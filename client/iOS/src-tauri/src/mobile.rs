//! iOS 生产宿主与 SecretStore：通过 `veyl-tunnel` 插件调 Swift。
//!
//! 插件 crate 只公开了 `debug_call`（内部就是 `PluginHandle::run_mobile_plugin`），
//! 这里用 [`MobileBridge`] 抽出来，单测不需要真机 / Tauri 运行时。
//!
//! 状态推送：`tunnelStart` 时把一个 `tauri::ipc::Channel<TunnelStatusUpdate>`
//! 放进 payload 的 `statusChannel`；Swift 会向它发状态。Channel 存在宿主里，
//! 与 Tunnel 同寿命，避免 drop 后状态不再更新。

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::sync::mpsc::UnboundedSender;

use crate::models::{SpeedTestError, SpeedTestResult};
use crate::secrets::{SecretError, SecretFuture, SecretStore};
use crate::tunnel::{HostFuture, TunnelError, TunnelHost, TunnelStatusUpdate};

/// 可替换的桥：生产走 Tauri 插件，测试用 FakeBridge。
pub trait MobileBridge: Send + Sync {
    fn call(&self, command: &str, payload: Value) -> Result<Value, String>;

    /// Swift `speedTest`；结果接受 `{results:[...]}` 或裸数组。
    fn speed_test(&self, tags: Vec<String>) -> Result<Vec<SpeedTestResult>, SpeedTestError> {
        let value = self
            .call("speedTest", json!({ "tags": tags }))
            .map_err(|error| speed_test_error(&error))?;
        parse_speed_results(value)
    }
}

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

pub struct MobileTunnelHost {
    bridge: Arc<dyn MobileBridge>,
    status_tx: UnboundedSender<TunnelStatusUpdate>,
    /// 每次 start 换一个新的 Channel；必须持有到下一次 start，否则回调被释放。
    channel: Mutex<Option<Channel<TunnelStatusUpdate>>>,
}

impl MobileTunnelHost {
    pub fn new(
        bridge: Arc<dyn MobileBridge>,
        status_tx: UnboundedSender<TunnelStatusUpdate>,
    ) -> Self {
        Self {
            bridge,
            status_tx,
            channel: Mutex::new(None),
        }
    }
}

impl TunnelHost for MobileTunnelHost {
    fn start<'a>(
        &'a self,
        config_json: String,
        profile_id: String,
    ) -> HostFuture<'a, Result<(), TunnelError>> {
        Box::pin(async move {
            let channel = Channel::<TunnelStatusUpdate>::new({
                let status_tx = self.status_tx.clone();
                move |body| {
                    if let Some(status) = parse_status_body(body) {
                        let _ = status_tx.send(status);
                    }
                    Ok(())
                }
            });
            *self
                .channel
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(channel.clone());

            let payload = json!({
                "config": config_json,
                "profileId": profile_id,
                "statusChannel": channel,
            });
            let bridge = self.bridge.clone();
            match tokio::task::spawn_blocking(move || bridge.call("tunnelStart", payload)).await {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(error)) => Err(tunnel_error_for("tunnelStart", &error)),
                Err(_) => Err(TunnelError::StartFailed),
            }
        })
    }

    fn stop<'a>(&'a self) -> HostFuture<'a, Result<(), TunnelError>> {
        Box::pin(async move {
            let bridge = self.bridge.clone();
            match tokio::task::spawn_blocking(move || bridge.call("tunnelStop", json!({}))).await {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(error)) => Err(tunnel_error_for("tunnelStop", &error)),
                Err(_) => Err(TunnelError::StopFailed),
            }
        })
    }

    fn status<'a>(&'a self) -> HostFuture<'a, Result<TunnelStatusUpdate, TunnelError>> {
        Box::pin(async move {
            let bridge = self.bridge.clone();
            match tokio::task::spawn_blocking(move || bridge.call("tunnelStatus", json!({}))).await
            {
                Ok(Ok(value)) => {
                    serde_json::from_value(value).map_err(|_| TunnelError::Unsupported)
                }
                Ok(Err(error)) => Err(status_error(&error)),
                Err(_) => Err(TunnelError::Unsupported),
            }
        })
    }

    fn speed_test<'a>(
        &'a self,
        tags: Vec<String>,
    ) -> HostFuture<'a, Result<Vec<SpeedTestResult>, SpeedTestError>> {
        Box::pin(async move {
            let bridge = self.bridge.clone();
            match tokio::task::spawn_blocking(move || bridge.speed_test(tags)).await {
                Ok(result) => result,
                Err(_) => Err(SpeedTestError::UrlTestFailed),
            }
        })
    }
}

