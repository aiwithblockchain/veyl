//! 订阅配置的业务层：导入、列表、选择、删除、重命名、刷新。
//!
//! 这一层不依赖 Tauri：`commands.rs` 只做参数与错误的转发，测试用假的
//! [`SecretStore`] 与 [`Fetcher`] 覆盖导入、回滚、401 停止刷新与单飞。
//!
//! 关键规则：
//! - 导入顺序：`parse → fetch → 结构校验 → store.import → Keychain`；
//!   Keychain 失败要删掉刚导入的配置（§4.1）。
//! - 401 之后 `sync_state = unauthorized`，后续刷新不再发请求（§6.2）。
//! - 刷新成功清空 `sync_error`；失败只写 [`SyncFailure`] 的固定短语（B6）。
//! - 同一配置的并发刷新复用同一次拉取（§6.2）。

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::watch;

use crate::assemble::{self, AssembleError};
use crate::fetch;
use crate::models::{
    FetchOutcome, NodeBrief, Profile, ProfileSource, ProxyNode, SpeedSnapshot, SpeedTestError,
    SpeedTestResult, SyncFailure, SyncState, TrafficScope,
};
use crate::secrets::{SecretError, SecretStore};
use crate::store::{self, Store, StoreError};
use crate::subscription_url::{SubscriptionUrl, SubscriptionUrlError};
use crate::tunnel::{ConnectionSnapshot, ConnectionState, Tunnel, TunnelError, TunnelStatusUpdate};

/// 订阅导入后的默认展示名。来源标签与查重指纹仍用链接 host，不受影响。
const SUBSCRIPTION_PROFILE_NAME: &str = "Veyl";

pub type FetchFuture<'a> = Pin<Box<dyn Future<Output = FetchOutcome> + Send + 'a>>;

/// 拉取的抽象：正式实现走 [`HttpFetcher`]，测试用假实现。
pub trait Fetcher: Send + Sync {
    fn fetch<'a>(&'a self, url: &'a SubscriptionUrl) -> FetchFuture<'a>;
}

pub struct HttpFetcher {
    user_agent: String,
}

impl HttpFetcher {
    /// `user_agent` 由 App 注入（形如 `<app>/<version>`）。
    pub fn new(user_agent: impl Into<String>) -> Self {
        Self {
            user_agent: user_agent.into(),
        }
    }
}

impl Fetcher for HttpFetcher {
    fn fetch<'a>(&'a self, url: &'a SubscriptionUrl) -> FetchFuture<'a> {
        Box::pin(fetch::fetch_profile(url, &self.user_agent))
    }
}

/// 业务层错误，也是命令层返回给前端的形状。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("{message}")]
pub struct ServiceError {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl ServiceError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            reason: None,
            hint: None,
        }
    }

    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// 拉取失败 → UI 错误。文案只来自 [`SyncFailure`]，不含 URL/令牌/响应体。
    pub fn from_failure(failure: SyncFailure) -> Self {
        let (code, hint) = match failure {
            SyncFailure::Unauthorized => {
                ("TOKEN_INVALID", "回主客户端重新复制订阅链接，再导入一次。")
            }
            SyncFailure::Forbidden => ("ACCOUNT_DISABLED", "联系支持确认账户状态。"),
            SyncFailure::RateLimited { .. } => ("RATE_LIMITED", "稍后重试。"),
            SyncFailure::Failed(_) => ("NETWORK", "保留旧配置，检查网络后重试。"),
            SyncFailure::InvalidConfig => {
                ("CONFIG_INVALID", "保留旧配置，回主客户端重新导出配置。")
            }
        };
        Self::new(code, failure.message()).with_hint(hint)
    }
}

impl From<SubscriptionUrlError> for ServiceError {
    fn from(error: SubscriptionUrlError) -> Self {
        Self::new("INVALID_ARGUMENT", error.to_string())
            .with_reason(error.reason())
            .with_hint(error.hint())
    }
}

impl From<StoreError> for ServiceError {
    fn from(error: StoreError) -> Self {
        let (code, hint) = match &error {
            StoreError::NotFound => ("NOT_FOUND", Some("刷新列表后重试。")),
            StoreError::AlreadyExists => ("ALREADY_EXISTS", Some("刷新列表后重试。")),
            StoreError::InvalidId | StoreError::InvalidName => {
                ("INVALID_ARGUMENT", Some("检查输入后重试。"))
            }
            StoreError::CorruptList => (
                "STORE_CORRUPT",
                Some("重启 App 后重试；仍然失败就重新导入配置。"),
            ),
            _ => ("INTERNAL", Some("重试一次；仍然失败就检查应用数据目录。")),
        };
        let mut mapped = Self::new(code, error.to_string());
        if let Some(hint) = hint {
            mapped = mapped.with_hint(hint);
        }
        mapped
    }
}

impl From<SecretError> for ServiceError {
    fn from(error: SecretError) -> Self {
        let hint = match error {
            SecretError::Unsupported => "使用已签名的完整构建后再试。",
            SecretError::Failed => "重试；反复失败时重启 App。",
        };
        let code = match error {
            SecretError::Unsupported => "SECRET_UNAVAILABLE",
            SecretError::Failed => "SECRET_FAILED",
        };
        Self::new(code, error.to_string()).with_hint(hint)
    }
}

impl From<AssembleError> for ServiceError {
    fn from(error: AssembleError) -> Self {
        Self::new(error.code(), error.to_string()).with_hint(error.hint())
    }
}

impl From<TunnelError> for ServiceError {
    fn from(error: TunnelError) -> Self {
        Self::new(error.wire_code(), error.to_string()).with_hint(error.hint())
    }
}

impl From<SpeedTestError> for ServiceError {
    fn from(error: SpeedTestError) -> Self {
        Self::new(error.code(), error.to_string()).with_hint(error.hint())
    }
}

pub struct Service {
    store: Store,
    secrets: Arc<dyn SecretStore>,
    fetcher: Arc<dyn Fetcher>,
    tunnel: Tunnel,
    /// 各端注入的选择器 tag（形如 `<平台>-local`），用于 Smart/Global 装配。
    scope_tag: String,
    /// 同一配置的进行中刷新；后到的调用等待并复用结果（§6.2）。
    refreshing: Mutex<HashMap<String, watch::Sender<Option<SharedRefresh>>>>,
    /// 宿主经 speedChannel 推来的最新快照，按配置缓存。
    speeds: Mutex<HashMap<String, SpeedSnapshot>>,
    speed_events: Arc<dyn SpeedEventSink>,
    /// 连接时冻结的节点集合：刷新后 UI/测速仍打旧隧道里的节点。
    running: Mutex<Option<RunningConfig>>,
}

struct RunningConfig {
    profile_id: String,
    nodes: Vec<ProxyNode>,
}

/// 测速快照事件；命令层转发为 `speeds-changed`。
pub trait SpeedEventSink: Send + Sync {
    fn emit(&self, snapshot: SpeedSnapshot);
}

pub struct NoopSpeedEvents;

impl SpeedEventSink for NoopSpeedEvents {
    fn emit(&self, _snapshot: SpeedSnapshot) {}
}

type SharedRefresh = Arc<Result<Profile, ServiceError>>;

enum RefreshRole {
    Leader(watch::Sender<Option<SharedRefresh>>),
    Follower(watch::Receiver<Option<SharedRefresh>>),
}

/// 单飞 leader 的清理护栏：future 被取消时也要唤醒等待者并移除槽位。
struct LeaderGuard<'a> {
    service: &'a Service,
    id: String,
    sender: watch::Sender<Option<SharedRefresh>>,
    finished: bool,
}

impl<'a> LeaderGuard<'a> {
    fn new(service: &'a Service, id: String, sender: watch::Sender<Option<SharedRefresh>>) -> Self {
        Self {
            service,
            id,
            sender,
            finished: false,
        }
    }

    fn finish(mut self, result: &Result<Profile, ServiceError>) {
        let _ = self.sender.send(Some(Arc::new(result.clone())));
        self.remove_slot();
        self.finished = true;
    }

    fn remove_slot(&self) {
        self.service
            .refreshing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.id);
    }
}

impl Drop for LeaderGuard<'_> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let interrupted = Err(ServiceError::new("INTERNAL", "刷新被中断").with_hint("重试一次。"));
        let _ = self.sender.send(Some(Arc::new(interrupted)));
        self.remove_slot();
    }
}

impl Service {
    pub fn new(
        store: Store,
        secrets: Arc<dyn SecretStore>,
        fetcher: Arc<dyn Fetcher>,
        scope_tag: impl Into<String>,
    ) -> Self {
        Self::with_tunnel(store, secrets, fetcher, Tunnel::unsupported(), scope_tag)
    }

