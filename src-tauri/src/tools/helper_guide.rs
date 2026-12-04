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
    /// 发起这次等待的 AI 请求 id；用户点 Stop 时按它整轮取消。
    scope: Option<String>,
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

/// Stop 可能早于 `start` 登记（服务调用 / 就绪检查还在跑），所以取消要落到
/// 请求 id 本身：保留 60 秒，足够覆盖从取消到登记的最长间隔。
const CANCELLED_SCOPE_TTL: Duration = Duration::from_secs(60);

fn cancelled_scopes() -> &'static Mutex<HashMap<String, Instant>> {
    static CANCELLED: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    CANCELLED.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cancelled_scopes_lock() -> std::sync::MutexGuard<'static, HashMap<String, Instant>> {
    cancelled_scopes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 该请求是否已被 Stop 取消；查询时顺带清理过期项。
pub(crate) fn scope_is_cancelled(scope: &str) -> bool {
    let mut cancelled = cancelled_scopes_lock();
    cancelled.retain(|_, at| at.elapsed() < CANCELLED_SCOPE_TTL);
    cancelled.contains_key(scope)
}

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
/// `scope` 是发起等待的 AI 请求 id：用户点 Stop 时 `cancel_scope` 按它整轮
/// 取消（claurst 不会因为令牌取消而丢弃正在执行的工具 future）。`None` 表示
/// 不绑定请求，任何 AI 取消都不影响它。
///
/// 返回 `None` 表示检查时助手已经就绪（用户可能刚批准）：不用弹引导，调用方
/// 直接重试原服务调用即可。清理超过总等待上限的残留登记，避免工具异常退出后泄漏。
pub async fn start<R: Readiness + ?Sized>(
    source: Source,
    scope: Option<&str>,
    readiness: &R,
) -> Option<Guide> {
    // Stop 早于登记：不弹引导、不登记，直接给一个未 armed 的句柄；`wait` 的
    // 「登记不存在」路径会立刻按取消收尾。
    if let Some(scope) = scope {
        if scope_is_cancelled(scope) {
            return Some(Guide {
                id: next_request_id(),
                armed: false,
            });
        }
    }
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
                scope: scope.map(str::to_string),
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
            // Stop 与「恰好就绪」同刻到达时让 Stop 优先：不为一个已取消的请求重试。
            break if is_cancelled(&request_id) {
                WaitOutcome::Cancelled
            } else {
                WaitOutcome::Approved
            };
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

/// 一整轮 AI 请求被取消（用户点 Stop）时调用：把登记里属于该请求的等待全部
/// 标记为取消，`wait` 在下一次轮询看到后按 `Cancelled` 收尾；同时记下这个
/// 请求，覆盖「Stop 早于 `start` 登记」的情况。其它请求与不绑定请求
/// （`scope = None`）的等待不受影响；幂等。
pub fn cancel_scope(scope: &str) {
    {
        let mut cancelled = cancelled_scopes_lock();
        cancelled.retain(|_, at| at.elapsed() < CANCELLED_SCOPE_TTL);
        cancelled.insert(scope.to_string(), Instant::now());
    }
    for entry in lock().values_mut() {
        if entry.scope.as_deref() == Some(scope) {
            entry.cancelled = true;
        }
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
        assert!(start(Source::Mode, None, &fake).await.is_none());
    }

    #[tokio::test]
    async fn approval_while_waiting_returns_approved() {
        let (fake, flag) = Fake::new(true);
        let mut guide = start(Source::Connect, None, &fake).await.expect("应当登记");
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
        let mut guide = start(Source::Mode, None, &fake).await.expect("应当登记");
        cancel(guide.id());
        assert_eq!(
            wait(&mut guide, &fake, config()).await,
            WaitOutcome::Cancelled
        );
    }

    /// 用户点 Stop：`cancel_scope` 只取消这一轮请求的等待，其它请求与
    /// 不绑定请求的等待不受影响。
    #[tokio::test]
    async fn cancel_scope_only_stops_waits_of_that_request() {
        let (fake, _) = Fake::new(true);
        let mut mine = start(Source::Mode, Some("req_a"), &fake)
            .await
            .expect("应当登记");
        let mut other = start(Source::Mode, Some("req_b"), &fake)
            .await
            .expect("应当登记");
        let mut unbound = start(Source::Connect, None, &fake)
            .await
            .expect("应当登记");

        cancel_scope("req_a");
        assert!(is_cancelled(mine.id()));
        assert!(!is_cancelled(other.id()), "别的请求不能被一起取消");
        assert!(!is_cancelled(unbound.id()), "没有请求 id 的等待不受影响");

        assert_eq!(
            wait(&mut mine, &fake, config()).await,
            WaitOutcome::Cancelled
        );
        // 收尾后登记清空、句柄已 disarm：不会再有第二条 settled。
        assert!(!lock().contains_key(mine.id()));

        cancel(other.id());
        assert_eq!(
            wait(&mut other, &fake, config()).await,
            WaitOutcome::Cancelled
        );
        cancel(unbound.id());
        assert_eq!(
            wait(&mut unbound, &fake, config()).await,
            WaitOutcome::Cancelled
        );
    }

    /// Stop 之后最多一个轮询间隔就收尾，不会等满总超时。
    #[tokio::test]
    async fn a_cancelled_scope_settles_on_the_next_poll() {
        let (fake, _) = Fake::new(true);
        let mut guide = start(Source::Connect, Some("req_stop"), &fake)
            .await
            .expect("应当登记");
        let id = guide.id().to_string();
        cancel_scope("req_stop");
        let started = Instant::now();
        assert_eq!(
            wait(&mut guide, &fake, config()).await,
            WaitOutcome::Cancelled
        );
        assert!(
            started.elapsed() < Duration::from_millis(150),
            "应当在短轮询内返回，实际 {:?}",
            started.elapsed()
        );
        assert!(!lock().contains_key(&id));
        // 登记已清理、句柄已 disarm：再等同一个句柄不再登记，不会多发 settled。
        assert_eq!(
            wait(&mut guide, &fake, config()).await,
            WaitOutcome::Cancelled
        );
    }

    /// Stop 早于登记（工具还在服务调用 / 就绪检查里）：不弹引导、不登记，
    /// `wait` 立刻按取消收尾。
    #[tokio::test]
    async fn a_scope_cancelled_before_starting_never_waits() {
        let (fake, _) = Fake::new(true);
        cancel_scope("req_early");
        let mut guide = start(Source::Mode, Some("req_early"), &fake)
            .await
            .expect("已取消的请求也要返回句柄，便于调用方统一收尾");
        let id = guide.id().to_string();
        assert!(!lock().contains_key(&id), "Stop 早于登记时不能再登记");
        assert_eq!(
            wait(&mut guide, &fake, config()).await,
            WaitOutcome::Cancelled
        );
        assert!(!lock().contains_key(&id));
    }

    /// `wait` 正睡在轮询间隔里时从别处取消：下一轮就返回，不等满总超时。
    #[tokio::test]
    async fn cancelling_during_the_poll_sleep_settles_on_the_next_round() {
        let (fake, _) = Fake::new(true);
        let mut guide = start(Source::Connect, Some("req_sleep"), &fake)
            .await
            .expect("应当登记");
        let id = guide.id().to_string();
        let config = WaitConfig {
            poll: Duration::from_millis(30),
            timeout: Duration::from_secs(5),
        };
        let stopper = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            cancel_scope("req_sleep");
        });
        let started = Instant::now();
        assert_eq!(
            wait(&mut guide, &fake, config).await,
            WaitOutcome::Cancelled
        );
        stopper.await.unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "应当在下一次轮询返回，实际 {:?}",
            started.elapsed()
        );
        assert!(!lock().contains_key(&id));
    }

    /// Stop 与「恰好就绪」同一轮到达：取消优先，不为已取消的请求重试。
    #[tokio::test]
    async fn a_stop_that_races_approval_wins() {
        struct ReadyOnSecondCheck {
            calls: AtomicU64,
        }

        #[async_trait]
        impl Readiness for ReadyOnSecondCheck {
            async fn awaiting_approval(&self) -> bool {
                if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    return true;
                }
                // 就绪与 Stop 在同一刻到达。
                cancel_scope("req_race");
                false
            }
        }

        let readiness = ReadyOnSecondCheck {
            calls: AtomicU64::new(0),
        };
        let mut guide = start(Source::Mode, Some("req_race"), &readiness)
            .await
            .expect("应当登记");
        assert_eq!(
            wait(&mut guide, &readiness, config()).await,
            WaitOutcome::Cancelled
        );
    }

    #[tokio::test]
    async fn a_never_approved_helper_times_out() {
        let (fake, _) = Fake::new(true);
        let mut guide = start(Source::Mode, None, &fake).await.expect("应当登记");
        let short = WaitConfig {
            poll: Duration::from_millis(5),
            timeout: Duration::from_millis(30),
        };
        assert_eq!(wait(&mut guide, &fake, short).await, WaitOutcome::Timeout);
    }

    /// 工具 future 被丢弃的其它场景（整轮请求结束等）由 `Guide` 的 Drop 兜底：
    /// 按取消收尾并清理登记。用户点 Stop 不走这里，走 `cancel_scope`
    /// （claurst 不会丢弃执行中的工具 future）。
    #[tokio::test]
    async fn dropping_the_wait_future_settles_as_cancelled() {
        let (fake, _) = Fake::new(true);
        let mut guide = start(Source::Mode, None, &fake).await.expect("应当登记");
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
        let guide = start(Source::Mode, None, &fake).await.expect("应当登记");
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