pub struct MobileSecretStore {
    bridge: Arc<dyn MobileBridge>,
}

impl MobileSecretStore {
    pub fn new(bridge: Arc<dyn MobileBridge>) -> Self {
        Self { bridge }
    }
}

impl SecretStore for MobileSecretStore {
    fn set<'a>(
        &'a self,
        account: &'a str,
        value: &'a str,
    ) -> SecretFuture<'a, Result<(), SecretError>> {
        let bridge = self.bridge.clone();
        let account = account.to_string();
        let value = value.to_string();
        Box::pin(async move {
            match tokio::task::spawn_blocking(move || {
                bridge.call("secretsSet", json!({ "account": account, "value": value }))
            })
            .await
            {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(error)) => Err(secret_error(&error)),
                Err(_) => Err(SecretError::Failed),
            }
        })
    }

    fn get<'a>(
        &'a self,
        account: &'a str,
    ) -> SecretFuture<'a, Result<Option<String>, SecretError>> {
        let bridge = self.bridge.clone();
        let account = account.to_string();
        Box::pin(async move {
            match tokio::task::spawn_blocking(move || {
                bridge.call("secretsGet", json!({ "account": account }))
            })
            .await
            {
                Ok(Ok(Value::Null)) => Ok(None),
                Ok(Ok(Value::String(value))) => Ok(Some(value)),
                Ok(Ok(_)) => Err(SecretError::Failed),
                Ok(Err(error)) => Err(secret_error(&error)),
                Err(_) => Err(SecretError::Failed),
            }
        })
    }

    fn delete<'a>(&'a self, account: &'a str) -> SecretFuture<'a, Result<(), SecretError>> {
        let bridge = self.bridge.clone();
        let account = account.to_string();
        Box::pin(async move {
            match tokio::task::spawn_blocking(move || {
                bridge.call("secretsDelete", json!({ "account": account }))
            })
            .await
            {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(error)) => Err(secret_error(&error)),
                Err(_) => Err(SecretError::Failed),
            }
        })
    }
}

fn parse_status_body(body: InvokeResponseBody) -> Option<TunnelStatusUpdate> {
    let text = match body {
        InvokeResponseBody::Json(text) => text,
        InvokeResponseBody::Raw(bytes) => String::from_utf8(bytes).ok()?,
    };
    serde_json::from_str(&text).ok()
}

fn parse_speed_results(value: Value) -> Result<Vec<SpeedTestResult>, SpeedTestError> {
    let payload = value.get("results").cloned().unwrap_or(value);
    serde_json::from_value(payload).map_err(|_| SpeedTestError::UrlTestFailed)
}

fn speed_test_error(error: &str) -> SpeedTestError {
    if error.contains("not_ready") {
        SpeedTestError::NotReady
    } else if error.contains("invalid_state") {
        SpeedTestError::InvalidState
    } else if error.contains("timeout") {
        SpeedTestError::Timeout
    } else if error.contains("urltest_failed") {
        SpeedTestError::UrlTestFailed
    } else {
        SpeedTestError::UrlTestFailed
    }
}

/// Swift reject 的字符串码（`[start_failed] - ...`）映射到 TunnelError。
fn tunnel_error_for(command: &str, error: &str) -> TunnelError {
    if error.contains("unsupported") {
        TunnelError::Unsupported
    } else if error.contains("invalid_state") {
        TunnelError::InvalidState
    } else if error.contains("stop_failed") {
        TunnelError::StopFailed
    } else if error.contains("start_failed") {
        TunnelError::StartFailed
    } else if command == "tunnelStop" {
        TunnelError::StopFailed
    } else {
        TunnelError::StartFailed
    }
}

