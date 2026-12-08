//! 隧道状态机与宿主抽象。
//!
//! 本层不接触系统隧道 API：宿主由 [`TunnelHost`] 隔离，各端插件提供实现
//! （iOS Swift / Network Extension，Android Kotlin / VpnService）。未接宿主时
//! 返回 [`TunnelError::Unsupported`]。状态变化通过 [`ConnectionEventSink`] 交给
//! 命令层发 `connection-changed`；宿主的状态推送走独立事件 `tunnel-status`，
//! 由 [`Tunnel::apply_external_status`] 校准。
//!
//! 状态：`idle → connecting → connected → disconnecting → idle`；失败 → `failed`。
//! 快照序列化用 camelCase、`since` 是 ISO-8601 UTC 字符串（iOS 技术设计 §6）。

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::models::{
    SpeedSnapshot, SpeedTestError, SpeedTestResult, TunnelSubstate, masked_node_name,
};

pub type HostFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    #[default]
    Idle,
    Connecting,
    Connected,
    Disconnecting,
    Failed,
}

// Rust 与各端适配层（Swift / Kotlin）共用的 wire format 码。
pub const WIRE_UNSUPPORTED: &str = "unsupported";
pub const WIRE_INVALID_STATE: &str = "invalid_state";
pub const WIRE_START_FAILED: &str = "start_failed";
pub const WIRE_STOP_FAILED: &str = "stop_failed";
pub const WIRE_SWITCH_FAILED: &str = "switch_failed";
/// 系统 VPN 授权被拒绝（目前只有 Android 会返回）。
pub const WIRE_PERMISSION_DENIED: &str = "VPN_PERMISSION_DENIED";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TunnelError {
    #[error("当前构建还没有接入隧道宿主")]
    Unsupported,
    #[error("当前状态不允许这个操作")]
    InvalidState,
    #[error("隧道启动失败")]
    StartFailed,
    /// 系统 VPN 授权被拒绝；不能当成普通启动失败，否则 UI 看不到「去授权」。
    #[error("VPN 授权被拒绝")]
    PermissionDenied,
    #[error("隧道停止失败")]
    StopFailed,
    #[error("等待隧道停止超时")]
    StopTimeout,
    #[error("切换节点失败，已保持断开")]
    SwitchFailed,
    /// 只用于回退成功的快照文案；不会作为命令错误返回。
    #[error("切换节点失败，已恢复原节点")]
    SwitchRecovered,
}

impl TunnelError {
    pub fn wire_code(&self) -> &'static str {
        match self {
            Self::Unsupported => WIRE_UNSUPPORTED,
            Self::InvalidState => WIRE_INVALID_STATE,
            Self::StartFailed => WIRE_START_FAILED,
            Self::PermissionDenied => WIRE_PERMISSION_DENIED,
            Self::StopFailed | Self::StopTimeout => WIRE_STOP_FAILED,
            Self::SwitchFailed | Self::SwitchRecovered => WIRE_SWITCH_FAILED,
        }
    }

    pub fn hint(&self) -> &'static str {
        match self {
            Self::Unsupported => "请使用完整安装包，并确认隧道组件已接入后再试。",
            Self::InvalidState => "等待当前操作结束再试。",
            Self::StartFailed => "重试；反复失败时重启 App。",
            Self::PermissionDenied => "重新连接会再次弹出授权；若在系统设置里关闭过 VPN，去设置里恢复。",
            Self::StopFailed => "重试；或在系统设置里关闭 VPN。",
            Self::StopTimeout => "在系统设置里检查 VPN 状态后重试。",
            Self::SwitchFailed => "重试，或回退到原节点。",
            Self::SwitchRecovered => "连接已恢复到原节点。",
        }
    }

    pub fn info(&self) -> TunnelErrorInfo {
        TunnelErrorInfo {
            code: self.wire_code().to_string(),
            message: self.to_string(),
            reason: None,
            hint: Some(self.hint().to_string()),
        }
    }
}

/// 连接事件/快照里的错误形状，与其它命令一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelErrorInfo {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// 发给前端的连接快照。字段 camelCase（与 ProfileView 的 snake_case 有意不同）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSnapshot {
    pub state: ConnectionState,
    /// 只在 `state = "connecting"` 时出现；小写枚举。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub substate: Option<TunnelSubstate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    /// 打码后的展示名，可为空。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// ISO-8601 UTC，例如 `2026-12-03T00:00:00Z`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<TunnelErrorInfo>,
}

/// 宿主状态，也是宿主经 `tunnel-status` 推送的 payload 形状。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TunnelStatusUpdate {
    pub state: ConnectionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub substate: Option<TunnelSubstate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// 宿主报 Failed 时必须带原因；Rust 会用它覆盖旧 error。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<TunnelErrorInfo>,
    /// ISO-8601 UTC；用于丢弃迟到的旧事件（事件串行消费）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl TunnelStatusUpdate {
    pub fn idle() -> Self {
        Self::default()
    }
}

/// 热切换（`selectOutbound`）的失败原因；生产宿主映射扩展的 wire 码。
/// 任何失败都只让调用方回退到 stop → start，不会直接写进快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SelectOutboundError {
    #[error("连接后可切换节点")]
    NotReady,
    #[error("找不到这个节点")]
    NotFound,
    #[error("切换参数无效")]
    InvalidArgument,
    #[error("切换节点失败")]
    Failed,
}

/// 宿主接口。生产实现由各端插件提供；测试用 FakeHost。
///
/// `status()` 是异步的：Tauri 插件调用本身异步，宿主缓存系统状态后返回。
pub trait TunnelHost: Send + Sync {
    fn start<'a>(
        &'a self,
        config_json: String,
        profile_id: String,
    ) -> HostFuture<'a, Result<(), TunnelError>>;
    /// 只持久化一份装配后的配置，供系统 always-on 恢复时使用；不启动、不影响运行中的隧道。
    ///
    /// 默认什么都不做：没有 always-on 概念的宿主不必实现。
    fn stage<'a>(
        &'a self,
        _config_json: String,
        _profile_id: String,
    ) -> HostFuture<'a, Result<(), TunnelError>> {
        Box::pin(async { Ok(()) })
    }
    fn stop<'a>(&'a self) -> HostFuture<'a, Result<(), TunnelError>>;
    fn status<'a>(&'a self) -> HostFuture<'a, Result<TunnelStatusUpdate, TunnelError>>;
    fn speed_test<'a>(
        &'a self,
        tags: Vec<String>,
    ) -> HostFuture<'a, Result<Vec<SpeedTestResult>, SpeedTestError>>;
    /// 已连接时热切换 selector 的当前节点，不断开隧道。
    fn select_outbound<'a>(
        &'a self,
        group: String,
        outbound: String,
    ) -> HostFuture<'a, Result<(), SelectOutboundError>>;
    /// 冷启动读取扩展落盘的上次测速快照；不支持/没有时返回 None。
    fn speed_snapshot<'a>(
        &'a self,
        profile_id: String,
    ) -> HostFuture<'a, Option<SpeedSnapshot>>;
}

/// 未接宿主前的占位宿主：启动/停止都返回 Unsupported，状态恒为 idle。
pub struct UnsupportedTunnelHost;

