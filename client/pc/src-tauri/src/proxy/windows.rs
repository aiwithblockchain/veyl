//! Windows 系统代理后端：把 `windows_wire` 的注册表读写包成 App 使用的后端。
//!
//! 具体语义（备份哪些值、PAC 怎么处理、残留怎么清）都在 `windows_wire`，
//! 那份不依赖任何 trait，看门狗二进制引的是同一份。

use serde_json::Value;

use super::windows_wire;
use super::{conservative_attempt, ApplyAttempt, Prompt};

pub struct WindowsProxy;

impl WindowsProxy {
    pub fn capture(&self) -> Result<Value, String> {
        windows_wire::capture()
    }

    pub fn apply(&self, port: u16, _prompt: Prompt) -> ApplyAttempt {
        // 注册表分两步写入（先开关后地址），失败时无法确认已写到哪一步：
        // 按已写保守保留备份，交给回滚还原。
        conservative_attempt(windows_wire::apply(port))
    }

    pub fn restore(&self, payload: &Value, _prompt: Prompt) -> Result<(), String> {
        windows_wire::restore(payload)
    }

    pub fn current(&self) -> Result<Option<String>, String> {
        windows_wire::current()
    }

    pub fn active_endpoints(&self) -> Result<Vec<String>, String> {
        windows_wire::active_endpoints()
    }

    pub fn original_endpoint(&self, payload: &Value) -> Option<String> {
        windows_wire::original_endpoint(payload)
    }

    pub fn clear_stale_endpoints(&self, _prompt: Prompt) -> Result<usize, String> {
        windows_wire::clear_stale_endpoints()
    }
}
