//! Windows 系统代理：`HKCU\...\Internet Settings` 的 `ProxyEnable` / `ProxyServer`，
//! 改完调 WinINet 的 `InternetSetOptionW` 让缓存立刻刷新（移植自主客户端同名前缀文件，
//! 并按本仓 proxy 的契约补齐了两处：PAC 与残留清理）。
//!
//! 与 macOS 后端的差别：
//! - 读写的是一组注册表值，不是 per-service 的 `networksetup`；
//! - 只有一个端点，没有「多个服务各自一个端点」的概念；
//! - 崩溃恢复只靠租约文件 + 下次启动的 `recover_on_startup`，Windows 上不看门狗。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
use winreg::types::FromRegValue;
use winreg::RegKey;

use super::ProxyBackend;

pub struct WindowsProxy;

const SETTINGS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

/// 我们动过的那几个值的原样备份。缺失的键在还原时删掉，而不是写成 0。
///
/// `ProxyOverride` 不在这里：`apply` 从没写过它，写回只会冒改坏类型的风险
/// （用户原本可能是 `REG_MULTI_SZ`，我们写回的是 `REG_SZ`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WinPayload {
    pub proxy_enable: Option<u32>,
    pub proxy_server: Option<String>,
    /// 自动配置脚本。它不是我们要写的值，但**必须临时清掉**：PAC 优先于手动代理，
    /// 留着它我们的代理就不生效（界面显示已连接、流量却没走我们）。断开再原样还回。
    pub auto_config_url: Option<String>,
}

impl ProxyBackend for WindowsProxy {
    fn capture(&self) -> Result<Value, String> {
        let key = open()?;
        let payload = WinPayload {
            proxy_enable: read_opt(&key, "ProxyEnable")?,
            proxy_server: read_opt(&key, "ProxyServer")?,
            auto_config_url: read_opt(&key, "AutoConfigURL")?,
        };
        serde_json::to_value(payload).map_err(|error| format!("备份系统代理失败：{error}"))
    }

    fn apply(&self, port: u16) -> Result<(), String> {
        let key = open()?;
        key.set_value("ProxyEnable", &1u32)
            .map_err(|error| format!("写 ProxyEnable 失败：{error}"))?;
        key.set_value("ProxyServer", &format!("127.0.0.1:{port}"))
            .map_err(|error| format!("写 ProxyServer 失败：{error}"))?;
        // PAC 压过手动代理：不清掉它，上面写进去的端点等于没写。删失败不能咽下去，
        // 否则就退回「界面显示已连接、流量却没走我们」的静默状态。
        match key.delete_value("AutoConfigURL") {
            Ok(()) => {}
            // 本来就没有 PAC 是最常见的情况，不算失败。
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("清 AutoConfigURL 失败（PAC 会盖住我们的代理）：{error}")),
        }
        notify_settings_changed();
        Ok(())
    }

    fn restore(&self, payload: &Value) -> Result<(), String> {
        let payload: WinPayload = serde_json::from_value(payload.clone())
            .map_err(|error| format!("解析系统代理备份失败：{error}"))?;
        let key = open()?;

        restore_value(&key, "ProxyEnable", payload.proxy_enable)?;
        restore_value(&key, "ProxyServer", payload.proxy_server)?;
        restore_value(&key, "AutoConfigURL", payload.auto_config_url)?;

        notify_settings_changed();
        Ok(())
    }

    fn current(&self) -> Result<Option<String>, String> {
        let key = open()?;
        let enabled: u32 = key.get_value("ProxyEnable").unwrap_or(0);
        if enabled == 0 {
            return Ok(None);
        }
        let server: String = key.get_value("ProxyServer").unwrap_or_default();
        if server.is_empty() {
            Ok(None)
        } else {
            Ok(Some(server))
        }
    }

    /// Windows 只有一个端点，这里就是当前值。
    fn active_endpoints(&self) -> Result<Vec<String>, String> {
        Ok(self.current()?.into_iter().collect())
    }

    fn original_endpoint(&self, payload: &Value) -> Option<String> {
        let payload: WinPayload = serde_json::from_value(payload.clone()).ok()?;
        // 用户原本没开代理（或没填服务器）：没有「原来的端点」可回。
        if payload.proxy_enable != Some(1) {
            return None;
        }
        payload.proxy_server.filter(|server| !server.is_empty())
    }

    /// 没有租约、但系统代理还指着我们端口段：上次没收尾干净的残留。
    ///
    /// 不清掉的话 `conflicting_owner()` 会把它当成「另一个代理」，用户会卡在
    /// 一个永远连不上、也解释不通的状态里（macOS 上撞到过同一条路径）。
    fn clear_stale_endpoints(&self) -> Result<usize, String> {
        let key = open()?;
        // 这里读失败一律当「不是我们的」处理：与 `capture` 的严格口径**故意不同**。
        // capture 要把值记下来供还原，读错就必须中止；这里只是在找残留，认不出来
        // 就什么都不动——少清一次不会坏事，清错一次会动到用户的设置。
        let enabled: u32 = key.get_value("ProxyEnable").unwrap_or(0);
        if enabled == 0 {
            return Ok(0);
        }
        let server: String = key.get_value("ProxyServer").unwrap_or_default();
        if !is_our_endpoint(&server) {
            return Ok(0);
        }
        let _ = key.set_value("ProxyEnable", &0u32);
        let _ = key.delete_value("ProxyServer");
        notify_settings_changed();
        Ok(1)
    }
}