impl TunnelHost for UnsupportedTunnelHost {
    fn start<'a>(
        &'a self,
        _config_json: String,
        _profile_id: String,
    ) -> HostFuture<'a, Result<(), TunnelError>> {
        Box::pin(async { Err(TunnelError::Unsupported) })
    }

    fn stop<'a>(&'a self) -> HostFuture<'a, Result<(), TunnelError>> {
        Box::pin(async { Err(TunnelError::Unsupported) })
    }

    fn status<'a>(&'a self) -> HostFuture<'a, Result<TunnelStatusUpdate, TunnelError>> {
        Box::pin(async { Ok(TunnelStatusUpdate::idle()) })
    }

    fn speed_test<'a>(
        &'a self,
        _tags: Vec<String>,
    ) -> HostFuture<'a, Result<Vec<SpeedTestResult>, SpeedTestError>> {
        Box::pin(async { Err(SpeedTestError::NotReady) })
    }

    fn select_outbound<'a>(
        &'a self,
        _group: String,
        _outbound: String,
    ) -> HostFuture<'a, Result<(), SelectOutboundError>> {
        Box::pin(async { Err(SelectOutboundError::NotReady) })
    }

    fn speed_snapshot<'a>(
        &'a self,
        _profile_id: String,
    ) -> HostFuture<'a, Option<SpeedSnapshot>> {
        Box::pin(async { None })
    }
}

pub trait ConnectionEventSink: Send + Sync {
    fn emit(&self, snapshot: ConnectionSnapshot);
}

pub struct NoopConnectionEvents;

impl ConnectionEventSink for NoopConnectionEvents {
    fn emit(&self, _snapshot: ConnectionSnapshot) {}
}

pub trait Clock: Send + Sync {
    fn now(&self) -> SystemTime;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TunnelState {
    state: ConnectionState,
    substate: Option<TunnelSubstate>,
    profile_id: Option<String>,
    node: Option<String>,
    since: Option<String>,
    error: Option<TunnelErrorInfo>,
    /// 最后一次本地/宿主状态的时间戳，用于丢弃迟到的旧事件。
    updated_at: Option<String>,
}

impl Default for TunnelState {
    fn default() -> Self {
        Self {
            state: ConnectionState::Idle,
            substate: None,
            profile_id: None,
            node: None,
            since: None,
            error: None,
            updated_at: None,
        }
    }
}

impl TunnelState {
    fn snapshot(&self) -> ConnectionSnapshot {
        ConnectionSnapshot {
            state: self.state,
            substate: if self.state == ConnectionState::Connecting {
                self.substate
            } else {
                None
            },
            profile_id: self.profile_id.clone(),
            node: self.node.clone(),
            since: if self.state == ConnectionState::Connected {
                self.since.clone()
            } else {
                None
            },
            error: self.error.clone(),
        }
    }
}

pub struct Tunnel {
    host: Arc<dyn TunnelHost>,
    clock: Arc<dyn Clock>,
    events: Arc<dyn ConnectionEventSink>,
    start_timeout: Duration,
    stop_timeout: Duration,
    /// 隧道操作串行化：避免 connect/disconnect/switch/reconcile 交错改状态。
    op: tokio::sync::Mutex<()>,
    inner: Mutex<TunnelState>,
}

impl Tunnel {
    pub fn new(
        host: Arc<dyn TunnelHost>,
        clock: Arc<dyn Clock>,
        events: Arc<dyn ConnectionEventSink>,
    ) -> Self {
        Self {
            host,
            clock,
            events,
            start_timeout: Duration::from_secs(60),
            stop_timeout: Duration::from_secs(10),
            op: tokio::sync::Mutex::new(()),
            inner: Mutex::new(TunnelState::default()),
        }
    }

    /// 仅给尚未接宿主的构建用。
    pub fn unsupported() -> Self {
        Self::new(
            Arc::new(UnsupportedTunnelHost),
            Arc::new(SystemClock),
            Arc::new(NoopConnectionEvents),
        )
    }

    pub fn with_stop_timeout(mut self, timeout: Duration) -> Self {
        self.stop_timeout = timeout;
        self
    }

    pub fn with_timeouts(mut self, start: Duration, stop: Duration) -> Self {
        self.start_timeout = start;
        self.stop_timeout = stop;
        self
    }

    pub fn snapshot(&self) -> ConnectionSnapshot {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .snapshot()
    }

    /// 用宿主状态校准缓存；拿不到 op 锁时直接返回缓存，保证 UI 在
    /// connect 的 60s 内仍能查到状态。
    pub async fn reconcile(&self) -> Result<ConnectionSnapshot, TunnelError> {
        let guard = match self.op.try_lock() {
            Ok(guard) => guard,
            Err(_) => return Ok(self.snapshot()),
        };
        let result = self.reconcile_locked().await;
        drop(guard);
        result?;
        Ok(self.snapshot())
    }

    /// 与 `reconcile` 相同，但返回校准后的快照。
    pub async fn connection_status(&self) -> ConnectionSnapshot {
        let _ = self.reconcile().await;
        self.snapshot()
    }

    /// 宿主经 `tunnel-status` 推送时调用：校准缓存并发出 `connection-changed`。
    ///
    /// 不取 op 锁：connect 会全程持锁（最多 60s），加锁会让连接期间的子状态事件
    /// 排队到 connect 结束后再被时间戳排序丢弃。`apply_status` 自己按 `updatedAt`
    /// 严格排序，迟到事件不会盖掉更新的状态。
    pub async fn apply_external_status(&self, status: TunnelStatusUpdate) {
        self.apply_status(status);
    }

    /// 测速只发给宿主，不切 selector、不改连接状态。
    pub async fn speed_test(
        &self,
        tags: Vec<String>,
    ) -> Result<Vec<SpeedTestResult>, SpeedTestError> {
        self.host.speed_test(tags).await
    }

    /// 冷启动读扩展落盘的上次测速快照；读不到就是 None。
    pub async fn speed_snapshot(&self, profile_id: &str) -> Option<SpeedSnapshot> {
        self.host.speed_snapshot(profile_id.to_string()).await
    }

    /// 热切换：在已连接的隧道里切 selector 的当前节点，不断开。
    ///
    /// 失败不改快照，调用方据 `Err` 回退到 stop → start；成功后 `since` 保持不变。
    pub async fn select_outbound(
        &self,
        group: &str,
        outbound: &str,
    ) -> Result<ConnectionSnapshot, SelectOutboundError> {
        let _op = self.op.lock().await;
        // 内存里是 connected 不代表 NE 还在跑，先对账。
        let _ = self.reconcile_locked().await;
        if self.snapshot().state != ConnectionState::Connected {
            return Err(SelectOutboundError::NotReady);
        }
        self.host
            .select_outbound(group.to_string(), outbound.to_string())
            .await?;
        Ok(self.transition(ConnectionState::Connected, |state| {
            state.node = Some(masked_node_name(outbound));
            state.error = None;
        }))
    }

    pub async fn connect(
        &self,
        profile_id: &str,
        node: Option<&str>,
        config_json: String,
    ) -> Result<ConnectionSnapshot, TunnelError> {
        let _op = self.op.lock().await;
        // 先对账：NE 可能已经在跑，内存快照不能当真。
        let _ = self.reconcile_locked().await;
        if !matches!(
            self.snapshot().state,
            ConnectionState::Idle | ConnectionState::Failed
        ) {
            return Err(TunnelError::InvalidState);
        }

        let masked = node.map(masked_node_name);
        self.transition(ConnectionState::Connecting, |state| {
            state.substate = None;
            state.profile_id = Some(profile_id.to_string());
            state.node = masked.clone();
            state.since = None;
            state.error = None;
        });

        match self.start_host(config_json, profile_id.to_string()).await {
            Ok(()) => Ok(self.transition(ConnectionState::Connected, |state| {
                // 连接期间宿主可能推过 idle 把缓存清空；终止状态要自带身份字段。
                state.profile_id = Some(profile_id.to_string());
                state.node = masked;
                state.since = Some(iso8601_utc(self.clock.now()));
                state.error = None;
            })),
            Err(error) => {
                let info = error.info();
                self.transition(ConnectionState::Failed, |state| {
                    state.profile_id = Some(profile_id.to_string());
                    state.node = masked;
                    state.since = None;
                    state.error = Some(info);
                });
                Err(error)
            }
        }
    }