fn status_error(error: &str) -> TunnelError {
    if error.contains("invalid_state") {
        TunnelError::InvalidState
    } else {
        TunnelError::Unsupported
    }
}

fn secret_error(error: &str) -> SecretError {
    if error.contains("unsupported") {
        SecretError::Unsupported
    } else {
        SecretError::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::SpeedState;
    use crate::tunnel::ConnectionState;
    use std::collections::HashMap;

    #[derive(Default)]
    struct FakeBridge {
        calls: Mutex<Vec<(String, Value)>>,
        responses: Mutex<HashMap<String, Result<Value, String>>>,
    }

    impl FakeBridge {
        fn respond(&self, command: &str, response: Result<Value, String>) {
            self.responses
                .lock()
                .unwrap()
                .insert(command.to_string(), response);
        }

        fn calls(&self) -> Vec<(String, Value)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl MobileBridge for FakeBridge {
        fn call(&self, command: &str, payload: Value) -> Result<Value, String> {
            self.calls
                .lock()
                .unwrap()
                .push((command.to_string(), payload));
            self.responses
                .lock()
                .unwrap()
                .get(command)
                .cloned()
                .unwrap_or(Ok(Value::Null))
        }
    }

    fn host() -> (Arc<FakeBridge>, MobileTunnelHost) {
        let bridge = Arc::new(FakeBridge::default());
        let (status_tx, _status_rx) = tokio::sync::mpsc::unbounded_channel();
        (bridge.clone(), MobileTunnelHost::new(bridge, status_tx))
    }

    #[tokio::test]
    async fn start_sends_the_expected_payload_and_channel() {
        let (bridge, host) = host();
        host.start("{\"log\":{}}".into(), "p1".into())
            .await
            .unwrap();

        let calls = bridge.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "tunnelStart");
        assert_eq!(calls[0].1["config"], "{\"log\":{}}");
        assert_eq!(calls[0].1["profileId"], "p1");
        assert!(calls[0].1["statusChannel"].is_string());
    }

    #[tokio::test]
    async fn stop_sends_an_empty_payload() {
        let (bridge, host) = host();
        host.stop().await.unwrap();
        let calls = bridge.calls();
        assert_eq!(calls[0].0, "tunnelStop");
        assert_eq!(calls[0].1, json!({}));
    }

    #[tokio::test]
    async fn status_parses_the_swift_payload() {
        let (bridge, host) = host();
        bridge.respond(
            "tunnelStatus",
            Ok(json!({
                "state": "connected",
                "profileId": "p1",
                "node": "node-a",
                "updatedAt": "2026-12-03T00:00:00.123Z"
            })),
        );
        let status = host.status().await.unwrap();
        assert_eq!(status.state, ConnectionState::Connected);
        assert_eq!(status.profile_id.as_deref(), Some("p1"));
        assert_eq!(status.node.as_deref(), Some("node-a"));
        assert_eq!(
            status.updated_at.as_deref(),
            Some("2026-12-03T00:00:00.123Z")
        );
    }

    #[tokio::test]
    async fn swift_reject_codes_map_to_tunnel_errors() {
        let cases = [
            ("tunnelStart", "[start_failed]", TunnelError::StartFailed),
            ("tunnelStart", "[unsupported]", TunnelError::Unsupported),
            ("tunnelStart", "[invalid_state]", TunnelError::InvalidState),
            ("tunnelStop", "[stop_failed]", TunnelError::StopFailed),
        ];
        for (command, error, expected) in cases {
            let (bridge, host) = host();
            bridge.respond(command, Err(error.to_string()));
            let result = if command == "tunnelStart" {
                host.start("{}".into(), "p1".into()).await
            } else {
                host.stop().await
            };
            assert_eq!(result.unwrap_err(), expected, "{command} {error}");
        }
    }

    #[test]
    fn parses_channel_status_bodies() {
        let body = InvokeResponseBody::Json(
            r#"{"state":"connecting","substate":"installing_profile"}"#.into(),
        );
        let status = parse_status_body(body).unwrap();
        assert_eq!(status.state, ConnectionState::Connecting);
    }

    #[tokio::test]
    async fn secrets_use_the_expected_commands() {
        let bridge = Arc::new(FakeBridge::default());
        let store = MobileSecretStore::new(bridge.clone());

        store
            .set("p1", "https://veyl:mp_x@example.com/v1/mobile/profile")
            .await
            .unwrap();
        assert_eq!(
            bridge.calls()[0],
            (
                "secretsSet".to_string(),
                json!({"account": "p1", "value": "https://veyl:mp_x@example.com/v1/mobile/profile"})
            )
        );

        bridge.respond("secretsGet", Ok(json!("https://example.com")));
        assert_eq!(
            store.get("p1").await.unwrap().as_deref(),
            Some("https://example.com")
        );

        bridge.respond("secretsGet", Ok(Value::Null));
        assert_eq!(store.get("p1").await.unwrap(), None);

        store.delete("p1").await.unwrap();
        assert_eq!(bridge.calls().last().unwrap().0, "secretsDelete");
    }

    #[tokio::test]
    async fn secret_errors_map_to_secret_failed() {
        let bridge = Arc::new(FakeBridge::default());
        let store = MobileSecretStore::new(bridge.clone());
        bridge.respond("secretsGet", Err("[secret_failed]".into()));
        assert_eq!(store.get("p1").await, Err(SecretError::Failed));
    }

    #[tokio::test]
    async fn speed_test_sends_tags_and_parses_results() {
        let (bridge, host) = host();
        bridge.respond(
            "speedTest",
            Ok(json!({"results": [
                {"tag": "node-a", "state": "ok", "delay_ms": 123, "tested_at": 1_796_256_000_123_i64},
                {"tag": "node-b", "state": "unreachable", "error": "UNREACHABLE", "tested_at": 1_796_256_000_456_i64},
                {"tag": "node-c", "state": "untested"}
            ]})),
        );

        let results = host
            .speed_test(vec!["node-a".into(), "node-b".into(), "node-c".into()])
            .await
            .unwrap();
        let calls = bridge.calls();
        assert_eq!(calls[0].0, "speedTest");
        assert_eq!(calls[0].1, json!({"tags": ["node-a", "node-b", "node-c"]}));
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].state, SpeedState::Ok);
        assert_eq!(results[0].delay_ms, Some(123));
        assert_eq!(results[0].tested_at, Some(1_796_256_000_123));
        assert_eq!(results[1].state, SpeedState::Unreachable);
        assert_eq!(results[2].state, SpeedState::Untested);
    }

    #[tokio::test]
    async fn speed_test_accepts_camel_case_payload_too() {
        let (bridge, host) = host();
        bridge.respond(
            "speedTest",
            Ok(json!({"results": [
                {"tag": "node-a", "state": "ok", "delayMs": 321, "testedAt": 1_796_256_000_321_i64}
            ]})),
        );

        let results = host.speed_test(vec!["node-a".into()]).await.unwrap();
        assert_eq!(results[0].state, SpeedState::Ok);
        assert_eq!(results[0].delay_ms, Some(321));
        assert_eq!(results[0].tested_at, Some(1_796_256_000_321));
    }

    #[tokio::test]
    async fn speed_test_error_codes_map() {
        let cases = [
            ("not_ready", SpeedTestError::NotReady),
            ("invalid_state", SpeedTestError::InvalidState),
            ("timeout", SpeedTestError::Timeout),
            ("urltest_failed", SpeedTestError::UrlTestFailed),
        ];
        for (wire, expected) in cases {
            let (bridge, host) = host();
            bridge.respond("speedTest", Err(format!("[{wire}]")));
            let error = host.speed_test(vec!["node-a".into()]).await.unwrap_err();
            assert_eq!(error, expected, "{wire}");
        }
    }
}
