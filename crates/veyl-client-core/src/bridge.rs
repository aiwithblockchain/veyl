//! 移动端宿主与 SecretStore：经 [`MobileBridge`] 调各端原生插件。
//!
//! 两端插件都只暴露一个「按命令名调用」的入口（iOS 是 `veyl-tunnel` 的
//! `debug_call`，内部就是 `PluginHandle::run_mobile_plugin`；Android 实现
//! 同形状的调用）。这里用 [`MobileBridge`] 抽出来，单测不需要真机 / Tauri 运行时。
//!
//! 状态推送：iOS 等默认桥在 `tunnelStart` 时把 `Channel<TunnelStatusUpdate>` /
//! `Channel<SpeedSnapshot>` 放进 payload 的 `statusChannel` / `speedChannel`；
//! Android 等支持持久订阅的桥在首次 `status()` / `start()` 前一次性调
//! `tunnelListen` 注册两个 Channel，之后 `tunnelStart` payload 不再携带 Channel。
//! Channel 存在宿主里，与 Tunnel 同寿命，避免 drop 后状态不再更新。

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::sync::mpsc::UnboundedSender;

use crate::models::{SpeedSnapshot, SpeedTestError, SpeedTestResult};
use crate::secrets::{SecretError, SecretFuture, SecretStore};
use crate::tunnel::{
    HostFuture, SelectOutboundError, TunnelError, TunnelHost, TunnelStatusUpdate,
};

/// 可替换的桥：生产走 Tauri 插件，测试用 FakeBridge。
pub trait MobileBridge: Send + Sync {
    fn call(&self, command: &str, payload: Value) -> Result<Value, String>;

    /// 是否支持先注册一次 `tunnelListen` 持久订阅，再由 `tunnelStart` 复用通道。
    /// 默认 false（iOS 等保持 `tunnelStart` 自带 Channel 的旧协议）。
    fn supports_persistent_listen(&self) -> bool {
        false
    }

    /// 原生插件的 `speedTest`；结果接受 `{results:[...]}` 或裸数组。
    fn speed_test(&self, tags: Vec<String>) -> Result<Vec<SpeedTestResult>, SpeedTestError> {
        let value = self
            .call("speedTest", json!({ "tags": tags }))
            .map_err(|error| speed_test_error(&error))?;
        parse_speed_results(value)
    }

    /// 原生插件的 `selectOutbound`：已连接时热切换 selector 的当前节点。
    ///
    /// 插件回 `{ok: bool, error?: string}`；没接这个命令时会直接 reject。
    /// 只有明确 `ok = true` 才算成功，避免把 `{ok:false}` 当成功。
    fn select_outbound(&self, group: &str, outbound: &str) -> Result<(), SelectOutboundError> {
        let value = self
            .call("selectOutbound", json!({ "group": group, "outbound": outbound }))
            .map_err(|error| select_outbound_error(&error))?;
        match value.get("ok").and_then(Value::as_bool) {
            Some(true) => Ok(()),
            Some(false) => Err(select_outbound_error(
                value.get("error").and_then(Value::as_str).unwrap_or_default(),
            )),
            None => Err(SelectOutboundError::Failed),
        }
    }

    /// 原生插件的 `speedSnapshot {profileId}`：冷启动读宿主落盘的上次快照。
    /// 命令不存在、无文件或解析失败都当没有缓存。
    fn speed_snapshot(&self, profile_id: &str) -> Option<SpeedSnapshot> {
        match self.call("speedSnapshot", json!({ "profileId": profile_id })) {
            Ok(Value::Null) => None,
            Ok(value) => serde_json::from_value(value).ok(),
            Err(_) => None,
        }
    }
}

