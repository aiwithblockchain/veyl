//! AI 工具的后台助手授权等待（`docs/design/helper-guide-tool-wait.md`）。
//!
//! 工具遇到权限类失败时不直接返回：登记一次待决请求、发
//! `helper-guide-requested`，由界面弹现有引导；用户处理期间每秒查一次助手
//! 是否就绪。批准 → 工具重试原调用一次；取消 / 超时 → 返回原权限错误。
//!
//! 登记表是进程内的：等待与取消都只影响当前进程，重启后自然清空。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;

use crate::claurst_session::events;
use crate::tools::services::{ServiceError, VpnToolServices};

/// 轮询间隔与总等待上限（设计 §1：每秒一次、最多 5 分钟）。
pub const DEFAULT_POLL: Duration = Duration::from_secs(1);
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// 引导来源：决定界面文案（连接 vs 切换接管方式）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Connect,
    Mode,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Connect => "connect",
            Source::Mode => "mode",
        }
    }
}

/// 等待结果；`approved` 时调用方重试一次原服务调用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitOutcome {
    Approved,
    Cancelled,
    Timeout,
}

impl WaitOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            WaitOutcome::Approved => "approved",
            WaitOutcome::Cancelled => "cancelled",
            WaitOutcome::Timeout => "timeout",
        }
    }
}

/// 轮询参数；测试注入更短的间隔/上限，不真的等 5 分钟。
#[derive(Clone, Copy, Debug)]
pub struct WaitConfig {
    pub poll: Duration,
    pub timeout: Duration,
}

