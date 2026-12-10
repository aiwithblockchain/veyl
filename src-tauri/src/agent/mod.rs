//! Agent 层：会话注册表与对前端的命令面。

pub mod app_handle;
pub mod commands;
pub mod permission_handler;
pub mod questions;
pub mod server_watch;
pub mod ui_context;
pub mod upgrade;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::claurst_session::provider::LlmCredentials;
use crate::claurst_session::AivpnSession;
use crate::tools::VpnToolServices;

pub struct AppState {
    pub services: Arc<dyn VpnToolServices>,
    sessions: Mutex<HashMap<String, SessionEntry>>,
    /// request_id → session_id，用于占用会话槽与删除前检查。
    active_requests: parking_lot::Mutex<HashMap<String, String>>,
    /// request_id → 取消令牌。令牌不挂在会话实例上：切 provider 会重建会话，
    /// 但取消必须始终能找到正在跑的那一轮。
    request_cancels: parking_lot::Mutex<HashMap<String, CancellationToken>>,
    credentials: parking_lot::RwLock<Option<LlmCredentials>>,
    /// 凭据每变一次 +1；已经建好的会话拿着旧凭据，下次取用时按代数重建。
    credential_generation: AtomicU64,
    /// 本次启动读到的系统代理自动恢复结果；`commands::proxy_recovery_report` 只读一次。
    proxy_recovery: parking_lot::Mutex<Option<crate::proxy::ProxyRecoveryReport>>,
    /// 启动恢复闸门挂在同一个代理控制器上（lib.rs 在构造后接线）；
    /// 命令面不直接摸 `WiredServices` 的私有字段。
    startup_recovery_proxy: parking_lot::Mutex<Option<Arc<crate::proxy::ProxyController>>>,
    working_dir: PathBuf,
}

struct SessionEntry {
    generation: u64,
    session: Arc<AivpnSession>,
}

/// 进程级句柄：工具路径（`tools::services`）拿不到 `AppState`，通过它热更新凭据。
static APP_STATE: OnceLock<Weak<AppState>> = OnceLock::new();

pub fn install_app_state(state: &Arc<AppState>) {
    let _ = APP_STATE.set(Arc::downgrade(state));
}

/// 保存/清除 Key 后统一从这里更新内存凭据。
pub fn update_credentials(api_key: Option<String>) {
    if let Some(state) = APP_STATE.get().and_then(|weak| weak.upgrade()) {
        state.apply_credentials(api_key);
    }
}