    /// 只持久化配置给 always-on 恢复用；不取 op 锁、不改状态，可与连接/断开并行。
    pub async fn stage(&self, config_json: String, profile_id: String) -> Result<(), TunnelError> {
        self.host.stage(config_json, profile_id).await
    }

    pub async fn disconnect(&self) -> Result<ConnectionSnapshot, TunnelError> {
        let _op = self.op.lock().await;
        // 先对账：内存里是 idle 不代表 NE 没在跑。
        let _ = self.reconcile_locked().await;
        match self.snapshot().state {
            ConnectionState::Idle => return Ok(self.snapshot()),
            // Failed 不再等于「宿主已经不在运行」：Android 的 always-on 恢复失败会刻意保留
            // 前台服务与通知（VeylVpnService.keepServiceOnFailure），不 stop 就会残留服务/VPN。
            // best-effort 收尾，失败或超时都不阻塞回到 idle。
            ConnectionState::Failed => {
                let _ = self.stop_host().await;
                return Ok(self.transition(ConnectionState::Idle, clear_connection));
            }
            ConnectionState::Disconnecting => return Err(TunnelError::InvalidState),
            ConnectionState::Connecting | ConnectionState::Connected => {}
        }

        self.transition(ConnectionState::Disconnecting, |state| {
            state.substate = None;
            state.error = None;
        });

        if let Err(error) = self.stop_host().await {
            let info = error.info();
            self.transition(ConnectionState::Idle, |state| {
                clear_connection(state);
                state.error = Some(info);
            });
            return Err(error);
        }
        if let Err(error) = self.wait_until_stopped().await {
            let info = error.info();
            self.transition(ConnectionState::Idle, |state| {
                clear_connection(state);
                state.error = Some(info);
            });
            return Err(error);
        }
        Ok(self.transition(ConnectionState::Idle, clear_connection))
    }

    pub async fn switch_node(
        &self,
        new_node: &str,
        new_config_json: String,
        fallback_config_json: String,
    ) -> Result<ConnectionSnapshot, TunnelError> {
        let _op = self.op.lock().await;
        let _ = self.reconcile_locked().await;
        let current = self.snapshot();
        if current.state != ConnectionState::Connected {
            return Err(TunnelError::InvalidState);
        }
        let profile_id = current.profile_id.unwrap_or_default();
        let old_node = current.node;

        self.transition(ConnectionState::Disconnecting, |state| {
            state.substate = None;
            state.error = None;
        });

        if self.stop_host().await.is_err() || self.wait_until_stopped().await.is_err() {
            return Err(self.fail_switch(TunnelError::SwitchFailed));
        }

        match self.start_host(new_config_json, profile_id.clone()).await {
            Ok(()) => Ok(self.transition(ConnectionState::Connected, |state| {
                state.node = Some(masked_node_name(new_node));
                state.since = Some(iso8601_utc(self.clock.now()));
                state.error = None;
            })),
            Err(_) => match self.start_host(fallback_config_json, profile_id).await {
                Ok(()) => {
                    // P2-4：回退成功返回 Ok；UI 视为「已回退、连接仍在」，不得断开界面。
                    let info = TunnelError::SwitchRecovered.info();
                    Ok(self.transition(ConnectionState::Connected, |state| {
                        state.node = old_node;
                        state.since = Some(iso8601_utc(self.clock.now()));
                        state.error = Some(info);
                    }))
                }
                Err(_) => Err(self.fail_switch(TunnelError::SwitchFailed)),
            },
        }
    }

    async fn reconcile_locked(&self) -> Result<(), TunnelError> {
        let status = self.host.status().await?;
        self.apply_status(status);
        Ok(())
    }

    fn apply_status(&self, status: TunnelStatusUpdate) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // 串行消费后仍可能收到迟到的旧事件；时间戳不前进就丢弃。
        if let (Some(existing), Some(incoming)) = (&inner.updated_at, &status.updated_at) {
            let ordered = match (parse_iso8601_utc(existing), parse_iso8601_utc(incoming)) {
                (Some(existing_ts), Some(incoming_ts)) => incoming_ts <= existing_ts,
                // 格式不认识时退回字符串比较。
                _ => incoming <= existing,
            };
            if ordered {
                return;
            }
        }
        let before = inner.snapshot();
        let stamp = status
            .updated_at
            .clone()
            .unwrap_or_else(|| iso8601_utc_millis(self.clock.now()));

        if status.state == ConnectionState::Idle {
            *inner = TunnelState::default();
        } else {
            let was_connected = inner.state == ConnectionState::Connected;
            // 回退成功的 notice 要保留到下一次成功操作，不能被状态对账清掉。
            let keep_switch_notice = was_connected
                && inner
                    .error
                    .as_ref()
                    .is_some_and(|error| error.code == WIRE_SWITCH_FAILED);
            inner.state = status.state;
            inner.substate = if status.state == ConnectionState::Connecting {
                status.substate
            } else {
                None
            };
            if let Some(profile_id) = status.profile_id {
                inner.profile_id = Some(profile_id);
            }
            if let Some(node) = status.node {
                inner.node = Some(masked_node_name(&node));
            }
            if status.state == ConnectionState::Connected {
                if !was_connected || inner.since.is_none() {
                    inner.since = Some(iso8601_utc(self.clock.now()));
                }
                if !keep_switch_notice {
                    inner.error = None;
                }
            } else {
                inner.since = None;
                if status.state == ConnectionState::Failed {
                    // 宿主报 Failed 必须带原因；写新 error，不保留旧错误。
                    inner.error = status.error.clone();
                } else {
                    inner.error = None;
                }
            }
        }
        inner.updated_at = Some(stamp);
        let after = inner.snapshot();
        drop(inner);
        if after != before {
            self.events.emit(after.clone());
        }
    }

    fn transition(
        &self,
        next: ConnectionState,
        mutate: impl FnOnce(&mut TunnelState),
    ) -> ConnectionSnapshot {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = inner.snapshot();
        inner.state = next;
        mutate(&mut inner);
        inner.updated_at = Some(iso8601_utc_millis(self.clock.now()));
        let after = inner.snapshot();
        drop(inner);
        if after != before {
            self.events.emit(after.clone());
        }
        after
    }

    fn fail_switch(&self, error: TunnelError) -> TunnelError {
        let info = error.info();
        self.transition(ConnectionState::Failed, |state| {
            state.since = None;
            state.error = Some(info);
        });
        error
    }

