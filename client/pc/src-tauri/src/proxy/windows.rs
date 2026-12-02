//! Windows 系统代理：`HKCU\...\Internet Settings` 的 `ProxyEnable` / `ProxyServer`，
//! 改完调 WinINet 的 `InternetSetOptionW` 让缓存立刻刷新（移植自主客户端同名前缀文件）。
//!
//! 与 macOS 后端的差别：
//! - 读写的是一组注册表值，不是 per-service 的 `networksetup`；
//! - 没有「多个服务各自一个端点」的概念，所以 `clear_stale_endpoints` 无事可做；
//! - 崩溃恢复只靠租约文件 + 下次启动的 `recover_on_startup`，Windows 上不看门狗。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
use winreg::RegKey;

use super::ProxyBackend;

pub struct WindowsProxy;

const SETTINGS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

/// 我们动过的那三个值的原样备份。缺失的键在还原时删掉，而不是写成 0。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WinPayload {
    pub proxy_enable: Option<u32>,
    pub proxy_server: Option<String>,
    pub proxy_override: Option<String>,
}

impl ProxyBackend for WindowsProxy {
    fn capture(&self) -> Result<Value, String> {
        let payload = read_payload(&open()?);
        serde_json::to_value(payload).map_err(|error| format!("备份系统代理失败：{error}"))
    }

    fn apply(&self, port: u16) -> Result<(), String> {
        let key = open()?;
        key.set_value("ProxyEnable", &1u32)
            .map_err(|error| format!("写 ProxyEnable 失败：{error}"))?;
        key.set_value("ProxyServer", &format!("127.0.0.1:{port}"))
            .map_err(|error| format!("写 ProxyServer 失败：{error}"))?;
        notify_settings_changed();
        Ok(())
    }

    fn restore(&self, payload: &Value) -> Result<(), String> {
        let payload: WinPayload = serde_json::from_value(payload.clone())
            .map_err(|error| format!("解析系统代理备份失败：{error}"))?;
        let key = open()?;

        restore_value(&key, "ProxyEnable", payload.proxy_enable)?;
        restore_value(&key, "ProxyServer", payload.proxy_server)?;
        restore_value(&key, "ProxyOverride", payload.proxy_override)?;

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

    /// Windows 只有「当前代理」这一项，收尾清理没有对象可清。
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

    fn clear_stale_endpoints(&self) -> Result<usize, String> {
        Ok(0)
    }
}

fn open() -> Result<RegKey, String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(SETTINGS_KEY, KEY_READ | KEY_WRITE)
        .map_err(|error| format!("打开 Internet Settings 失败：{error}"))
}

fn read_payload(key: &RegKey) -> WinPayload {
    WinPayload {
        proxy_enable: key.get_value("ProxyEnable").ok(),
        proxy_server: key.get_value("ProxyServer").ok(),
        proxy_override: key.get_value("ProxyOverride").ok(),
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
            proxy_override: None,
        };
        let value = serde_json::to_value(&payload).unwrap();
        let back: WinPayload = serde_json::from_value(value).unwrap();
        assert_eq!(back.proxy_enable, Some(0));
        assert_eq!(back.proxy_server.as_deref(), Some("corp.example:8080"));
        assert_eq!(back.proxy_override, None);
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
}