    pub fn with_tunnel(
        store: Store,
        secrets: Arc<dyn SecretStore>,
        fetcher: Arc<dyn Fetcher>,
        tunnel: Tunnel,
        scope_tag: impl Into<String>,
    ) -> Self {
        Self {
            store,
            secrets,
            fetcher,
            tunnel,
            scope_tag: scope_tag.into(),
            refreshing: Mutex::new(HashMap::new()),
            speeds: Mutex::new(HashMap::new()),
            speed_events: Arc::new(NoopSpeedEvents),
            running: Mutex::new(None),
        }
    }

    /// 命令层注入 `speeds-changed` 的发送端；测试可换成记录器。
    pub fn with_speed_events(mut self, sink: Arc<dyn SpeedEventSink>) -> Self {
        self.speed_events = sink;
        self
    }

    pub fn list(&self) -> Result<Vec<Profile>, ServiceError> {
        Ok(self.store.list()?)
    }

    pub fn active_id(&self) -> Result<Option<String>, ServiceError> {
        Ok(self.store.active_id()?)
    }

    /// 连接页的节点列表：只返回代理节点，`id` 可直接用于 `switch_node`。
    ///
    /// 已连接且就是这套配置时，返回连接时冻结的节点集合——刷新拿到的新配置
    /// 还没被隧道使用，拿它去测速会全部 URLTEST_FAILED。断开后回到 store 里的新集合。
    pub fn profile_nodes(&self, profile_id: &str) -> Result<Vec<NodeBrief>, ServiceError> {
        self.store.get(profile_id)?.ok_or_else(not_found)?;
        let snapshot = self.tunnel.snapshot();
        if snapshot.state == ConnectionState::Connected
            && snapshot.profile_id.as_deref() == Some(profile_id)
        {
            if let Some(running) = self
                .running
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
                .filter(|running| running.profile_id == profile_id)
            {
                return Ok(running.nodes.iter().map(NodeBrief::from_proxy).collect());
            }
        }
        let raw = self
            .store
            .read_raw(profile_id)?
            .ok_or_else(config_missing)?;
        let value = assemble::parse(&raw)?;
        Ok(assemble::nodes_of(&value)
            .iter()
            .map(NodeBrief::from_proxy)
            .collect())
    }

    pub async fn import_url(&self, raw_url: &str) -> Result<Profile, ServiceError> {
        let url = SubscriptionUrl::parse(raw_url)?;
        let body = match self.fetcher.fetch(&url).await {
            FetchOutcome::Ok(body) => body,
            other => {
                let failure = other.failure().expect("non-Ok fetch outcome");
                return Err(ServiceError::from_failure(failure));
            }
        };
        let node_count = {
            let value = assemble::parse(&body)?;
            assemble::validate_structure(&value)?;
            assemble::nodes_of(&value).len()
        };

        let now = now_millis();
        let host = url.host();
        let id = store::new_id();
        let profile = Profile {
            id: id.clone(),
            name: SUBSCRIPTION_PROFILE_NAME.to_string(),
            source: ProfileSource::Subscription {
                host,
                secret_ref: id,
            },
            node_count,
            last_synced_at: Some(now),
            sync_state: SyncState::Ok,
            sync_error: None,
            created_at: now,
            selected_node: None,
            traffic_scope: TrafficScope::Smart,
        };

        let saved = self.store.import(profile, &body)?;
        self.clear_speeds(&saved.id);
        if let Err(error) = self.secrets.set(&saved.id, url.expose_secret()).await {
            // Keychain 失败：删掉刚导入的配置，别留下一条读不到链接的条目。
            let _ = self.store.remove(&saved.id);
            return Err(error.into());
        }
        Ok(saved)
    }

    pub fn set_active(&self, id: &str) -> Result<(), ServiceError> {
        Ok(self.store.set_active(id)?)
    }

    pub async fn remove(&self, id: &str) -> Result<(), ServiceError> {
        let snapshot = self.connection_status().await;
        if snapshot.profile_id.as_deref() == Some(id) {
            // 拖着的隧道如果就是这套配置，先断开；失败则不删，避免留下运行中的孤立配置。
            self.tunnel.disconnect().await?;
        }
        self.store.remove(id)?;
        self.clear_speeds(id);
        // Keychain 删除失败不复活配置；孤立条目按 §7 的重装枚举清理。
        let _ = self.secrets.delete(id).await;
        Ok(())
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<Profile, ServiceError> {
        Ok(self.store.rename(id, name)?)
    }

    /// 显式传入配置 id；不是 active 就先切 active，再组装并启动隧道。
    /// 失败时回滚 active。
    pub async fn connect(&self, profile_id: &str) -> Result<ConnectionSnapshot, ServiceError> {
        let previous = self.store.active_id()?;
        if previous.as_deref() != Some(profile_id) {
            self.store.set_active(profile_id)?;
        }
        let result = self.connect_inner(profile_id).await;
        if result.is_err() && previous.as_deref() != Some(profile_id) {
            match previous.as_deref() {
                Some(id) => {
                    let _ = self.store.set_active(id);
                }
                None => {
                    let _ = self.store.clear_active();
                }
            }
        }
        result
    }

    async fn connect_inner(&self, profile_id: &str) -> Result<ConnectionSnapshot, ServiceError> {
        let profile = self.store.get(profile_id)?.ok_or_else(not_found)?;
        let raw = self
            .store
            .read_raw(profile_id)?
            .ok_or_else(config_missing)?;
        let value = assemble::parse(&raw)?;
        assemble::ensure_connectable(&value)?;

        let selected = profile.selected_node.as_deref().filter(|tag| {
            assemble::nodes_of(&value)
                .iter()
                .any(|node| node.tag == *tag)
        });
        let config = assemble::runtime_config(
            &value,
            profile.traffic_scope,
            selected,
            &self.scope_tag,
        );
        let snapshot = self.tunnel.connect(profile_id, selected, config).await?;
        // 冻结这次连接实际使用的节点集合，刷新后 profile_nodes/测速仍用它。
        *self
            .running
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(RunningConfig {
            profile_id: profile_id.to_string(),
            nodes: assemble::nodes_of(&value),
        });
        Ok(snapshot)
    }

    /// 同步成功后把「最新 body 装配出来的配置」持久化给 always-on 恢复用。
    ///
    /// 运行中的隧道不动（换规则要重连才生效，这是产品取舍）；这里只保证系统下次
    /// 拉起服务时拿到的是新规则，而不是上次手动连接时的旧配置。装配失败、配置
    /// 不可连接都直接跳过——不能让一次持久化失败把刷新结果变成错误。
    async fn stage_active_config(&self, id: &str) {
        let active = self.store.active_id().ok().flatten();
        if active.as_deref() != Some(id) {
            return;
        }
        let (Ok(Some(profile)), Ok(Some(raw))) = (self.store.get(id), self.store.read_raw(id))
        else {
            return;
        };
        let Ok(value) = assemble::parse(&raw) else {
            return;
        };
        if assemble::ensure_connectable(&value).is_err() {
            return;
        }
        let selected = profile.selected_node.as_deref().filter(|tag| {
            assemble::nodes_of(&value)
                .iter()
                .any(|node| node.tag == *tag)
        });
        let config = assemble::runtime_config(
            &value,
            profile.traffic_scope,
            selected,
            &self.scope_tag,
        );
        let _ = self.tunnel.stage(config, id.to_string()).await;
    }

    pub async fn disconnect(&self) -> Result<ConnectionSnapshot, ServiceError> {
        let snapshot = self.tunnel.disconnect().await?;
        *self
            .running
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        Ok(snapshot)
    }

    /// 跨配置只写偏好；只有快照就是这套配置且 connected 时才重启隧道。
    pub async fn switch_node(&self, profile_id: &str, tag: &str) -> Result<(), ServiceError> {
        let profile = self.store.get(profile_id)?.ok_or_else(not_found)?;
        let raw = self
            .store
            .read_raw(profile_id)?
            .ok_or_else(config_missing)?;
        let value = assemble::parse(&raw)?;
        if !assemble::nodes_of(&value)
            .iter()
            .any(|node| node.tag == tag)
        {
            return Err(AssembleError::UnknownNode(tag.to_string()).into());
        }

        let snapshot = self.connection_status().await;
        if snapshot.state == ConnectionState::Connected
            && snapshot.profile_id.as_deref() == Some(profile_id)
        {
            return self
                .switch_connected(profile_id, &profile, &value, tag)
                .await;
        }

        self.store.set_selected_node(profile_id, Some(tag))?;
        // 重读：写偏好期间可能刚连上同一配置。
        let snapshot = self.connection_status().await;
        if snapshot.state == ConnectionState::Connected
            && snapshot.profile_id.as_deref() == Some(profile_id)
        {
            self.switch_connected(profile_id, &profile, &value, tag)
                .await?;
        }
        Ok(())
    }

    async fn switch_connected(
        &self,
        id: &str,
        profile: &Profile,
        value: &serde_json::Value,
        tag: &str,
    ) -> Result<(), ServiceError> {
        // 已连接且同配置：优先热切换（selectOutbound），不断开隧道。
        // 任何失败（含插件暂未暴露命令）都回退到 stop → start。
        if let Some(group) = assemble::main_selector_tag(value) {
            if self.tunnel.select_outbound(&group, tag).await.is_ok() {
                self.store.set_selected_node(id, Some(tag))?;
                return Ok(());
            }
        }

        let new_config = assemble::runtime_config(
            value,
            profile.traffic_scope,
            Some(tag),
            &self.scope_tag,
        );
        let fallback = assemble::runtime_config(
            value,
            profile.traffic_scope,
            profile.selected_node.as_deref(),
            &self.scope_tag,
        );
        let snapshot = self.tunnel.switch_node(tag, new_config, fallback).await?;
        // 回退成功时快照带 switch_failed，新节点并没有生效，不写偏好。
        if snapshot.error.is_none() {
            self.store.set_selected_node(id, Some(tag))?;
        }
        Ok(())
    }

    /// 宿主经 speedChannel 推送时调用：按 profile 缓存并转发 `speeds-changed`。
    pub fn apply_speed_snapshot(&self, snapshot: SpeedSnapshot) {
        if let Some(profile_id) = &snapshot.profile_id {
            self.speeds
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(profile_id.clone(), snapshot.clone());
        }
        self.speed_events.emit(snapshot);
    }

    /// UI 取某配置的最新测速快照。
    ///
    /// 先读内存缓存；没有时问宿主拿落盘的上次会话结果（iOS 是 App Group
    /// `speeds.json`，Android 由宿主决定落点），读到的快照标 `fromCache = true`
    /// 并放进缓存。仍然没有就返回空结果。
    pub async fn connection_speeds(&self, profile_id: &str) -> SpeedSnapshot {
        if let Some(cached) = self
            .speeds
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(profile_id)
            .cloned()
        {
            return cached;
        }
        match self.tunnel.speed_snapshot(profile_id).await {
            Some(mut snapshot) if snapshot.profile_id.as_deref() == Some(profile_id) => {
                snapshot.from_cache = true;
                self.speeds
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(profile_id.to_string(), snapshot.clone());
                snapshot
            }
            _ => SpeedSnapshot::empty(profile_id),
        }
    }

    fn clear_speeds(&self, profile_id: &str) {
        self.speeds
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(profile_id);
    }

    pub async fn connection_status(&self) -> ConnectionSnapshot {
        self.tunnel.connection_status().await
    }

    /// 只测运行中的这套配置；不改 selector、不改连接。
    pub async fn speed_test(
        &self,
        profile_id: &str,
        tags: Vec<String>,
    ) -> Result<Vec<SpeedTestResult>, ServiceError> {
        let snapshot = self.connection_status().await;
        if snapshot.state != ConnectionState::Connected
            || snapshot.profile_id.as_deref() != Some(profile_id)
        {
            return Err(
                ServiceError::new("NOT_READY", "连接后可测").with_hint("连接这套配置后再测速。")
            );
        }
        self.store.get(profile_id)?.ok_or_else(not_found)?;
        if tags.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self.tunnel.speed_test(tags).await?)
    }