pub struct MobileTunnelHost {
    bridge: Arc<dyn MobileBridge>,
    status_tx: UnboundedSender<TunnelStatusUpdate>,
    speed_tx: UnboundedSender<SpeedSnapshot>,
    /// 每次 start 换一个新的 Channel；必须持有到下一次 start，否则回调被释放。
    channel: Mutex<Option<Channel<TunnelStatusUpdate>>>,
    speed_channel: Mutex<Option<Channel<SpeedSnapshot>>>,
    /// 持久订阅是否已成功调过 `tunnelListen`；false 时首次 status/start 会注册一次。
    persistent_subscribed: tokio::sync::Mutex<bool>,
}

impl MobileTunnelHost {
    pub fn new(
        bridge: Arc<dyn MobileBridge>,
        status_tx: UnboundedSender<TunnelStatusUpdate>,
        speed_tx: UnboundedSender<SpeedSnapshot>,
    ) -> Self {
        Self {
            bridge,
            status_tx,
            speed_tx,
            channel: Mutex::new(None),
            speed_channel: Mutex::new(None),
            persistent_subscribed: tokio::sync::Mutex::new(false),
        }
    }

    fn new_status_channel(&self) -> Channel<TunnelStatusUpdate> {
        Channel::<TunnelStatusUpdate>::new({
            let status_tx = self.status_tx.clone();
            move |body| {
                if let Some(status) = parse_status_body(body) {
                    let _ = status_tx.send(status);
                }
                Ok(())
            }
        })
    }

    fn new_speed_channel(&self) -> Channel<SpeedSnapshot> {
        Channel::<SpeedSnapshot>::new({
            let speed_tx = self.speed_tx.clone();
            move |body| {
                if let Some(snapshot) = parse_speed_body(body) {
                    let _ = speed_tx.send(snapshot);
                }
                Ok(())
            }
        })
    }

    fn store_channels(
        &self,
        channel: Channel<TunnelStatusUpdate>,
        speed_channel: Channel<SpeedSnapshot>,
    ) {
        *self
            .channel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(channel);
        *self
            .speed_channel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(speed_channel);
    }

    /// Android 等持久订阅桥：首次 status/start 前创建并缓存两个 Channel，
    /// 调一次 `tunnelListen`；后续调用复用同一对 Channel，不重复注册。
    fn ensure_subscribed(&self) -> HostFuture<'_, Result<(), TunnelError>> {
        Box::pin(async move {
            if !self.bridge.supports_persistent_listen() {
                return Ok(());
            }
            let mut subscribed = self.persistent_subscribed.lock().await;
            if *subscribed {
                return Ok(());
            }
            let channel = self.new_status_channel();
            let speed_channel = self.new_speed_channel();
            self.store_channels(channel.clone(), speed_channel.clone());
            let payload = json!({
                "statusChannel": channel,
                "speedChannel": speed_channel,
            });
            let bridge = self.bridge.clone();
            match tokio::task::spawn_blocking(move || bridge.call("tunnelListen", payload)).await {
                Ok(Ok(_)) => {
                    *subscribed = true;
                    Ok(())
                }
                Ok(Err(error)) => Err(tunnel_error_for("tunnelListen", &error)),
                Err(_) => Err(TunnelError::StartFailed),
            }
        })
    }
}