/// 这个端点是不是我们写进去的（回环 + 混合端口段）。
///
/// 只认完全等于 `127.0.0.1:<段内端口>` 的串：我们的 `apply` 写的就是这个形状，
/// 用户自己配的多协议串（`http=...;https=...`）不会被误清。
fn is_our_endpoint(server: &str) -> bool {
    server
        .strip_prefix("127.0.0.1:")
        .and_then(|port| port.parse::<u16>().ok())
        .is_some_and(|port| crate::proxy_ports::MIXED_PORT_RANGE.contains(&port))
}

fn open() -> Result<RegKey, String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(SETTINGS_KEY, KEY_READ | KEY_WRITE)
        .map_err(|error| format!("打开 Internet Settings 失败：{error}"))
}

/// 读一个值：**不存在**给 `None`，**读不出来**直接报错。
///
/// 两者混同会出事：还原时 `None` 意味着「删掉它」，若把「类型不对读不出来」
/// （第三方工具把 `ProxyEnable` 写成 `REG_SZ`）也当成 `None`，就会删掉用户的值。
fn read_opt<T: FromRegValue>(key: &RegKey, name: &str) -> Result<Option<T>, String> {
    match key.get_value::<T, _>(name) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("读 {name} 失败：{error}")),
    }
}

/// 还原一个值：备份里有就写回，没有就删掉（不能留下我们写的那个）。
fn restore_value<T: winreg::types::ToRegValue>(
    key: &RegKey,
    name: &str,
    value: Option<T>,
) -> Result<(), String> {
    match value {
        Some(value) => key
            .set_value(name, &value)
            .map_err(|error| format!("还原 {name} 失败：{error}")),
        None => {
            let _ = key.delete_value(name);
            Ok(())
        }
    }
}

fn notify_settings_changed() {
    use windows_sys::Win32::Networking::WinInet::{
        InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
    };
    // WinINet 缓存了代理配置，改完注册表必须显式通知，否则其它进程看不到。
    unsafe {
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_SETTINGS_CHANGED,
            std::ptr::null_mut(),
            0,
        );
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_REFRESH,
            std::ptr::null_mut(),
            0,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 备份与还原是同一份 JSON：字段缺失也要能解出来（旧版本可能没写全）。
    #[test]
    fn a_payload_round_trips_through_json() {
        let payload = WinPayload {
            proxy_enable: Some(0),
            proxy_server: Some("corp.example:8080".into()),
            auto_config_url: None,
        };
        let value = serde_json::to_value(&payload).unwrap();
        let back: WinPayload = serde_json::from_value(value).unwrap();
        assert_eq!(back.proxy_enable, Some(0));
        assert_eq!(back.proxy_server.as_deref(), Some("corp.example:8080"));
        assert_eq!(back.auto_config_url, None);
    }

    /// 「原来的端点」只有用户本来就开着代理、而且填了服务器时才算数；
    /// 否则还原时不该把任何东西当成该回去的地址。
    #[test]
    fn the_original_endpoint_only_counts_when_a_proxy_was_on() {
        let proxy = WindowsProxy;
        assert_eq!(
            proxy.original_endpoint(&json!({"proxy_enable": 1, "proxy_server": "10.0.0.1:3128"})),
            Some("10.0.0.1:3128".into())
        );
        assert_eq!(
            proxy.original_endpoint(&json!({"proxy_enable": 0, "proxy_server": "10.0.0.1:3128"})),
            None
        );
        assert_eq!(
            proxy.original_endpoint(&json!({"proxy_enable": 1, "proxy_server": ""})),
            None
        );
        assert_eq!(proxy.original_endpoint(&json!({})), None);
    }

    /// 只清我们自己的端点：用户的多协议串与别的端口都不动。
    #[test]
    fn only_our_own_endpoint_shape_is_recognized() {
        assert!(is_our_endpoint("127.0.0.1:17890"));
        assert!(is_our_endpoint("127.0.0.1:17899"));
        assert!(!is_our_endpoint("127.0.0.1:17889"));
        assert!(!is_our_endpoint("127.0.0.1:17900"));
        assert!(!is_our_endpoint("127.0.0.1:7890"));
        assert!(!is_our_endpoint("http=127.0.0.1:17890;https=127.0.0.1:17890"));
        assert!(!is_our_endpoint("corp.example:8080"));
        assert!(!is_our_endpoint(""));
    }
}