    /// 启动/前台恢复时用宿主状态校准。
    pub async fn reconcile_connection(&self) -> Result<(), ServiceError> {
        self.tunnel.reconcile().await?;
        Ok(())
    }

    /// 宿主经 `tunnel-status` 推送时调用。
    pub async fn apply_tunnel_status(&self, status: TunnelStatusUpdate) {
        self.tunnel.apply_external_status(status).await;
    }

    pub async fn refresh(&self, id: &str) -> Result<Profile, ServiceError> {
        let profile = self.store.get(id)?.ok_or_else(not_found)?;
        if profile.sync_state == SyncState::Unauthorized {
            // 401/403 之后停止自动更新；按已落盘的文案区分两种原因。
            let failure = if profile.sync_error.as_deref() == Some(SyncFailure::FORBIDDEN_MESSAGE) {
                SyncFailure::Forbidden
            } else {
                SyncFailure::Unauthorized
            };
            return Err(ServiceError::from_failure(failure));
        }

        let role = {
            let mut map = self
                .refreshing
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match map.get(id) {
                Some(sender) => RefreshRole::Follower(sender.subscribe()),
                None => {
                    let (sender, _receiver) = watch::channel(None);
                    map.insert(id.to_string(), sender.clone());
                    RefreshRole::Leader(sender)
                }
            }
        };

        match role {
            RefreshRole::Follower(mut receiver) => {
                let ready = receiver.borrow().is_some();
                if !ready {
                    let _ = receiver.changed().await;
                }
                match receiver.borrow().clone() {
                    Some(shared) => (*shared).clone(),
                    None => {
                        Err(ServiceError::new("INTERNAL", "刷新被中断").with_hint("重试一次。"))
                    }
                }
            }
            RefreshRole::Leader(sender) => {
                let guard = LeaderGuard::new(self, id.to_string(), sender);
                let result = self.refresh_once(id).await;
                guard.finish(&result);
                result
            }
        }
    }

    async fn refresh_once(&self, id: &str) -> Result<Profile, ServiceError> {
        let profile = self.store.get(id)?.ok_or_else(not_found)?;
        if profile.sync_state == SyncState::Unauthorized {
            let failure = if profile.sync_error.as_deref() == Some(SyncFailure::FORBIDDEN_MESSAGE) {
                SyncFailure::Forbidden
            } else {
                SyncFailure::Unauthorized
            };
            return Err(ServiceError::from_failure(failure));
        }

        let secret = self.secrets.get(id).await?.ok_or_else(|| {
            ServiceError::new("SECRET_MISSING", "找不到这套配置的订阅链接")
                .with_hint("重新导入订阅链接。")
        })?;
        let url = SubscriptionUrl::parse(&secret)?;

        match self.fetcher.fetch(&url).await {
            FetchOutcome::Ok(body) => {
                let parsed = assemble::parse(&body)
                    .and_then(|value| assemble::validate_structure(&value).map(|()| value));
                match parsed {
                    Ok(value) => {
                        let node_count = assemble::nodes_of(&value).len();
                        let updated = self.store.refresh(id, &body, node_count, now_millis())?;
                        // 节点集合可能变了，旧测速结果不再对应这套配置。
                        self.clear_speeds(id);
                        // 规则/节点可能变了：把新装配结果持久化，常驻恢复才不会用旧规则。
                        self.stage_active_config(id).await;
                        Ok(updated)
                    }
                    Err(error) => {
                        // 新配置不可用：保留旧配置，只标记这次同步失败。
                        self.store.mark_sync(id, SyncFailure::InvalidConfig)?;
                        Err(error.into())
                    }
                }
            }
            other => {
                let failure = other.failure().expect("non-Ok fetch outcome");
                self.store.mark_sync(id, failure)?;
                Err(ServiceError::from_failure(failure))
            }
        }
    }
}

fn not_found() -> ServiceError {
    ServiceError::new("NOT_FOUND", "这套配置已经不存在了").with_hint("刷新列表后重试。")
}

