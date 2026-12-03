//! iOS 生产桥：通过 `veyl-tunnel` 插件调 Swift。
//!
//! 宿主与 SecretStore 的通用实现在 `veyl_client_core::bridge`；这里只提供
//! [`TauriBridge`]（用插件的 `debug_call` 实现 core 的 `MobileBridge`）。

use serde_json::Value;

use veyl_client_core::bridge::MobileBridge;

pub struct TauriBridge {
    app: tauri::AppHandle,
}

impl TauriBridge {
    pub fn new(app: tauri::AppHandle) -> Self {
        Self { app }
    }
}

impl MobileBridge for TauriBridge {
    fn call(&self, command: &str, payload: Value) -> Result<Value, String> {
        veyl_tunnel::debug_call(&self.app, command, payload)
    }
}
