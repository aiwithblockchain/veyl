use super::macos_wire;
use super::{ApplyAttempt, PlatformProxy, Prompt};
use crate::runtime::{RuntimeError, RuntimeResult};

pub struct MacProxy;

impl PlatformProxy for MacProxy {
    fn platform(&self) -> &'static str {
        "macos"
    }

    fn capture(&self) -> RuntimeResult<serde_json::Value> {
        macos_wire::capture().map_err(RuntimeError::Proxy)
    }

    fn apply(&self, port: u16, prompt: Prompt) -> ApplyAttempt {
        // Ask：用户主动连接时，写系统代理被「需要管理员」拒绝就弹 macOS 授权框。
        let outcome = macos_wire::apply(port, prompt);
        ApplyAttempt {
            written: outcome.written,
            result: outcome.result.map_err(RuntimeError::Proxy),
        }
    }

    fn restore(&self, payload: &serde_json::Value, prompt: Prompt) -> RuntimeResult<()> {
        macos_wire::restore(payload, prompt).map_err(RuntimeError::Proxy)
    }

    fn current(&self) -> RuntimeResult<Option<String>> {
        macos_wire::current().map_err(RuntimeError::Proxy)
    }

    fn active_endpoints(&self) -> RuntimeResult<Vec<String>> {
        macos_wire::active_endpoints().map_err(RuntimeError::Proxy)
    }

    fn original_endpoint(&self, payload: &serde_json::Value) -> Option<String> {
        macos_wire::original_endpoint(payload)
    }
}
