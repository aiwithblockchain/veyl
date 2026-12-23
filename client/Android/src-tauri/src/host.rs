//! Android 生产桥：通过 `tauri-plugin-veyl-tunnel` 调 Kotlin 的 `VeylTunnelPlugin`。
//!
//! 状态推送与 SecretStore 的通用实现在 `veyl_client_core::bridge`；这里只提供
//! [`TauriBridge`]（用插件的 `debug_call` 实现 core 的 `MobileBridge`）。
//! 命令名与 Kotlin 侧约定一致：`tunnelStart` / `tunnelStage` / `tunnelStop` /
//! `tunnelStatus` / `selectOutbound` / `speedTest` / `speedSnapshot` / `secretsSet` /
//! `secretsGet` / `secretsDelete`（见 `veyl_client_core::bridge`）。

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
        tauri_plugin_veyl_tunnel::debug_call(&self.app, command, payload)
    }

    fn supports_persistent_listen(&self) -> bool {
        true
    }
}