impl AppState {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self::build(services, load_initial_credentials())
    }

    /// 测试用：完全不碰系统钥匙串。
    /// `cargo test` 里如果读钥匙串，macOS 会每次弹授权框。
    pub fn new_without_keychain(services: Arc<dyn VpnToolServices>) -> Self {
        Self::build(services, None)
    }

    fn build(
        services: Arc<dyn VpnToolServices>,
        credentials: Option<LlmCredentials>,
    ) -> Self {
        Self {
            services,
            credential_generation: AtomicU64::new(0),
            sessions: Mutex::new(HashMap::new()),
            active_requests: parking_lot::Mutex::new(HashMap::new()),
            request_cancels: parking_lot::Mutex::new(HashMap::new()),
            credentials: parking_lot::RwLock::new(credentials),
            proxy_recovery: parking_lot::Mutex::new(None),
            startup_recovery_proxy: parking_lot::Mutex::new(None),
            working_dir: working_dir(),
        }
    }

    /// Host 启动时读到的恢复结果；同一进程内重复调用返回同一个值。
    pub fn set_proxy_recovery(&self, report: Option<crate::proxy::ProxyRecoveryReport>) {
        *self.proxy_recovery.lock() = report;
    }

    pub fn proxy_recovery(&self) -> Option<crate::proxy::ProxyRecoveryReport> {
        self.proxy_recovery.lock().clone()
    }

    /// lib.rs 在 `AppState::new` 之后接线：前端读恢复结果前先等后台闸门 settle。
    pub fn attach_recovery_gate(&self, proxy: Arc<crate::proxy::ProxyController>) {
        *self.startup_recovery_proxy.lock() = Some(proxy);
    }

    /// 等启动恢复发布最终结果。未接线视为已 settle；超时返回 false。
    pub async fn wait_startup_recovery_settled(&self, cap: std::time::Duration) -> bool {
        let proxy = self.startup_recovery_proxy.lock().clone();
        match proxy {
            Some(proxy) => proxy.wait_startup_recovery_settled(cap).await,
            None => true,
        }
    }

    /// 保存或清除 DeepSeek Key 后更新内存凭据（兼容旧入口）。
    /// 注意：只有在当前 active provider 是 DeepSeek 时才应调用；否则用 `refresh_credentials`。
    pub fn apply_credentials(&self, api_key: Option<String>) {
        let credentials = api_key
            .map(|key| key.trim().to_string())
            .filter(|key| !key.is_empty())
            .map(LlmCredentials::deepseek);
        self.apply_provider(credentials);
    }

    /// 切换当前 provider 后更新内存凭据；不打断进行中的请求（下次建会话生效）。
    pub fn apply_provider(&self, credentials: Option<LlmCredentials>) {
        *self.credentials.write() = credentials;
        self.credential_generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn has_credentials(&self) -> bool {
        self.credentials.read().is_some()
    }

    /// 设置页展示用；只返回掩码。
    pub fn masked_key(&self) -> Option<String> {
        self.credentials
            .read()
            .as_ref()
            .map(|credentials| crate::secrets::mask(&credentials.api_key))
    }

    pub async fn existing(&self, session_id: &str) -> Option<Arc<AivpnSession>> {
        self.sessions
            .lock()
            .await
            .get(session_id)
            .map(|entry| Arc::clone(&entry.session))
    }

    pub async fn session(&self, session_id: &str) -> anyhow::Result<Arc<AivpnSession>> {
        let mut sessions = self.sessions.lock().await;
        let generation = self.credential_generation.load(Ordering::SeqCst);

        if let Some(entry) = sessions.get(session_id) {
            if entry.generation == generation {
                return Ok(Arc::clone(&entry.session));
            }
            // 凭据换过了：丢掉旧会话，下面用新 Key 重建。
            sessions.remove(session_id);
        }

        let credentials = self
            .credentials
            .read()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("还没有配置 DeepSeek API Key"))?;

        let session = AivpnSession::new(
            session_id.to_string(),
            &credentials,
            Arc::clone(&self.services),
            self.working_dir.clone(),
        )?;

        sessions.insert(
            session_id.to_string(),
            SessionEntry {
                generation,
                session: Arc::clone(&session),
            },
        );
        Ok(session)
    }

    /// 占住会话的请求槽并创建取消令牌。同一会话已有请求在跑时返回它的
    /// request_id，不覆盖、不排队；调用方据此拒绝这次发送。
    ///
    /// 令牌在占槽时就建好并存进 `AppState`：spawn 之前、切 provider 重建
    /// 会话之后，`ai_cancel` 都能直接找到它。
    pub fn reserve_request(
        &self,
        request_id: &str,
        session_id: &str,
    ) -> Result<CancellationToken, String> {
        let mut active = self.active_requests.lock();
        if let Some((existing, _)) = active
            .iter()
            .find(|(_, value)| value.as_str() == session_id)
        {
            return Err(existing.clone());
        }
        active.insert(request_id.to_string(), session_id.to_string());
        let token = CancellationToken::new();
        self.request_cancels
            .lock()
            .insert(request_id.to_string(), token.clone());
        Ok(token)
    }

    /// 只取消指定请求；已结束或不存在返回 false，不误伤别的请求。
    ///
    /// **先取消、再作废问题**：取消令牌是权威状态，作废只是把阻塞在 oneshot 上的
    /// 工具解开。反过来时工具可能先返回、下一轮模型请求已经在路上，取消会晚一步生效。
    /// 不作废问题这一轮就永远走不到收尾：非 Anthropic provider 的工具执行
    /// 不与取消令牌竞速，只在循环顶端检查取消（契约 `events.md` §4.8.4）。
    pub fn cancel_request(&self, request_id: &str) -> bool {
        let cancelled = {
            let cancels = self.request_cancels.lock();
            match cancels.get(request_id) {
                Some(token) => {
                    token.cancel();
                    true
                }
                None => false,
            }
        };
        if cancelled {
            crate::agent::questions::cancel_request(request_id);
        }
        cancelled
    }

    /// 释放会话槽与取消令牌。幂等；RAII guard 的 Drop 会调它。
    pub fn finish_request(&self, request_id: &str) {
        self.active_requests.lock().remove(request_id);
        self.request_cancels.lock().remove(request_id);
    }

    /// 该会话是否还有进行中的 AI 请求（删除会话前必须为空）。
    pub fn has_active_request_for_session(&self, session_id: &str) -> bool {
        self.active_requests
            .lock()
            .values()
            .any(|value| value == session_id)
    }

    pub async fn drop_session(&self, session_id: &str) {
        self.sessions.lock().await.remove(session_id);
    }

    pub fn next_request_id() -> String {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("req_{nanos:x}_{seq}")
    }
}

/// 启动时取一次凭据：环境变量优先（便于测试），否则读系统钥匙串。
fn load_initial_credentials() -> Option<LlmCredentials> {
    if let Some(key) = std::env::var("DEEPSEEK_API_KEY")
        .ok()
        .filter(|key| !key.trim().is_empty())
    {
        return Some(LlmCredentials::deepseek(key));
    }
    crate::store::global().and_then(|store| crate::llm::credentials(store))
}

