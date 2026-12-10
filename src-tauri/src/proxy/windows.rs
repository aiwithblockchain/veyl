//! Windows 系统代理：注册表与 WinINet 的实现在共享 crate 里
//! （`veyl_tun::windows::proxy`），`veyl-service --uninstall` 用同一份做清理。

use super::{conservative_attempt, ApplyAttempt, PlatformProxy, Prompt};
use crate::runtime::{RuntimeError, RuntimeResult};
use veyl_tun::windows::proxy as shared;

pub use shared::WinPayload;

pub struct WindowsProxy;

fn wrap<T>(result: Result<T, String>) -> RuntimeResult<T> {
    result.map_err(RuntimeError::Proxy)
}

impl PlatformProxy for WindowsProxy {
    fn platform(&self) -> &'static str {
        "windows"
    }

    fn capture(&self) -> RuntimeResult<serde_json::Value> {
        serde_json::to_value(wrap(shared::capture())?).map_err(|error| {
            RuntimeError::Proxy(format!("serialize Windows proxy backup: {error}"))
        })
    }

    fn apply(&self, port: u16, _prompt: Prompt) -> ApplyAttempt {
        // 注册表分两步写入（先开关后地址），失败时无法确认已写到哪一步：
        // 按已写保守保留备份，交给回滚还原。
        // 共享 crate 另有卸载清理调用方，不在本批改动范围，因此由这里按 1 计。
        conservative_attempt(wrap(shared::apply(port)))
    }

    fn restore(&self, payload: &serde_json::Value, _prompt: Prompt) -> RuntimeResult<()> {
        let parsed: WinPayload = serde_json::from_value(payload.clone())
            .map_err(|error| RuntimeError::Proxy(format!("parse Windows proxy backup: {error}")))?;
        wrap(shared::restore(&parsed))
    }

    fn current(&self) -> RuntimeResult<Option<String>> {
        wrap(shared::current())
    }

    fn original_endpoint(&self, payload: &serde_json::Value) -> Option<String> {
        serde_json::from_value(payload.clone())
            .ok()
            .and_then(|payload: WinPayload| shared::original_endpoint(&payload))
    }
}