impl TunnelHost for MobileTunnelHost {
    fn start<'a>(
        &'a self,
        config_json: String,
        profile_id: String,
    ) -> HostFuture<'a, Result<(), TunnelError>> {
        Box::pin(async move {
            let payload = if self.bridge.supports_persistent_listen() {
                self.ensure_subscribed().await?;
                json!({
                    "config": config_json,
                    "profileId": profile_id,
                })
            } else {
                let channel = self.new_status_channel();
                let speed_channel = self.new_speed_channel();
                self.store_channels(channel.clone(), speed_channel.clone());
                json!({
                    "config": config_json,
                    "profileId": profile_id,
                    "statusChannel": channel,
                    "speedChannel": speed_channel,
                })
            };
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

    fn stage<'a>(
        &'a self,
        config_json: String,
        profile_id: String,
    ) -> HostFuture<'a, Result<(), TunnelError>> {
        Box::pin(async move {
            let payload = json!({
                "config": config_json,
                "profileId": profile_id,
            });
            let bridge = self.bridge.clone();
            match tokio::task::spawn_blocking(move || bridge.call("tunnelStage", payload)).await {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(error)) => Err(tunnel_error_for("tunnelStage", &error)),
                Err(_) => Err(TunnelError::StartFailed),
            }
        })
    }

    fn status<'a>(&'a self) -> HostFuture<'a, Result<TunnelStatusUpdate, TunnelError>> {
        Box::pin(async move {
            if self.bridge.supports_persistent_listen() {
                // 订阅失败不阻断状态查询：persistent_subscribed 保持 false，下次再重试注册。
                let _ = self.ensure_subscribed().await;
            }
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

    fn select_outbound<'a>(
        &'a self,
        group: String,
        outbound: String,
    ) -> HostFuture<'a, Result<(), SelectOutboundError>> {
        Box::pin(async move {
            let bridge = self.bridge.clone();
            match tokio::task::spawn_blocking(move || bridge.select_outbound(&group, &outbound))
                .await
            {
                Ok(result) => result,
                Err(_) => Err(SelectOutboundError::Failed),
            }
        })
    }

    fn speed_snapshot<'a>(
        &'a self,
        profile_id: String,
    ) -> HostFuture<'a, Option<SpeedSnapshot>> {
        Box::pin(async move {
            let bridge = self.bridge.clone();
            match tokio::task::spawn_blocking(move || bridge.speed_snapshot(&profile_id)).await {
                Ok(snapshot) => snapshot,
                Err(_) => None,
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

fn parse_speed_body(body: InvokeResponseBody) -> Option<SpeedSnapshot> {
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

/// 宿主 reject 的字符串码（`[start_failed] - ...`）映射到 TunnelError。
fn tunnel_error_for(command: &str, error: &str) -> TunnelError {
    if error.contains("VPN_PERMISSION_DENIED") {
        TunnelError::PermissionDenied
    } else if error.contains("unsupported") {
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

fn select_outbound_error(error: &str) -> SelectOutboundError {
    if error.contains("not_ready") {
        SelectOutboundError::NotReady
    } else if error.contains("not_found") {
        SelectOutboundError::NotFound
    } else if error.contains("invalid_argument") || error.contains("invalid_state") {
        SelectOutboundError::InvalidArgument
    } else {
        // 插件还没暴露 selectOutbound 时也落到这里；调用方会回退重启。
        SelectOutboundError::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{FetchOutcome, SpeedState, SyncError};
    use crate::service::{FetchFuture, Fetcher, Service};
    use crate::store::Store;
    use crate::subscription_url::SubscriptionUrl;
    use crate::tunnel::{ConnectionEventSink, ConnectionSnapshot, ConnectionState, SystemClock, Tunnel};
    use std::collections::HashMap;
    use std::time::Duration;

    #[derive(Default)]
    struct FakeBridge {
        calls: Mutex<Vec<(String, Value)>>,
        responses: Mutex<HashMap<String, Result<Value, String>>>,
        persistent_listen: bool,
        tunnel_listen_fail_remaining: Mutex<usize>,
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
            if command == "tunnelListen" {
                let mut remaining = self.tunnel_listen_fail_remaining.lock().unwrap();
                if *remaining > 0 {
                    *remaining -= 1;
                    return Err("[start_failed]".into());
                }
            }
            self.responses
                .lock()
                .unwrap()
                .get(command)
                .cloned()
                .unwrap_or(Ok(Value::Null))
        }

        fn supports_persistent_listen(&self) -> bool {
            self.persistent_listen
        }
    }

    #[derive(Default)]
    struct RecordingEvents {
        snapshots: Mutex<Vec<ConnectionSnapshot>>,
    }

    impl ConnectionEventSink for RecordingEvents {
        fn emit(&self, snapshot: ConnectionSnapshot) {
            self.snapshots.lock().unwrap().push(snapshot);
        }
    }

    struct NoopFetcher;

    impl Fetcher for NoopFetcher {
        fn fetch<'a>(&'a self, _url: &'a SubscriptionUrl) -> FetchFuture<'a> {
            Box::pin(async { FetchOutcome::Failed(SyncError::Network) })
        }
    }

    fn service_for(
        bridge: Arc<FakeBridge>,
        host: Arc<MobileTunnelHost>,
        events: Arc<RecordingEvents>,
        dir: &tempfile::TempDir,
    ) -> Service {
        let store = Store::new(dir.path()).unwrap();
        let tunnel = Tunnel::new(host, Arc::new(SystemClock), events);
        Service::with_tunnel(
            store,
            Arc::new(MobileSecretStore::new(bridge)),
            Arc::new(NoopFetcher),
            tunnel,
            "test",
        )
    }

    async fn assert_channel_callbacks_reach_service(
        host: &Arc<MobileTunnelHost>,
        service: &Service,
        events: &RecordingEvents,
        status_rx: &mut tokio::sync::mpsc::UnboundedReceiver<TunnelStatusUpdate>,
        speed_rx: &mut tokio::sync::mpsc::UnboundedReceiver<SpeedSnapshot>,
    ) {
        let status_channel = host.channel.lock().unwrap().as_ref().unwrap().clone();
        status_channel
            .send(TunnelStatusUpdate {
                state: ConnectionState::Connected,
                profile_id: Some("p1".into()),
                node: Some("node-a".into()),
                updated_at: Some("2026-12-03T00:00:02.000Z".into()),
                ..TunnelStatusUpdate::idle()
            })
            .unwrap();
        let pushed_status = tokio::time::timeout(Duration::from_secs(1), status_rx.recv())
            .await
            .unwrap()
            .unwrap();
        service.apply_tunnel_status(pushed_status).await;
        let last = events
            .snapshots
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("tunnel status should emit a connection snapshot");
        assert_eq!(last.state, ConnectionState::Connected);
        assert_eq!(last.profile_id.as_deref(), Some("p1"));

        let speed_channel = host.speed_channel.lock().unwrap().as_ref().unwrap().clone();
        speed_channel
            .send(SpeedSnapshot {
                profile_id: Some("p1".into()),
                updated_at: Some("2026-12-03T00:00:02.500Z".into()),
                results: vec![SpeedTestResult {
                    tag: "node-a".into(),
                    state: SpeedState::Ok,
                    delay_ms: Some(42),
                    error: None,
                    tested_at: Some(1_796_256_000_500),
                }],
                from_cache: false,
            })
            .unwrap();
        let pushed_speed = tokio::time::timeout(Duration::from_secs(1), speed_rx.recv())
            .await
            .unwrap()
            .unwrap();
        service.apply_speed_snapshot(pushed_speed);
        let cached = service.connection_speeds("p1").await;
        assert_eq!(cached.results.len(), 1);
        assert_eq!(cached.results[0].delay_ms, Some(42));
    }

    fn host() -> (Arc<FakeBridge>, MobileTunnelHost) {
        let bridge = Arc::new(FakeBridge::default());
        let (status_tx, _status_rx) = tokio::sync::mpsc::unbounded_channel();
        let (speed_tx, _speed_rx) = tokio::sync::mpsc::unbounded_channel();
        (
            bridge.clone(),
            MobileTunnelHost::new(bridge, status_tx, speed_tx),
        )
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
        assert!(calls[0].1["speedChannel"].is_string());
    }

    #[tokio::test]
    async fn persistent_listen_android_subscribes_once_and_starts_without_channels() {
        let bridge = Arc::new(FakeBridge {
            persistent_listen: true,
            ..Default::default()
        });
        let (status_tx, mut status_rx) = tokio::sync::mpsc::unbounded_channel();
        let (speed_tx, mut speed_rx) = tokio::sync::mpsc::unbounded_channel();
        let host = Arc::new(MobileTunnelHost::new(
            bridge.clone(),
            status_tx,
            speed_tx,
        ));
        let events = Arc::new(RecordingEvents::default());
        let dir = tempfile::tempdir().unwrap();
        let service = service_for(bridge.clone(), host.clone(), events.clone(), &dir);

        bridge.respond(
            "tunnelStatus",
            Ok(json!({
                "state": "connected",
                "profileId": "p1",
                "node": "node-a",
                "updatedAt": "2026-12-03T00:00:01.123Z"
            })),
        );
        let first = host.status().await.unwrap();
        assert_eq!(first.state, ConnectionState::Connected);

        let calls = bridge.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, "tunnelListen");
        assert!(calls[0].1["statusChannel"].is_string());
        assert!(calls[0].1["speedChannel"].is_string());
        assert_eq!(calls[1].0, "tunnelStatus");

        let status_channel_id = host.channel.lock().unwrap().as_ref().unwrap().id();
        let speed_channel_id = host.speed_channel.lock().unwrap().as_ref().unwrap().id();

        // 重连/再次对账复用已注册的持久订阅，不重复发 tunnelListen。
        host.status().await.unwrap();
        let calls = bridge.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|(command, _)| command == "tunnelListen")
                .count(),
            1
        );
        assert_eq!(
            calls
                .iter()
                .filter(|(command, _)| command == "tunnelStatus")
                .count(),
            2
        );

        host.start("{\"log\":{}}".into(), "p1".into())
            .await
            .unwrap();
        let calls = bridge.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|(command, _)| command == "tunnelListen")
                .count(),
            1
        );
        let start = calls
            .iter()
            .find(|(command, _)| command == "tunnelStart")
            .expect("tunnelStart should be called");
        assert_eq!(
            start.1,
            json!({"config": "{\"log\":{}}", "profileId": "p1"})
        );
        assert!(start.1.get("statusChannel").is_none());
        assert!(start.1.get("speedChannel").is_none());
        assert_eq!(
            host.channel.lock().unwrap().as_ref().unwrap().id(),
            status_channel_id
        );
        assert_eq!(
            host.speed_channel.lock().unwrap().as_ref().unwrap().id(),
            speed_channel_id
        );

        host.status().await.unwrap();
        let calls = bridge.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|(command, _)| command == "tunnelListen")
                .count(),
            1
        );
        assert_eq!(
            calls
                .iter()
                .filter(|(command, _)| command == "tunnelStatus")
                .count(),
            3
        );

        assert_channel_callbacks_reach_service(
            &host,
            &service,
            &events,
            &mut status_rx,
            &mut speed_rx,
        )
        .await;
    }

    #[tokio::test]
    async fn status_falls_back_when_persistent_listen_fails_and_retries() {
        let bridge = Arc::new(FakeBridge {
            persistent_listen: true,
            tunnel_listen_fail_remaining: Mutex::new(1),
            ..Default::default()
        });
        let (status_tx, _status_rx) = tokio::sync::mpsc::unbounded_channel();
        let (speed_tx, _speed_rx) = tokio::sync::mpsc::unbounded_channel();
        let host = MobileTunnelHost::new(bridge.clone(), status_tx, speed_tx);

        bridge.respond(
            "tunnelStatus",
            Ok(json!({
                "state": "connected",
                "profileId": "p1",
                "node": "node-a",
                "updatedAt": "2026-12-03T00:00:01.123Z"
            })),
        );

        let first = host.status().await.unwrap();
        assert_eq!(first.state, ConnectionState::Connected);
        let subscribed = *host.persistent_subscribed.lock().await;
        assert!(!subscribed);
        let calls = bridge.calls();
        assert_eq!(
            calls
                .iter()
                .map(|(command, _)| command.as_str())
                .collect::<Vec<_>>(),
            vec!["tunnelListen", "tunnelStatus"]
        );

        let second = host.status().await.unwrap();
        assert_eq!(second.state, ConnectionState::Connected);
        let subscribed = *host.persistent_subscribed.lock().await;
        assert!(subscribed);
        let calls = bridge.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|(command, _)| command == "tunnelListen")
                .count(),
            2
        );
        assert_eq!(
            calls
                .iter()
                .filter(|(command, _)| command == "tunnelStatus")
                .count(),
            2
        );

        host.status().await.unwrap();
        let calls = bridge.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|(command, _)| command == "tunnelListen")
                .count(),
            2
        );
        assert_eq!(
            calls
                .iter()
                .filter(|(command, _)| command == "tunnelStatus")
                .count(),
            3
        );
    }

    #[tokio::test]
    async fn default_bridge_keeps_start_channels_and_never_listens() {
        let bridge = Arc::new(FakeBridge::default());
        let (status_tx, mut status_rx) = tokio::sync::mpsc::unbounded_channel();
        let (speed_tx, mut speed_rx) = tokio::sync::mpsc::unbounded_channel();
        let host = Arc::new(MobileTunnelHost::new(
            bridge.clone(),
            status_tx,
            speed_tx,
        ));
        let events = Arc::new(RecordingEvents::default());
        let dir = tempfile::tempdir().unwrap();
        let service = service_for(bridge.clone(), host.clone(), events.clone(), &dir);

        bridge.respond(
            "tunnelStatus",
            Ok(json!({
                "state": "connected",
                "profileId": "p1",
                "updatedAt": "2026-12-03T00:00:01.123Z"
            })),
        );
        host.status().await.unwrap();
        let calls = bridge.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "tunnelStatus");
        assert!(calls.iter().all(|(command, _)| command != "tunnelListen"));

        host.start("{\"log\":{}}".into(), "p1".into())
            .await
            .unwrap();
        host.status().await.unwrap();
        let calls = bridge.calls();
        assert!(calls.iter().all(|(command, _)| command != "tunnelListen"));
        assert_eq!(
            calls
                .iter()
                .filter(|(command, _)| command == "tunnelStatus")
                .count(),
            2
        );
        let start = calls
            .iter()
            .find(|(command, _)| command == "tunnelStart")
            .expect("tunnelStart should be called");
        assert_eq!(start.1["config"], "{\"log\":{}}");
        assert_eq!(start.1["profileId"], "p1");
        assert!(start.1["statusChannel"].is_string());
        assert!(start.1["speedChannel"].is_string());

        assert_channel_callbacks_reach_service(
            &host,
            &service,
            &events,
            &mut status_rx,
            &mut speed_rx,
        )
        .await;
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
    async fn stage_sends_only_the_config_and_profile() {
        let (bridge, host) = host();
        host.stage("{\"route\":{}}".into(), "p1".into())
            .await
            .unwrap();
        let calls = bridge.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "tunnelStage");
        assert_eq!(
            calls[0].1,
            json!({"config": "{\"route\":{}}", "profileId": "p1"})
        );
    }

    #[tokio::test]
    async fn status_parses_the_host_payload() {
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
    async fn reject_codes_map_to_tunnel_errors() {
        let cases = [
            ("tunnelStart", "[start_failed]", TunnelError::StartFailed),
            ("tunnelStart", "[unsupported]", TunnelError::Unsupported),
            ("tunnelStart", "[invalid_state]", TunnelError::InvalidState),
            ("tunnelStart", "[VPN_PERMISSION_DENIED]", TunnelError::PermissionDenied),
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

    #[test]
    fn parses_speed_channel_bodies_with_snake_case_results() {
        let body = InvokeResponseBody::Json(
            r#"{"profileId":"p1","updatedAt":"2026-12-03T00:00:00.500Z","results":[
                {"tag":"node-a","state":"ok","delay_ms":88,"tested_at":1796256000500},
                {"tag":"node-b","state":"unreachable","error":"UNREACHABLE"}
            ]}"#
            .into(),
        );
        let snapshot = parse_speed_body(body).unwrap();
        assert_eq!(snapshot.profile_id.as_deref(), Some("p1"));
        assert_eq!(
            snapshot.updated_at.as_deref(),
            Some("2026-12-03T00:00:00.500Z")
        );
        assert_eq!(snapshot.results.len(), 2);
        assert_eq!(snapshot.results[0].delay_ms, Some(88));
        assert_eq!(snapshot.results[0].tested_at, Some(1_796_256_000_500));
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

    #[tokio::test]
    async fn select_outbound_sends_group_and_outbound() {
        let (bridge, host) = host();
        bridge.respond("selectOutbound", Ok(json!({"ok": true})));
        host.select_outbound("proxy".into(), "node-b".into())
            .await
            .unwrap();

        let calls = bridge.calls();
        assert_eq!(calls[0].0, "selectOutbound");
        assert_eq!(calls[0].1, json!({"group": "proxy", "outbound": "node-b"}));
    }

    #[tokio::test]
    async fn select_outbound_resolved_failure_is_an_error() {
        let (bridge1, host1) = host();
        bridge1.respond(
            "selectOutbound",
            Ok(json!({"ok": false, "error": "not_found"})),
        );
        let error = host1
            .select_outbound("proxy".into(), "node-b".into())
            .await
            .unwrap_err();
        assert_eq!(error, SelectOutboundError::NotFound);

        // 没有 ok 字段（插件/扩展都没实现）不能当成成功。
        let (bridge2, host2) = host();
        bridge2.respond("selectOutbound", Ok(Value::Null));
        assert_eq!(
            host2
                .select_outbound("proxy".into(), "node-b".into())
                .await
                .unwrap_err(),
            SelectOutboundError::Failed
        );
    }

    #[tokio::test]
    async fn speed_snapshot_reads_the_cold_cache() {
        let (bridge, host) = host();
        bridge.respond(
            "speedSnapshot",
            Ok(json!({
                "profileId": "p1",
                "updatedAt": "2026-12-03T00:00:00.500Z",
                "results": [
                    {"tag": "node-a", "state": "ok", "delay_ms": 66, "tested_at": 1_796_256_000_500_i64}
                ]
            })),
        );

        let snapshot = host.speed_snapshot("p1".into()).await.unwrap();
        assert_eq!(snapshot.profile_id.as_deref(), Some("p1"));
        assert_eq!(snapshot.results[0].delay_ms, Some(66));
        let calls = bridge.calls();
        assert_eq!(calls[0].0, "speedSnapshot");
        assert_eq!(calls[0].1, json!({"profileId": "p1"}));

        bridge.respond("speedSnapshot", Ok(Value::Null));
        assert!(host.speed_snapshot("p1".into()).await.is_none());

        // 插件还没接命令时会 reject；冷启动按无缓存处理。
        bridge.respond("speedSnapshot", Err("[unsupported]".into()));
        assert!(host.speed_snapshot("p1".into()).await.is_none());
    }

    #[tokio::test]
    async fn select_outbound_error_codes_map() {
        let cases = [
            ("not_ready", SelectOutboundError::NotReady),
            ("not_found", SelectOutboundError::NotFound),
            ("invalid_argument", SelectOutboundError::InvalidArgument),
            ("something_else", SelectOutboundError::Failed),
        ];
        for (wire, expected) in cases {
            let (bridge, host) = host();
            bridge.respond("selectOutbound", Err(format!("[{wire}]")));
            let error = host
                .select_outbound("proxy".into(), "node-b".into())
                .await
                .unwrap_err();
            assert_eq!(error, expected, "{wire}");
        }
    }
}
