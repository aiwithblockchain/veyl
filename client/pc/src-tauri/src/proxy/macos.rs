//! macOS 系统代理：把 `macos_wire` 的读写包成 App 使用的后端。

use serde_json::Value;

use super::guard::GuardBackend;
use super::macos_wire;

pub struct MacProxy;

impl MacProxy {
    pub fn capture(&self) -> Result<Value, String> {
        macos_wire::capture()
    }

    pub fn apply(&self, port: u16) -> Result<(), String> {
        macos_wire::apply(port)
    }

    pub fn restore(&self, payload: &Value) -> Result<(), String> {
        macos_wire::restore(payload)
    }

    pub fn current(&self) -> Result<Option<String>, String> {
        macos_wire::current()
    }

    pub fn active_endpoints(&self) -> Result<Vec<String>, String> {
        macos_wire::active_endpoints()
    }

    pub fn original_endpoint(&self, payload: &Value) -> Option<String> {
        macos_wire::original_endpoint(payload)
    }
}

/// 看门狗二进制与 App 共用同一套判定；这里把 macos_wire 接进 `GuardBackend`。
impl GuardBackend for MacProxy {
    fn current(&self) -> Result<Option<String>, String> {
        macos_wire::current()
    }

    fn endpoint_in_use(&self, endpoint: &str) -> Result<bool, String> {
        Ok(macos_wire::active_endpoints()?
            .iter()
            .any(|value| value == endpoint))
    }

    fn restore(&self, payload: &Value) -> Result<(), String> {
        macos_wire::restore(payload)
    }

    fn original_endpoint(&self, payload: &Value) -> Option<String> {
        macos_wire::original_endpoint(payload)
    }
}