fn config_missing() -> ServiceError {
    ServiceError::new("CONFIG_MISSING", "这套配置没有可用的配置文件")
        .with_hint("重新导入订阅链接。")
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{SpeedState, SyncError};
    use crate::secrets::SecretFuture;
    use crate::tunnel::{
        Clock, ConnectionState, HostFuture, NoopConnectionEvents, SelectOutboundError, Tunnel,
        TunnelError, TunnelHost, TunnelStatusUpdate,
    };
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;
    use tempfile::TempDir;
    use tokio::sync::Notify;

    /// 测试用注入 tag；各端实际值由壳传入。
    const TAG: &str = "veyl-test-local";

    const VALID_PROFILE: &str = r#"{
      "outbounds": [
        {"type": "selector", "tag": "proxy", "outbounds": ["node-a"], "default": "node-a"},
        {"type": "shadowsocks", "tag": "node-a", "server": "a.example.com"},
        {"type": "direct", "tag": "direct"}
      ],
      "route": {"final": "proxy"}
    }"#;

    /// 刷新后拿到的新 body：多一条 Apple 直连规则，装配结果必须跟着变。
    const UPDATED_PROFILE: &str = r#"{
      "outbounds": [
        {"type": "selector", "tag": "proxy", "outbounds": ["node-a"], "default": "node-a"},
        {"type": "shadowsocks", "tag": "node-a", "server": "a.example.com"},
        {"type": "direct", "tag": "direct"}
      ],
      "route": {
        "rules": [
          {"domain": ["account.apple.com"], "action": "route", "outbound": "direct"}
        ],
        "final": "proxy"
      }
    }"#;

    fn token() -> String {
        format!("mp_{}", "a".repeat(43))
    }

    fn link() -> String {
        format!("https://veyl:{}@vpn.example.com/v1/mobile/profile", token())
    }

    #[derive(Default)]
    struct FakeSecrets {
        values: Mutex<HashMap<String, String>>,
        fail_set: AtomicBool,
    }

    impl FakeSecrets {
        fn fail_sets(&self) {
            self.fail_set.store(true, Ordering::SeqCst);
        }

        fn len(&self) -> usize {
            self.values.lock().unwrap().len()
        }

        fn value(&self, account: &str) -> Option<String> {
            self.values.lock().unwrap().get(account).cloned()
        }
    }

    impl SecretStore for FakeSecrets {
        fn set<'a>(
            &'a self,
            account: &'a str,
            value: &'a str,
        ) -> SecretFuture<'a, Result<(), SecretError>> {
            let account = account.to_string();
            let value = value.to_string();
            Box::pin(async move {
                if self.fail_set.load(Ordering::SeqCst) {
                    return Err(SecretError::Failed);
                }
                self.values.lock().unwrap().insert(account, value);
                Ok(())
            })
        }

        fn get<'a>(
            &'a self,
            account: &'a str,
        ) -> SecretFuture<'a, Result<Option<String>, SecretError>> {
            let account = account.to_string();
            Box::pin(async move { Ok(self.value(&account)) })
        }

        fn delete<'a>(&'a self, account: &'a str) -> SecretFuture<'a, Result<(), SecretError>> {
            let account = account.to_string();
            Box::pin(async move {
                self.values.lock().unwrap().remove(&account);
                Ok(())
            })
        }
    }

    struct StaticFetcher {
        outcome: Mutex<FetchOutcome>,
        calls: AtomicUsize,
    }

    impl StaticFetcher {
        fn new(outcome: FetchOutcome) -> Self {
            Self {
                outcome: Mutex::new(outcome),
                calls: AtomicUsize::new(0),
            }
        }

        fn set(&self, outcome: FetchOutcome) {
            *self.outcome.lock().unwrap() = outcome;
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Fetcher for StaticFetcher {
        fn fetch<'a>(&'a self, _url: &'a SubscriptionUrl) -> FetchFuture<'a> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let outcome = self.outcome.lock().unwrap().clone();
            Box::pin(async move { outcome })
        }
    }

    struct BlockingFetcher {
        calls: AtomicUsize,
        started: Notify,
        release: Notify,
        body: &'static str,
    }

    impl BlockingFetcher {
        fn new(body: &'static str) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                started: Notify::new(),
                release: Notify::new(),
                body,
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Fetcher for BlockingFetcher {
        fn fetch<'a>(&'a self, _url: &'a SubscriptionUrl) -> FetchFuture<'a> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let body = self.body;
            Box::pin(async move {
                self.started.notify_one();
                self.release.notified().await;
                FetchOutcome::Ok(body.to_string())
            })
        }
    }

    struct Fixture {
        service: Arc<Service>,
        secrets: Arc<FakeSecrets>,
        fetcher: Arc<StaticFetcher>,
        dir: TempDir,
    }

    fn fixture(outcome: FetchOutcome) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let secrets = Arc::new(FakeSecrets::default());
        let fetcher = Arc::new(StaticFetcher::new(outcome));
        let service = Arc::new(Service::new(store, secrets.clone(), fetcher.clone(), TAG));
        Fixture {
            service,
            secrets,
            fetcher,
            dir,
        }
    }

    fn seed_profile() -> Profile {
        Profile {
            id: "p1".into(),
            name: "p1".into(),
            source: ProfileSource::Subscription {
                host: "vpn.example.com".into(),
                secret_ref: "p1".into(),
            },
            node_count: 1,
            last_synced_at: Some(1),
            sync_state: SyncState::Ok,
            sync_error: None,
            created_at: 1,
            selected_node: None,
            traffic_scope: TrafficScope::Smart,
        }
    }

    fn stored(service: &Service, id: &str) -> Profile {
        service
            .list()
            .unwrap()
            .into_iter()
            .find(|profile| profile.id == id)
            .expect("profile should exist")
    }

    #[tokio::test]
    async fn import_saves_profile_and_secret() {
        let fixture = fixture(FetchOutcome::Ok(VALID_PROFILE.into()));
        let url = link();
        let profile = fixture.service.import_url(&url).await.unwrap();

        assert_eq!(profile.name, "Veyl");
        let ProfileSource::Subscription { host, .. } = &profile.source;
        assert_eq!(host, "vpn.example.com");
        assert_eq!(profile.node_count, 1);
        assert_eq!(profile.sync_state, SyncState::Ok);
        assert_eq!(fixture.service.list().unwrap().len(), 1);
        assert_eq!(
            fixture.secrets.value(&profile.id).as_deref(),
            Some(url.as_str())
        );
        assert_eq!(fixture.fetcher.calls(), 1);

        // 发往前端的 DTO 不含 source / 令牌 / 链接。
        let json = serde_json::to_string(&crate::models::ProfileView::from(&profile)).unwrap();
        assert!(!json.contains("source"), "{json}");
        assert!(!json.contains("secret_ref"), "{json}");
        assert!(!json.contains("\"host\""), "{json}");
        assert!(!json.contains("mp_"), "{json}");
        assert!(!json.contains("https://"), "{json}");
    }

    #[tokio::test]
    async fn import_fetch_failure_saves_nothing() {
        let fixture = fixture(FetchOutcome::Unauthorized);
        let url = link();
        let error = fixture.service.import_url(&url).await.unwrap_err();

        assert_eq!(error.code, "TOKEN_INVALID");
        assert!(fixture.service.list().unwrap().is_empty());
        assert_eq!(fixture.secrets.len(), 0);
    }

    #[tokio::test]
    async fn import_rolls_back_when_the_keychain_fails() {
        let fixture = fixture(FetchOutcome::Ok(VALID_PROFILE.into()));
        fixture.secrets.fail_sets();
        let url = link();
        let error = fixture.service.import_url(&url).await.unwrap_err();

        assert_eq!(error.code, "SECRET_FAILED");
        assert!(fixture.service.list().unwrap().is_empty());
        assert_eq!(fixture.secrets.len(), 0);
        let profile_dirs = std::fs::read_dir(fixture.dir.path().join(crate::store::PROFILES_DIR))
            .unwrap()
            .count();
        assert_eq!(profile_dirs, 0);
    }

    #[tokio::test]
    async fn import_rejects_invalid_profile() {
        let fixture = fixture(FetchOutcome::Ok("not json".into()));
        let url = link();
        let error = fixture.service.import_url(&url).await.unwrap_err();

        assert_eq!(error.code, "CONFIG_INVALID");
        assert!(fixture.service.list().unwrap().is_empty());
        assert_eq!(fixture.secrets.len(), 0);
    }

    #[tokio::test]
    async fn import_rejects_dns_without_nodes() {
        let body = r#"{"outbounds":[{"type":"direct","tag":"direct"}],"route":{"final":"direct"},"dns":{"servers":[]}}"#;
        let fixture = fixture(FetchOutcome::Ok(body.into()));
        let url = link();
        let error = fixture.service.import_url(&url).await.unwrap_err();

        assert_eq!(error.code, "CONFIG_INVALID");
        assert!(error.message.contains("DNS"), "{}", error.message);
    }

    #[tokio::test]
    async fn refresh_success_clears_error() {
        let fixture = fixture(FetchOutcome::Ok(VALID_PROFILE.into()));
        let url = link();
        let profile = fixture.service.import_url(&url).await.unwrap();

        fixture
            .fetcher
            .set(FetchOutcome::Failed(SyncError::Server { status: 503 }));
        let error = fixture.service.refresh(&profile.id).await.unwrap_err();
        assert_eq!(error.code, "NETWORK");
        let failed = stored(&fixture.service, &profile.id);
        assert_eq!(failed.sync_state, SyncState::Failed);
        assert!(failed.sync_error.unwrap().contains("503"));

        fixture.fetcher.set(FetchOutcome::Ok(VALID_PROFILE.into()));
        let updated = fixture.service.refresh(&profile.id).await.unwrap();
        assert_eq!(updated.sync_state, SyncState::Ok);
        assert_eq!(updated.sync_error, None);
        assert_eq!(fixture.fetcher.calls(), 3);
    }

    #[tokio::test]
    async fn refresh_stages_the_new_config_for_always_on() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let fetcher = Arc::new(StaticFetcher::new(FetchOutcome::Ok(VALID_PROFILE.into())));
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = Arc::new(Service::with_tunnel(
            store,
            Arc::new(FakeSecrets::default()),
            fetcher.clone(),
            Tunnel::new(host.clone(), Arc::new(FixedClock), Arc::new(NoopConnectionEvents)),
            TAG,
        ));

        let profile = service.import_url(&link()).await.unwrap();
        service.connect(&profile.id).await.unwrap();
        assert_eq!(host.starts(), 1);
        assert!(host.stages().is_empty(), "连接本身只走 start，不重复 stage");

        fetcher.set(FetchOutcome::Ok(UPDATED_PROFILE.into()));
        let updated = service.refresh(&profile.id).await.unwrap();
        assert_eq!(updated.sync_state, SyncState::Ok);

        let staged = host.stages();
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].1, profile.id);
        assert!(
            staged[0].0.contains("account.apple.com"),
            "暂存的必须是重新装配后的新规则：{}",
            staged[0].0
        );
        // 原始 body 没有 log 字段，只有 runtime_config 会补上——证明暂存走的是装配而不是原文。
        assert!(
            staged[0].0.contains("\"level\":\"warn\""),
            "暂存的必须是 runtime_config 的产物：{}",
            staged[0].0
        );

        // 失败的同步不能覆盖已暂存的配置。
        fetcher.set(FetchOutcome::Failed(SyncError::Server { status: 503 }));
        assert!(service.refresh(&profile.id).await.is_err());
        assert_eq!(host.stages().len(), 1);
    }

    #[tokio::test]
    async fn refresh_does_not_stage_a_profile_that_is_not_active() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let fetcher = Arc::new(StaticFetcher::new(FetchOutcome::Ok(VALID_PROFILE.into())));
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = Arc::new(Service::with_tunnel(
            store,
            Arc::new(FakeSecrets::default()),
            fetcher.clone(),
            Tunnel::new(host.clone(), Arc::new(FixedClock), Arc::new(NoopConnectionEvents)),
            TAG,
        ));

        let active = service.import_url(&link()).await.unwrap();
        let other = service.import_url(&link()).await.unwrap();
        service.connect(&active.id).await.unwrap();

        fetcher.set(FetchOutcome::Ok(UPDATED_PROFILE.into()));
        service.refresh(&other.id).await.unwrap();
        assert!(host.stages().is_empty(), "非活动配置的同步不应动常驻配置");
    }

    #[tokio::test]
    async fn refresh_stages_even_when_not_connected() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let fetcher = Arc::new(StaticFetcher::new(FetchOutcome::Ok(VALID_PROFILE.into())));
        let host = Arc::new(RecordingHost::new(vec![]));
        let service = Arc::new(Service::with_tunnel(
            store,
            Arc::new(FakeSecrets::default()),
            fetcher.clone(),
            Tunnel::new(host.clone(), Arc::new(FixedClock), Arc::new(NoopConnectionEvents)),
            TAG,
        ));

        let profile = service.import_url(&link()).await.unwrap();
        fetcher.set(FetchOutcome::Ok(UPDATED_PROFILE.into()));
        service.refresh(&profile.id).await.unwrap();

        assert_eq!(host.starts(), 0, "暂存不能顺手启动隧道");
        let staged = host.stages();
        assert_eq!(staged.len(), 1);
        assert!(staged[0].0.contains("account.apple.com"), "{}", staged[0].0);
        assert_eq!(
            service.connection_status().await.state,
            ConnectionState::Idle
        );
    }

    #[tokio::test]
    async fn a_failed_stage_does_not_fail_the_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let fetcher = Arc::new(StaticFetcher::new(FetchOutcome::Ok(VALID_PROFILE.into())));
        let host = Arc::new(RecordingHost::new(vec![]));
        let service = Arc::new(Service::with_tunnel(
            store,
            Arc::new(FakeSecrets::default()),
            fetcher.clone(),
            Tunnel::new(host.clone(), Arc::new(FixedClock), Arc::new(NoopConnectionEvents)),
            TAG,
        ));

        let profile = service.import_url(&link()).await.unwrap();
        host.set_stage_result(Err(TunnelError::StartFailed));
        fetcher.set(FetchOutcome::Ok(UPDATED_PROFILE.into()));

        let updated = service.refresh(&profile.id).await.unwrap();
        assert_eq!(updated.sync_state, SyncState::Ok);
        assert_eq!(host.stages().len(), 1, "失败的暂存同样记录，便于排查");
    }

    #[tokio::test]
    async fn refresh_401_marks_unauthorized_and_stops() {
        let fixture = fixture(FetchOutcome::Ok(VALID_PROFILE.into()));
        let url = link();
        let profile = fixture.service.import_url(&url).await.unwrap();
        fixture.fetcher.set(FetchOutcome::Unauthorized);

        let error = fixture.service.refresh(&profile.id).await.unwrap_err();
        assert_eq!(error.code, "TOKEN_INVALID");
        let stored = stored(&fixture.service, &profile.id);
        assert_eq!(stored.sync_state, SyncState::Unauthorized);
        assert_eq!(fixture.fetcher.calls(), 2);

        let error = fixture.service.refresh(&profile.id).await.unwrap_err();
        assert_eq!(error.code, "TOKEN_INVALID");
        assert_eq!(fixture.fetcher.calls(), 2, "401 之后不应再发请求");
    }

    #[tokio::test]
    async fn refresh_403_marks_unauthorized_and_stops() {
        let fixture = fixture(FetchOutcome::Ok(VALID_PROFILE.into()));
        let url = link();
        let profile = fixture.service.import_url(&url).await.unwrap();
        fixture.fetcher.set(FetchOutcome::Forbidden);

        let error = fixture.service.refresh(&profile.id).await.unwrap_err();
        assert_eq!(error.code, "ACCOUNT_DISABLED");
        let stored = stored(&fixture.service, &profile.id);
        assert_eq!(stored.sync_state, SyncState::Unauthorized);
        assert_eq!(fixture.fetcher.calls(), 2);

        let error = fixture.service.refresh(&profile.id).await.unwrap_err();
        assert_eq!(error.code, "ACCOUNT_DISABLED");
        assert_eq!(fixture.fetcher.calls(), 2, "403 之后也不应再发请求");
    }

    #[tokio::test]
    async fn refresh_invalid_body_marks_failed() {
        let fixture = fixture(FetchOutcome::Ok(VALID_PROFILE.into()));
        let url = link();
        let profile = fixture.service.import_url(&url).await.unwrap();
        fixture.fetcher.set(FetchOutcome::Ok("not json".into()));

        let error = fixture.service.refresh(&profile.id).await.unwrap_err();
        assert_eq!(error.code, "CONFIG_INVALID");
        let stored = stored(&fixture.service, &profile.id);
        assert_eq!(stored.sync_state, SyncState::Failed);
        assert_eq!(stored.sync_error.as_deref(), Some("配置结构无效"));
    }

    #[tokio::test]
    async fn refresh_missing_secret_errors_without_fetching() {
        let fixture = fixture(FetchOutcome::Ok(VALID_PROFILE.into()));
        let url = link();
        let profile = fixture.service.import_url(&url).await.unwrap();
        fixture.secrets.delete(&profile.id).await.unwrap();

        let error = fixture.service.refresh(&profile.id).await.unwrap_err();
        assert_eq!(error.code, "SECRET_MISSING");
        assert_eq!(fixture.fetcher.calls(), 1);
    }

    #[tokio::test]
    async fn list_select_remove_and_rename() {
        let fixture = fixture(FetchOutcome::Ok(VALID_PROFILE.into()));
        let url = link();
        let first = fixture.service.import_url(&url).await.unwrap();
        let second = fixture.service.import_url(&url).await.unwrap();
        assert_eq!(fixture.service.list().unwrap().len(), 2);
        assert_eq!(
            fixture.service.active_id().unwrap().as_deref(),
            Some(first.id.as_str())
        );

        fixture.service.set_active(&second.id).unwrap();
        assert_eq!(
            fixture.service.active_id().unwrap().as_deref(),
            Some(second.id.as_str())
        );

        // 同名是允许的。
        fixture.service.rename(&first.id, "同名").unwrap();
        fixture.service.rename(&second.id, "同名").unwrap();

        fixture.service.remove(&second.id).await.unwrap();
        assert_eq!(
            fixture.service.active_id().unwrap().as_deref(),
            Some(first.id.as_str())
        );
        assert_eq!(fixture.secrets.value(&second.id), None);
        assert_eq!(fixture.service.list().unwrap().len(), 1);
    }

    /// §6.2：同配置并发刷新复用同一次拉取。
    #[tokio::test]
    async fn concurrent_refreshes_share_one_fetch() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let seed = store.import(seed_profile(), VALID_PROFILE).unwrap();
        let secrets = Arc::new(FakeSecrets::default());
        secrets.set(&seed.id, &link()).await.unwrap();
        let fetcher = Arc::new(BlockingFetcher::new(VALID_PROFILE));
        let service = Arc::new(Service::new(store, secrets, fetcher.clone(), TAG));

        let first = tokio::spawn({
            let service = service.clone();
            let id = seed.id.clone();
            async move { service.refresh(&id).await }
        });
        fetcher.started.notified().await;

        let second = tokio::spawn({
            let service = service.clone();
            let id = seed.id.clone();
            async move { service.refresh(&id).await }
        });
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }

        fetcher.release.notify_waiters();
        let (first, second) = tokio::join!(first, second);
        assert!(first.unwrap().is_ok());
        assert!(second.unwrap().is_ok());
        assert_eq!(fetcher.calls(), 1);
    }

    // -----------------------------------------------------------------------
    // 隧道连接
    // -----------------------------------------------------------------------

    const TWO_NODE_PROFILE: &str = r#"{
      "outbounds": [
        {"type": "selector", "tag": "proxy", "outbounds": ["node-a", "node-b"], "default": "node-a"},
        {"type": "vless", "tag": "node-a", "server": "a.example.com"},
        {"type": "hysteria2", "tag": "node-b", "server": "b.example.com"},
        {"type": "direct", "tag": "direct"}
      ],
      "route": {"final": "proxy"}
    }"#;

    const REFRESHED_PROFILE: &str = r#"{
      "outbounds": [
        {"type": "selector", "tag": "proxy", "outbounds": ["node-c", "node-d"], "default": "node-c"},
        {"type": "vless", "tag": "node-c", "server": "c.example.com"},
        {"type": "hysteria2", "tag": "node-d", "server": "d.example.com"},
        {"type": "direct", "tag": "direct"}
      ],
      "route": {"final": "proxy"}
    }"#;

    const ZERO_NODE_PROFILE: &str = r#"{
      "outbounds": [{"type": "direct", "tag": "direct"}],
      "route": {"final": "direct"}
    }"#;

    struct FixedClock;

    impl Clock for FixedClock {
        fn now(&self) -> SystemTime {
            UNIX_EPOCH + Duration::from_secs(1_796_256_000)
        }
    }

    struct RecordingHost {
        starts: Mutex<Vec<(String, String)>>,
        stages: Mutex<Vec<(String, String)>>,
        stage_result: Mutex<Result<(), TunnelError>>,
        stops: AtomicUsize,
        start_results: Mutex<VecDeque<Result<(), TunnelError>>>,
        stop_result: Mutex<Result<(), TunnelError>>,
        status: Mutex<ConnectionState>,
        speed_result: Mutex<Result<Vec<SpeedTestResult>, SpeedTestError>>,
        speed_calls: AtomicUsize,
        selects: Mutex<Vec<(String, String)>>,
        select_result: Mutex<Result<(), SelectOutboundError>>,
        cold_snapshot: Mutex<Option<SpeedSnapshot>>,
        cold_calls: AtomicUsize,
    }

    impl RecordingHost {
        fn new(start_results: Vec<Result<(), TunnelError>>) -> Self {
            Self {
                starts: Mutex::new(Vec::new()),
                stages: Mutex::new(Vec::new()),
                stage_result: Mutex::new(Ok(())),
                stops: AtomicUsize::new(0),
                start_results: Mutex::new(start_results.into()),
                stop_result: Mutex::new(Ok(())),
                status: Mutex::new(ConnectionState::Idle),
                speed_result: Mutex::new(Ok(Vec::new())),
                speed_calls: AtomicUsize::new(0),
                selects: Mutex::new(Vec::new()),
                select_result: Mutex::new(Ok(())),
                cold_snapshot: Mutex::new(None),
                cold_calls: AtomicUsize::new(0),
            }
        }

        fn set_cold_snapshot(&self, snapshot: Option<SpeedSnapshot>) {
            *self.cold_snapshot.lock().unwrap() = snapshot;
        }

        fn cold_calls(&self) -> usize {
            self.cold_calls.load(Ordering::SeqCst)
        }

        fn selects(&self) -> Vec<(String, String)> {
            self.selects.lock().unwrap().clone()
        }

        fn set_select_result(&self, result: Result<(), SelectOutboundError>) {
            *self.select_result.lock().unwrap() = result;
        }

        fn starts(&self) -> usize {
            self.starts.lock().unwrap().len()
        }

        fn stages(&self) -> Vec<(String, String)> {
            self.stages.lock().unwrap().clone()
        }

        fn set_stage_result(&self, result: Result<(), TunnelError>) {
            *self.stage_result.lock().unwrap() = result;
        }

        fn stops(&self) -> usize {
            self.stops.load(Ordering::SeqCst)
        }

        fn set_speed_result(&self, result: Result<Vec<SpeedTestResult>, SpeedTestError>) {
            *self.speed_result.lock().unwrap() = result;
        }

        fn speed_calls(&self) -> usize {
            self.speed_calls.load(Ordering::SeqCst)
        }

        fn last_profile(&self) -> Option<String> {
            self.starts
                .lock()
                .unwrap()
                .last()
                .map(|(_, profile_id)| profile_id.clone())
        }

        fn last_config(&self) -> Option<String> {
            self.starts
                .lock()
                .unwrap()
                .last()
                .map(|(config, _)| config.clone())
        }

        fn set_status(&self, state: ConnectionState) {
            *self.status.lock().unwrap() = state;
        }
    }

    impl TunnelHost for RecordingHost {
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
            if result.is_ok() {
                *self.status.lock().unwrap() = ConnectionState::Idle;
            }
            Box::pin(async move { result })
        }

        fn stage<'a>(
            &'a self,
            config_json: String,
            profile_id: String,
        ) -> HostFuture<'a, Result<(), TunnelError>> {
            self.stages.lock().unwrap().push((config_json, profile_id));
            let result = *self.stage_result.lock().unwrap();
            Box::pin(async move { result })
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
            self.speed_calls.fetch_add(1, Ordering::SeqCst);
            let result = self.speed_result.lock().unwrap().clone();
            Box::pin(async move { result })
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
            self.cold_calls.fetch_add(1, Ordering::SeqCst);
            let snapshot = self.cold_snapshot.lock().unwrap().clone();
            Box::pin(async move { snapshot })
        }
    }

    fn connection_profile(id: &str, created_at: i64) -> Profile {
        let mut profile = seed_profile();
        profile.id = id.to_string();
        profile.name = format!("配置 {id}");
        profile.source = ProfileSource::Subscription {
            host: "vpn.example.com".into(),
            secret_ref: id.to_string(),
        };
        profile.node_count = 2;
        profile.created_at = created_at;
        profile
    }

    fn service_with_tunnel(store: Store, host: Arc<RecordingHost>) -> Arc<Service> {
        Arc::new(Service::with_tunnel(
            store,
            Arc::new(FakeSecrets::default()),
            Arc::new(StaticFetcher::new(FetchOutcome::Ok(VALID_PROFILE.into()))),
            Tunnel::new(host, Arc::new(FixedClock), Arc::new(NoopConnectionEvents)),
            TAG,
        ))
    }

    #[tokio::test]
    async fn connect_with_no_nodes_does_not_start_the_host() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(seed_profile(), ZERO_NODE_PROFILE).unwrap();
        let host = Arc::new(RecordingHost::new(vec![]));
        let service = service_with_tunnel(store, host.clone());

        let error = service.connect("p1").await.unwrap_err();
        assert_eq!(error.code, "NO_NODES");
        assert_eq!(host.starts(), 0);
        assert_eq!(
            service.connection_status().await.state,
            ConnectionState::Idle
        );
    }

    #[tokio::test]
    async fn connect_switches_active_and_passes_the_assembled_config() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("a", 100), TWO_NODE_PROFILE)
            .unwrap();
        store
            .import(connection_profile("b", 200), TWO_NODE_PROFILE)
            .unwrap();
        store.set_selected_node("b", Some("node-b")).unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = service_with_tunnel(store, host.clone());
        assert_eq!(service.active_id().unwrap().as_deref(), Some("a"));

        service.connect("b").await.unwrap();
        assert_eq!(service.active_id().unwrap().as_deref(), Some("b"));
        assert_eq!(host.starts(), 1);
        assert_eq!(host.last_profile().as_deref(), Some("b"));

        let config: serde_json::Value = serde_json::from_str(&host.last_config().unwrap()).unwrap();
        assert!(config.get("experimental").is_none());
        assert_eq!(config["log"], serde_json::json!({"level": "warn"}));
        assert_eq!(config["outbounds"][0]["default"], "node-b");
        assert_eq!(
            service.connection_status().await.state,
            ConnectionState::Connected
        );
    }

    #[tokio::test]
    async fn switch_node_when_idle_only_persists_the_preference() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("a", 100), TWO_NODE_PROFILE)
            .unwrap();
        let host = Arc::new(RecordingHost::new(vec![]));
        let service = service_with_tunnel(store, host.clone());

        service.switch_node("a", "node-b").await.unwrap();
        assert_eq!(host.starts(), 0);
        assert_eq!(
            service.list().unwrap()[0].selected_node.as_deref(),
            Some("node-b")
        );
        assert_eq!(
            service.connection_status().await.state,
            ConnectionState::Idle
        );
    }

    #[tokio::test]
    async fn connected_switch_uses_hot_select_without_restarting() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        store.set_selected_node("p1", Some("node-a")).unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = service_with_tunnel(store, host.clone());

        service.connect("p1").await.unwrap();
        service.switch_node("p1", "node-b").await.unwrap();

        assert_eq!(host.starts(), 1, "热切换不能重启隧道");
        assert_eq!(host.stops(), 0);
        assert_eq!(
            host.selects(),
            vec![("proxy".to_string(), "node-b".to_string())]
        );
        assert_eq!(
            service.list().unwrap()[0].selected_node.as_deref(),
            Some("node-b")
        );
        let snapshot = service.connection_status().await;
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.node.as_deref(), Some("node-b"));
        assert!(snapshot.error.is_none());
    }

    #[tokio::test]
    async fn hot_switch_failure_falls_back_to_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        store.set_selected_node("p1", Some("node-a")).unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(()), Ok(())]));
        host.set_select_result(Err(SelectOutboundError::NotFound));
        let service = service_with_tunnel(store, host.clone());

        service.connect("p1").await.unwrap();
        service.switch_node("p1", "node-b").await.unwrap();

        assert_eq!(host.selects().len(), 1);
        assert_eq!(host.starts(), 2, "回退路径要 stop → start");
        assert_eq!(host.stops(), 1);
        assert_eq!(
            service.list().unwrap()[0].selected_node.as_deref(),
            Some("node-b")
        );
        let snapshot = service.connection_status().await;
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.node.as_deref(), Some("node-b"));
    }

    #[tokio::test]
    async fn failed_switch_keeps_the_old_preference() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        store.set_selected_node("p1", Some("node-a")).unwrap();
        let host = Arc::new(RecordingHost::new(vec![
            Ok(()),
            Err(TunnelError::StartFailed),
            Ok(()),
        ]));
        host.set_select_result(Err(SelectOutboundError::NotFound));
        let service = service_with_tunnel(store, host.clone());

        service.connect("p1").await.unwrap();
        service.switch_node("p1", "node-b").await.unwrap();
        assert_eq!(
            service.list().unwrap()[0].selected_node.as_deref(),
            Some("node-a")
        );
        let snapshot = service.connection_status().await;
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.node.as_deref(), Some("node-a"));
        assert_eq!(snapshot.error.unwrap().code, "switch_failed");
    }

    #[tokio::test]
    async fn failed_connect_restores_the_previous_active() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("a", 100), TWO_NODE_PROFILE)
            .unwrap();
        store
            .import(connection_profile("b", 200), TWO_NODE_PROFILE)
            .unwrap();
        let host = Arc::new(RecordingHost::new(vec![Err(TunnelError::StartFailed)]));
        let service = service_with_tunnel(store, host.clone());
        assert_eq!(service.active_id().unwrap().as_deref(), Some("a"));

        service.connect("b").await.unwrap_err();
        assert_eq!(service.active_id().unwrap().as_deref(), Some("a"));
    }

    #[tokio::test]
    async fn switch_after_an_external_disconnect_only_persists() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        store.set_selected_node("p1", Some("node-a")).unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = service_with_tunnel(store, host.clone());

        service.connect("p1").await.unwrap();
        // 模拟系统侧已经断开，而 Rust 缓存仍是 connected。
        host.set_status(ConnectionState::Idle);
        service.switch_node("p1", "node-b").await.unwrap();
        assert_eq!(host.starts(), 1);
        assert!(host.selects().is_empty(), "已断开的隧道不能热切");
        assert_eq!(
            service.list().unwrap()[0].selected_node.as_deref(),
            Some("node-b")
        );
        assert_eq!(
            service.connection_status().await.state,
            ConnectionState::Idle
        );
    }

    const NODE_PROFILE: &str = r#"{
      "outbounds": [
        {"type": "selector", "tag": "proxy", "outbounds": ["node-a", "a.example.com", "1.2.3.4:443"]},
        {"type": "vless", "tag": "node-a", "server": "a.example.com"},
        {"type": "vless", "tag": "a.example.com", "server": "b.example.com"},
        {"type": "hysteria2", "tag": "1.2.3.4:443", "server": "1.2.3.4"},
        {"type": "direct", "tag": "direct"},
        {"type": "block", "tag": "block"},
        {"type": "dns", "tag": "dns-out"},
        {"type": "urltest", "tag": "auto"}
      ],
      "route": {"final": "proxy"}
    }"#;

    fn service_with_seed(raw: &str) -> (Arc<Service>, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(connection_profile("p1", 100), raw).unwrap();
        let service = Arc::new(Service::new(
            store,
            Arc::new(FakeSecrets::default()),
            Arc::new(StaticFetcher::new(FetchOutcome::Ok(VALID_PROFILE.into()))),
            TAG,
        ));
        (service, dir)
    }

    #[test]
    fn profile_nodes_masks_hosts_and_keeps_order() {
        let (service, _dir) = service_with_seed(NODE_PROFILE);
        let nodes = service.profile_nodes("p1").unwrap();

        let ids: Vec<&str> = nodes.iter().map(|node| node.id.as_str()).collect();
        assert_eq!(ids, ["node-a", "a.example.com", "1.2.3.4:443"]);
        let names: Vec<&str> = nodes.iter().map(|node| node.name.as_str()).collect();
        assert_eq!(names, ["node-a", "***", "***"]);
    }

    #[test]
    fn profile_nodes_zero_nodes_is_empty() {
        let (service, _dir) = service_with_seed(ZERO_NODE_PROFILE);
        assert!(service.profile_nodes("p1").unwrap().is_empty());
    }

    #[test]
    fn profile_nodes_unknown_profile_is_not_found() {
        let (service, _dir) = service_with_seed(NODE_PROFILE);
        let error = service.profile_nodes("missing").unwrap_err();
        assert_eq!(error.code, "NOT_FOUND");
    }

    #[tokio::test]
    async fn switch_node_for_another_profile_only_writes_the_preference() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("a", 100), TWO_NODE_PROFILE)
            .unwrap();
        store
            .import(connection_profile("b", 200), TWO_NODE_PROFILE)
            .unwrap();
        store.set_selected_node("a", Some("node-a")).unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = service_with_tunnel(store, host.clone());

        service.connect("a").await.unwrap();
        // UI 选中 B（只改 active），再点 B 的节点。
        service.set_active("b").unwrap();
        service.switch_node("b", "node-b").await.unwrap();

        assert_eq!(host.starts(), 1, "不能重启 A 的隧道");
        assert_eq!(host.stops(), 0);
        assert!(host.selects().is_empty(), "跨配置不能热切 A 的选择器");
        let profiles = service.list().unwrap();
        let a = profiles.iter().find(|profile| profile.id == "a").unwrap();
        let b = profiles.iter().find(|profile| profile.id == "b").unwrap();
        assert_eq!(a.selected_node.as_deref(), Some("node-a"));
        assert_eq!(b.selected_node.as_deref(), Some("node-b"));
        let snapshot = service.connection_status().await;
        assert_eq!(snapshot.profile_id.as_deref(), Some("a"));
        assert_eq!(snapshot.state, ConnectionState::Connected);
    }

    #[tokio::test]
    async fn removing_the_connected_profile_disconnects_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = service_with_tunnel(store, host.clone());

        service.connect("p1").await.unwrap();
        service.remove("p1").await.unwrap();
        assert_eq!(host.stops(), 1);
        assert!(service.list().unwrap().is_empty());
        assert_eq!(
            service.connection_status().await.state,
            ConnectionState::Idle
        );
    }

    #[tokio::test]
    async fn removing_a_profile_fails_when_disconnect_fails() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = service_with_tunnel(store, host.clone());

        service.connect("p1").await.unwrap();
        *host.stop_result.lock().unwrap() = Err(TunnelError::StopFailed);
        let error = service.remove("p1").await.unwrap_err();
        assert_eq!(error.code, "stop_failed");
        assert_eq!(service.list().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn removing_another_profile_keeps_the_tunnel() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("a", 100), TWO_NODE_PROFILE)
            .unwrap();
        store
            .import(connection_profile("b", 200), TWO_NODE_PROFILE)
            .unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = service_with_tunnel(store, host.clone());

        service.connect("a").await.unwrap();
        service.remove("b").await.unwrap();
        assert_eq!(host.stops(), 0);
        let snapshot = service.connection_status().await;
        assert_eq!(snapshot.state, ConnectionState::Connected);
        assert_eq!(snapshot.profile_id.as_deref(), Some("a"));
        assert_eq!(service.list().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn speed_test_returns_results_when_connected() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        host.set_speed_result(Ok(vec![
            SpeedTestResult {
                tag: "node-a".into(),
                state: SpeedState::Ok,
                delay_ms: Some(42),
                error: None,
                tested_at: Some(1),
            },
            SpeedTestResult {
                tag: "node-b".into(),
                state: SpeedState::Unreachable,
                delay_ms: None,
                error: Some("UNREACHABLE".into()),
                tested_at: Some(2),
            },
        ]));
        let service = service_with_tunnel(store, host.clone());

        service.connect("p1").await.unwrap();
        let results = service
            .speed_test("p1", vec!["node-a".into(), "node-b".into()])
            .await
            .unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].state, SpeedState::Ok);
        assert_eq!(results[1].state, SpeedState::Unreachable);
        assert_eq!(host.speed_calls(), 1);
    }

    #[tokio::test]
    async fn speed_test_requires_connection() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        let host = Arc::new(RecordingHost::new(vec![]));
        let service = service_with_tunnel(store, host.clone());

        let error = service
            .speed_test("p1", vec!["node-a".into()])
            .await
            .unwrap_err();
        assert_eq!(error.code, "NOT_READY");
        assert_eq!(host.speed_calls(), 0);
    }

    #[tokio::test]
    async fn speed_test_rejects_another_profile() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("a", 100), TWO_NODE_PROFILE)
            .unwrap();
        store
            .import(connection_profile("b", 200), TWO_NODE_PROFILE)
            .unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = service_with_tunnel(store, host.clone());

        service.connect("a").await.unwrap();
        let error = service
            .speed_test("b", vec!["node-b".into()])
            .await
            .unwrap_err();
        assert_eq!(error.code, "NOT_READY");
        assert_eq!(host.speed_calls(), 0);
    }

    #[tokio::test]
    async fn speed_test_maps_extension_errors() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = service_with_tunnel(store, host.clone());
        service.connect("p1").await.unwrap();

        host.set_speed_result(Err(SpeedTestError::Timeout));
        let error = service
            .speed_test("p1", vec!["node-a".into()])
            .await
            .unwrap_err();
        assert_eq!(error.code, "TIMEOUT");

        host.set_speed_result(Err(SpeedTestError::UrlTestFailed));
        let error = service
            .speed_test("p1", vec!["node-a".into()])
            .await
            .unwrap_err();
        assert_eq!(error.code, "URLTEST_FAILED");
    }

    #[derive(Default)]
    struct FakeSpeedEvents {
        seen: Mutex<Vec<SpeedSnapshot>>,
    }

    impl SpeedEventSink for FakeSpeedEvents {
        fn emit(&self, snapshot: SpeedSnapshot) {
            self.seen.lock().unwrap().push(snapshot);
        }
    }

    #[tokio::test]
    async fn speed_snapshots_are_cached_per_profile_and_emitted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let events = Arc::new(FakeSpeedEvents::default());
        let service = Service::new(
            store,
            Arc::new(FakeSecrets::default()),
            Arc::new(StaticFetcher::new(FetchOutcome::Ok(VALID_PROFILE.into()))),
            TAG,
        )
        .with_speed_events(events.clone());

        let snapshot = SpeedSnapshot {
            profile_id: Some("p1".into()),
            updated_at: Some("2026-12-03T00:00:00.500Z".into()),
            results: vec![SpeedTestResult {
                tag: "node-a".into(),
                state: SpeedState::Ok,
                delay_ms: Some(88),
                error: None,
                tested_at: Some(1_796_256_000_500),
            }],
            from_cache: false,
        };
        service.apply_speed_snapshot(snapshot.clone());

        assert_eq!(service.connection_speeds("p1").await, snapshot);
        assert_eq!(events.seen.lock().unwrap().as_slice(), [snapshot]);
        // 没有缓存时回填空快照，profileId 不丢。
        let empty = service.connection_speeds("p2").await;
        assert_eq!(empty.profile_id.as_deref(), Some("p2"));
        assert!(empty.results.is_empty());
        assert!(empty.updated_at.is_none());
        assert!(!empty.from_cache);
    }

    #[tokio::test]
    async fn refresh_invalidates_the_speed_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        let secrets = Arc::new(FakeSecrets::default());
        secrets.set("p1", &link()).await.unwrap();
        let fetcher = Arc::new(StaticFetcher::new(FetchOutcome::Ok(VALID_PROFILE.into())));
        let host = Arc::new(RecordingHost::new(vec![]));
        let service = Service::with_tunnel(
            store,
            secrets,
            fetcher,
            Tunnel::new(host, Arc::new(FixedClock), Arc::new(NoopConnectionEvents)),
            TAG,
        );

        service.apply_speed_snapshot(SpeedSnapshot {
            profile_id: Some("p1".into()),
            updated_at: Some("2026-12-03T00:00:00.500Z".into()),
            results: vec![SpeedTestResult {
                tag: "node-a".into(),
                state: SpeedState::Ok,
                delay_ms: Some(42),
                error: None,
                tested_at: Some(1),
            }],
            from_cache: false,
        });
        assert_eq!(service.connection_speeds("p1").await.results.len(), 1);

        service.refresh("p1").await.unwrap();
        let cleared = service.connection_speeds("p1").await;
        assert!(cleared.results.is_empty(), "刷新后旧测速结果必须失效");
        assert!(!cleared.from_cache);
    }

    #[tokio::test]
    async fn removing_a_profile_invalidates_its_speed_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        let host = Arc::new(RecordingHost::new(vec![]));
        let service = service_with_tunnel(store, host);

        service.apply_speed_snapshot(SpeedSnapshot {
            profile_id: Some("p1".into()),
            updated_at: None,
            results: vec![SpeedTestResult {
                tag: "node-a".into(),
                state: SpeedState::Ok,
                delay_ms: Some(42),
                error: None,
                tested_at: Some(1),
            }],
            from_cache: false,
        });
        service.remove("p1").await.unwrap();
        assert!(service.connection_speeds("p1").await.results.is_empty());
    }

    #[tokio::test]
    async fn profile_nodes_freezes_the_running_set_until_disconnect() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store
            .import(connection_profile("p1", 100), TWO_NODE_PROFILE)
            .unwrap();
        store.set_selected_node("p1", Some("node-a")).unwrap();
        let secrets = Arc::new(FakeSecrets::default());
        secrets.set("p1", &link()).await.unwrap();
        let fetcher = Arc::new(StaticFetcher::new(FetchOutcome::Ok(VALID_PROFILE.into())));
        let host = Arc::new(RecordingHost::new(vec![Ok(())]));
        let service = Service::with_tunnel(
            store,
            secrets,
            fetcher.clone(),
            Tunnel::new(host, Arc::new(FixedClock), Arc::new(NoopConnectionEvents)),
            TAG,
        );

        let ids = |service: &Service| -> Vec<String> {
            service
                .profile_nodes("p1")
                .unwrap()
                .into_iter()
                .map(|node| node.id)
                .collect()
        };
        service.connect("p1").await.unwrap();
        assert_eq!(ids(&service), ["node-a", "node-b"]);

        // 连接期间刷新到另一套节点：UI 仍要看到隧道里正在用的旧集合。
        fetcher.set(FetchOutcome::Ok(REFRESHED_PROFILE.into()));
        service.refresh("p1").await.unwrap();
        assert_eq!(ids(&service), ["node-a", "node-b"]);

        service.disconnect().await.unwrap();
        assert_eq!(ids(&service), ["node-c", "node-d"]);
    }

    #[tokio::test]
    async fn connection_speeds_falls_back_to_the_cold_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let host = Arc::new(RecordingHost::new(vec![]));
        let service = service_with_tunnel(store, host.clone());

        assert!(service.connection_speeds("p1").await.results.is_empty());
        assert!(!service.connection_speeds("p1").await.from_cache);

        let cold = SpeedSnapshot {
            profile_id: Some("p1".into()),
            updated_at: Some("2026-12-03T00:00:00.500Z".into()),
            results: vec![SpeedTestResult {
                tag: "node-a".into(),
                state: SpeedState::Ok,
                delay_ms: Some(66),
                error: None,
                tested_at: Some(1_796_256_000_500),
            }],
            from_cache: false,
        };
        host.set_cold_snapshot(Some(cold));
        let calls_before = host.cold_calls();

        let snapshot = service.connection_speeds("p1").await;
        assert!(snapshot.from_cache, "冷启动结果要标记来源");
        assert_eq!(snapshot.results.len(), 1);
        assert_eq!(host.cold_calls(), calls_before + 1);

        // 第二次走内存缓存，不再问宿主。
        let again = service.connection_speeds("p1").await;
        assert!(again.from_cache);
        assert_eq!(host.cold_calls(), calls_before + 1);

        // 宿主返回的 profileId 不匹配时不能串配置。
        let other = service.connection_speeds("p2").await;
        assert!(other.results.is_empty());
        assert!(!other.from_cache);
    }
}