impl Default for WaitConfig {
    fn default() -> Self {
        Self {
            poll: DEFAULT_POLL,
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

/// 等待只需要的只读判断；单独成 trait 便于测试注入，不必实现整个服务层。
#[async_trait]
pub trait Readiness: Send + Sync {
    async fn awaiting_approval(&self) -> bool;
}

/// 把服务层适配成就绪判断。
pub struct ServicesReadiness<'a>(pub &'a dyn VpnToolServices);

#[async_trait]
impl Readiness for ServicesReadiness<'_> {
    async fn awaiting_approval(&self) -> bool {
        self.0.tun_helper_awaiting_approval().await
    }
}

struct Pending {
    cancelled: bool,
    started: Instant,
}

fn registry() -> &'static Mutex<HashMap<String, Pending>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<String, Pending>> {
    registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

static SEQ: AtomicU64 = AtomicU64::new(0);

fn next_request_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    format!("hg_{nanos:x}_{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

/// 是否值得进入等待：
/// - `tun_denied`：系统在等用户批准，直接算；
/// - `helper_requires_approval`：`details.readiness` 存在时只接受
///   `approval` / `install` / `update`（`reinstall` / `unregistered` 点了也没用，
///   立即失败）；旧 Host 没有该字段时维持原判；
/// - `helper_missing`：只有服务层确认「确实在等批准 / Windows 服务不可用」才算，
///   注册失败但还没进入等批准时不要误导；
/// - `helper_requires_reinstall` / `helper_registration_failed` 与其它失败（参数、
///   网络、运行时）照旧立即返回。
pub async fn is_guideable(error: &anyhow::Error, services: &dyn VpnToolServices) -> bool {
    let details = error
        .downcast_ref::<ServiceError>()
        .and_then(|service| service.details.as_ref());
    let reason = details
        .and_then(|details| details.get("reason"))
        .and_then(|value| value.as_str())
        .map(str::to_string);
    match reason.as_deref() {
        Some("tun_denied") => true,
        Some("helper_requires_approval") => match details
            .and_then(|details| details.get("readiness"))
            .and_then(|value| value.as_str())
        {
            Some(readiness) => matches!(readiness, "approval" | "install" | "update"),
            None => true,
        },
        Some("helper_missing") => services.tun_helper_awaiting_approval().await,
        _ => false,
    }
}

/// 一次待决引导的句柄。持有期间由它负责收尾：工具 future 在 `start` 之后、
/// `wait` 之前或之中被丢弃（用户点 Stop、整轮请求结束）时，Drop 按取消
/// `finish`，登记不会残留、弹层也能收到结束信号。
///
/// 每个 request 最多一条 settled：正常路径先 `finish` 再 disarm，Drop 不重复发。
pub struct Guide {
    id: String,
    armed: bool,
}

impl Guide {
    pub fn id(&self) -> &str {
        &self.id
    }
}

impl Drop for Guide {
    fn drop(&mut self) {
        if self.armed {
            finish(&self.id, WaitOutcome::Cancelled);
        }
    }
}

/// 登记待决请求并发 `helper-guide-requested`。
///
/// 返回 `None` 表示检查时助手已经就绪（用户可能刚批准）：不用弹引导，调用方
/// 直接重试原服务调用即可。清理超过总等待上限的残留登记，避免工具异常退出后泄漏。
pub async fn start<R: Readiness + ?Sized>(source: Source, readiness: &R) -> Option<Guide> {
    if !readiness.awaiting_approval().await {
        return None;
    }
    let request_id = next_request_id();
    {
        let mut pending = lock();
        let stale_after = DEFAULT_TIMEOUT + Duration::from_secs(60);
        pending.retain(|_, entry| entry.started.elapsed() < stale_after);
        pending.insert(
            request_id.clone(),
            Pending {
                cancelled: false,
                started: Instant::now(),
            },
        );
    }
    events::emit_helper_guide_requested(&request_id, source.as_str());
    Some(Guide {
        id: request_id,
        armed: true,
    })
}

/// 等待用户处理完。结束时发 `helper-guide-settled` 并清理登记。
///
/// 登记已不存在（理论上不会）时只 disarm、不发事件。
pub async fn wait<R: Readiness + ?Sized>(
    guide: &mut Guide,
    readiness: &R,
    config: WaitConfig,
) -> WaitOutcome {
    let request_id = guide.id().to_string();
    if !lock().contains_key(&request_id) {
        guide.armed = false;
        return WaitOutcome::Cancelled;
    }
    let deadline = Instant::now() + config.timeout;
    let outcome = loop {
        if is_cancelled(&request_id) {
            break WaitOutcome::Cancelled;
        }
        if !readiness.awaiting_approval().await {
            break WaitOutcome::Approved;
        }
        let now = Instant::now();
        if now >= deadline {
            break WaitOutcome::Timeout;
        }
        tokio::time::sleep(config.poll.min(deadline - now)).await;
    };
    finish(&request_id, outcome);
    guide.armed = false;
    outcome
}

/// 界面关闭/取消引导时调用；未知或重复取消都是幂等成功。
pub fn cancel(request_id: &str) {
    if let Some(entry) = lock().get_mut(request_id) {
        entry.cancelled = true;
    }
}

fn is_cancelled(request_id: &str) -> bool {
    lock()
        .get(request_id)
        .map(|entry| entry.cancelled)
        .unwrap_or(false)
}

fn finish(request_id: &str, outcome: WaitOutcome) {
    lock().remove(request_id);
    events::emit_helper_guide_settled(request_id, outcome.as_str());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    struct Fake {
        awaiting: Arc<AtomicBool>,
    }

    impl Fake {
        fn new(awaiting: bool) -> (Self, Arc<AtomicBool>) {
            let flag = Arc::new(AtomicBool::new(awaiting));
            (
                Self {
                    awaiting: Arc::clone(&flag),
                },
                flag,
            )
        }
    }

    #[async_trait]
    impl Readiness for Fake {
        async fn awaiting_approval(&self) -> bool {
            self.awaiting.load(Ordering::Relaxed)
        }
    }

    fn config() -> WaitConfig {
        WaitConfig {
            poll: Duration::from_millis(5),
            timeout: Duration::from_millis(200),
        }
    }

    #[tokio::test]
    async fn an_already_ready_helper_needs_no_guide() {
        let (fake, _) = Fake::new(false);
        assert!(start(Source::Mode, &fake).await.is_none());
    }

    #[tokio::test]
    async fn approval_while_waiting_returns_approved() {
        let (fake, flag) = Fake::new(true);
        let mut guide = start(Source::Connect, &fake).await.expect("应当登记");
        flag.store(false, Ordering::Relaxed);
        assert_eq!(
            wait(&mut guide, &fake, config()).await,
            WaitOutcome::Approved
        );
        // 结束后登记已清理、句柄已 disarm：再等同一个句柄按取消处理且不重复发事件。
        assert_eq!(
            wait(&mut guide, &fake, config()).await,
            WaitOutcome::Cancelled
        );
    }

    #[tokio::test]
    async fn cancel_stops_the_wait_even_if_the_helper_is_still_pending() {
        let (fake, _) = Fake::new(true);
        let mut guide = start(Source::Mode, &fake).await.expect("应当登记");
        cancel(guide.id());
        assert_eq!(
            wait(&mut guide, &fake, config()).await,
            WaitOutcome::Cancelled
        );
    }

    #[tokio::test]
    async fn a_never_approved_helper_times_out() {
        let (fake, _) = Fake::new(true);
        let mut guide = start(Source::Mode, &fake).await.expect("应当登记");
        let short = WaitConfig {
            poll: Duration::from_millis(5),
            timeout: Duration::from_millis(30),
        };
        assert_eq!(wait(&mut guide, &fake, short).await, WaitOutcome::Timeout);
    }

    /// 用户点 Stop 时 claurst 会丢弃工具 future（连带 `Guide`）：
    /// Drop 必须按取消收尾并清理登记。
    #[tokio::test]
    async fn dropping_the_wait_future_settles_as_cancelled() {
        let (fake, _) = Fake::new(true);
        let mut guide = start(Source::Mode, &fake).await.expect("应当登记");
        let id = guide.id().to_string();
        let lingering = WaitConfig {
            poll: Duration::from_secs(5),
            timeout: Duration::from_secs(5),
        };
        let fut = async move { wait(&mut guide, &fake, lingering).await };
        let dropped = tokio::time::timeout(Duration::from_millis(20), fut).await;
        assert!(dropped.is_err(), "20ms 内 future 应当被丢弃");
        assert!(
            !lock().contains_key(&id),
            "Drop 收尾后登记必须清空：{id}"
        );
    }

    /// future 死在 `start` 之后、`wait` 之前：句柄 drop 也要收尾。
    #[tokio::test]
    async fn dropping_the_guide_before_waiting_settles_as_cancelled() {
        let (fake, _) = Fake::new(true);
        let guide = start(Source::Mode, &fake).await.expect("应当登记");
        let id = guide.id().to_string();
        assert!(lock().contains_key(&id));
        drop(guide);
        assert!(
            !lock().contains_key(&id),
            "start 之后直接 drop 也必须清理登记"
        );
    }

    #[tokio::test]
    async fn cancelling_an_unknown_request_is_a_no_op() {
        cancel("hg_missing");
        let (fake, _) = Fake::new(false);
        let mut guide = Guide {
            id: "hg_missing".to_string(),
            armed: true,
        };
        assert_eq!(
            wait(&mut guide, &fake, config()).await,
            WaitOutcome::Cancelled
        );
    }

    #[test]
    fn outcomes_and_sources_use_the_contract_spellings() {
        assert_eq!(Source::Connect.as_str(), "connect");
        assert_eq!(Source::Mode.as_str(), "mode");
        assert_eq!(WaitOutcome::Approved.as_str(), "approved");
        assert_eq!(WaitOutcome::Cancelled.as_str(), "cancelled");
        assert_eq!(WaitOutcome::Timeout.as_str(), "timeout");
    }

    fn permission_error(reason: &str) -> anyhow::Error {
        anyhow::Error::new(ServiceError {
            code: "PRECONDITION_FAILED".to_string(),
            message: "需要允许后台助手".to_string(),
            retryable: false,
            details: Some(serde_json::json!({ "reason": reason })),
        })
    }

    fn permission_error_with_readiness(reason: &str, readiness: &str) -> anyhow::Error {
        anyhow::Error::new(ServiceError {
            code: "PRECONDITION_FAILED".to_string(),
            message: "需要允许后台助手".to_string(),
            retryable: false,
            details: Some(serde_json::json!({ "reason": reason, "readiness": readiness })),
        })
    }

    /// 只有权限类失败值得等；`helper_missing` 还要服务层确认可引导。
    #[tokio::test]
    async fn only_guideable_permission_failures_enter_the_wait() {
        let services = crate::tools::services::NotWiredServices;
        for reason in ["tun_denied", "helper_requires_approval"] {
            assert!(
                is_guideable(&permission_error(reason), &services).await,
                "{reason}"
            );
        }
        // NotWiredServices 的 awaiting 恒为 false：没进入等批准时不能误导。
        assert!(!is_guideable(&permission_error("helper_missing"), &services).await);
        assert!(!is_guideable(&permission_error("no_nodes"), &services).await);
        assert!(!is_guideable(&anyhow::anyhow!("boom"), &services).await);
    }

    /// 新 Host 带 `readiness`：只有真的能靠「允许」解决的才等。
    #[tokio::test]
    async fn readiness_narrows_which_approval_failures_wait() {
        let services = crate::tools::services::NotWiredServices;
        for readiness in ["approval", "install", "update"] {
            assert!(
                is_guideable(
                    &permission_error_with_readiness("helper_requires_approval", readiness),
                    &services
                )
                .await,
                "{readiness}"
            );
        }
        // 文件损坏 / 注册失败：等待修不好，立即失败。
        for readiness in ["reinstall", "unregistered", "restart", "unsupported", "none"] {
            assert!(
                !is_guideable(
                    &permission_error_with_readiness("helper_requires_approval", readiness),
                    &services
                )
                .await,
                "{readiness}"
            );
        }
        // 独立 reason 本就不可引导。
        for reason in ["helper_requires_reinstall", "helper_registration_failed"] {
            assert!(!is_guideable(&permission_error(reason), &services).await, "{reason}");
        }
    }
}