    /// 任何 start 失败（含超时）统一映射为 `StartFailed`；授权被拒绝要保留，
    /// UI 才能区分「去系统里授权」和「重试」。
    async fn start_host(&self, config_json: String, profile_id: String) -> Result<(), TunnelError> {
        match tokio::time::timeout(self.start_timeout, self.host.start(config_json, profile_id))
            .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(TunnelError::PermissionDenied)) => Err(TunnelError::PermissionDenied),
            Ok(Err(_)) | Err(_) => Err(TunnelError::StartFailed),
        }
    }

    async fn stop_host(&self) -> Result<(), TunnelError> {
        match tokio::time::timeout(self.stop_timeout, self.host.stop()).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(TunnelError::StopFailed),
            Err(_) => Err(TunnelError::StopTimeout),
        }
    }

    /// 等宿主进入 `idle | failed`；`connecting` / `disconnecting` 继续轮询。
    async fn wait_until_stopped(&self) -> Result<(), TunnelError> {
        let wait = async {
            loop {
                let status = self
                    .host
                    .status()
                    .await
                    .map_err(|_| TunnelError::StopFailed)?;
                if matches!(
                    status.state,
                    ConnectionState::Idle | ConnectionState::Failed
                ) {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        match tokio::time::timeout(self.stop_timeout, wait).await {
            Ok(result) => result,
            Err(_) => Err(TunnelError::StopTimeout),
        }
    }
}

fn clear_connection(state: &mut TunnelState) {
    state.substate = None;
    state.profile_id = None;
    state.node = None;
    state.since = None;
    state.error = None;
}

/// ISO-8601 UTC 秒级时间戳。
pub fn iso8601_utc(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// 毫秒级 ISO-8601 UTC，用于状态事件排序。
pub fn iso8601_utc_millis(time: SystemTime) -> String {
    let elapsed = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = elapsed.as_secs() as i64;
    let millis = elapsed.subsec_millis();
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// 解析 `YYYY-MM-DDTHH:MM:SS[.fff]Z` 为 epoch 毫秒；用于混合精度时间戳排序。
fn parse_iso8601_utc(text: &str) -> Option<i64> {
    if !text.is_ascii() {
        return None;
    }
    let bytes = text.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || *bytes.last()? != b'Z'
    {
        return None;
    }
    let year: i64 = text[0..4].parse().ok()?;
    let month: i64 = text[5..7].parse().ok()?;
    let day: i64 = text[8..10].parse().ok()?;
    let hour: i64 = text[11..13].parse().ok()?;
    let minute: i64 = text[14..16].parse().ok()?;
    let second: i64 = text[17..19].parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let millis = if bytes.len() > 20 {
        if bytes[19] != b'.' {
            return None;
        }
        let fraction = &text[20..text.len() - 1];
        if fraction.is_empty()
            || fraction.len() > 3
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let mut value: i64 = fraction.parse().ok()?;
        for _ in fraction.len()..3 {
            value *= 10;
        }
        value
    } else {
        0
    };
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3_600 + minute * 60 + second) * 1_000 + millis)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Howard Hinnant 的 civil_from_days。
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    const NOW: u64 = 1_796_256_000;
    const SINCE: &str = "2026-12-03T00:00:00Z";

    struct FixedClock(SystemTime);

    impl Clock for FixedClock {
        fn now(&self) -> SystemTime {
            self.0
        }
    }

    #[derive(Default)]
    struct FakeEvents {
        seen: Mutex<Vec<ConnectionSnapshot>>,
    }

    impl FakeEvents {
        fn take(&self) -> Vec<ConnectionSnapshot> {
            std::mem::take(&mut *self.seen.lock().unwrap())
        }
    }

    impl ConnectionEventSink for FakeEvents {
        fn emit(&self, snapshot: ConnectionSnapshot) {
            self.seen.lock().unwrap().push(snapshot);
        }
    }

    struct FakeHost {
        starts: Mutex<Vec<(String, String)>>,
        stops: AtomicUsize,
        start_results: Mutex<VecDeque<Result<(), TunnelError>>>,
        stop_result: Mutex<Result<(), TunnelError>>,
        status: Mutex<ConnectionState>,
        status_script: Mutex<VecDeque<ConnectionState>>,
        status_profile: Mutex<Option<String>>,
        status_node: Mutex<Option<String>>,
        keep_connected: AtomicBool,
        selects: Mutex<Vec<(String, String)>>,
        select_result: Mutex<Result<(), SelectOutboundError>>,
    }

    impl FakeHost {
        fn new(start_results: Vec<Result<(), TunnelError>>) -> Self {
            Self {
                starts: Mutex::new(Vec::new()),
                stops: AtomicUsize::new(0),
                start_results: Mutex::new(start_results.into()),
                stop_result: Mutex::new(Ok(())),
                status: Mutex::new(ConnectionState::Idle),
                status_script: Mutex::new(VecDeque::new()),
                status_profile: Mutex::new(None),
                status_node: Mutex::new(None),
                keep_connected: AtomicBool::new(false),
                selects: Mutex::new(Vec::new()),
                select_result: Mutex::new(Ok(())),
            }
        }

        fn set_status(&self, state: ConnectionState) {
            *self.status.lock().unwrap() = state;
        }

        fn set_details(&self, profile_id: &str, node: &str) {
            *self.status_profile.lock().unwrap() = Some(profile_id.to_string());
            *self.status_node.lock().unwrap() = Some(node.to_string());
        }

        fn script_status(&self, states: Vec<ConnectionState>) {
            *self.status_script.lock().unwrap() = states.into();
        }
    }

    impl TunnelHost for FakeHost {
        fn start<'a>(
            &'a self,
            config_json: String,
            profile_id: String,
        ) -> HostFuture<'a, Result<(), TunnelError>> {
            self.starts.lock().unwrap().push((config_json, profile_id));
            let result = self
                .start_results
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(()));
            *self.status.lock().unwrap() = if result.is_ok() {
                ConnectionState::Connected
            } else {
                ConnectionState::Failed
            };
            Box::pin(async move { result })
        }

        fn stop<'a>(&'a self) -> HostFuture<'a, Result<(), TunnelError>> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            let result = *self.stop_result.lock().unwrap();
            if result.is_ok() && !self.keep_connected.load(Ordering::SeqCst) {
                *self.status.lock().unwrap() = ConnectionState::Idle;
            }
            Box::pin(async move { result })
        }

        fn status<'a>(&'a self) -> HostFuture<'a, Result<TunnelStatusUpdate, TunnelError>> {
            let state = {
                let mut script = self.status_script.lock().unwrap();
                match script.pop_front() {
                    Some(state) => {
                        *self.status.lock().unwrap() = state;
                        state
                    }
                    None => *self.status.lock().unwrap(),
                }
            };
            let update = TunnelStatusUpdate {
                state,
                substate: None,
                profile_id: self.status_profile.lock().unwrap().clone(),
                node: self.status_node.lock().unwrap().clone(),
                ..Default::default()
            };
            Box::pin(async move { Ok(update) })
        }

        fn speed_test<'a>(
            &'a self,
            _tags: Vec<String>,
        ) -> HostFuture<'a, Result<Vec<SpeedTestResult>, SpeedTestError>> {
            Box::pin(async { Err(SpeedTestError::NotReady) })
        }

        fn select_outbound<'a>(
            &'a self,
            group: String,
            outbound: String,
        ) -> HostFuture<'a, Result<(), SelectOutboundError>> {
            self.selects.lock().unwrap().push((group, outbound));
            let result = *self.select_result.lock().unwrap();
            Box::pin(async move { result })
        }

        fn speed_snapshot<'a>(
            &'a self,
            _profile_id: String,
        ) -> HostFuture<'a, Option<SpeedSnapshot>> {
            Box::pin(async { None })
        }
    }

    fn setup(
        start_results: Vec<Result<(), TunnelError>>,
    ) -> (Arc<FakeHost>, Arc<FakeEvents>, Tunnel) {
        let host = Arc::new(FakeHost::new(start_results));
        let events = Arc::new(FakeEvents::default());
        let tunnel = Tunnel::new(
            host.clone(),
            Arc::new(FixedClock(UNIX_EPOCH + Duration::from_secs(NOW))),
            events.clone(),
        );
        (host, events, tunnel)
    }

    fn states(events: &[ConnectionSnapshot]) -> Vec<ConnectionState> {
        events.iter().map(|snapshot| snapshot.state).collect()
    }

    #[test]
    fn iso8601_formats_utc() {
        assert_eq!(iso8601_utc(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601_utc(UNIX_EPOCH + Duration::from_secs(NOW)), SINCE);
        assert_eq!(iso8601_utc_millis(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn parses_mixed_precision_iso8601() {
        assert_eq!(parse_iso8601_utc("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso8601_utc("1970-01-01T00:00:00.500Z"), Some(500));
        assert_eq!(
            parse_iso8601_utc("2026-12-03T00:00:00.000Z"),
            Some(1_796_256_000_000)
        );
        assert_eq!(parse_iso8601_utc("not a time"), None);
    }

    #[tokio::test]
    async fn mixed_precision_updated_at_orders_correctly() {
        let (_host, _events, tunnel) = setup(vec![]);
        tunnel
            .apply_external_status(TunnelStatusUpdate {
                state: ConnectionState::Connected,
                updated_at: Some("2026-12-03T00:00:05.500Z".into()),
                ..Default::default()
            })
            .await;
        // 05Z == 05.000Z，比 05.500Z 旧，应丢弃。
        tunnel
            .apply_external_status(TunnelStatusUpdate {
                state: ConnectionState::Connecting,
                updated_at: Some("2026-12-03T00:00:05Z".into()),
                ..Default::default()
            })
            .await;
        assert_eq!(tunnel.snapshot().state, ConnectionState::Connected);

        tunnel
            .apply_external_status(TunnelStatusUpdate {
                state: ConnectionState::Disconnecting,
                updated_at: Some("2026-12-03T00:00:06Z".into()),
                ..Default::default()
            })
            .await;
        assert_eq!(tunnel.snapshot().state, ConnectionState::Disconnecting);
    }

    #[test]
    fn snapshot_serializes_camel_case() {
        let snapshot = ConnectionSnapshot {
            state: ConnectionState::Connecting,
            substate: Some(TunnelSubstate::InstallingProfile),
            profile_id: Some("p1".into()),
            node: Some("***".into()),
            since: Some(SINCE.into()),
            error: Some(TunnelError::StartFailed.info()),
        };
        let value = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(value["state"], "connecting");
        assert_eq!(value["substate"], "installing_profile");
        assert_eq!(value["profileId"], "p1");
        assert!(value.get("profile_id").is_none());
        assert_eq!(value["node"], "***");
        assert_eq!(value["since"], SINCE);
        assert_eq!(value["error"]["code"], "start_failed");
    }

    #[test]
    fn idle_and_failed_snapshots_omit_the_right_fields() {
        let idle = TunnelState::default().snapshot();
        let value = serde_json::to_value(&idle).unwrap();
        assert_eq!(value["state"], "idle");
        for key in ["profileId", "node", "since", "substate", "error"] {
            assert!(value.get(key).is_none(), "{key}: {value}");
        }

        let mut state = TunnelState::default();
        state.state = ConnectionState::Failed;
        state.profile_id = Some("p1".into());
        state.node = Some("node-a".into());
        state.since = Some(SINCE.into());
        state.substate = Some(TunnelSubstate::InstallingProfile);
        state.error = Some(TunnelError::StartFailed.info());
        let value = serde_json::to_value(state.snapshot()).unwrap();
        assert_eq!(value["state"], "failed");
        assert_eq!(value["profileId"], "p1");
        assert_eq!(value["error"]["code"], "start_failed");
        assert!(value.get("since").is_none());
        assert!(value.get("substate").is_none());
    }

    #[test]
    fn substate_only_appears_while_connecting() {
        let mut state = TunnelState::default();
        state.state = ConnectionState::Connected;
        state.substate = Some(TunnelSubstate::RequestingPermission);
        assert!(state.snapshot().substate.is_none());

        state.state = ConnectionState::Connecting;
        assert_eq!(
            state.snapshot().substate,
            Some(TunnelSubstate::RequestingPermission)
        );
    }

    #[tokio::test]
    async fn connect_moves_to_connected_and_emits() {
        let (host, events, tunnel) = setup(vec![Ok(())]);
        let snapshot = tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();

        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.profile_id.as_deref(), Some("p1"));
        assert_eq!(snapshot.node.as_deref(), Some("node-a"));
        assert_eq!(snapshot.since.as_deref(), Some(SINCE));
        assert_eq!(snapshot.error, None);
        assert_eq!(host.starts.lock().unwrap().len(), 1);
        assert_eq!(
            states(&events.take()),
            vec![ConnectionState::Connecting, ConnectionState::Connected]
        );
    }

    #[tokio::test]
    async fn second_connect_while_connected_is_invalid() {
        let (host, events, tunnel) = setup(vec![Ok(()), Ok(())]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        events.take();

        let error = tunnel.connect("p1", None, "{}".into()).await.unwrap_err();
        assert_eq!(error, TunnelError::InvalidState);
        assert_eq!(tunnel.snapshot().state, ConnectionState::Connected);
        assert!(events.take().is_empty());
        assert_eq!(host.starts.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn any_start_error_maps_to_start_failed() {
        let (_host, events, tunnel) = setup(vec![Err(TunnelError::Unsupported)]);
        let error = tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap_err();

        assert_eq!(error, TunnelError::StartFailed);
        let snapshot = tunnel.snapshot();
        assert_eq!(snapshot.state, ConnectionState::Failed);
        assert_eq!(snapshot.error.as_ref().unwrap().code, "start_failed");
        assert_eq!(
            states(&events.take()),
            vec![ConnectionState::Connecting, ConnectionState::Failed]
        );
    }

    #[tokio::test]
    async fn failed_connect_can_be_retried() {
        let (_host, _events, tunnel) = setup(vec![Err(TunnelError::StartFailed), Ok(())]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap_err();
        assert_eq!(tunnel.snapshot().state, ConnectionState::Failed);

        let snapshot = tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        assert_eq!(snapshot.state, ConnectionState::Connected);
    }

    #[tokio::test]
    async fn disconnect_failure_returns_idle_with_error() {
        let (host, events, tunnel) = setup(vec![Ok(())]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        events.take();
        *host.stop_result.lock().unwrap() = Err(TunnelError::StopFailed);

        let error = tunnel.disconnect().await.unwrap_err();
        assert_eq!(error, TunnelError::StopFailed);
        let snapshot = tunnel.snapshot();
        assert_eq!(snapshot.state, ConnectionState::Idle);
        assert_eq!(snapshot.profile_id, None);
        assert_eq!(snapshot.node, None);
        assert_eq!(snapshot.since, None);
        assert_eq!(snapshot.error.as_ref().unwrap().code, "stop_failed");
        assert_eq!(
            states(&events.take()),
            vec![ConnectionState::Disconnecting, ConnectionState::Idle]
        );
    }

    #[tokio::test]
    async fn disconnect_waits_through_connecting_and_disconnecting() {
        let (host, events, tunnel) = setup(vec![Ok(())]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        events.take();
        // reconcile -> connected；stop 后依次看到 connecting / disconnecting / idle。
        host.script_status(vec![
            ConnectionState::Connected,
            ConnectionState::Connecting,
            ConnectionState::Disconnecting,
            ConnectionState::Idle,
        ]);

        let snapshot = tunnel.disconnect().await.unwrap();
        assert_eq!(snapshot.state, ConnectionState::Idle);
        assert_eq!(host.stops.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn disconnect_timeout_returns_idle_with_error() {
        let (host, events, tunnel) = setup(vec![Ok(())]);
        let tunnel = tunnel.with_stop_timeout(Duration::from_millis(5));
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        events.take();
        host.keep_connected.store(true, Ordering::SeqCst);

        let error = tunnel.disconnect().await.unwrap_err();
        assert_eq!(error, TunnelError::StopTimeout);
        let snapshot = tunnel.snapshot();
        assert_eq!(snapshot.state, ConnectionState::Idle);
        assert_eq!(snapshot.error.as_ref().unwrap().code, "stop_failed");
    }

    #[tokio::test]
    async fn disconnect_while_idle_is_a_noop() {
        let (host, events, tunnel) = setup(vec![]);
        let snapshot = tunnel.disconnect().await.unwrap();
        assert_eq!(snapshot.state, ConnectionState::Idle);
        assert_eq!(host.stops.load(Ordering::SeqCst), 0);
        assert!(events.take().is_empty());
    }

    #[tokio::test]
    async fn disconnect_reconciles_a_running_host_before_returning() {
        let (host, _events, tunnel) = setup(vec![]);
        host.set_status(ConnectionState::Connected);
        host.set_details("p1", "node-a");

        let snapshot = tunnel.disconnect().await.unwrap();
        assert_eq!(snapshot.state, ConnectionState::Idle);
        assert_eq!(host.stops.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn disconnect_from_failed_stops_the_host() {
        let (host, _events, tunnel) = setup(vec![Err(TunnelError::StartFailed)]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap_err();

        let snapshot = tunnel.disconnect().await.unwrap();
        assert_eq!(snapshot.state, ConnectionState::Idle);
        // Failed 不等于宿主已停：Android 的 always-on 失败会保留服务，必须补一次 stop。
        assert_eq!(host.stops.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn disconnect_from_failed_ignores_stop_errors() {
        let (host, _events, tunnel) = setup(vec![Err(TunnelError::StartFailed)]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap_err();
        *host.stop_result.lock().unwrap() = Err(TunnelError::StopFailed);

        let snapshot = tunnel.disconnect().await.unwrap();
        assert_eq!(snapshot.state, ConnectionState::Idle);
        assert_eq!(host.stops.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reconcile_adopts_the_host_state() {
        let (host, events, tunnel) = setup(vec![]);
        host.set_status(ConnectionState::Connected);
        host.set_details("p1", "a.example.com");

        let snapshot = tunnel.reconcile().await.unwrap();
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.profile_id.as_deref(), Some("p1"));
        assert_eq!(snapshot.node.as_deref(), Some("***"));
        assert_eq!(snapshot.since.as_deref(), Some(SINCE));
        assert_eq!(states(&events.take()), vec![ConnectionState::Connected]);
    }

    #[tokio::test]
    async fn external_status_updates_the_cache_and_emits() {
        let (_host, events, tunnel) = setup(vec![]);
        tunnel
            .apply_external_status(TunnelStatusUpdate {
                state: ConnectionState::Connecting,
                substate: Some(TunnelSubstate::RequestingPermission),
                profile_id: Some("p1".into()),
                node: Some("node-a".into()),
                ..Default::default()
            })
            .await;

        let snapshot = tunnel.snapshot();
        assert_eq!(snapshot.state, ConnectionState::Connecting);
        assert_eq!(
            snapshot.substate,
            Some(TunnelSubstate::RequestingPermission)
        );
        assert_eq!(states(&events.take()), vec![ConnectionState::Connecting]);
    }

    fn failed_status(updated_at: &str, error: Option<TunnelErrorInfo>) -> TunnelStatusUpdate {
        TunnelStatusUpdate {
            state: ConnectionState::Failed,
            error,
            updated_at: Some(updated_at.to_string()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn external_failed_status_replaces_the_error() {
        let (_host, _events, tunnel) = setup(vec![]);
        tunnel
            .apply_external_status(failed_status(
                "2026-12-03T00:00:01Z",
                Some(TunnelErrorInfo {
                    code: "start_failed".into(),
                    message: "first".into(),
                    reason: None,
                    hint: None,
                }),
            ))
            .await;
        assert_eq!(
            tunnel.snapshot().error.as_ref().unwrap().code,
            "start_failed"
        );

        tunnel
            .apply_external_status(failed_status(
                "2026-12-03T00:00:02Z",
                Some(TunnelErrorInfo {
                    code: "stop_failed".into(),
                    message: "second".into(),
                    reason: None,
                    hint: None,
                }),
            ))
            .await;
        assert_eq!(
            tunnel.snapshot().error.as_ref().unwrap().code,
            "stop_failed"
        );

        // 宿主没带原因时也不保留旧错误。
        tunnel
            .apply_external_status(failed_status("2026-12-03T00:00:03Z", None))
            .await;
        assert!(tunnel.snapshot().error.is_none());
    }

    #[tokio::test]
    async fn stale_status_events_are_discarded() {
        let (_host, _events, tunnel) = setup(vec![]);
        tunnel
            .apply_external_status(TunnelStatusUpdate {
                state: ConnectionState::Connected,
                updated_at: Some("2026-12-03T00:00:05Z".into()),
                ..Default::default()
            })
            .await;
        tunnel
            .apply_external_status(TunnelStatusUpdate {
                state: ConnectionState::Connecting,
                updated_at: Some("2026-12-03T00:00:01Z".into()),
                ..Default::default()
            })
            .await;

        assert_eq!(tunnel.snapshot().state, ConnectionState::Connected);
    }

    #[tokio::test]
    async fn switch_success_updates_the_node() {
        let (host, events, tunnel) = setup(vec![Ok(()), Ok(())]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        events.take();

        let snapshot = tunnel
            .switch_node("node-b", "new".into(), "old".into())
            .await
            .unwrap();
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.node.as_deref(), Some("node-b"));
        assert_eq!(snapshot.error, None);
        assert_eq!(host.starts.lock().unwrap().len(), 2);
        assert_eq!(
            states(&events.take()),
            vec![ConnectionState::Disconnecting, ConnectionState::Connected]
        );
    }

    #[tokio::test]
    async fn switch_falls_back_to_the_old_node_with_ok() {
        let (_host, events, tunnel) = setup(vec![Ok(()), Err(TunnelError::StartFailed), Ok(())]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        events.take();

        let snapshot = tunnel
            .switch_node("node-b", "new".into(), "old".into())
            .await
            .unwrap();
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.node.as_deref(), Some("node-a"));
        let info = snapshot.error.unwrap();
        assert_eq!(info.code, "switch_failed");
        assert!(info.message.contains("恢复"), "{}", info.message);
        assert_eq!(
            states(&events.take()),
            vec![ConnectionState::Disconnecting, ConnectionState::Connected]
        );
    }

    #[tokio::test]
    async fn switch_fails_when_both_starts_fail() {
        let (_host, events, tunnel) = setup(vec![
            Ok(()),
            Err(TunnelError::StartFailed),
            Err(TunnelError::StartFailed),
        ]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        events.take();

        let error = tunnel
            .switch_node("node-b", "new".into(), "old".into())
            .await
            .unwrap_err();
        assert_eq!(error, TunnelError::SwitchFailed);
        let snapshot = tunnel.snapshot();
        assert_eq!(snapshot.state, ConnectionState::Failed);
        assert_eq!(snapshot.node.as_deref(), Some("node-a"));
        assert_eq!(snapshot.error.as_ref().unwrap().code, "switch_failed");
        assert_eq!(
            states(&events.take()),
            vec![ConnectionState::Disconnecting, ConnectionState::Failed]
        );
    }

    #[tokio::test]
    async fn switch_fails_when_stop_fails() {
        let (host, _events, tunnel) = setup(vec![Ok(())]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        *host.stop_result.lock().unwrap() = Err(TunnelError::StopFailed);

        let error = tunnel
            .switch_node("node-b", "new".into(), "old".into())
            .await
            .unwrap_err();
        assert_eq!(error, TunnelError::SwitchFailed);
        assert_eq!(tunnel.snapshot().state, ConnectionState::Failed);
    }

    #[tokio::test]
    async fn switch_fails_when_stop_times_out() {
        let (host, _events, tunnel) = setup(vec![Ok(())]);
        let tunnel = tunnel.with_stop_timeout(Duration::from_millis(5));
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        host.keep_connected.store(true, Ordering::SeqCst);

        let error = tunnel
            .switch_node("node-b", "new".into(), "old".into())
            .await
            .unwrap_err();
        assert_eq!(error, TunnelError::SwitchFailed);
        assert_eq!(tunnel.snapshot().state, ConnectionState::Failed);
    }

    #[tokio::test]
    async fn select_outbound_updates_the_node_without_restarting() {
        let (host, events, tunnel) = setup(vec![Ok(())]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        events.take();

        let snapshot = tunnel.select_outbound("proxy", "node-b").await.unwrap();
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.node.as_deref(), Some("node-b"));
        assert_eq!(snapshot.error, None);
        assert_eq!(host.starts.lock().unwrap().len(), 1);
        assert_eq!(host.stops.load(Ordering::SeqCst), 0);
        assert_eq!(
            *host.selects.lock().unwrap(),
            vec![("proxy".to_string(), "node-b".to_string())]
        );
        assert_eq!(states(&events.take()), vec![ConnectionState::Connected]);
    }

    #[tokio::test]
    async fn failed_select_keeps_the_snapshot_connected() {
        let (host, _events, tunnel) = setup(vec![Ok(())]);
        tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap();
        *host.select_result.lock().unwrap() = Err(SelectOutboundError::NotFound);

        let error = tunnel.select_outbound("proxy", "node-b").await.unwrap_err();
        assert_eq!(error, SelectOutboundError::NotFound);
        let snapshot = tunnel.snapshot();
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.node.as_deref(), Some("node-a"));
    }

    #[tokio::test]
    async fn select_outbound_requires_a_connected_tunnel() {
        let (host, _events, tunnel) = setup(vec![]);
        let error = tunnel.select_outbound("proxy", "node-b").await.unwrap_err();
        assert_eq!(error, SelectOutboundError::NotReady);
        assert!(host.selects.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn switch_requires_a_connected_tunnel() {
        let (host, events, tunnel) = setup(vec![]);
        let error = tunnel
            .switch_node("node-b", "new".into(), "old".into())
            .await
            .unwrap_err();
        assert_eq!(error, TunnelError::InvalidState);
        assert!(host.starts.lock().unwrap().is_empty());
        assert!(events.take().is_empty());
    }

    #[test]
    fn masks_names_that_look_like_hosts_or_ips() {
        assert_eq!(masked_node_name("node-a"), "node-a");
        assert_eq!(masked_node_name("a.example.com"), "***");
        assert_eq!(masked_node_name("1.2.3.4:443"), "***");
    }

    struct HangingHost;

    impl TunnelHost for HangingHost {
        fn start<'a>(
            &'a self,
            _config_json: String,
            _profile_id: String,
        ) -> HostFuture<'a, Result<(), TunnelError>> {
            Box::pin(std::future::pending::<Result<(), TunnelError>>())
        }

        fn stop<'a>(&'a self) -> HostFuture<'a, Result<(), TunnelError>> {
            Box::pin(async { Ok(()) })
        }

        fn status<'a>(&'a self) -> HostFuture<'a, Result<TunnelStatusUpdate, TunnelError>> {
            Box::pin(async { Ok(TunnelStatusUpdate::idle()) })
        }

        fn speed_test<'a>(
            &'a self,
            _tags: Vec<String>,
        ) -> HostFuture<'a, Result<Vec<SpeedTestResult>, SpeedTestError>> {
            Box::pin(async { Err(SpeedTestError::NotReady) })
        }

        fn select_outbound<'a>(
            &'a self,
            _group: String,
            _outbound: String,
        ) -> HostFuture<'a, Result<(), SelectOutboundError>> {
            Box::pin(async { Err(SelectOutboundError::NotReady) })
        }

        fn speed_snapshot<'a>(
            &'a self,
            _profile_id: String,
        ) -> HostFuture<'a, Option<SpeedSnapshot>> {
            Box::pin(async { None })
        }
    }

    #[tokio::test]
    async fn start_timeout_maps_to_start_failed() {
        let tunnel = Tunnel::new(
            Arc::new(HangingHost),
            Arc::new(FixedClock(UNIX_EPOCH + Duration::from_secs(NOW))),
            Arc::new(FakeEvents::default()),
        )
        .with_timeouts(Duration::from_millis(5), Duration::from_millis(5));

        let error = tunnel.connect("p1", None, "{}".into()).await.unwrap_err();
        assert_eq!(error, TunnelError::StartFailed);
        let snapshot = tunnel.snapshot();
        assert_eq!(snapshot.state, ConnectionState::Failed);
        assert_eq!(snapshot.error.as_ref().unwrap().code, "start_failed");
    }

    struct BlockingHost {
        starts: AtomicUsize,
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
        status: Mutex<ConnectionState>,
        fail: AtomicBool,
    }

    impl BlockingHost {
        fn new() -> Self {
            Self {
                starts: AtomicUsize::new(0),
                started: tokio::sync::Notify::new(),
                release: tokio::sync::Notify::new(),
                status: Mutex::new(ConnectionState::Idle),
                fail: AtomicBool::new(false),
            }
        }

        fn fail_next(&self) {
            self.fail.store(true, Ordering::SeqCst);
        }
    }

    impl TunnelHost for BlockingHost {
        fn start<'a>(
            &'a self,
            _config_json: String,
            _profile_id: String,
        ) -> HostFuture<'a, Result<(), TunnelError>> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                self.started.notify_one();
                self.release.notified().await;
                if self.fail.load(Ordering::SeqCst) {
                    *self.status.lock().unwrap() = ConnectionState::Failed;
                    return Err(TunnelError::StartFailed);
                }
                *self.status.lock().unwrap() = ConnectionState::Connected;
                Ok(())
            })
        }

        fn stop<'a>(&'a self) -> HostFuture<'a, Result<(), TunnelError>> {
            *self.status.lock().unwrap() = ConnectionState::Idle;
            Box::pin(async { Ok(()) })
        }

        fn status<'a>(&'a self) -> HostFuture<'a, Result<TunnelStatusUpdate, TunnelError>> {
            let state = *self.status.lock().unwrap();
            Box::pin(async move {
                Ok(TunnelStatusUpdate {
                    state,
                    ..Default::default()
                })
            })
        }

        fn speed_test<'a>(
            &'a self,
            _tags: Vec<String>,
        ) -> HostFuture<'a, Result<Vec<SpeedTestResult>, SpeedTestError>> {
            Box::pin(async { Err(SpeedTestError::NotReady) })
        }

        fn select_outbound<'a>(
            &'a self,
            _group: String,
            _outbound: String,
        ) -> HostFuture<'a, Result<(), SelectOutboundError>> {
            Box::pin(async { Err(SelectOutboundError::NotReady) })
        }

        fn speed_snapshot<'a>(
            &'a self,
            _profile_id: String,
        ) -> HostFuture<'a, Option<SpeedSnapshot>> {
            Box::pin(async { None })
        }
    }

    #[tokio::test]
    async fn concurrent_connects_are_serialized() {
        let host = Arc::new(BlockingHost::new());
        let events = Arc::new(FakeEvents::default());
        let tune = Tunnel::new(
            host.clone(),
            Arc::new(FixedClock(UNIX_EPOCH + Duration::from_secs(NOW))),
            events,
        );
        let tunnel = Arc::new(tune);

        let first = tokio::spawn({
            let tunnel = tunnel.clone();
            async move { tunnel.connect("p1", Some("node-a"), "{}".into()).await }
        });
        host.started.notified().await;
        let second = tokio::spawn({
            let tunnel = tunnel.clone();
            async move { tunnel.connect("p1", Some("node-a"), "{}".into()).await }
        });
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        host.release.notify_waiters();

        let (first, second) = tokio::join!(first, second);
        assert!(first.unwrap().is_ok());
        assert_eq!(second.unwrap().unwrap_err(), TunnelError::InvalidState);
        assert_eq!(host.starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn permission_denied_is_not_collapsed_into_start_failed() {
        let (_host, events, tunnel) = setup(vec![Err(TunnelError::PermissionDenied)]);
        let error = tunnel
            .connect("p1", Some("node-a"), "{}".into())
            .await
            .unwrap_err();

        assert_eq!(error, TunnelError::PermissionDenied);
        let snapshot = tunnel.snapshot();
        assert_eq!(snapshot.state, ConnectionState::Failed);
        assert_eq!(
            snapshot.error.as_ref().unwrap().code,
            "VPN_PERMISSION_DENIED"
        );
        assert_eq!(
            states(&events.take()),
            vec![ConnectionState::Connecting, ConnectionState::Failed]
        );
    }

    /// 状态事件不跟 connect 抢 op 锁：连接进行中的子状态要立刻进快照并发出，
    /// connect 自己的 CONNECTED 仍然最后生效，之后迟到的旧事件被丢弃。
    struct StepClock {
        millis: std::sync::atomic::AtomicU64,
    }

    impl StepClock {
        fn new(base_millis: u64) -> Self {
            Self {
                millis: std::sync::atomic::AtomicU64::new(base_millis),
            }
        }
    }

    impl Clock for StepClock {
        fn now(&self) -> SystemTime {
            UNIX_EPOCH
                + Duration::from_millis(self.millis.fetch_add(10_000, Ordering::SeqCst))
        }
    }

    #[tokio::test]
    async fn substates_sent_during_connect_reach_the_snapshot() {
        let host = Arc::new(BlockingHost::new());
        let events = Arc::new(FakeEvents::default());
        let tunnel = Arc::new(Tunnel::new(
            host.clone(),
            Arc::new(StepClock::new(NOW * 1_000)),
            events.clone(),
        ));

        let connect = tokio::spawn({
            let tunnel = tunnel.clone();
            async move { tunnel.connect("p1", Some("node-a"), "{}".into()).await }
        });
        host.started.notified().await;

        tunnel
            .apply_external_status(TunnelStatusUpdate {
                state: ConnectionState::Connecting,
                substate: Some(TunnelSubstate::StartingService),
                profile_id: Some("p1".into()),
                updated_at: Some("2026-12-03T00:00:15Z".into()),
                ..Default::default()
            })
            .await;
        assert_eq!(
            tunnel.snapshot().substate,
            Some(TunnelSubstate::StartingService),
            "连接中推送的子状态必须立刻可见"
        );

        host.release.notify_waiters();
        let snapshot = connect.await.unwrap().unwrap();
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.substate, None);

        // 25Z 早于 connect 结束写的 30Z，必须被丢弃。
        tunnel
            .apply_external_status(TunnelStatusUpdate {
                state: ConnectionState::Connecting,
                substate: Some(TunnelSubstate::RequestingPermission),
                updated_at: Some("2026-12-03T00:00:25Z".into()),
                ..Default::default()
            })
            .await;
        assert_eq!(tunnel.snapshot().state, ConnectionState::Connected);

        let seen = events.take();
        assert!(
            seen.iter()
                .any(|snapshot| snapshot.state == ConnectionState::Connecting
                    && snapshot.substate == Some(TunnelSubstate::StartingService)),
            "子状态事件没有发出：{seen:?}"
        );
        assert_eq!(seen.last().unwrap().state, ConnectionState::Connected);
    }

    /// 连接期间宿主推 idle 会清空缓存；终止 transition 必须把身份字段写回。
    #[tokio::test]
    async fn idle_during_connect_does_not_erase_profile_or_node() {
        let host = Arc::new(BlockingHost::new());
        let tunnel = Arc::new(Tunnel::new(
            host.clone(),
            Arc::new(StepClock::new(NOW * 1_000)),
            Arc::new(FakeEvents::default()),
        ));

        let connect = tokio::spawn({
            let tunnel = tunnel.clone();
            async move { tunnel.connect("p1", Some("node-a"), "{}".into()).await }
        });
        host.started.notified().await;
        tunnel
            .apply_external_status(TunnelStatusUpdate {
                state: ConnectionState::Idle,
                updated_at: Some("2026-12-03T00:00:15Z".into()),
                ..Default::default()
            })
            .await;
        assert_eq!(tunnel.snapshot().state, ConnectionState::Idle);

        host.release.notify_waiters();
        let snapshot = connect.await.unwrap().unwrap();
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.profile_id.as_deref(), Some("p1"));
        assert_eq!(snapshot.node.as_deref(), Some("node-a"));
    }

    #[tokio::test]
    async fn idle_during_a_failing_connect_keeps_identity_fields() {
        let host = Arc::new(BlockingHost::new());
        host.fail_next();
        let tunnel = Arc::new(Tunnel::new(
            host.clone(),
            Arc::new(StepClock::new(NOW * 1_000)),
            Arc::new(FakeEvents::default()),
        ));

        let connect = tokio::spawn({
            let tunnel = tunnel.clone();
            async move { tunnel.connect("p1", Some("node-a"), "{}".into()).await }
        });
        host.started.notified().await;
        tunnel
            .apply_external_status(TunnelStatusUpdate {
                state: ConnectionState::Idle,
                updated_at: Some("2026-12-03T00:00:15Z".into()),
                ..Default::default()
            })
            .await;

        host.release.notify_waiters();
        let error = connect.await.unwrap().unwrap_err();
        assert_eq!(error, TunnelError::StartFailed);
        let snapshot = tunnel.snapshot();
        assert_eq!(snapshot.state, ConnectionState::Failed);
        assert_eq!(snapshot.profile_id.as_deref(), Some("p1"));
        assert_eq!(snapshot.node.as_deref(), Some("node-a"));
        assert_eq!(snapshot.error.as_ref().unwrap().code, "start_failed");
    }

    #[tokio::test]
    async fn connection_status_returns_cache_while_connect_holds_the_lock() {
        let host = Arc::new(BlockingHost::new());
        let tunnel = Arc::new(Tunnel::new(
            host.clone(),
            Arc::new(FixedClock(UNIX_EPOCH + Duration::from_secs(NOW))),
            Arc::new(FakeEvents::default()),
        ));

        let connect = tokio::spawn({
            let tunnel = tunnel.clone();
            async move { tunnel.connect("p1", Some("node-a"), "{}".into()).await }
        });
        host.started.notified().await;

        let snapshot = tokio::time::timeout(Duration::from_millis(50), tunnel.connection_status())
            .await
            .expect("connection_status 不能阻塞在 op 锁上");
        assert_eq!(snapshot.state, ConnectionState::Connecting);

        host.release.notify_waiters();
        assert!(connect.await.unwrap().is_ok());
    }
}