/// 切 provider / 改 Key 后，从 settings 重新解析当前凭据。
pub fn refresh_credentials() {
    let Some(state) = APP_STATE.get().and_then(|weak| weak.upgrade()) else {
        return;
    };
    let credentials = crate::store::global().and_then(|store| crate::llm::credentials(store));
    state.apply_provider(credentials);
}

/// 只有改动的是当前 provider 时才重建凭据，避免无关改动丢掉会话上下文。
pub fn refresh_credentials_if_active(provider_id: &str) {
    let active = crate::store::global().and_then(|store| crate::llm::active_id(store));
    if active.as_deref() == Some(provider_id) {
        refresh_credentials();
    }
}

/// 会话工作目录：`<data_dir>/sessions`，跟着构建渠道走——dev 与正式包不能
/// 共用 AI 会话和文件工具的工作区；但不随平台数据目录变，相对路径的行为稳定。
///
/// 由本函数在每次取用时创建；创建失败仍返回路径——读写工具执行时自己会报错，
/// 不能因为建不了目录就连会话都起不来。`HOME` / `USERPROFILE` 都没有时退到临时目录。
fn working_dir() -> PathBuf {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());

    let dir = crate::veyl_paths::data_dir_under(&home).join("sessions");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::NotWiredServices;

    fn app_state() -> Arc<AppState> {
        Arc::new(AppState::new_without_keychain(Arc::new(NotWiredServices)))
    }

    #[tokio::test]
    async fn a_pending_startup_recovery_times_out_to_the_stored_value() {
        let state = app_state();
        let proxy = Arc::new(crate::proxy::ProxyController::new(Box::new(
            crate::proxy::backup::MemoryBackupStore::new(),
        )));
        state.attach_recovery_gate(Arc::clone(&proxy));
        state.set_proxy_recovery(Some(crate::proxy::ProxyRecoveryReport::new(
            crate::proxy::lease::RecoveryStatus::Failed,
            "127.0.0.1:2080",
            None,
            None,
            crate::proxy::lease::RecoverySource::Startup,
        )));

        // 没挂闸门：立刻返回已 settle。
        assert!(
            state
                .wait_startup_recovery_settled(std::time::Duration::from_millis(10))
                .await
        );

        let guard = proxy.begin_startup_recovery();
        // 闸门一直 pending：按上限返回 false，命令侧据此记 warn 并返回当前已存值。
        assert!(
            !state
                .wait_startup_recovery_settled(std::time::Duration::from_millis(30))
                .await,
            "闸门 pending 时必须按上限返回 false"
        );
        assert!(
            state.proxy_recovery().is_some(),
            "超时也必须能返回当前已存值，不能挂死前端"
        );

        drop(guard);
        assert!(
            state
                .wait_startup_recovery_settled(std::time::Duration::from_millis(100))
                .await
        );
    }

    #[test]
    fn saving_a_key_updates_memory_immediately() {
        let state = app_state();
        state.apply_credentials(Some(" sk-abcdefgh1234 ".into()));
        assert!(state.has_credentials());
        assert_eq!(state.masked_key().as_deref(), Some("sk-****1234"));
    }

    #[test]
    fn clearing_a_key_empties_memory() {
        let state = app_state();
        state.apply_credentials(Some("sk-abcdefgh1234".into()));
        state.apply_credentials(None);
        assert!(!state.has_credentials());
        assert!(state.masked_key().is_none());
    }

    #[test]
    fn a_blank_key_counts_as_cleared() {
        let state = app_state();
        state.apply_credentials(Some("sk-abcdefgh1234".into()));
        state.apply_credentials(Some("   ".into()));
        assert!(!state.has_credentials());
    }

    #[tokio::test]
    async fn changing_the_key_rebuilds_the_session() {
        let state = app_state();
        state.apply_credentials(Some("sk-first-key-1111".into()));
        let first = state.session("ses_hot_reload").await.unwrap();

        state.apply_credentials(Some("sk-second-key-2222".into()));
        let second = state.session("ses_hot_reload").await.unwrap();

        assert!(
            !Arc::ptr_eq(&first, &second),
            "换 Key 后必须重建会话，否则对话仍用旧 Key"
        );
    }

    #[tokio::test]
    async fn sessions_survive_an_unchanged_key() {
        let state = app_state();
        state.apply_credentials(Some("sk-stable-key-3333".into()));
        let first = state.session("ses_stable").await.unwrap();
        let second = state.session("ses_stable").await.unwrap();
        assert!(Arc::ptr_eq(&first, &second), "Key 没变就不该重建会话");
    }
}
