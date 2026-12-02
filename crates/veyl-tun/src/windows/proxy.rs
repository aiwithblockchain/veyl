//! Windows 用户级系统代理（HKCU Internet Settings）的读写与卸载清理。
//!
//! 主程序的 `proxy::windows` 与 `veyl-service --uninstall` 共用这一份实现：
//! 注册表布局、WinINet 通知都只在这里写一次。

use serde::{Deserialize, Serialize};
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
use winreg::RegKey;

pub const SETTINGS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WinPayload {
    pub proxy_enable: Option<u32>,
    pub proxy_server: Option<String>,
    pub proxy_override: Option<String>,
}

pub fn capture() -> Result<WinPayload, String> {
    let key = open()?;
    Ok(WinPayload {
        proxy_enable: key.get_value("ProxyEnable").ok(),
        proxy_server: key.get_value("ProxyServer").ok(),
        proxy_override: key.get_value("ProxyOverride").ok(),
    })
}

/// 把系统代理指向本机 `port`。
pub fn apply(port: u16) -> Result<(), String> {
    let key = open()?;
    key.set_value("ProxyEnable", &1u32)
        .map_err(|error| format!("write ProxyEnable: {error}"))?;
    key.set_value("ProxyServer", &format!("127.0.0.1:{port}"))
        .map_err(|error| format!("write ProxyServer: {error}"))?;
    notify_settings_changed();
    Ok(())
}

pub fn restore(payload: &WinPayload) -> Result<(), String> {
    let key = open()?;
    match payload.proxy_enable {
        Some(value) => key
            .set_value("ProxyEnable", &value)
            .map_err(|error| format!("restore ProxyEnable: {error}"))?,
        None => {
            let _ = key.delete_value("ProxyEnable");
        }
    }
    match payload.proxy_server.as_deref() {
        Some(value) => key
            .set_value("ProxyServer", &value)
            .map_err(|error| format!("restore ProxyServer: {error}"))?,
        None => {
            let _ = key.delete_value("ProxyServer");
        }
    }
    match payload.proxy_override.as_deref() {
        Some(value) => key
            .set_value("ProxyOverride", &value)
            .map_err(|error| format!("restore ProxyOverride: {error}"))?,
        None => {
            let _ = key.delete_value("ProxyOverride");
        }
    }
    notify_settings_changed();
    Ok(())
}

/// 当前启用的系统代理端点；没启用或为空时返回 `None`。
pub fn current() -> Result<Option<String>, String> {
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

pub fn original_endpoint(payload: &WinPayload) -> Option<String> {
    if payload.proxy_enable != Some(1) {
        return None;
    }
    payload
        .proxy_server
        .clone()
        .filter(|server| !server.is_empty())
}

/// 卸载清理的结果，让调用方能把「端口仍有人监听」与「本来就没设置」区分开。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopbackReset {
    /// 已关闭并清掉残留代理。
    Cleared,
    /// 没有启用代理，或代理不指向本机回环。
    NotApplicable,
    /// 代理指向本机回环，但端口上仍有进程监听（可能是别的本机代理）。
    PortStillListening,
}

/// 卸载用：系统代理若仍指向本机回环（Veyl 的代理端口），关闭并清掉。
/// 只处理本机回环端点；`ProxyEnable=0` 但 `ProxyServer` 仍是回环残值时也清掉。
/// 端口上仍有进程在监听时不碰——那可能是用户自己的本机代理；等 500ms
/// 再确认一次，给刚被结束的 sing-box 一点释放端口的时间。
pub fn reset_loopback_proxy() -> Result<LoopbackReset, String> {
    use std::net::TcpStream;
    use std::time::Duration;

    let key = open()?;
    let server: String = key.get_value("ProxyServer").unwrap_or_default();
    if !is_loopback(&server) {
        return Ok(LoopbackReset::NotApplicable);
    }
    if let Some(address) = loopback_socket(&server) {
        let listening = || TcpStream::connect_timeout(&address, Duration::from_millis(300)).is_ok();
        if listening() {
            std::thread::sleep(Duration::from_millis(500));
            if listening() {
                return Ok(LoopbackReset::PortStillListening);
            }
        }
    }
    restore(&WinPayload {
        proxy_enable: Some(0),
        proxy_server: None,
        proxy_override: None,
    })?;
    Ok(LoopbackReset::Cleared)
}

fn loopback_socket(server: &str) -> Option<std::net::SocketAddr> {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

    let (host, port) = server.trim().rsplit_once(':')?;
    let port: u16 = port.trim().parse().ok()?;
    let host = host.trim().trim_matches(|c| c == '[' || c == ']');
    match host.to_ascii_lowercase().as_str() {
        "127.0.0.1" | "localhost" => Some(SocketAddr::from((Ipv4Addr::LOCALHOST, port))),
        "::1" => Some(SocketAddr::from((Ipv6Addr::LOCALHOST, port))),
        _ => None,
    }
}

/// 端点是否是本机回环（大小写不敏感）。
pub fn is_loopback(server: &str) -> bool {
    let server = server.trim().to_ascii_lowercase();
    let (host, _) = server.rsplit_once(':').unwrap_or((server.as_str(), ""));
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
        || server.contains("127.0.0.1")
        || server.contains("localhost")
}

fn open() -> Result<RegKey, String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(SETTINGS_KEY, KEY_READ | KEY_WRITE)
        .map_err(|error| format!("open Internet Settings: {error}"))
}

fn notify_settings_changed() {
    use windows_sys::Win32::Networking::WinInet::{
        InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
    };
    // WinINet 缓存了代理配置，改注册表后必须显式通知。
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

    #[test]
    fn loopback_endpoints_are_recognised() {
        for server in [
            "127.0.0.1:7890",
            "localhost:2080",
            "[::1]:7897",
            "127.0.0.1",
        ] {
            assert!(is_loopback(server), "{server}");
        }
        for server in ["10.0.0.1:8080", "proxy.example:3128", ""] {
            assert!(!is_loopback(server), "{server}");
        }
    }

    #[test]
    fn original_endpoint_requires_an_enabled_proxy() {
        let payload = WinPayload {
            proxy_enable: Some(1),
            proxy_server: Some("127.0.0.1:7890".into()),
            proxy_override: None,
        };
        assert_eq!(
            original_endpoint(&payload).as_deref(),
            Some("127.0.0.1:7890")
        );
        let disabled = WinPayload {
            proxy_enable: Some(0),
            ..payload
        };
        assert_eq!(original_endpoint(&disabled), None);
    }
}
