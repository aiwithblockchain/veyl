//! 连接状态机：装配 → 交给 helper → 等就绪 → 断开 / 切节点。
//!
//! 就绪判定按技术设计 §3.3：进程仍在 + Clash API `GET /version` 返回 200，
//! 期限内没起来就停掉隧道并判失败（Windows 30 秒、macOS 15 秒，见
//! `READY_TIMEOUT`）。设备是否 UP、路由是否接管只做诊断展示，
//! 不作为就绪门槛——它们比控制口慢，也更容易被系统策略影响。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::assemble;
use crate::error::{AppError, AppResult};
use crate::models::{ConnectMode, Profile};
use crate::proxy::{Prompt, ProxyController};
use crate::proxy_runtime::RuntimeProcess;
use crate::speed::{self, Traffic};
use veyl_tun::backend::TunErrorCode;
use veyl_tun::privilege::{open_login_items, HelperStatus};
use veyl_tun::session::{TunLaunchMeta, TunSession, TunState};

/// 收到 `start` 回复之后、等控制口（Clash API `/version`）应答的探测窗口。
///
/// Windows 用 30 秒而不是 15 秒：这只是回包之后的兜底探测窗口。真正的排队
/// 发生在服务端 `start` 内部（等跨进程 Wintun 适配器锁 + 等内核就绪才回包），
/// 由共享 crate 的 `TUN_REPLY_DEADLINE_START` 管，不占这里的窗口。内核刚起、
/// 控制口还没开始监听时给足余量。macOS 走自己的 XPC helper，没有这条排队
/// 路径，保持 15 秒。
#[cfg(target_os = "windows")]
const READY_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(not(target_os = "windows"))]
const READY_TIMEOUT: Duration = Duration::from_secs(15);
const READY_INTERVAL: Duration = Duration::from_millis(300);
const VERSION_TIMEOUT: Duration = Duration::from_secs(1);
const STOP_DEADLINE: Duration = Duration::from_secs(10);
/// 启动后的对账窗口：起算点是 `ConnectionManager` 的构造（`AppState::new`，
/// setup 早期），不是第一次健康 tick。启动那次接手 / 查询可能正撞上 IPC
/// 抖动，这段时间即使本地显示未连接，也持续向服务端确认（见 `needs_reconcile`）。
const STARTUP_RECONCILE_WINDOW: Duration = Duration::from_secs(60);
/// 失败后的对账窗口（从进入 `Failed` 起算）：断开失败 / 启动失败时内核可能
/// 残留，必须持续确认，直到服务端明确说没在跑。
const FAILED_RECONCILE_WINDOW: Duration = Duration::from_secs(60);
/// 唤醒探活的尝试间隔：第一次立即，其余给网络就绪留时间。
const WAKE_BACKOFF: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(4),
    Duration::from_secs(10),
];

/// system proxy 模式装配完、起进程前需要的信息。
struct PreparedProxy {
    selector: Option<String>,
    scope: assemble::ScopePlan,
    runtime: Value,
    clash_port: u16,
    clash_secret: String,
    mixed_port: u16,
}

fn random_secret() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..32)
        .map(|_| format!("{:x}", rng.gen_range(0..16u8)))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ConnectionState {
    Idle,
    Connecting { config_id: String },
    Connected {
        config_id: String,
        pid: u32,
        /// helper 不知道连接起始时间时不上线，别发一个空串出去。
        #[serde(skip_serializing_if = "String::is_empty")]
        since: String,
        node: Option<String>,
    },
    Disconnecting,
    Failed {
        code: String,
        message: String,
        reason: String,
        hint: String,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionSnapshot {
    #[serde(flatten)]
    pub state: ConnectionState,
    /// 已连接的秒数；未连接为 null。
    pub uptime_seconds: Option<u64>,
    /// 用户选中的节点（未连接时也在）：界面据此高亮，连接时自动应用。
    pub selected_node: Option<String>,
    /// system proxy 模式下本机代理地址；TUN 模式为 null。
    pub proxy_endpoint: Option<String>,
}

/// 已连接的秒数；`since` 是 helper 报的 ISO 起始时刻（接手老连接时用）。
/// 解析不了就不知道，不编一个 0 出来。
fn uptime_from_since(since: &str) -> Option<u64> {
    let started = chrono::DateTime::parse_from_rfc3339(since).ok()?;
    let elapsed = chrono::Utc::now() - started.with_timezone(&chrono::Utc);
    Some(elapsed.num_seconds().max(0) as u64)
}

struct Inner {
    state: ConnectionState,
    /// 当前连接的接管方式；未连接时为空。
    active_mode: Option<ConnectMode>,
    /// 连接时用的 selector tag（`route.final` 指向的 selector）。
    selector: Option<String>,
    /// 本次装配的流量范围选择器；未连接或配置不支持时为空。
    scope: Option<assemble::ScopePlan>,
    /// 用户选过的节点；未连接时只记在内存里（持久化留到下一轮）。
    selected_node: Option<String>,
    /// 代理模式的 mixed 端口（用于界面展示本机代理地址）。
    mixed_port: Option<u16>,
    /// 代理模式的连接起始时刻（TUN 模式用 helper 报的时间）。
    started_at: Option<Instant>,
}

type Observer = Arc<dyn Fn(&ConnectionSnapshot) + Send + Sync>;

/// 连接前确保后台组件不是旧映像。抽成 trait 只为测试能注入一次失败，
/// 生产实现就是 `HelperUpdater`。
trait HelperRefresh: Send + Sync {
    fn ensure_current_for_connect(&self) -> Result<(), (String, &'static str)>;
}

impl HelperRefresh for veyl_tun::helper_update::HelperUpdater {
    fn ensure_current_for_connect(&self) -> Result<(), (String, &'static str)> {
        veyl_tun::helper_update::HelperUpdater::ensure_current_for_connect(self)
    }
}

pub struct ConnectionManager {
    session: Arc<TunSession>,
    http: reqwest::Client,
    /// system proxy 模式的用户级内核进程。
    runtime: Arc<dyn RuntimeProcess>,
    /// 系统代理的备份 / 还原 / 看门狗。
    proxy: Arc<ProxyController>,
    /// helper 构建检查；连接前用它确保后台组件不是旧映像。
    /// 单测里为 `None` 或注入的假实现（测试进程不是 `.app`，真实现只会报
    /// `dev_unbundled`）。
    helper: Option<Arc<dyn HelperRefresh>>,
    /// 构建期注入的随包产物哈希；预检用。
    runtime_sha: String,
    rules_sha: String,
    ready_timeout: Duration,
    ready_interval: Duration,
    /// 唤醒探活的尝试间隔；测试用毫秒级。
    wake_backoff: Vec<Duration>,
    /// 连接探活的第二次尝试间隔；测试用毫秒级。
    connect_probe_retry: Duration,
    inner: Mutex<Inner>,
    /// 连接/断开/切节点串行化，避免两次点击交叉执行。
    op: tokio::sync::Mutex<()>,
    /// 连接进行中请求取消：`wait_ready` 每轮检查，断开不用干等整个就绪期限。
    cancel: std::sync::atomic::AtomicBool,
    /// 应用正在退出。sticky：一旦置位，后续 `connect` 一律拒绝。
    closing: std::sync::atomic::AtomicBool,
    /// 正在进行的 connect 数量：退出时要等它们落地，不能抢先退出把隧道留下。
    inflight: std::sync::atomic::AtomicUsize,
    observer: Mutex<Option<Observer>>,
    /// 连接期间每 2 秒一次的上/下行速率；断开时中止。
    traffic_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    traffic_observer: Mutex<Option<Arc<dyn Fn(Traffic) + Send + Sync>>>,
    /// 进程内连接管理器的启动时刻：健康对账的启动窗口从这里算。
    created_at: Instant,
    /// 最近一次进入 `Failed` 的时刻；失败后的对账窗口从这里算。
    failed_at: Mutex<Option<Instant>>,
}

/// 唤醒探活的结果。`Recovered` 表示已经切到能用的节点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WakeHealth {
    Healthy,
    Recovered { tag: String },
    KernelDown,
    AllNodesDown,
    /// 底层链路没起来：节点探不通证明不了节点有问题，不能据此拆隧道。
    UnderlayDown,
}

impl ConnectionManager {
    pub fn new(
        session: Arc<TunSession>,
        http: reqwest::Client,
        runtime: Arc<dyn RuntimeProcess>,
        proxy: Arc<ProxyController>,
        helper: Arc<veyl_tun::helper_update::HelperUpdater>,
    ) -> Self {
        let (runtime_sha, rules_sha) = veyl_tun::identity::try_identity()
            .map(|identity| {
                (
                    identity.runtime_sha256.to_string(),
                    identity.rules_archive_sha256.to_string(),
                )
            })
            .unwrap_or_default();
        Self {
            session,
            http,
            runtime,
            proxy,
            helper: Some(helper as Arc<dyn HelperRefresh>),
            runtime_sha,
            rules_sha,
            ready_timeout: READY_TIMEOUT,
            ready_interval: READY_INTERVAL,
            wake_backoff: WAKE_BACKOFF.to_vec(),
            connect_probe_retry: Duration::from_millis(1500),
            inner: Mutex::new(Inner {
                state: ConnectionState::Idle,
                active_mode: None,
                selector: None,
                scope: None,
                selected_node: None,
                mixed_port: None,
                started_at: None,
            }),
            op: tokio::sync::Mutex::new(()),
            cancel: std::sync::atomic::AtomicBool::new(false),
            closing: std::sync::atomic::AtomicBool::new(false),
            inflight: std::sync::atomic::AtomicUsize::new(0),
            observer: Mutex::new(None),
            traffic_task: Mutex::new(None),
            traffic_observer: Mutex::new(None),
            created_at: Instant::now(),
            failed_at: Mutex::new(None),
        }
    }

    /// 测试用：跳过构建期哈希（本机构建可能没有随包产物）。
    #[cfg(test)]
    pub fn for_tests(session: Arc<TunSession>, http: reqwest::Client) -> Self {
        Self::for_tests_with(
            session,
            http,
            Arc::new(NoopRuntime),
            Arc::new(ProxyController::with_backend(
                std::path::Path::new("/tmp/veyl-cli-test-proxy"),
                Box::new(NoopProxyBackend),
            )),
        )
    }

    /// 测试用：注入一个「连接前刷新」实现，验证失败路径。
    #[cfg(test)]
    fn for_tests_with_helper(
        session: Arc<TunSession>,
        http: reqwest::Client,
        helper: Arc<dyn HelperRefresh>,
    ) -> Self {
        let mut manager = Self::for_tests(session, http);
        manager.helper = Some(helper);
        manager
    }

    /// 测试用：代理模式相关的协作对象可替换。
    #[cfg(test)]
    pub fn for_tests_with(
        session: Arc<TunSession>,
        http: reqwest::Client,
        runtime: Arc<dyn RuntimeProcess>,
        proxy: Arc<ProxyController>,
    ) -> Self {
        Self {
            session,
            http,
            runtime,
            proxy,
            helper: None,
            runtime_sha: "a".repeat(64),
            rules_sha: "b".repeat(64),
            ready_timeout: Duration::from_millis(400),
            ready_interval: Duration::from_millis(20),
            wake_backoff: vec![
                Duration::ZERO,
                Duration::from_millis(5),
                Duration::from_millis(10),
            ],
            connect_probe_retry: Duration::from_millis(10),
            inner: Mutex::new(Inner {
                state: ConnectionState::Idle,
                active_mode: None,
                selector: None,
                scope: None,
                selected_node: None,
                mixed_port: None,
                started_at: None,
            }),
            op: tokio::sync::Mutex::new(()),
            cancel: std::sync::atomic::AtomicBool::new(false),
            closing: std::sync::atomic::AtomicBool::new(false),
            inflight: std::sync::atomic::AtomicUsize::new(0),
            observer: Mutex::new(None),
            traffic_task: Mutex::new(None),
            traffic_observer: Mutex::new(None),
            created_at: Instant::now(),
            failed_at: Mutex::new(None),
        }
    }

    /// 测试用：摆出「这条配置正连着、走的是 `mode`」的状态，不碰后端。
    ///
    /// 只有模块内够得着 `set_state`，而命令层的「切换接管方式失败要回滚」必须站在
    /// 已连接的位置上才走得到；测试环境起不来真隧道，只能直接摆。
    #[cfg(test)]
    pub(crate) fn force_connected_for_tests(&self, config_id: &str, mode: ConnectMode) {
        self.set_state(ConnectionState::Connected {
            config_id: config_id.to_string(),
            pid: 4242,
            since: String::new(),
            node: None,
        });
        // 隧道当前用的模式：断开按它选路径（真机上就是连接时那一次的模式）。
        self.inner.lock().unwrap().active_mode = Some(mode);
    }

    /// 测试用：装上「这套配置当前的分流计划」，让 `switch_scope` 有得切。
    ///
    /// 真机上它由 `connect` 从装配结果里装（`inner.scope = Some(prepared.scope)`）；
    /// 测试环境起不来真隧道，只能像连接状态一样直接摆。计划里的 `selector` / `direct` /
    /// `proxy` 就是热切时要 PUT 的目标，用 `assemble::scope_plan(配置, 范围)` 造。
    #[cfg(test)]
    pub(crate) fn force_scope_for_tests(&self, scope: crate::assemble::ScopePlan) {
        self.inner.lock().unwrap().scope = Some(scope);
    }

    /// 同步收尾，给退出路径用：Tauri 在 `RunEvent::Exit` 里不会再给异步清理的机会。
    ///
    /// 只做「停隧道 + 还原 DNS」。正在飞的 start 由 `stop_with_deadline` 里的
    /// `cancel_launch` 作废；helper 若仍把那次 start 跑完，presence 租约会在
    /// 宽限期后兜底。
    ///
    /// **不发通知**：这时主线程正在销毁事件循环，任何回调（托盘图标、菜单、
    /// 前端事件）都要跨线程回主线程，能把退出流程整条挂死。
    pub fn disconnect_blocking(&self) {
        self.begin_shutdown();
        self.stop_traffic();
        let proxy_mode = {
            let inner = self.inner.lock().unwrap();
            inner.active_mode == Some(ConnectMode::SystemProxy)
        };
        if proxy_mode || self.runtime.is_alive() {
            // 先还原系统代理，再停内核对退出同样成立。正常退出要等授权完成，
            // 失败时由上层中止退出（除非进程已经走到不可拦截的 Exit）。
            let _ = self.proxy.disable(Prompt::Ask);
            let _ = self.runtime.stop();
        } else {
            let _ = self.session.stop_with_deadline(STOP_DEADLINE);
            let _ = self.session.restore_dns();
            let _ = self.session.flush_dns();
        }
        // 退出路径不发通知：事件回调会跨线程回主线程，能把退出流程挂死。
        {
            let mut inner = self.inner.lock().unwrap();
            inner.state = ConnectionState::Idle;
            inner.active_mode = None;
            inner.selector = None;
            inner.scope = None;
            inner.mixed_port = None;
            inner.started_at = None;
        }
    }

    /// 启动时收尾：上次崩溃留下的系统代理与孤儿内核进程。
    ///
    /// 首次恢复用 `Never`：窗口还没确认可见，不能弹授权框。失败原因由调用方
    /// 判断，值得时再在窗口可见后用 `Ask` 重试一次。
    pub fn recover_proxy_on_startup(&self, prompt: Prompt) -> Result<(), String> {
        let result = self.proxy.recover_on_startup(prompt);
        self.runtime.cleanup_stale();
        result
    }

    /// 只恢复系统代理，不清孤儿内核。
    ///
    /// 退出被中止的兜底路径专用：此时 `runtime.stop()` 还没执行，内核仍活着；
    /// `recover_proxy_on_startup` 里的 `cleanup_stale` 会把活内核杀掉，系统代理
    /// 却还指着本机端口——流量全断，和提示文案「当前连接仍在运行」矛盾。
    /// 冷启动路径继续用带 cleanup 的包装。
    pub fn recover_proxy_only(&self, prompt: Prompt) -> Result<(), String> {
        self.proxy.recover_on_startup(prompt)
    }

    /// 启动恢复重试前确认：没有连接在飞，也没有已经建立的连接。
    pub fn startup_recovery_is_safe(&self) -> bool {
        if self.inflight_connections() > 0 {
            return false;
        }
        matches!(
            self.inner.lock().unwrap().state,
            ConnectionState::Idle | ConnectionState::Failed { .. }
        )
    }

    /// 退出流程开始：启动恢复线程据此尽快收尾，不再等窗口、不再弹授权框。
    pub fn note_proxy_shutdown(&self) {
        self.proxy.note_shutdown();
    }

    /// 退出被中止（应用继续运行）：清掉标记，后台恢复线程重新可用。
    pub fn clear_proxy_shutdown(&self) {
        self.proxy.clear_shutdown();
    }

    pub fn proxy_shutdown_requested(&self) -> bool {
        self.proxy.shutdown_requested()
    }

    /// 退出是否需要先撤系统代理（Proxy 模式，或 Proxy 内核还在跑）。
    pub fn exit_needs_proxy_disable(&self) -> bool {
        let proxy_mode = self.inner.lock().unwrap().active_mode == Some(ConnectMode::SystemProxy);
        proxy_mode || self.runtime.is_alive()
    }

    /// 中止退出：清掉 `begin_shutdown()` 设下的拒连/取消标志，让应用继续可用。
    pub fn abort_shutdown(&self) {
        self.closing
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.cancel
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// 正在进行的连接数。退出流程用它判断「有没有还没落地的 connect」。
    pub fn inflight_connections(&self) -> usize {
        self.inflight.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 特权助手状态：设置页「关于」显示，不触发任何安装动作。
    pub fn helper_status(&self) -> veyl_tun::privilege::HelperStatus {
        self.session.helper_status()
    }

    /// 退出流程开始：拒绝新的连接，并让正在等待就绪的连接尽快收尾。
    pub fn begin_shutdown(&self) {
        self.closing
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.cancel
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn set_observer(&self, observer: Observer) {
        *self.observer.lock().unwrap() = Some(observer);
    }

    /// 连接期间的速率回调（前端 `traffic-changed` 事件用它）。
    pub fn set_traffic_observer(&self, observer: Arc<dyn Fn(Traffic) + Send + Sync>) {
        *self.traffic_observer.lock().unwrap() = Some(observer);
    }

    /// 让会话自己发现的断开也走同一条 `connection-changed` 事件流。
    ///
    /// `TunSession` 只在有人调 `status()` 且发现后端没了时回调（helper 被杀、
    /// sing-box 崩溃、双隧道接管停掉我们的内核）。CLI 过去没装这个观察者，
    /// 状态一直停在「已连接」；事件链路断在这里（评审 2026-12-02 P1-6）。
    pub fn install_session_observer(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.session
            .set_state_observer(Arc::new(move |_from, to, reason| {
                if !matches!(to, TunState::Stopped) {
                    return;
                }
                let Some(this) = weak.upgrade() else {
                    return;
                };
                this.mark_stopped_from_session(reason);
            }));
    }

    /// 会话确认后端已退出：把本地缓存同步为未连接并推给界面。
    ///
    /// 主动断开有自己的 `disconnect → Idle` 路径（会话在 `stopping` 期间不回调），
    /// 这里只处理「外部终止」。
    fn mark_stopped_from_session(&self, reason: &str) {
        // 连接 / 断开流程在跑时由那条路径收尾，不在这里抢写。
        let Ok(_op) = self.op.try_lock() else {
            return;
        };
        let connected = {
            let inner = self.inner.lock().unwrap();
            inner.active_mode == Some(ConnectMode::Tun)
                && matches!(inner.state, ConnectionState::Connected { .. })
        };
        if !connected {
            return;
        }
        // 状态写入持 op，emit 放到放锁之后（托盘 / 菜单回调会同步执行）。
        self.write_idle_state();
        drop(_op);
        self.stop_traffic();
        log::warn!("TUN 后端已退出（{reason}），连接状态回到未连接");
        self.emit();
    }

    /// 以服务端快照为准对账本地状态。
    ///
    /// 连接 / 断开动作的返回值与事件是主路径；这个方法只覆盖主路径覆盖不到的
    /// 分叉：隧道被外部停掉（双隧道接管、helper 被杀）时界面停在「已连接」，
    /// 或启动期 IPC 抖动让本地停在「未连接」而内核其实在跑。
    ///
    /// 阻塞调用：`status()` 缓存过期时会做一次最长 10 秒的特权探测，
    /// 必须在阻塞线程池里跑。`active` 是当前选中的配置（id, 原始 JSON），
    /// 只用于本地是 Idle 时把接手来的隧道记成「哪套配置」。
    pub fn reconcile(&self, active: Option<(String, String)>) {
        if self.closing.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        // 决策段：确认没有连接 / 断开在跑，并记下此刻**完整**状态。探测可能
        // 阻塞 10 秒，**不能持 op 锁**，否则用户点断开要排在探测后面。
        // 写回时必须复核「还是同一条连接」（`inner.state == phase`）：
        // 探测期间用户可能已经重连，旧探测结果不得翻转 / 覆盖新连接。
        let phase = {
            let Ok(_op) = self.op.try_lock() else {
                return;
            };
            let phase = { self.inner.lock().unwrap().state.clone() };
            match phase {
                // 在途启动 / 断开由那条路径自己收尾，这里不碰。
                ConnectionState::Connecting { .. } | ConnectionState::Disconnecting => return,
                other => other,
            }
        };
        match &phase {
            ConnectionState::Connected { .. } => {
                if !self.is_tun_mode() {
                    return;
                }
                match self.session.status() {
                    TunState::Running { pid: live } => {
                        // 服务端确认在跑：把 pid / since 同步回缓存（接手场景）。
                        // 先取值再拿 op：会话查询尽量不占用户命令的锁。
                        let session_since = self.session.connected_since();
                        // 探针期间可能已有新连接，写回前重新拿 op 并核对身份。
                        let Ok(_op) = self.op.try_lock() else {
                            return;
                        };
                        let mut inner = self.inner.lock().unwrap();
                        if inner.state != phase {
                            return;
                        }
                        if let ConnectionState::Connected { pid, since, .. } = &mut inner.state {
                            *pid = live;
                            if since.is_empty() {
                                *since = session_since.unwrap_or_default();
                            }
                        }
                    }
                    TunState::Stopped => {
                        let Ok(_op) = self.op.try_lock() else {
                            return;
                        };
                        // 探针期间用户可能已重连：只翻「还是探测时那条」连接。
                        let still_ours = {
                            let inner = self.inner.lock().unwrap();
                            inner.state == phase && inner.active_mode == Some(ConnectMode::Tun)
                        };
                        if !still_ours {
                            return;
                        }
                        // 状态写入持 op，emit 放到放锁之后。
                        self.write_idle_state();
                        drop(_op);
                        self.stop_traffic();
                        log::warn!("后台隧道已被外部停止，连接状态回到未连接");
                        self.emit();
                    }
                }
            }
            ConnectionState::Idle | ConnectionState::Failed { .. } => {
                if self.session.is_launching() {
                    return;
                }
                // 只有服务端明确确认「在跑」才接手；问不到时保持未连接，下一轮再试。
                if let TunState::Running { pid } = self.session.status() {
                    self.adopt_running(pid, active, &phase);
                }
            }
            _ => {}
        }
    }

    /// 健康循环用：本地认为连着、失败后 60 秒内，或还在启动窗口内
    /// （启动那次可能正撞上 IPC 抖动），才值得去问服务端；其余时候保持常态零开销。
    pub fn needs_reconcile(&self) -> bool {
        let active_or_starting = {
            let inner = self.inner.lock().unwrap();
            matches!(
                inner.state,
                ConnectionState::Connected { .. } | ConnectionState::Connecting { .. }
            )
        };
        let failed_recently = self
            .failed_at
            .lock()
            .unwrap()
            .map(|at| at.elapsed() < FAILED_RECONCILE_WINDOW)
            .unwrap_or(false);
        active_or_starting
            || failed_recently
            || self.created_at.elapsed() < STARTUP_RECONCILE_WINDOW
    }

    fn is_tun_mode(&self) -> bool {
        self.inner.lock().unwrap().active_mode == Some(ConnectMode::Tun)
    }

    /// 服务端确认隧道在跑、本地却没有连接：把状态补成已连接（外部残留 /
    /// 启动接手时 IPC 抖动漏掉的连接）。
    ///
    /// `phase` 是探测开始前的状态：探测期间若已有新的连接 / 失败推进了状态，
    /// 这次结果作废，不能拿旧探测覆盖新状态。
    fn adopt_running(&self, pid: u32, active: Option<(String, String)>, phase: &ConnectionState) {
        // 先取值再拿 op：会话查询尽量不占用户命令的锁。
        let since = self.session.connected_since().unwrap_or_default();
        let (config_id, selector, scope) = match active {
            Some((id, raw)) => {
                let parsed = assemble::parse(&raw).ok();
                let selector = parsed.as_ref().and_then(selector_of);
                let scope = parsed
                    .as_ref()
                    .map(|config| assemble::scope_plan(config, crate::models::TrafficScope::Smart))
                    .filter(|plan| plan.supported());
                (id, selector, scope)
            }
            None => (String::new(), None, None),
        };
        // 探针期间用户可能发起了连接 / 断开：不抢写。
        let Ok(_op) = self.op.try_lock() else {
            return;
        };
        {
            let mut inner = self.inner.lock().unwrap();
            // 状态已被别的路径推进：本次探测结果作废。
            if inner.state != *phase {
                return;
            }
            inner.active_mode = Some(ConnectMode::Tun);
            inner.selector = selector;
            inner.scope = scope;
            inner.state = ConnectionState::Connected {
                config_id,
                pid,
                since,
                node: None,
            };
            *self.failed_at.lock().unwrap() = None;
        }
        // 状态写入持 op，emit 放到放锁之后（托盘 / 菜单回调会同步执行）。
        drop(_op);
        log::info!("对账：服务端确认隧道在跑，接手已连接状态 pid={pid}");
        self.emit();
    }

    fn start_traffic(&self, addr: &str, secret: &str) {
        self.stop_traffic();
        let http = self.http.clone();
        let observer = self.traffic_observer.lock().unwrap().clone();
        let addr = addr.to_string();
        let secret = secret.to_string();
        let task = tokio::spawn(async move {
            let mut previous: Option<(u64, u64, Instant)> = None;
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let Some((up_total, down_total)) =
                    speed::connections(&http, &addr, &secret).await
                else {
                    continue;
                };
                let now = Instant::now();
                let (up, down) = previous
                    .map(|(prev_up, prev_down, prev_at)| {
                        let secs = now.duration_since(prev_at).as_secs_f64().max(0.05);
                        (
                            ((up_total.saturating_sub(prev_up)) as f64 / secs).round() as u64,
                            ((down_total.saturating_sub(prev_down)) as f64 / secs).round() as u64,
                        )
                    })
                    .unwrap_or((0, 0));
                previous = Some((up_total, down_total, now));
                if let Some(observer) = &observer {
                    observer(Traffic {
                        up,
                        down,
                        up_total,
                        down_total,
                    });
                }
            }
        });
        *self.traffic_task.lock().unwrap() = Some(task);
    }

    fn stop_traffic(&self) {
        if let Some(task) = self.traffic_task.lock().unwrap().take() {
            task.abort();
        }
    }

    pub fn snapshot(&self) -> ConnectionSnapshot {
        // 锁内只复制，解锁后再算 uptime：TUN 接手（started_at 为空）时旧实现
        // 会在这里问会话、最多卡 10 秒的后端 IPC，把所有状态迁移堵在锁外
        // （评审 2026-12-02 B15）。
        let (state, selected_node, mixed_port, started_at) = {
            let inner = self.inner.lock().unwrap();
            (
                inner.state.clone(),
                inner.selected_node.clone(),
                inner.mixed_port,
                inner.started_at,
            )
        };
        let uptime_seconds = match &state {
            ConnectionState::Connected { since, .. } => started_at
                .map(|at| at.elapsed().as_secs())
                .or_else(|| uptime_from_since(since)),
            _ => None,
        };
        ConnectionSnapshot {
            state,
            uptime_seconds,
            selected_node,
            proxy_endpoint: mixed_port.map(|port| format!("127.0.0.1:{port}")),
        }
    }

    /// 模式切换取代上一次失败：没有连接可断时把陈旧的 `Failed` 清回 `Idle`。
    ///
    /// 失败属于上一次尝试；留着会让「未连接时切到 Proxy」看起来还是刚才那次
    /// 失败，前端还会把它当成这次切换的结果。
    pub fn clear_failed(&self) {
        if matches!(self.snapshot().state, ConnectionState::Failed { .. }) {
            self.set_idle();
        }
    }

    fn set_state(&self, state: ConnectionState) {
        let failed = matches!(state, ConnectionState::Failed { .. });
        {
            let mut inner = self.inner.lock().unwrap();
            inner.state = state;
        }
        *self.failed_at.lock().unwrap() = failed.then(Instant::now);
        self.emit();
    }

    /// 回到未连接，并清掉这次连接的模式 / 选择器。
    fn set_idle(&self) {
        self.stop_traffic();
        self.write_idle_state();
        self.emit();
    }

    /// 只改内存状态（调用方负责 `emit`）。
    ///
    /// 给「写状态时持 op、发事件前先放锁」的路径用：`emit` 回调会同步做
    /// 托盘 / 菜单更新，不能让用户命令一直等在这把锁上。
    fn write_idle_state(&self) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.state = ConnectionState::Idle;
            inner.active_mode = None;
            inner.selector = None;
            inner.scope = None;
            inner.mixed_port = None;
            inner.started_at = None;
        }
        *self.failed_at.lock().unwrap() = None;
    }

    /// 当前运行时的控制口：TUN 走 helper，代理模式走用户级内核。
    pub(crate) fn clash_api(&self) -> Option<veyl_tun::backend::ClashApi> {
        let proxy_mode = {
            let inner = self.inner.lock().unwrap();
            inner.active_mode == Some(ConnectMode::SystemProxy)
        };
        if proxy_mode {
            self.runtime
                .clash_api()
                .map(|(addr, secret)| veyl_tun::backend::ClashApi { addr, secret })
        } else {
            self.session.clash_api()
        }
    }

    fn fail_with(
        &self,
        what: &str,
        code: &str,
        message: impl Into<String>,
        reason: impl Into<String>,
        hint: impl Into<String>,
    ) -> AppError {
        self.stop_traffic();
        let error = AppError::new(code_static(code), message)
            .with_reason(reason)
            .with_hint(hint);
        // 只记错误码：文案可能带内核输出的节点地址，日志里不留（§8 FR-11）。
        log::warn!("{what}失败 code={}", error.code);
        self.set_state(ConnectionState::Failed {
            code: error.code.to_string(),
            message: error.message.clone(),
            reason: error.reason.clone(),
            hint: error.hint.clone(),
        });
        error
    }

    /// `ensure_current_for_connect` 的失败映射：`message` 是 helper_update 给的
    /// 人话，`reason` 是它的稳定原因码。换新失败不是网络问题，不提示换节点。
    fn refresh_failure(&self, message: String, reason: &'static str) -> AppError {
        let (code, why, hint) = refresh_failure_parts(reason);
        // 进程内只请求一次管理员授权；取消后再点连接不会再弹，不能沿用
        // helper_update 那句「可以再试一次」，否则用户会反复重连。
        let message = if reason == "helper_admin_cancelled" {
            "这次没有授权换新后台组件。".to_string()
        } else {
            message
        };
        self.fail_with("连接", code, message, why, hint)
    }

    /// 打开系统代理失败：按原因码给界面码与下一步。
    ///
    /// helper 换新失败沿用 TUN 路径同一套映射（`refresh_failure_parts`）；
    /// 非管理员、TUN 运行中、组件过旧各有自己的码与下一步，不能一律说成
    /// 「设置系统代理失败」再让人重试——重试解决不了它们。
    fn proxy_set_failure(&self, failure: crate::proxy::ProxyFailure) -> AppError {
        let (code, message, why, hint) = proxy_enable_failure_parts(failure);
        self.fail_with("连接", code, message, why, hint)
    }

    fn emit(&self) {
        let snapshot = self.snapshot();
        let observer = self.observer.lock().unwrap().clone();
        if let Some(observer) = observer {
            observer(&snapshot);
        }
    }

    /// 启动时接手已在运行的隧道（上次 App 没拆干净、或崩溃残留）。
    ///
    /// helper 只记 pid / Clash / since，不记是哪套配置，所以 `config_id` 留空；
    /// 但控制口就在手边，可以问出当前 selector 和它指向的节点，界面据此显示
    /// 「已连接 · <节点>」，节点切换也才用得上。
    pub async fn adopt_existing(
        &self,
        active: Option<(String, String)>,
    ) -> Option<ConnectionSnapshot> {
        if !matches!(self.inner.lock().unwrap().state, ConnectionState::Idle) {
            return None;
        }

        let session = self.session.clone();
        let probed = tauri::async_runtime::spawn_blocking(move || session.status()).await;
        let TunState::Running { pid } = probed.ok()? else {
            return None;
        };
        let since = self.session.connected_since().unwrap_or_default();

        // 接手的隧道不属于「这次点击」，但界面正在看那套配置：把 id 与
        // 流量范围计划一并记下，切换模式/范围才有对象可操作。
        let (config_id, selector, scope) = match active {
            Some((id, raw)) => {
                let parsed = assemble::parse(&raw).ok();
                let selector = parsed.as_ref().and_then(selector_of);
                let scope = parsed
                    .as_ref()
                    .map(|config| assemble::scope_plan(config, crate::models::TrafficScope::Smart))
                    .filter(|plan| plan.supported());
                (id, selector, scope)
            }
            None => (String::new(), None, None),
        };

        {
            let mut inner = self.inner.lock().unwrap();
            // 探测期间可能有别的命令把状态推进了，别覆盖。
            if !matches!(inner.state, ConnectionState::Idle) {
                return None;
            }
            inner.active_mode = Some(ConnectMode::Tun);
            inner.selector = selector;
            inner.scope = scope;
            inner.state = ConnectionState::Connected {
                config_id,
                pid,
                since,
                node: None,
            };
        }
        self.emit();

        // 尽力问出「当前是哪个节点组、指向哪个节点」；问不到也保持已连接。
        if let Some(api) = self.session.clash_api() {
            let known = self.inner.lock().unwrap().selector.clone();
            // 已知节点组就直接问它：注入的流量范围选择器也是 Selector，
            // 扫全表在多选择器配置里可能挑错组（节点切换会打到范围上）。
            let found = match known {
                Some(tag) => clash_get_selector(&self.http, &api.addr, &api.secret, &tag)
                    .await
                    .ok()
                    .flatten()
                    .map(|node| (tag, Some(node))),
                None => running_selector(&self.http, &api.addr, &api.secret).await,
            };
            if let Some((selector, node)) = found {
                {
                    let mut inner = self.inner.lock().unwrap();
                    inner.selector = Some(selector);
                    inner.selected_node = node.clone();
                    if let ConnectionState::Connected { node: current, .. } = &mut inner.state {
                        *current = node;
                    }
                }
                self.emit();
            }
        }

        Some(self.snapshot())
    }

    /// 记住用户选的节点（未连接时只改内存）。
    pub fn select_node(&self, tag: &str) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.selected_node = Some(tag.to_string());
        }
        self.emit();
    }

    /// 恢复/清空界面选中的节点（未连接时由命令层按配置里记住的节点调用）。
    /// 值没变化时不发事件，避免打开一次详情页就广播一次连接快照。
    pub fn set_selected_node(&self, tag: Option<String>) {
        let changed = {
            let mut inner = self.inner.lock().unwrap();
            if inner.selected_node == tag {
                false
            } else {
                inner.selected_node = tag;
                true
            }
        };
        if changed {
            self.emit();
        }
    }

    pub fn selected_node(&self) -> Option<String> {
        self.inner.lock().unwrap().selected_node.clone()
    }

    // -----------------------------------------------------------------------
    // 连接
    // -----------------------------------------------------------------------

    pub async fn connect(&self, profile: &Profile, raw: &str) -> AppResult<ConnectionSnapshot> {
        struct InflightGuard<'a>(&'a std::sync::atomic::AtomicUsize);
        impl Drop for InflightGuard<'_> {
            fn drop(&mut self) {
                self.0
                    .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        self.inflight
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let _inflight = InflightGuard(&self.inflight);

        let _guard = self.op.lock().await;
        if self.closing.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(AppError::new("SHUTTING_DOWN", "应用正在退出，不能再发起连接")
                .with_hint("重新打开应用即可。"));
        }
        self.cancel
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let started_at = Instant::now();
        log::info!("开始连接 profile={}", profile.id);

        let current = { self.inner.lock().unwrap().state.clone() };
        match current {
            ConnectionState::Connecting { .. } | ConnectionState::Disconnecting => {
                return Err(AppError::new("BUSY", "上一次连接还没结束")
                    .with_hint("等它完成，或者先断开。"));
            }
            ConnectionState::Connected { config_id, .. } if config_id == profile.id => {
                return Ok(self.snapshot());
            }
            ConnectionState::Connected { .. } => {
                self.disconnect_locked().await?;
            }
            _ => {}
        }

        // 接管方式决定走哪条运行时：TUN 交给 helper，Proxy 以当前用户跑内核。
        match profile.connect_mode {
            ConnectMode::Tun => self.connect_tun(profile, raw, started_at).await,
            ConnectMode::SystemProxy => self.connect_proxy(profile, raw, started_at).await,
        }
    }

    async fn connect_tun(
        &self,
        profile: &Profile,
        raw: &str,
        started_at: Instant,
    ) -> AppResult<ConnectionSnapshot> {
        // 先做本地装配与配置预检：坏配置不碰 helper，也不进入授权流程。
        let prepared = (|| -> AppResult<(String, Option<String>, assemble::ScopePlan)> {
            let config = assemble::parse(raw)?;
            let assembled = assemble::assemble(
                &config,
                &assemble::ConnectParams {
                    clash_port: 0,
                    clash_secret: String::new(),
                    mode: ConnectMode::Tun,
                    scope: profile.traffic_scope,
                    mixed_port: None,
                },
            )?;
            let scope = assembled.scope.clone();
            let helper_config = assemble::sanitize_for_helper(assembled)?;
            self.preflight(&helper_config)?;
            let selector = selector_of(&config);
            let text = serde_json::to_string(&helper_config)
                .map_err(|error| AppError::internal(format!("序列化配置失败：{error}")))?;
            Ok((text, selector, scope))
        })();

        let (config_json, selector, scope) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                self.fail_with(
                    "连接",
                    error.code,
                    error.message.clone(),
                    error.reason.clone(),
                    error.hint.clone(),
                );
                return Err(error);
            }
        };

        // 授权前置：系统没允许后台助手就不进入 start，也不把界面切成「连接中」。
        // `ensure_available` 的顺序是 status → 必要时 register → 待批准时打开登录项
        // 并返回 tun_denied；只有 Enabled 才继续。Enabled 时它还会做一次 3 秒
        // XPC 预检，注册与 launchd 不一致就先修复一次。
        {
            let session = self.session.clone();
            let ready =
                tauri::async_runtime::spawn_blocking(move || session.backend().ensure_available())
                    .await
                    .map_err(|error| AppError::internal(format!("授权检查线程异常：{error}")))?;
            match ready {
                // 只有系统明确放行（Enabled）才继续。
                Ok(status) if status.is_ready() => {}
                Ok(status) => {
                    let awaiting = status == HelperStatus::RequiresApproval;
                    let (code, message, reason, error_code) = if awaiting {
                        // 竞态下 `ensure_available` 可能只回了状态而没打开设置，
                        // 这里补一次；其余未就绪状态没有可让用户操作的动作。
                        open_login_items();
                        (
                            "TUN_DENIED",
                            approval_message(),
                            "后台助手还没有被系统允许。",
                            TunErrorCode::TunDenied,
                        )
                    } else {
                        (
                            "HELPER_MISSING",
                            "后台助手还没有就绪，请重试；仍然不行就重新安装应用。".to_string(),
                            "后台助手还没有就绪。",
                            TunErrorCode::HelperMissing,
                        )
                    };
                    return Err(self.fail_with(
                        "连接",
                        code,
                        message,
                        reason,
                        hint_for(error_code),
                    ));
                }
                Err(error) => {
                    // detail 只进日志；reason 给人看，不把结构化诊断甩到界面。
                    if let Some(detail) = &error.detail {
                        log::warn!("TUN 授权前置诊断：{detail}");
                    }
                    let (code, message) = match error.code {
                        TunErrorCode::TunDenied => {
                            // 与上面 `Ok(RequiresApproval)` 分支同一行为：待批准
                            // 时把系统设置带到前台。这条路径来自注册抛错后重读
                            // 到待批准，之前漏了打开设置，用户只能自己找过去。
                            open_login_items();
                            ("TUN_DENIED", approval_message())
                        }
                        other => (tun_code(other), error.message.clone()),
                    };
                    return Err(self.fail_with(
                        "连接",
                        code,
                        message,
                        user_reason(error.code),
                        hint_for(error.code),
                    ));
                }
            }
        }

        // 连接前再确认一次后台组件不是旧映像：后台线程遇到旧 helper（不支持
        // restart）只会标记「需要管理员授权」，不会自己弹框；这里给用户一次
        // 授权换新的机会，换不了就让本次连接失败，避免用旧 helper 接管流量。
        if let Some(helper) = self.helper.clone() {
            let refreshed =
                tauri::async_runtime::spawn_blocking(move || helper.ensure_current_for_connect())
                    .await
                    .map_err(|error| AppError::internal(format!("检查后台组件线程异常：{error}")))?;
            if let Err((message, reason)) = refreshed {
                return Err(self.refresh_failure(message, reason));
            }
        }

        {
            let mut inner = self.inner.lock().unwrap();
            inner.active_mode = Some(ConnectMode::Tun);
            inner.selector = selector;
            inner.scope = Some(scope);
            inner.state = ConnectionState::Connecting {
                config_id: profile.id.clone(),
            };
        }
        self.emit();

        let meta = TunLaunchMeta {
            config_id: profile.id.clone(),
            config_name: Some(profile.name.clone()),
            node_id: None,
            node_name: self.selected_node(),
            applied_route_revision: None,
            route_region: None,
        };

        let session = self.session.clone();
        let config_for_start = config_json.clone();
        let id_for_start = profile.id.clone();
        let started = tauri::async_runtime::spawn_blocking(move || {
            let slot = session.begin_launch(&id_for_start);
            session.launch_registered(&slot, &config_for_start, &meta)
        })
        .await
        .map_err(|error| AppError::internal(format!("启动线程异常：{error}")))?;

        let reply = match started {
            Ok(reply) => reply,
            Err(error) => {
                // detail 是结构化诊断（local_code / launchd_state 等），只进日志，
                // 不当作给人看的 reason——界面会把 reason 原样显示出来。
                if let Some(detail) = &error.detail {
                    log::warn!("TUN start 诊断：{detail}");
                }
                return Err(self.fail_with(
                    "连接",
                    tun_code(error.code),
                    error.message.clone(),
                    user_reason(error.code),
                    hint_for(error.code),
                ));
            }
        };

        if let Err(error) = self
            .wait_ready(&reply.clash_addr, &reply.clash_secret)
            .await
        {
            let session = self.session.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || {
                let _ = session.stop_with_deadline(STOP_DEADLINE);
                let _ = session.restore_dns();
            })
            .await;
            // 用户主动取消不是失败：停干净后回到未连接，别再弹错误。
            if error.code == "CANCELED" {
                self.set_idle();
                return Ok(self.snapshot());
            }
            return Err(self.fail_with(
                "连接",
                error.code,
                error.message.clone(),
                error.reason.clone(),
                error.hint.clone(),
            ));
        }

        // 连接成功后应用用户记住的节点；失败不阻断连接，用户可以再点一次。
        let chosen = self.selected_node();
        if let Some(node) = &chosen {
            let _ = self
                .switch_live(&reply.clash_addr, &reply.clash_secret, node)
                .await;
        }

        // 控制口是「现在连的是哪个节点」的唯一真源：用户没点过任何节点时
        // 也得问出来，否则界面和托盘只能说「已连接」，说不出节点名。
        let node = self
            .read_live_node(&reply.clash_addr, &reply.clash_secret)
            .await
            .or(chosen);

        {
            let mut inner = self.inner.lock().unwrap();
            inner.selected_node = node.clone();
            inner.state = ConnectionState::Connected {
                config_id: profile.id.clone(),
                pid: reply.pid,
                since: self.session.connected_since().unwrap_or_default(),
                node,
            };
        }
        let allowed = config_node_tags(raw);
        if let Err(error) = self
            .verify_connected_node(&reply.clash_addr, &reply.clash_secret, &allowed)
            .await
        {
            if let Err(cleanup) = self.disconnect_locked().await {
                return Err(cleanup);
            }
            return Err(self.fail_with(
                "连接",
                error.code,
                error.message.clone(),
                error.reason.clone(),
                error.hint.clone(),
            ));
        }
        log::info!(
            "已连接 profile={} mode=tun pid={} 耗时={}ms",
            profile.id,
            reply.pid,
            started_at.elapsed().as_millis()
        );
        self.start_traffic(&reply.clash_addr, &reply.clash_secret);
        self.emit();
        Ok(self.snapshot())
    }

    /// system proxy 模式：自己起内核、自己设系统代理；失败要把两样都收干净。
    async fn connect_proxy(
        &self,
        profile: &Profile,
        raw: &str,
        started_at: Instant,
    ) -> AppResult<ConnectionSnapshot> {
        // 配置坏了根本用不到授权框：先 parse，再碰系统代理，否则坏配置会先
        // 弹一次管理员授权、再报配置错。
        let config = match assemble::parse(raw) {
            Ok(config) => config,
            Err(error) => {
                self.fail_with(
                    "连接",
                    error.code,
                    error.message.clone(),
                    error.reason.clone(),
                    error.hint.clone(),
                );
                return Err(error);
            }
        };
        // 先收尾上一次的残留：没有租约、但系统代理还指着我们端口的情况也
        // 在这里清，否则下面的冲突检查会把它误判成「另一个客户端」。
        // 清不掉就不要再往下走——`enable` 里还会再尝试一次恢复，那会在
        // 刚取消授权后立刻弹第二次授权框。提权等待最长 120 秒，放到阻塞
        // 线程，别占 tokio worker。
        let proxy = self.proxy.clone();
        let recovered = tauri::async_runtime::spawn_blocking(move || {
            proxy.recover_on_startup(Prompt::Ask)
        })
        .await
        .unwrap_or_else(|error| Err(format!("清理系统代理线程异常：{error}")));
        if let Err(error) = recovered {
            let (message, hint) = match crate::proxy::admin_outcome(&error) {
                Some("cancelled") => (
                    "这次没有完成管理员授权，网络设置没有恢复。".to_string(),
                    "重新连接会再次请求授权。",
                ),
                Some("timeout") => (
                    "等待管理员授权超时，网络设置没有恢复。".to_string(),
                    "重新连接会再次请求授权。",
                ),
                _ => (
                    format!("没能清理上一次的系统代理：{error}"),
                    "如果另一个实例或进程正占用系统代理，先关掉它再试。",
                ),
            };
            // 走 `fail_with`，与其它连接失败一样把状态折叠成 Failed 快照；
            // 直接返回 Err 会让界面停在 Idle，错误条也没了宿主。
            return Err(self.fail_with("连接", "PROXY_RESTORE_FAILED", message, "", hint));
        }
        let prepared = (|| -> AppResult<PreparedProxy> {
            if let Some(owner) = self.proxy.conflicting_owner() {
                return Err(AppError::new(
                    "PROXY_CONFLICT",
                    format!("系统代理已被本机另一个代理占用（{owner}）"),
                )
                .with_hint("先关掉那个代理，或改用 Tun 模式。"));
            }
            let mixed_port = crate::proxy_ports::mixed_port().ok_or_else(|| {
                AppError::new("PORT_UNAVAILABLE", "17890–17899 端口段都被占用了")
                    .with_hint("关掉占用端口的程序后重试。")
            })?;
            let clash_port = crate::proxy_ports::clash_port().ok_or_else(|| {
                AppError::new("PORT_UNAVAILABLE", "找不到可用的控制端口")
                    .with_hint("稍后重试。")
            })?;
            let clash_secret = random_secret();
            let assembled = assemble::assemble(
                &config,
                &assemble::ConnectParams {
                    clash_port,
                    clash_secret: clash_secret.clone(),
                    mode: ConnectMode::SystemProxy,
                    scope: profile.traffic_scope,
                    mixed_port: Some(mixed_port),
                },
            )?;
            self.preflight_proxy(&assembled.runtime)?;
            Ok(PreparedProxy {
                selector: selector_of(&config),
                scope: assembled.scope,
                runtime: assembled.runtime,
                clash_port,
                clash_secret,
                mixed_port,
            })
        })();

        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                self.fail_with(
                    "连接",
                    error.code,
                    error.message.clone(),
                    error.reason.clone(),
                    error.hint.clone(),
                );
                return Err(error);
            }
        };

        {
            let mut inner = self.inner.lock().unwrap();
            inner.active_mode = Some(ConnectMode::SystemProxy);
            inner.selector = prepared.selector.clone();
            inner.scope = Some(prepared.scope.clone());
            inner.mixed_port = Some(prepared.mixed_port);
            inner.state = ConnectionState::Connecting {
                config_id: profile.id.clone(),
            };
        }
        self.emit();

        let runtime = self.runtime.clone();
        let id_for_start = profile.id.clone();
        let config_for_start = prepared.runtime.clone();
        let clash_port = prepared.clash_port;
        let clash_secret = prepared.clash_secret.clone();
        let mixed_port = prepared.mixed_port;
        let started = tauri::async_runtime::spawn_blocking(move || {
            runtime.start(
                &id_for_start,
                &config_for_start,
                clash_port,
                &clash_secret,
                mixed_port,
            )
        })
        .await
        .map_err(|error| AppError::internal(format!("启动线程异常：{error}")))?;

        let started = match started {
            Ok(started) => started,
            Err(error) => {
                return Err(self.fail_with(
                    "连接",
                    "PROXY_START_FAILED",
                    format!("代理内核启动失败：{error}"),
                    "",
                    "重试一次；反复出现就改用 Tun 模式。",
                ));
            }
        };

        let runtime = self.runtime.clone();
        if let Err(error) = self
            .wait_ready_with(&started.clash_addr, &started.clash_secret, move || {
                runtime.is_alive()
            })
            .await
        {
            let runtime = self.runtime.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || runtime.stop()).await;
            if error.code == "CANCELED" {
                self.set_idle();
                return Ok(self.snapshot());
            }
            return Err(self.fail_with(
                "连接",
                error.code,
                error.message.clone(),
                error.reason.clone(),
                error.hint.clone(),
            ));
        }

        // 内核就绪之后再改系统代理：改早了会把流量指到还没起来的端口。
        let proxy = self.proxy.clone();
        let enable = tauri::async_runtime::spawn_blocking(move || proxy.enable(started.mixed_port, Prompt::Ask))
            .await
            .map_err(|error| AppError::internal(format!("设置系统代理线程异常：{error}")))?;
        if let Err(failure) = enable {
            let runtime = self.runtime.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || runtime.stop()).await;
            return Err(self.proxy_set_failure(failure));
        }

        let chosen = self.selected_node();
        if let Some(node) = &chosen {
            let _ = self
                .switch_live(&started.clash_addr, &started.clash_secret, node)
                .await;
        }
        let node = self
            .read_live_node(&started.clash_addr, &started.clash_secret)
            .await
            .or(chosen);

        {
            let mut inner = self.inner.lock().unwrap();
            inner.selected_node = node.clone();
            inner.started_at = Some(Instant::now());
            inner.state = ConnectionState::Connected {
                config_id: profile.id.clone(),
                pid: started.pid,
                since: String::new(),
                node,
            };
        }
        let allowed = config_node_tags(raw);
        if let Err(error) = self
            .verify_connected_node(&started.clash_addr, &started.clash_secret, &allowed)
            .await
        {
            if let Err(cleanup) = self.disconnect_proxy_locked().await {
                return Err(cleanup);
            }
            return Err(self.fail_with(
                "连接",
                error.code,
                error.message.clone(),
                error.reason.clone(),
                error.hint.clone(),
            ));
        }
        log::info!(
            "已连接 profile={} mode=system_proxy pid={} 耗时={}ms",
            profile.id,
            started.pid,
            started_at.elapsed().as_millis()
        );
        self.start_traffic(&started.clash_addr, &started.clash_secret);
        self.emit();
        Ok(self.snapshot())
    }

    async fn wait_ready_with(
        &self,
        addr: &str,
        secret: &str,
        alive: impl Fn() -> bool,
    ) -> AppResult<()> {
        let deadline = Instant::now() + self.ready_timeout;
        loop {
            if self.cancel.load(std::sync::atomic::Ordering::SeqCst)
                || self.closing.load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err(AppError::new("CANCELED", "连接已取消")
                    .with_hint("再点一次「连接」即可重连。"));
            }
            if !alive() {
                return Err(AppError::new("TUN_EXITED", "内核进程启动后又退出了")
                    .with_hint("重试连接；反复出现就换个节点再试。"));
            }
            if clash_version(&self.http, addr, secret).await {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(AppError::new(
                    "READY_TIMEOUT",
                    format!(
                        "内核起来了，但控制口 {} 秒内没有响应",
                        self.ready_timeout.as_secs()
                    ),
                )
                .with_hint("重试一次；仍然不行就换一个节点再试。"));
            }
            tokio::time::sleep(self.ready_interval).await;
        }
    }

    async fn wait_ready(&self, addr: &str, secret: &str) -> AppResult<()> {
        let deadline = Instant::now() + self.ready_timeout;
        loop {
            if self.cancel.load(std::sync::atomic::Ordering::SeqCst)
                || self.closing.load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err(AppError::new("CANCELED", "连接已取消")
                    .with_hint("再点一次「连接」即可重连。"));
            }
            if !matches!(self.session.status(), TunState::Running { .. }) {
                return Err(AppError::new("TUN_EXITED", "隧道进程启动后又退出了")
                    .with_hint("重试连接；反复出现就换个节点再试。"));
            }
            if clash_version(&self.http, addr, secret).await {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(AppError::new(
                    "READY_TIMEOUT",
                    format!(
                        "隧道起来了，但控制口 {} 秒内没有响应",
                        self.ready_timeout.as_secs()
                    ),
                )
                .with_hint("重试一次；仍然不行就换一个节点再试。"));
            }
            tokio::time::sleep(self.ready_interval).await;
        }
    }

    // -----------------------------------------------------------------------
    // 断开
    // -----------------------------------------------------------------------

    pub async fn disconnect(&self) -> AppResult<ConnectionSnapshot> {
        // 先请求取消：连接若还在等就绪，会在下一轮（≤300ms）退出，不用干等整个期限。
        self.cancel
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _guard = self.op.lock().await;
        self.disconnect_locked().await?;
        Ok(self.snapshot())
    }

    async fn disconnect_locked(&self) -> AppResult<()> {
        let was_idle = {
            let mut inner = self.inner.lock().unwrap();
            if matches!(inner.state, ConnectionState::Idle) {
                true
            } else {
                inner.state = ConnectionState::Disconnecting;
                false
            }
        };
        if !was_idle {
            self.emit();
        }

        // system proxy 模式：先还原系统代理，再停内核。还原失败就保持现状，
        // 否则流量会指向一个已经关掉的端口。
        let proxy_mode = {
            let inner = self.inner.lock().unwrap();
            inner.active_mode == Some(ConnectMode::SystemProxy)
        };
        if proxy_mode || self.runtime.is_alive() {
            return self.disconnect_proxy_locked().await;
        }

        // 本地状态是 Idle 也可能后端还在跑：刚点连接、状态还没推到 Connecting，
        // 或者隧道是接手来的。这里必须问一次后端，不能凭本地状态就收工。
        let session = self.session.clone();
        let running = tauri::async_runtime::spawn_blocking(move || {
            matches!(session.status(), TunState::Running { .. })
        })
        .await
        .unwrap_or(false);

        if was_idle && !running {
            self.set_idle();
            return Ok(());
        }
        if was_idle {
            self.set_state(ConnectionState::Disconnecting);
        }

        let session = self.session.clone();
        let stopped =
            tauri::async_runtime::spawn_blocking(move || session.stop_with_deadline(STOP_DEADLINE))
                .await
                .map_err(|error| AppError::internal(format!("停止线程异常：{error}")))?;

        if let Err(error) = stopped {
            return Err(self.fail_with(
                "断开",
                tun_code(error.code),
                error.message,
                "",
                "先重试断开；仍然失败就用「重置网络」清掉残留。",
            ));
        }

        // DNS 还原与缓存刷新是幂等的；失败不改变「已断开」的结论。
        let session = self.session.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = session.restore_dns();
            let _ = session.flush_dns();
        })
        .await;

        self.set_idle();
        log::info!("已断开");
        Ok(())
    }

    async fn disconnect_proxy_locked(&self) -> AppResult<()> {
        let proxy = self.proxy.clone();
        let restored = tauri::async_runtime::spawn_blocking(move || proxy.disable(Prompt::Ask))
            .await
            .map_err(|error| AppError::internal(format!("还原系统代理线程异常：{error}")))?;
        if let Err(error) = restored {
            let (message, hint) = match crate::proxy::admin_outcome(&error) {
                Some("cancelled") => (
                    "这次没有完成管理员授权，网络设置没有恢复。".to_string(),
                    "再断开一次会重新请求授权；当前连接仍在运行。",
                ),
                Some("timeout") => (
                    "等待管理员授权超时，网络设置没有恢复。".to_string(),
                    "再断开一次会重新请求授权；当前连接仍在运行。",
                ),
                _ => (
                    format!("没能还原系统代理：{error}"),
                    "重试断开；代理仍指向本机端口，流量还能走。",
                ),
            };
            return Err(self.fail_with("断开", "PROXY_RESTORE_FAILED", message, "", hint));
        }

        let runtime = self.runtime.clone();
        let stopped = tauri::async_runtime::spawn_blocking(move || runtime.stop())
            .await
            .map_err(|error| AppError::internal(format!("停止代理内核线程异常：{error}")))?;
        if let Err(error) = stopped {
            return Err(self.fail_with(
                "断开",
                "PROXY_STOP_FAILED",
                format!("代理内核没能停下：{error}"),
                "",
                "重试断开。",
            ));
        }

        self.set_idle();
        log::info!("已断开（system proxy）");
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 节点切换
    // -----------------------------------------------------------------------

    pub async fn switch_node(&self, tag: &str) -> AppResult<ConnectionSnapshot> {
        let _guard = self.op.lock().await;
        let connected = matches!(
            self.inner.lock().unwrap().state,
            ConnectionState::Connected { .. }
        );
        if !connected {
            self.select_node(tag);
            return Ok(self.snapshot());
        }

        let api = self
            .clash_api()
            .ok_or_else(|| AppError::new("NOT_RUNNING", "隧道没有在运行，无法切换节点"))?;
        self.switch_live(&api.addr, &api.secret, tag).await?;
        log::info!("切换节点 tag={}", loggable_tag(tag));
        self.record_node(tag);
        Ok(self.snapshot())
    }

    /// 热切流量范围：只改注入的本地选择器，不重启、不断流。
    pub async fn switch_scope(
        &self,
        scope: crate::models::TrafficScope,
    ) -> AppResult<ConnectionSnapshot> {
        use crate::models::TrafficScope;

        let _guard = self.op.lock().await;
        let connected = matches!(
            self.inner.lock().unwrap().state,
            ConnectionState::Connected { .. }
        );
        if !connected {
            return Ok(self.snapshot());
        }

        let plan = {
            let inner = self.inner.lock().unwrap();
            inner.scope.clone()
        }
        .filter(|plan| plan.supported())
        .ok_or_else(|| {
            AppError::new("SCOPE_UNSUPPORTED", "这套配置不能切换流量范围")
                .with_hint("保持智能模式即可。")
        })?;
        let selector = plan.selector.clone().unwrap();
        let target = match scope {
            TrafficScope::Smart => plan.direct.clone().unwrap(),
            TrafficScope::Global => plan.proxy.clone().unwrap(),
        };

        let api = self
            .clash_api()
            .ok_or_else(|| AppError::new("NOT_RUNNING", "隧道没有在运行，无法切换流量范围"))?;
        let previous = clash_get_selector(&self.http, &api.addr, &api.secret, &selector)
            .await
            .ok()
            .flatten();
        clash_put_selector(&self.http, &api.addr, &api.secret, &selector, &target)
            .await
            .map_err(|reason| {
                AppError::new("SWITCH_FAILED", format!("切换流量范围失败：{reason}"))
                    .with_hint("重试一次；仍然不行就断开重连。")
            })?;
        let current = clash_get_selector(&self.http, &api.addr, &api.secret, &selector)
            .await
            .map_err(|reason| {
                AppError::new("SWITCH_FAILED", format!("切换后读不回来：{reason}"))
            })?;
        if current.as_deref() != Some(target.as_str()) {
            if let Some(previous) = previous {
                let _ = clash_put_selector(
                    &self.http,
                    &api.addr,
                    &api.secret,
                    &selector,
                    &previous,
                )
                .await;
            }
            return Err(AppError::new("SWITCH_FAILED", "切换流量范围没有生效")
                .with_hint("重试一次；仍然不行就断开重连。"));
        }
        log::info!("切换流量范围 -> {scope:?}");
        Ok(self.snapshot())
    }

    /// 问控制口「这台配置的节点组现在指向哪个节点」。读不到就是不知道。
    async fn read_live_node(&self, addr: &str, secret: &str) -> Option<String> {
        let selector = self.inner.lock().unwrap().selector.clone()?;
        clash_get_selector(&self.http, addr, secret, &selector)
            .await
            .ok()
            .flatten()
    }

    async fn switch_live(&self, addr: &str, secret: &str, tag: &str) -> AppResult<()> {
        let selector = self
            .inner
            .lock()
            .unwrap()
            .selector
            .clone()
            .ok_or_else(|| AppError::new("NO_SELECTOR", "这套配置里没有可切换的节点组"))?;

        clash_put_selector(&self.http, addr, secret, &selector, tag)
        .await
        .map_err(|reason| {
            AppError::new("SWITCH_FAILED", format!("切换节点失败：{reason}"))
                .with_hint("重试一次；仍然不行就断开重连。")
        })?;

        // 读回校验：PUT 成功不等于真的生效。
        let current = clash_get_selector(&self.http, addr, secret, &selector)
        .await
        .map_err(|reason| AppError::new("SWITCH_FAILED", format!("切换后读不回来：{reason}")))?;
        if current.as_deref() != Some(tag) {
            return Err(AppError::new("SWITCH_FAILED", "切换没有生效")
                .with_hint("重试一次；仍然不行就断开重连。"));
        }
        Ok(())
    }

    /// 控制口是否还在：唤醒探活先问内核，再问节点。
    pub(crate) async fn kernel_alive(&self) -> bool {
        let Some(api) = self.clash_api() else {
            return false;
        };
        clash_version(&self.http, &api.addr, &api.secret).await
    }

    /// 节点组里的候选清单；读不到就是不知道。
    pub(crate) async fn selector_members(&self) -> Option<Vec<String>> {
        let api = self.clash_api()?;
        let selector = self.inner.lock().unwrap().selector.clone()?;
        clash_selector_all(&self.http, &api.addr, &api.secret, &selector).await
    }

    /// 让内核测一个节点的延迟；探活用，不写状态。
    pub(crate) async fn probe_node_delay(&self, tag: &str) -> Result<u64, String> {
        let api = self.clash_api().ok_or_else(|| "控制口不可用".to_string())?;
        speed::delay(&self.http, &api.addr, &api.secret, tag).await
    }

    /// 记下当前节点：用户选择与「已连接」里的节点名一起更新。
    fn record_node(&self, tag: &str) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.selected_node = Some(tag.to_string());
            if let ConnectionState::Connected { node, .. } = &mut inner.state {
                *node = Some(tag.to_string());
            }
        }
        self.emit();
    }

    /// 连接成功后的节点探活：死节点必须让这次连接失败，不能留一个全网黑洞。
    async fn verify_connected_node(
        &self,
        addr: &str,
        secret: &str,
        allowed: &[String],
    ) -> AppResult<()> {
        let current = self
            .read_live_node(addr, secret)
            .await
            .or_else(|| self.selected_node());
        let Some(current) = current else {
            return Ok(());
        };
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(self.connect_probe_retry).await;
            }
            if self.probe_node_delay(&current).await.is_ok() {
                log::info!("连接探活：节点正常");
                return Ok(());
            }
        }

        // 当前节点不通：先试组内其他节点，和唤醒探活的处理保持一致。
        let mut candidates = self.selector_members().await.unwrap_or_default();
        if !allowed.is_empty() {
            // 节点组可能含 DIRECT/REJECT 这类内建出站；只允许配置里的真实节点。
            candidates.retain(|tag| allowed.iter().any(|node| node == tag));
        }
        candidates.retain(|tag| tag != &current);
        for (tag, _) in self.probe_reachable(candidates).await {
            if self.switch_live(addr, secret, &tag).await.is_ok() {
                self.record_node(&tag);
                log::info!("连接探活：已切换节点");
                return Ok(());
            }
        }
        Err(AppError::new("NODE_UNREACHABLE", "节点连不上，已断开")
            .with_hint("换一个节点，或等网络恢复后再试。"))
    }

    /// 睡眠唤醒后的自检：内核活不活、当前节点通不通，不通就换一个能用的。
    ///
    /// `underlay` 是**被连那套配置**里的直连出口 tag：内核的直连出口走物理
    /// 链路，用它区分「节点不可用」和「底层链路还没起来」。
    pub(crate) async fn probe_after_wake(
        &self,
        fallback: &[String],
        underlay: Option<&str>,
    ) -> WakeHealth {
        if !matches!(self.snapshot().state, ConnectionState::Connected { .. }) {
            return WakeHealth::Healthy;
        }
        let Some(api) = self.clash_api() else {
            return WakeHealth::KernelDown;
        };
        let selector = { self.inner.lock().unwrap().selector.clone() };
        let Some(selector) = selector else {
            return WakeHealth::Healthy;
        };

        let mut kernel_seen = false;
        for (index, wait) in self.wake_backoff.iter().enumerate() {
            if index > 0 {
                tokio::time::sleep(*wait).await;
            }
            if !self.kernel_alive().await {
                continue;
            }
            kernel_seen = true;
            if !matches!(self.snapshot().state, ConnectionState::Connected { .. }) {
                return WakeHealth::Healthy;
            }
            if let Some(tag) = self.current_node(&api).await {
                if self.probe_node_delay(&tag).await.is_ok() {
                    return WakeHealth::Healthy;
                }
            }
        }
        if !kernel_seen {
            return WakeHealth::KernelDown;
        }

        // 节点全探不通，也可能是底层链路压根没起来——刚唤醒时网卡常常还没就绪，
        // 这时「直连出口」也探不通，探活失败的证据说明不了节点有问题。
        // 内核的直连出口走物理链路（auto_detect_interface），只有它能回答这个问题。
        if let Some(underlay) = underlay {
            if self.probe_node_delay(underlay).await.is_err() {
                return WakeHealth::UnderlayDown;
            }
        }

        let current = self.current_node(&api).await;
        let mut candidates = self.selector_members().await.unwrap_or_default();
        if candidates.is_empty() {
            candidates = fallback.to_vec();
        } else if !fallback.is_empty() {
            // 节点组可能含 DIRECT/REJECT 这类内建出站；只允许配置里的真实节点。
            candidates.retain(|tag| fallback.iter().any(|node| node == tag));
        }
        candidates.retain(|tag| Some(tag) != current.as_ref());
        if candidates.is_empty() {
            return WakeHealth::AllNodesDown;
        }

        for (tag, _) in self.probe_reachable(candidates).await {
            if !matches!(self.snapshot().state, ConnectionState::Connected { .. }) {
                return WakeHealth::Healthy;
            }
            if self.inner.lock().unwrap().selector.as_deref() != Some(selector.as_str()) {
                return WakeHealth::Healthy;
            }
            if self.switch_node(&tag).await.is_ok() {
                return WakeHealth::Recovered { tag };
            }
        }
        WakeHealth::AllNodesDown
    }

    async fn current_node(&self, api: &veyl_tun::backend::ClashApi) -> Option<String> {
        self.read_live_node(&api.addr, &api.secret)
            .await
            .or_else(|| self.selected_node())
    }

    /// 并发测候选节点，只留成功的，按延迟升序。
    async fn probe_reachable(&self, tags: Vec<String>) -> Vec<(String, u64)> {
        const WORKERS: usize = 4;
        let Some(api) = self.clash_api() else {
            return Vec::new();
        };
        let mut pending = tags.into_iter();
        let mut set = tokio::task::JoinSet::new();
        let mut results = Vec::new();

        let spawn =
            |tag: String, set: &mut tokio::task::JoinSet<(String, Result<u64, String>)>| {
                let http = self.http.clone();
                let addr = api.addr.clone();
                let secret = api.secret.clone();
                set.spawn(async move {
                    let outcome = speed::delay(&http, &addr, &secret, &tag).await;
                    (tag, outcome)
                });
            };

        for _ in 0..WORKERS {
            if let Some(tag) = pending.next() {
                spawn(tag, &mut set);
            }
        }
        while let Some(joined) = set.join_next().await {
            if let Ok((tag, Ok(ms))) = joined {
                results.push((tag, ms));
            }
            if let Some(tag) = pending.next() {
                spawn(tag, &mut set);
            }
        }
        results.sort_by_key(|(_, ms)| *ms);
        results
    }
}

// ---------------------------------------------------------------------------
// 预检与 Clash 调用
// ---------------------------------------------------------------------------

impl ConnectionManager {
fn preflight(&self, config: &Value) -> AppResult<()> {
    if !is_full_sha256(&self.runtime_sha) {
        return Err(AppError::new("RUNTIME_MISSING", "这次构建没有随包内核")
            .with_reason("安装包里缺少 sing-box 运行时")
            .with_hint("重新安装完整安装包。"));
    }

    let has_rule_sets = config
        .get("route")
        .and_then(|route| route.get("rule_set"))
        .and_then(Value::as_array)
        .map(|entries| !entries.is_empty())
        .unwrap_or(false);
    if has_rule_sets && !is_full_sha256(&self.rules_sha) {
        return Err(AppError::new("RULE_SET_MISSING", "这次构建没有随包规则数据")
            .with_reason("订阅里的分流规则需要本地规则归档")
            .with_hint("重新安装完整安装包。"));
    }
    Ok(())
}

/// 代理模式不经过 helper：规则由用户级内核自己下载，所以要求远程规则集。
fn preflight_proxy(&self, config: &Value) -> AppResult<()> {
    if !is_full_sha256(&self.runtime_sha) {
        return Err(AppError::new("RUNTIME_MISSING", "这次构建没有随包内核")
            .with_reason("安装包里缺少 sing-box 运行时")
            .with_hint("重新安装完整安装包。"));
    }
    if let Some(entries) = config
        .get("route")
        .and_then(|route| route.get("rule_set"))
        .and_then(Value::as_array)
    {
        for entry in entries {
            if entry.get("type").and_then(Value::as_str) != Some("remote") {
                return Err(AppError::new(
                    "RULE_SET_UNSUPPORTED",
                    "这份配置的分流规则不是远程 URL，系统代理模式用不了",
                )
                .with_hint("改用 Tun 模式。"));
            }
        }
    }
    Ok(())
}
}

fn is_full_sha256(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|c| c.is_ascii_hexdigit())
}

/// 日志里的节点名：订阅常把节点直接命名成主机名或地址，那种一律隐去
/// （技术设计 §8 FR-11：日志不记节点地址）。
fn loggable_tag(tag: &str) -> &str {
    if tag.contains('.') || tag.contains(':') {
        "(已隐去)"
    } else {
        tag
    }
}

/// 配置里的真实节点标签（不含 selector / direct 这类内建出站）。
pub(crate) fn config_node_tags(raw: &str) -> Vec<String> {
    assemble::parse(raw)
        .map(|config| {
            assemble::nodes_of(&config)
                .into_iter()
                .map(|node| node.tag)
                .collect()
        })
        .unwrap_or_default()
}

/// selector 优先取 `route.final` 指向的那个；没有就用配置里第一个 selector。
pub fn selector_of(config: &Value) -> Option<String> {
    let outbounds = config.get("outbounds").and_then(Value::as_array)?;
    let is_selector = |tag: &str| {
        outbounds.iter().any(|outbound| {
            outbound.get("tag").and_then(Value::as_str) == Some(tag)
                && outbound.get("type").and_then(Value::as_str) == Some("selector")
        })
    };

    if let Some(final_tag) = config
        .get("route")
        .and_then(|route| route.get("final"))
        .and_then(Value::as_str)
    {
        if is_selector(final_tag) {
            return Some(final_tag.to_string());
        }
    }

    outbounds
        .iter()
        .find(|outbound| outbound.get("type").and_then(Value::as_str) == Some("selector"))
        .and_then(|outbound| outbound.get("tag").and_then(Value::as_str))
        .map(str::to_string)
}

/// 从控制口读回「当前节点组」与它指向的节点。
///
/// 配置里可能不止一个组；优先 Selector，其次 URLTest，多个时取第一个——
/// 我们的模板只有一个节点组，多组的情形等真出现再细化。
async fn running_selector(
    http: &reqwest::Client,
    addr: &str,
    secret: &str,
) -> Option<(String, Option<String>)> {
    let response = http
        .get(format!("http://{addr}/proxies"))
        .bearer_auth(secret)
        .timeout(VERSION_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let text = response.text().await.ok()?;
    let body: Value = serde_json::from_str(&text).ok()?;
    let proxies = body.get("proxies")?.as_object()?;

    let pick = |wanted: &str| {
        proxies.iter().find_map(|(tag, info)| {
            let kind = info.get("type").and_then(Value::as_str)?;
            if !kind.eq_ignore_ascii_case(wanted) {
                return None;
            }
            let now = info.get("now").and_then(Value::as_str).map(str::to_string);
            Some((tag.clone(), now))
        })
    };
    pick("selector").or_else(|| pick("urltest"))
}

async fn clash_version(http: &reqwest::Client, addr: &str, secret: &str) -> bool {
    let Ok(response) = http
        .get(format!("http://{addr}/version"))
        .bearer_auth(secret)
        .timeout(VERSION_TIMEOUT)
        .send()
        .await
    else {
        return false;
    };
    response.status().is_success()
}

async fn clash_put_selector(
    http: &reqwest::Client,
    addr: &str,
    secret: &str,
    selector: &str,
    name: &str,
) -> Result<(), String> {
    let response = http
        .put(format!("http://{addr}/proxies/{selector}"))
        .bearer_auth(secret)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(serde_json::json!({ "name": name }).to_string())
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .map_err(|error| format!("控制口不可达：{error}"))?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!("控制口返回 HTTP {}", response.status()))
    }
}

/// 读 selector 的候选清单（`all`）；任何一步失败或为空都返回 `None`。
async fn clash_selector_all(
    http: &reqwest::Client,
    addr: &str,
    secret: &str,
    selector: &str,
) -> Option<Vec<String>> {
    let response = http
        .get(format!("http://{addr}/proxies/{selector}"))
        .bearer_auth(secret)
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: Value = serde_json::from_str(&response.text().await.ok()?).ok()?;
    let members: Vec<String> = body
        .get("all")?
        .as_array()?
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect();
    (!members.is_empty()).then_some(members)
}

async fn clash_get_selector(
    http: &reqwest::Client,
    addr: &str,
    secret: &str,
    selector: &str,
) -> Result<Option<String>, String> {    let response = http
        .get(format!("http://{addr}/proxies/{selector}"))
        .bearer_auth(secret)
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .map_err(|error| format!("控制口不可达：{error}"))?;
    if !response.status().is_success() {
        return Err(format!("控制口返回 HTTP {}", response.status()));
    }
    let text = response
        .text()
        .await
        .map_err(|error| format!("控制口返回读不出来：{error}"))?;
    let body: Value = serde_json::from_str(&text)
        .map_err(|error| format!("控制口返回的不是 JSON：{error}"))?;
    Ok(body
        .get("now")
        .and_then(Value::as_str)
        .map(str::to_string))
}

fn tun_code(code: TunErrorCode) -> &'static str {
    match code {
        TunErrorCode::BadRequest => "BAD_REQUEST",
        TunErrorCode::ConfigTooLarge => "CONFIG_TOO_LARGE",
        TunErrorCode::ConfigInvalid => "CONFIG_INVALID",
        TunErrorCode::ConfigForbidden => "CONFIG_FORBIDDEN",
        TunErrorCode::RuleSetMissing => "RULE_SET_MISSING",
        TunErrorCode::RuntimeMissing => "RUNTIME_MISSING",
        TunErrorCode::TunStartFailed => "TUN_START_FAILED",
        TunErrorCode::TunDenied => "TUN_DENIED",
        TunErrorCode::HelperMissing => "HELPER_MISSING",
        TunErrorCode::HelperInstallFailed => "HELPER_INSTALL_FAILED",
        TunErrorCode::HelperUnavailable => "HELPER_UNAVAILABLE",
        _ => "TUN_ERROR",
    }
}

/// 错误码是 `&'static str`；这里把动态码映射回静态串。
fn code_static(code: &str) -> &'static str {
    match code {
        "BAD_REQUEST" => "BAD_REQUEST",
        "CONFIG_TOO_LARGE" => "CONFIG_TOO_LARGE",
        "CONFIG_INVALID" => "CONFIG_INVALID",
        "CONFIG_FORBIDDEN" => "CONFIG_FORBIDDEN",
        "RULE_SET_MISSING" => "RULE_SET_MISSING",
        "RUNTIME_MISSING" => "RUNTIME_MISSING",
        "TUN_START_FAILED" => "TUN_START_FAILED",
        "TUN_DENIED" => "TUN_DENIED",
        "HELPER_MISSING" => "HELPER_MISSING",
        "HELPER_INSTALL_FAILED" => "HELPER_INSTALL_FAILED",
        "HELPER_UNAVAILABLE" => "HELPER_UNAVAILABLE",
        "TUN_EXITED" => "TUN_EXITED",
        "READY_TIMEOUT" => "READY_TIMEOUT",
        "NOT_RUNNING" => "NOT_RUNNING",
        "NO_SELECTOR" => "NO_SELECTOR",
        "NODE_UNREACHABLE" => "NODE_UNREACHABLE",
        "SWITCH_FAILED" => "SWITCH_FAILED",
        "BUSY" => "BUSY",
        "PROXY_START_FAILED" => "PROXY_START_FAILED",
        "PROXY_SET_FAILED" => "PROXY_SET_FAILED",
        "PROXY_RESTORE_FAILED" => "PROXY_RESTORE_FAILED",
        "PROXY_STOP_FAILED" => "PROXY_STOP_FAILED",
        "PROXY_CONFLICT" => "PROXY_CONFLICT",
        "PROXY_ADMIN_REQUIRED" => "PROXY_ADMIN_REQUIRED",
        "PROXY_ADMIN_DENIED" => "PROXY_ADMIN_DENIED",
        "PROXY_TUN_RUNNING" => "PROXY_TUN_RUNNING",
        "PROXY_RETRY" => "PROXY_RETRY",
        "PORT_UNAVAILABLE" => "PORT_UNAVAILABLE",
        "UNSUPPORTED" => "UNSUPPORTED",
        "RULE_SET_UNSUPPORTED" => "RULE_SET_UNSUPPORTED",
        _ => "TUN_ERROR",
    }
}

/// 待批准时给人看的下一步。App 名取 identity 注入值，不写死。
fn approval_message() -> String {
    format!(
        "请在「系统设置 › 登录项与扩展」允许 {} 的后台助手，然后回来点连接",
        veyl_tun::identity::app_display_name()
    )
}

/// 给人看的失败原因。错误码供界面分支，这句话供人读——两条失败路径
/// （授权前置与 start）共用同一套文案，不把 `helper_missing` 这类码当句子显示。
fn user_reason(code: TunErrorCode) -> &'static str {
    match code {
        TunErrorCode::TunDenied => "后台助手还没有被系统允许。",
        TunErrorCode::HelperMissing => "系统里找不到可用的后台助手。",
        TunErrorCode::HelperInstallFailed => {
            "后台助手没有安装成功，这是安装或签名问题，不是网络问题。"
        }
        TunErrorCode::HelperUnavailable => "后台助手的注册与系统状态不一致，已尝试修复。",
        TunErrorCode::PeerUnverified => "后台助手的身份校验没有通过，请重新安装应用。",
        TunErrorCode::UnsupportedPlatform => "这个平台还不能接管全部流量。",
        TunErrorCode::Cancelled => "这次连接已经结束了。",
        TunErrorCode::Timeout => "后台助手没有在限定时间内回复。",
        TunErrorCode::TransportError => "和后台助手的连接中断了。",
        TunErrorCode::BadRequest
        | TunErrorCode::ConfigInvalid
        | TunErrorCode::ConfigForbidden
        | TunErrorCode::ConfigTooLarge => "这条配置被后台助手拒绝了。",
        TunErrorCode::RuleSetMissing | TunErrorCode::RuntimeMissing => {
            "随包的运行时或规则缺失，安装包不完整。"
        }
        TunErrorCode::TunStartFailed => {
            "隧道没有启动成功：内核未就绪，或后台组件启动较慢 / 被另一个应用占用。"
        }
        TunErrorCode::Internal => "后台助手返回了意外的结果。",
    }
}

/// helper 换新失败的原因码 → 界面码 / 人话原因 / 下一步。
///
/// 全部是不涉及节点的问题：换节点救不了，hint 里不出现「节点」。
fn refresh_failure_parts(reason: &str) -> (&'static str, &'static str, &'static str) {
    match reason {
        "tun_denied" => (
            "TUN_DENIED",
            "后台助手还没有被系统允许。",
            hint_for(TunErrorCode::TunDenied),
        ),
        "helper_busy" => ("HELPER_MISSING", "后台组件正在准备。", "过几秒再连接一次。"),
        "helper_admin_cancelled" => (
            "HELPER_MISSING",
            "进程内只会请求一次管理员授权，取消后不会再次弹窗。",
            "重启应用后再连接，并在系统弹窗里允许换新后台组件。",
        ),
        "dev_unbundled" => (
            "HELPER_MISSING",
            "当前进程不是打包后的应用。",
            "用打包后的应用运行；开发进程系统不认后台助手。",
        ),
        "helper_file_invalid" => (
            "HELPER_MISSING",
            "后台组件文件没有通过验签。",
            "重新安装完整安装包。",
        ),
        "helper_start_failed" => (
            "HELPER_INSTALL_FAILED",
            "后台组件换新后没有启动起来。",
            "重新连接一次；仍然不行就重启系统或重新安装应用。",
        ),
        _ => (
            "HELPER_MISSING",
            "后台组件需要先换新。",
            "重新连接一次；仍然不行就重新安装应用。",
        ),
    }
}

/// 打开系统代理失败的原因码 → 界面码 / 人话 / 下一步。
///
/// helper 换新类原因（`helper_admin_cancelled` / `tun_denied` / `dev_unbundled` …）
/// 沿用 TUN 路径的同一套映射；专用码处理代理特有的边界。非管理员与
/// TUN 运行中都不能落到 `PROXY_SET_FAILED`：重试解决不了它们。
fn proxy_enable_failure_parts(
    failure: crate::proxy::ProxyFailure,
) -> (&'static str, String, &'static str, &'static str) {
    use crate::proxy::{
        PROXY_ADMIN_CANCELLED, PROXY_ADMIN_REQUIRED, PROXY_ADMIN_TIMEOUT, PROXY_FAILED,
        PROXY_HELPER_PROBE_FAILED, PROXY_HELPER_REPROBE_TIMEOUT, PROXY_HELPER_UNSUPPORTED,
        PROXY_TUN_RUNNING, PROXY_TUN_UNKNOWN,
    };
    match failure.reason {
        PROXY_ADMIN_REQUIRED => (
            "PROXY_ADMIN_REQUIRED",
            failure.message,
            "当前账户没有修改网络设置的管理员权限。",
            // 正文已经写了「用管理员账户登录后再试」，下一步不重复同一句。
            "",
        ),
        PROXY_TUN_RUNNING => (
            "PROXY_TUN_RUNNING",
            failure.message,
            "后台组件需要升级，而全部流量（TUN）正在运行。",
            "先断开全部流量，再连接代理。",
        ),
        PROXY_TUN_UNKNOWN => (
            "PROXY_RETRY",
            failure.message,
            "暂时无法确认全部流量是否在运行。",
            "过几秒再连接一次。",
        ),
        PROXY_HELPER_REPROBE_TIMEOUT => (
            "PROXY_RETRY",
            failure.message,
            "后台组件刚刚换新，暂时没有响应。",
            "过几秒再连接一次。",
        ),
        PROXY_HELPER_UNSUPPORTED => (
            "HELPER_UNAVAILABLE",
            failure.message,
            "这个后台组件不支持免授权的代理写入。",
            "重启应用；仍然不行就重新安装完整安装包。",
        ),
        PROXY_HELPER_PROBE_FAILED => (
            "PROXY_RETRY",
            failure.message,
            "后台组件的代理能力暂时不可用。",
            "过几秒再连接一次。",
        ),
        PROXY_ADMIN_CANCELLED => (
            "PROXY_ADMIN_DENIED",
            "这次没有完成管理员授权，系统代理没有修改。".to_string(),
            "系统授权框被取消。",
            "重新连接会再次请求授权。",
        ),
        PROXY_ADMIN_TIMEOUT => (
            "PROXY_ADMIN_DENIED",
            "等待管理员授权超时，系统代理没有修改。".to_string(),
            "系统授权框等待超时。",
            "重新连接会再次请求授权。",
        ),
        PROXY_FAILED => (
            "PROXY_SET_FAILED",
            format!("没能设置系统代理：{}", failure.message),
            "",
            "确认系统设置允许修改网络代理后重试。",
        ),
        // helper 换新失败：与 TUN 路径共用同一套界面码与下一步。
        reason => {
            let (code, why, hint) = refresh_failure_parts(reason);
            let message = if reason == "helper_admin_cancelled" {
                // 进程内只请求一次授权；不能沿用「可以再试一次」的说法。
                "这次没有授权换新后台组件。".to_string()
            } else {
                failure.message
            };
            (code, message, why, hint)
        }
    }
}

fn hint_for(code: TunErrorCode) -> &'static str {
    match code {
        TunErrorCode::TunDenied => "到「系统设置 → 通用 → 登录项」里允许本应用的后台项，然后再连一次。",
        TunErrorCode::HelperMissing => "重新安装应用；仍然不行就重启一次系统。",
        // 注册还在但 launchd 起不来助手：已自动尝试重新注册，换节点救不了。
        TunErrorCode::HelperUnavailable => "重新安装应用；仍然不行就重启一次系统。",
        TunErrorCode::RuntimeMissing | TunErrorCode::RuleSetMissing => "重新安装完整安装包。",
        // 装的东西不对：对端签名没验过、助手没装成，和上面同一类，换节点救不了。
        TunErrorCode::PeerUnverified | TunErrorCode::HelperInstallFailed => {
            "重新安装完整安装包；仍然不行就重启一次系统。"
        }
        TunErrorCode::UnsupportedPlatform => "这份配置在这个平台上不能接管全部流量。",
        // 配置本身被拒：换节点还是同一份配置，必然同样失败，得回主客户端重来。
        TunErrorCode::BadRequest
        | TunErrorCode::ConfigInvalid
        | TunErrorCode::ConfigForbidden
        | TunErrorCode::ConfigTooLarge => "回主客户端重新导出一份配置，再导入一次。",
        // 不是故障：被切配置或断开取代了。
        TunErrorCode::Cancelled => "这次连接已经结束了；要连的话再点一次。",
        // 助手侧的三类：没在期限内回话、回话读不出来、回话不是预期结果。
        // 节点不是嫌疑——换节点不会让助手正常起来，重启应用才会。
        TunErrorCode::Timeout | TunErrorCode::TransportError | TunErrorCode::Internal => {
            "先重试一次；反复出现就重启应用再连。"
        }
        // 内核没起来 / 没就绪：可能是内核自己失败（节点是合理嫌疑），也可能是
        // 后台组件启动较慢，或被另一个应用（主客户端）的启动占着适配器锁——
        // 后者重试即可，换节点没用。所以先重试，反复失败再换节点。
        //
        // 整个 match **故意不写 `_`**：`TunErrorCode` 没有 `non_exhaustive`，列全之后
        // 「还剩哪些码没归宿」就是编译期的事实，不是注释里的说法；将来共享 crate 加了新码，
        // 这里当场编不过，逼人决定它归哪一类，而不是被默认话术默默接住。
        TunErrorCode::TunStartFailed => {
            "先重试一次；后台组件启动较慢或被另一个应用占用时，重试即可。反复失败再换一个节点。"
        }
    }
}

/// 测试默认协作对象：不真起代理、不碰系统代理。
#[cfg(test)]
struct NoopRuntime;

#[cfg(test)]
impl RuntimeProcess for NoopRuntime {
    fn start(
        &self,
        _profile_id: &str,
        _config: &Value,
        _clash_port: u16,
        _clash_secret: &str,
        _mixed_port: u16,
    ) -> Result<crate::proxy_runtime::StartedProxy, String> {
        Err("测试未配置代理运行时".into())
    }

    fn stop(&self) -> Result<(), String> {
        Ok(())
    }

    fn is_alive(&self) -> bool {
        false
    }

    fn clash_api(&self) -> Option<(String, String)> {
        None
    }

    fn cleanup_stale(&self) {}
}

#[cfg(test)]
pub(crate) struct NoopProxyBackend;

#[cfg(test)]
impl crate::proxy::ProxyBackend for NoopProxyBackend {
    fn capture(&self) -> Result<Value, String> {
        Err("测试不碰系统代理".into())
    }

    fn apply(&self, _port: u16, _prompt: Prompt) -> crate::proxy::ApplyAttempt {
        crate::proxy::ApplyAttempt {
            written: 0,
            result: Err("测试不碰系统代理".into()),
        }
    }

    fn restore(&self, _payload: &Value, _prompt: Prompt) -> Result<(), String> {
        Err("测试不碰系统代理".into())
    }

    fn current(&self) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn active_endpoints(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    fn original_endpoint(&self, _payload: &Value) -> Option<String> {
        None
    }

    fn clear_stale_endpoints(&self, _prompt: Prompt) -> Result<usize, String> {
        Err("测试不碰系统代理".into())
    }
}

/// 启动时 `Never` 恢复失败后，是否值得在窗口可见时用 `Ask` 再试一次。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartupRecoveryRetry {
    Retry,
    SkipNotAdmin,
    SkipWindowHidden,
    SkipBusy,
}

/// 纯判定：只有「后台被管理员拒绝」才值得再问一次，且必须窗口可见、
/// 用户还没开始连接。窗口等待超时等价于 `window_visible = false`。
pub(crate) fn startup_recovery_retry(
    first_error: Option<&str>,
    window_visible: bool,
    connection_idle: bool,
) -> StartupRecoveryRetry {
    let Some(error) = first_error else {
        return StartupRecoveryRetry::SkipNotAdmin;
    };
    if !crate::proxy::recovery_needs_admin_retry(error) {
        return StartupRecoveryRetry::SkipNotAdmin;
    }
    if !window_visible {
        return StartupRecoveryRetry::SkipWindowHidden;
    }
    if !connection_idle {
        return StartupRecoveryRetry::SkipBusy;
    }
    StartupRecoveryRetry::Retry
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use veyl_tun::backend::{
        ClashApi, DnsHijack, StartReply, TunBackend, TunError, TunErrorCode, TunSnapshot,
    };
    use veyl_tun::privilege::HelperStatus;

    struct FakeBackend {
        reply: Mutex<Result<StartReply, TunError>>,
        /// 授权前置的返回值：默认 Enabled；用例可改成待批准 / 安装失败 / 不可用。
        ensure: Mutex<Result<HelperStatus, TunError>>,
        /// `start` 被调用的次数：授权前置失败时必须保持 0。
        starts: AtomicUsize,
        stops: AtomicUsize,
        restores: AtomicUsize,
        running: AtomicBool,
        /// 后端报告的在跑 pid（0 = 没在跑）；接手用例用。
        running_pid: std::sync::atomic::AtomicU32,
        /// 后端报告的控制口；接手后要能问出当前节点。
        clash: Mutex<Option<ClashApi>>,
        /// 测试用：`status` 返回这个错误（模拟 IPC 暂时不可用）。
        status_error: Mutex<Option<TunErrorCode>>,
        /// 测试用：`status` 先取快照、再等这个放行信号才回包（模拟探测结果
        /// 在途期间用户已重连）。`(放行发送端, 等待端)`。
        status_gate: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    }

    impl FakeBackend {
        fn new(reply: Result<StartReply, TunError>) -> Arc<Self> {
            Arc::new(Self {
                reply: Mutex::new(reply),
                ensure: Mutex::new(Ok(HelperStatus::Enabled)),
                starts: AtomicUsize::new(0),
                stops: AtomicUsize::new(0),
                restores: AtomicUsize::new(0),
                running: AtomicBool::new(false),
                running_pid: std::sync::atomic::AtomicU32::new(0),
                clash: Mutex::new(None),
                status_error: Mutex::new(None),
                status_gate: Mutex::new(None),
            })
        }
    }

    impl TunBackend for FakeBackend {
        fn availability(&self) -> Result<HelperStatus, TunError> {
            Ok(HelperStatus::Enabled)
        }

        fn ensure_available(&self) -> Result<HelperStatus, TunError> {
            self.ensure.lock().unwrap().clone()
        }

        fn start(&self, _config: &str) -> Result<StartReply, TunError> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            let reply = self.reply.lock().unwrap().clone();
            if reply.is_ok() {
                self.running.store(true, Ordering::SeqCst);
            }
            reply
        }

        fn stop(&self) -> Result<(), TunError> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            self.running.store(false, Ordering::SeqCst);
            Ok(())
        }

        fn restore_dns(&self) -> Result<(), TunError> {
            self.restores.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn status(&self) -> Result<TunSnapshot, TunError> {
            if let Some(code) = *self.status_error.lock().unwrap() {
                return Err(TunError::new(code, "fake status error"));
            }
            // 先取快照再等放行：模拟「探测结果在等待期间已经定型、送达更晚」。
            let pid = self.running_pid.load(Ordering::SeqCst);
            let snapshot = TunSnapshot {
                running: self.running.load(Ordering::SeqCst),
                pid: (pid > 0).then_some(pid),
                clash_api: self.clash.lock().unwrap().clone(),
                since: (pid > 0).then(|| "2026-11-27T00:00:00Z".to_string()),
                last_error: None,
                dns_hijack: DnsHijack::default(),
                helper_build: None,
                helper_version: None,
                helper_pid: None,
            };
            let gate = self.status_gate.lock().unwrap();
            if let Some((entered, release)) = gate.as_ref() {
                let _ = entered.send(());
                let _ = release.recv();
            }
            drop(gate);
            Ok(snapshot)
        }

        fn restart(&self) -> Result<(), TunError> {
            Ok(())
        }
    }

    /// 进程内的假 Clash 控制口。
    struct FakeClash {
        addr: SocketAddr,
        now: Arc<std::sync::Mutex<String>>,
        /// 流量范围选择器的当前值（初始 direct）。
        scope_now: Arc<std::sync::Mutex<String>>,
        /// PUT 之后是否忽略写入（模拟「没生效」）。
        scope_stuck: Arc<AtomicBool>,
        puts: Arc<AtomicUsize>,
        /// `/version` 的健康开关；测试中途可关掉，模拟内核退出。
        health: Arc<AtomicBool>,
        /// `GET /proxies/{tag}/delay` 的返回值；没有条目返回 404。
        delays: Arc<std::sync::Mutex<std::collections::HashMap<String, u64>>>,
        /// selector 的 `all` 列表。
        members: Arc<std::sync::Mutex<Vec<String>>>,
    }

    fn fake_clash(healthy: bool) -> FakeClash {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let healthy = Arc::new(AtomicBool::new(healthy));
        let now = Arc::new(std::sync::Mutex::new("悉尼".to_string()));
        let scope_now = Arc::new(std::sync::Mutex::new("direct".to_string()));
        let scope_stuck = Arc::new(AtomicBool::new(false));
        let puts = Arc::new(AtomicUsize::new(0));
        let delays = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        // 默认当前节点可达：连接探活会真的去测它。
        delays.lock().unwrap().insert("悉尼".to_string(), 20);
        let members = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (h, n, s, stuck, p, ds, ms) = (
            healthy.clone(),
            now.clone(),
            scope_now.clone(),
            scope_stuck.clone(),
            puts.clone(),
            delays.clone(),
            members.clone(),
        );
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let request = read_request(&mut stream);
                let first = request.lines().next().unwrap_or_default().to_string();
                let response = if first.starts_with("GET /version") {
                    if h.load(Ordering::SeqCst) {
                        http_response("200 OK", "{\"version\":\"1.14.4\"}")
                    } else {
                        http_response("500 Internal Server Error", "")
                    }
                } else if first.starts_with("GET /proxies/") && first.contains("/delay") {
                    let tag = percent_decode(
                        first
                            .split_whitespace()
                            .nth(1)
                            .unwrap_or("")
                            .split('?')
                            .next()
                            .unwrap_or("")
                            .strip_prefix("/proxies/")
                            .and_then(|rest| rest.strip_suffix("/delay"))
                            .unwrap_or(""),
                    );
                    match ds.lock().unwrap().get(&tag).copied() {
                        Some(ms) => http_response("200 OK", &format!("{{\"delay\":{ms}}}")),
                        None => http_response("404 Not Found", ""),
                    }
                } else if first.starts_with("GET /proxies/veyl-cli-local") {
                    let current = s.lock().unwrap().clone();
                    http_response("200 OK", &format!("{{\"now\":\"{current}\"}}"))
                } else if first.starts_with("PUT /proxies/veyl-cli-local") {
                    p.fetch_add(1, Ordering::SeqCst);
                    if !stuck.load(Ordering::SeqCst) {
                        if let Some(body) = request.split("\r\n\r\n").nth(1) {
                            if let Ok(value) = serde_json::from_str::<Value>(body) {
                                if let Some(name) = value.get("name").and_then(Value::as_str) {
                                    *s.lock().unwrap() = name.to_string();
                                }
                            }
                        }
                    }
                    http_response("204 No Content", "")
                } else if first.starts_with("GET /proxies/proxy") {
                    let all = serde_json::to_string(&*ms.lock().unwrap()).unwrap();
                    http_response(
                        "200 OK",
                        &format!("{{\"now\":\"{}\",\"all\":{all}}}", n.lock().unwrap()),
                    )
                } else if first.starts_with("GET /proxies") {
                    http_response(
                        "200 OK",
                        &format!(
                            "{{\"proxies\":{{\"proxy\":{{\"type\":\"Selector\",\"now\":\"{}\"}}}}}}",
                            n.lock().unwrap()
                        ),
                    )
                } else if first.starts_with("PUT /proxies/proxy") {
                    p.fetch_add(1, Ordering::SeqCst);
                    if let Some(body) = request.split("\r\n\r\n").nth(1) {
                        if let Ok(value) = serde_json::from_str::<Value>(body) {
                            if let Some(name) = value.get("name").and_then(Value::as_str) {
                                *n.lock().unwrap() = name.to_string();
                            }
                        }
                    }
                    http_response("204 No Content", "")
                } else {
                    http_response("404 Not Found", "")
                };
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            }
        });
        FakeClash {
            addr,
            now,
            scope_now,
            scope_stuck,
            puts,
            health: healthy,
            delays,
            members,
        }
    }

    /// 测试桩用：把 `/delay` 路径里的百分号编码还原成节点名。
    fn percent_decode(text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'%' && index + 2 < bytes.len() {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                if let Some(value) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(value);
                    index += 3;
                    continue;
                }
            }
            out.push(bytes[index]);
            index += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn read_request(stream: &mut TcpStream) -> String {
        let mut buffer = Vec::new();
        let mut byte = [0u8; 1];
        while stream.read(&mut byte).is_ok() && byte[0] != 0 {
            buffer.push(byte[0]);
            if buffer.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        // PUT 带 body：按 Content-Length 读完。
        let head = String::from_utf8_lossy(&buffer).into_owned();
        let length = head
            .lines()
            .find_map(|line| {
                let lower = line.to_ascii_lowercase();
                lower
                    .strip_prefix("content-length:")
                    .and_then(|value| value.trim().parse::<usize>().ok())
            })
            .unwrap_or(0);
        let mut body = vec![0u8; length];
        if length > 0 {
            let _ = stream.read_exact(&mut body);
        }
        format!("{head}{}", String::from_utf8_lossy(&body))
    }

    fn http_response(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn profile() -> Profile {
        Profile {
            id: "p1".into(),
            name: "测试配置".into(),
            source: crate::models::ProfileSource::Subscription {
                host: "vpn.example.com".into(),
            },
            node_count: 1,
            last_synced_at: None,
            sync_state: crate::models::SyncState::Ok,
            sync_error: None,
            created_at: 0,
            kernel_check: crate::models::KernelCheck::Unavailable,
            connect_mode: crate::models::ConnectMode::Tun,
            traffic_scope: crate::models::TrafficScope::Smart,
            current_node: None,
        }
    }

    fn raw_config() -> String {
        serde_json::json!({
            "dns": {
                "servers": [{"type": "udp", "tag": "dns-cn", "server": "223.5.5.5"}],
                "rules": [],
                "final": "dns-cn"
            },
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": ["node-a"], "default": "node-a"},
                {"type": "vless", "tag": "node-a", "server": "a.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {"final": "proxy"}
        })
        .to_string()
    }

    fn start_reply(clash: &FakeClash) -> StartReply {
        StartReply {
            pid: 4242,
            clash_api: ClashApi {
                addr: clash.addr.to_string(),
                secret: "s".into(),
            },
            since: "2026-11-27T00:00:00Z".into(),
            dns_hijack: DnsHijack::default(),
        }
    }

    fn manager(backend: Arc<FakeBackend>, clash: &FakeClash) -> ConnectionManager {
        let session = Arc::new(TunSession::with_backend(backend, "fake"));
        let _ = clash;
        ConnectionManager::for_tests(session, reqwest::Client::new())
    }

    /// 未连接时切模式要取代上一次失败的结论：陈旧的 `Failed` 清回 `Idle`，
    /// 否则界面会把上次失败的快照当成本次切换的结果。
    #[test]
    fn clearing_a_stale_failure_returns_to_idle() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);

        manager.set_state(ConnectionState::Failed {
            code: "TUN_DENIED".into(),
            message: "需要允许后台助手".into(),
            reason: "后台助手还没有被系统允许。".into(),
            hint: String::new(),
        });
        assert!(matches!(
            manager.snapshot().state,
            ConnectionState::Failed { .. }
        ));

        manager.clear_failed();
        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));

        // 已经是 Idle 时什么也不做。
        manager.clear_failed();
        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));
    }

    struct FailingRefresh(&'static str);
    impl HelperRefresh for FailingRefresh {
        fn ensure_current_for_connect(&self) -> Result<(), (String, &'static str)> {
            Err(("后台组件换新后没有启动起来。".into(), self.0))
        }
    }

    /// helper 换新失败时不能让这次连接进入 start。
    #[tokio::test]
    async fn a_helper_refresh_failure_never_reaches_start() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let session = Arc::new(TunSession::with_backend(backend.clone(), "fake"));
        let manager = ConnectionManager::for_tests_with_helper(
            session,
            reqwest::Client::new(),
            Arc::new(FailingRefresh("helper_start_failed")),
        );

        let error = manager.connect(&profile(), &raw_config()).await.unwrap_err();
        assert_eq!(error.code, "HELPER_INSTALL_FAILED");
        assert_eq!(backend.starts.load(Ordering::SeqCst), 0, "不能进入 start");
        assert!(!error.hint.contains("节点"));
    }

    /// 取消管理员授权后进程内不会再弹，提示必须让用户重启应用而不是反复重连。
    #[test]
    fn a_cancelled_admin_prompt_asks_for_an_app_restart() {
        let (_, why, hint) = refresh_failure_parts("helper_admin_cancelled");
        assert!(hint.contains("重启应用"), "{hint}");
        assert!(!hint.contains("重新连接一次"), "{hint}");
        assert!(!why.is_empty());
    }

    #[tokio::test]
    async fn connects_once_the_control_port_answers() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend.clone(), &clash);

        let snapshot = manager.connect(&profile(), &raw_config()).await.unwrap();
        assert!(matches!(snapshot.state, ConnectionState::Connected { pid: 4242, .. }));
        assert!(snapshot.uptime_seconds.is_some());
        assert_eq!(backend.stops.load(Ordering::SeqCst), 0);
    }

    // -----------------------------------------------------------------------
    // 连接前的授权前置
    // -----------------------------------------------------------------------

    /// 待批准：不进 start，回 TUN_DENIED（界面已有权限引导分支），
    /// reason 是给人看的话而不是结构化 detail。
    #[tokio::test]
    async fn approval_required_never_reaches_start() {
        crate::tun_identity::install();
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        *backend.ensure.lock().unwrap() = Err(TunError::new(
            TunErrorCode::TunDenied,
            "需要在系统设置里允许后台助手",
        ));
        let manager = manager(backend.clone(), &clash);

        let error = manager.connect(&profile(), &raw_config()).await.unwrap_err();
        assert_eq!(error.code, "TUN_DENIED");
        assert!(error.message.contains("veyl-cli"), "{}", error.message);
        assert!(error.message.contains("回来点连接"), "{}", error.message);
        assert_eq!(error.reason, "后台助手还没有被系统允许。");
        assert_eq!(backend.starts.load(Ordering::SeqCst), 0, "不能进入 start");
    }

    /// 授权失败时不能先 emit 一个 Connecting 再改成 Failed：界面不该闪一下
    /// 「连接中」。本地装配/预检失败同理。
    #[tokio::test]
    async fn approval_failure_never_emits_connecting() {
        crate::tun_identity::install();
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        *backend.ensure.lock().unwrap() =
            Err(TunError::new(TunErrorCode::TunDenied, "等待允许"));
        let manager = manager(backend.clone(), &clash);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        manager.set_observer(Arc::new(move |snapshot| {
            sink.lock().unwrap().push(snapshot.state.clone());
        }));

        let _ = manager.connect(&profile(), &raw_config()).await;
        let states = seen.lock().unwrap();
        assert!(
            states
                .iter()
                .all(|state| !matches!(state, ConnectionState::Connecting { .. })),
            "授权失败不该发布 Connecting：{states:?}"
        );
        assert!(states
            .iter()
            .any(|state| matches!(state, ConnectionState::Failed { .. })));
    }

    /// 注册后状态又回到待批准（竞态）：同样不进入 start。
    #[tokio::test]
    async fn a_status_that_is_not_enabled_never_reaches_start() {
        crate::tun_identity::install();
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        *backend.ensure.lock().unwrap() = Ok(HelperStatus::RequiresApproval);
        let manager = manager(backend.clone(), &clash);

        let error = manager.connect(&profile(), &raw_config()).await.unwrap_err();
        assert_eq!(error.code, "TUN_DENIED");
        assert_eq!(backend.starts.load(Ordering::SeqCst), 0);
    }

    /// 没注册 → 注册成功（Enabled）后才发 start。
    #[tokio::test]
    async fn registration_then_enabled_reaches_start() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        // 默认 ensure 返回 Enabled，等价于「注册后拿到 Enabled」。
        let manager = manager(backend.clone(), &clash);

        let snapshot = manager.connect(&profile(), &raw_config()).await.unwrap();
        assert!(matches!(snapshot.state, ConnectionState::Connected { pid: 4242, .. }));
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
    }

    /// 注册 EPERM：报安装失败，不是超时，也不进入 start。
    #[tokio::test]
    async fn a_failed_registration_reports_install_failure() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        *backend.ensure.lock().unwrap() = Err(TunError::new(
            TunErrorCode::HelperInstallFailed,
            "安装后台助手失败",
        )
        .with_detail(serde_json::json!({ "local_code": "helper_install_failed" })));
        let manager = manager(backend.clone(), &clash);

        let error = manager.connect(&profile(), &raw_config()).await.unwrap_err();
        assert_eq!(error.code, "HELPER_INSTALL_FAILED");
        assert!(
            !error.reason.contains("local_code"),
            "detail 只进日志：{}",
            error.reason
        );
        assert_eq!(backend.starts.load(Ordering::SeqCst), 0);
    }

    /// Enabled 但 XPC 不可达：预检修复成功后照常 start。
    #[tokio::test]
    async fn a_repaired_helper_reaches_start() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        // repair 成功后 `ensure_available` 仍返回 Enabled。
        *backend.ensure.lock().unwrap() = Ok(HelperStatus::Enabled);
        let manager = manager(backend.clone(), &clash);

        manager.connect(&profile(), &raw_config()).await.unwrap();
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
    }

    /// Enabled 但修复也失败（helper_unavailable）：不进入 start。
    #[tokio::test]
    async fn a_helper_that_stays_unavailable_never_reaches_start() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        *backend.ensure.lock().unwrap() = Err(TunError::new(
            TunErrorCode::HelperUnavailable,
            "后台助手注册与系统状态不一致",
        ));
        let manager = manager(backend.clone(), &clash);

        let error = manager.connect(&profile(), &raw_config()).await.unwrap_err();
        assert_eq!(error.code, "HELPER_UNAVAILABLE");
        assert_eq!(backend.starts.load(Ordering::SeqCst), 0);
    }

    /// 带分流规则的配置：让智能/全局有东西可切。
    fn scoped_config() -> String {
        serde_json::json!({
            "dns": {
                "servers": [{"type": "udp", "tag": "dns-cn", "server": "223.5.5.5"}],
                "rules": [],
                "final": "dns-cn"
            },
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": ["node-a"], "default": "node-a"},
                {"type": "vless", "tag": "node-a", "server": "a.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {
                "final": "proxy",
                "rule_set": [{"type": "remote", "tag": "geosite-cn", "url": "https://example.com/g.srs"}],
                "rules": [{"action": "route", "rule_set": ["geosite-cn"], "outbound": "direct"}]
            }
        })
        .to_string()
    }

    #[tokio::test]
    async fn switching_scope_hot_updates_the_local_selector() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend.clone(), &clash);
        manager.connect(&profile(), &scoped_config()).await.unwrap();

        manager
            .switch_scope(crate::models::TrafficScope::Global)
            .await
            .unwrap();
        assert_eq!(*clash.scope_now.lock().unwrap(), "proxy");
        assert_eq!(clash.puts.load(Ordering::SeqCst), 1);
        assert_eq!(backend.stops.load(Ordering::SeqCst), 0, "热切不能重启进程");
    }

    #[tokio::test]
    async fn a_stuck_scope_switch_rolls_back_and_fails() {
        let clash = fake_clash(true);
        clash.scope_stuck.store(true, Ordering::SeqCst);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend.clone(), &clash);
        manager.connect(&profile(), &scoped_config()).await.unwrap();

        let error = manager
            .switch_scope(crate::models::TrafficScope::Global)
            .await
            .unwrap_err();
        assert_eq!(error.code, "SWITCH_FAILED");
        assert_eq!(clash.puts.load(Ordering::SeqCst), 2, "失败后要尝试回滚");
    }

    #[tokio::test]
    async fn scope_is_unsupported_without_split_rules() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();

        let error = manager
            .switch_scope(crate::models::TrafficScope::Global)
            .await
            .unwrap_err();
        assert_eq!(error.code, "SCOPE_UNSUPPORTED");
    }

    /// 上一次 App 没拆干净时，新实例启动要如实报告「隧道在跑」。
    #[tokio::test]
    async fn an_existing_tunnel_is_adopted_at_startup() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        let manager = manager(backend.clone(), &clash);

        let snapshot = manager.adopt_existing(None).await.expect("应当接手已在跑的隧道");
        match &snapshot.state {
            ConnectionState::Connected {
                pid, config_id, ..
            } => {
                assert_eq!(*pid, 4242);
                assert!(config_id.is_empty(), "接手时不知道是哪套配置，别假装知道");
            }
            other => panic!("期望已连接，拿到 {other:?}"),
        }
        assert!(snapshot.uptime_seconds.is_some());
        // 只接手一次。
        assert!(manager.adopt_existing(None).await.is_none());
    }

    /// `since` 未知时字段不该出现在快照里——空串是假信息。
    #[test]
    fn an_unknown_since_is_omitted_from_the_snapshot() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        {
            let mut inner = manager.inner.lock().unwrap();
            inner.state = ConnectionState::Connected {
                config_id: "p1".into(),
                pid: 4242,
                since: String::new(),
                node: None,
            };
        }
        let json = serde_json::to_value(manager.snapshot()).unwrap();
        assert!(json.get("since").is_none(), "空 since 不该出现：{json}");

        if let ConnectionState::Connected { since, .. } =
            &mut manager.inner.lock().unwrap().state
        {
            *since = "2026-11-27T00:00:00Z".into();
        }
        let json = serde_json::to_value(manager.snapshot()).unwrap();
        assert_eq!(
            json.get("since").and_then(serde_json::Value::as_str),
            Some("2026-11-27T00:00:00Z")
        );
    }

    /// 没在跑就保持 Idle，不要凭空造一个已连接。
    #[tokio::test]
    async fn nothing_is_adopted_when_no_tunnel_runs() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        assert!(manager.adopt_existing(None).await.is_none());
        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));
    }

    /// 接手之后还要能说出「当前是哪个节点」，否则界面只能显示「已连接」。
    #[tokio::test]
    async fn adoption_also_reads_the_current_node() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        *backend.clash.lock().unwrap() = Some(ClashApi {
            addr: clash.addr.to_string(),
            secret: "s".into(),
        });
        let manager = manager(backend.clone(), &clash);

        let snapshot = manager.adopt_existing(None).await.unwrap();
        match &snapshot.state {
            ConnectionState::Connected { node, .. } => {
                assert_eq!(node.as_deref(), Some("悉尼"));
            }
            other => panic!("期望已连接，拿到 {other:?}"),
        }
        assert_eq!(manager.selected_node().as_deref(), Some("悉尼"));

        // 接手时也把 selector 问出来了，所以切换节点照样可用。
        let switched = manager.switch_node("新加坡").await.unwrap();
        match &switched.state {
            ConnectionState::Connected { node, .. } => {
                assert_eq!(node.as_deref(), Some("新加坡"));
            }
            other => panic!("期望已连接，拿到 {other:?}"),
        }
        assert_eq!(clash.puts.load(Ordering::SeqCst), 1);
    }

    /// 接手时带上当前配置：模式 / 流量范围命令才有对象可操作。
    #[tokio::test]
    async fn adoption_carries_the_active_profile_and_scope_plan() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        *backend.clash.lock().unwrap() = Some(ClashApi {
            addr: clash.addr.to_string(),
            secret: "s".into(),
        });
        let manager = manager(backend.clone(), &clash);

        let snapshot = manager
            .adopt_existing(Some(("p1".into(), scoped_config())))
            .await
            .unwrap();
        match &snapshot.state {
            ConnectionState::Connected { config_id, .. } => assert_eq!(config_id, "p1"),
            other => panic!("期望已连接，拿到 {other:?}"),
        }

        // 接手的隧道照样能热切流量范围。
        manager
            .switch_scope(crate::models::TrafficScope::Global)
            .await
            .unwrap();
        assert_eq!(*clash.scope_now.lock().unwrap(), "proxy");
    }

    /// 外部终止（双隧道接管 / helper 被杀）：对账必须以服务端快照为准
    /// 把界面从「已连接」翻回「未连接」，并推出 `connection-changed`。
    #[tokio::test]
    async fn an_external_stop_flips_a_connected_tunnel_to_idle_on_reconcile() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        let session = Arc::new(TunSession::with_backend(backend.clone(), "fake"));
        let manager = ConnectionManager::for_tests(session.clone(), reqwest::Client::new());
        manager
            .adopt_existing(None)
            .await
            .expect("应当接手已在跑的隧道");
        let events = Arc::new(AtomicUsize::new(0));
        let seen = events.clone();
        manager.set_observer(Arc::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        }));

        // 另一个产品接管：服务端把我们的内核停掉，本地缓存还不知道。
        backend.running.store(false, Ordering::SeqCst);
        backend.running_pid.store(0, Ordering::SeqCst);
        session.force_recheck_due_for_test();
        manager.reconcile(None);

        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));
        assert_eq!(
            events.load(Ordering::SeqCst),
            1,
            "对账修正必须推 connection-changed"
        );
    }

    /// IPC 短暂失败不能判成断开；恢复后以服务端真值为准，外部终止随后照常翻转。
    #[tokio::test]
    async fn an_ipc_blip_keeps_the_connection_and_reconciliation_recovers() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        let session = Arc::new(TunSession::with_backend(backend.clone(), "fake"));
        let manager = ConnectionManager::for_tests(session.clone(), reqwest::Client::new());
        manager.adopt_existing(None).await.expect("应当接手");

        // IPC 抖动：问不到后端不等于断开。
        *backend.status_error.lock().unwrap() = Some(TunErrorCode::Timeout);
        session.force_recheck_due_for_test();
        manager.reconcile(None);
        assert!(
            matches!(manager.snapshot().state, ConnectionState::Connected { .. }),
            "问不到后端时不能把连接判死"
        );

        // 恢复后后端确认仍在跑：保持已连接。
        *backend.status_error.lock().unwrap() = None;
        session.force_recheck_due_for_test();
        manager.reconcile(None);
        assert!(matches!(
            manager.snapshot().state,
            ConnectionState::Connected { .. }
        ));

        // 恢复后的外部终止：同一轮对账翻回未连接。
        backend.running.store(false, Ordering::SeqCst);
        backend.running_pid.store(0, Ordering::SeqCst);
        session.force_recheck_due_for_test();
        manager.reconcile(None);
        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));
    }

    /// 反向分叉：本地显示未连接，但服务端确认隧道在跑（启动接手撞上 IPC 抖动）。
    /// 对账要把它补成已连接，而不是一直停在未连接。
    #[tokio::test]
    async fn reconciliation_adopts_a_running_tunnel_when_local_state_is_idle() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(7777, Ordering::SeqCst);
        let session = Arc::new(TunSession::with_backend(backend.clone(), "fake"));
        let manager = ConnectionManager::for_tests(session, reqwest::Client::new());
        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));

        manager.reconcile(Some(("p1".into(), raw_config())));

        match &manager.snapshot().state {
            ConnectionState::Connected {
                config_id, pid, ..
            } => {
                assert_eq!(config_id, "p1");
                assert_eq!(*pid, 7777);
            }
            other => panic!("期望已连接，拿到 {other:?}"),
        }

        // 已连接后的下一轮对账不应重复推事件。
        let events = Arc::new(AtomicUsize::new(0));
        let seen = events.clone();
        manager.set_observer(Arc::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        }));
        manager.reconcile(Some(("p1".into(), raw_config())));
        assert_eq!(events.load(Ordering::SeqCst), 0);
    }

    /// 会话自己发现的断开（不经过 connect / disconnect）也必须进事件流：
    /// CLI 过去没装 `TunSession` 的状态观察者，界面永远停在「已连接」。
    #[tokio::test]
    async fn the_session_observer_flips_the_manager_when_the_backend_dies() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        let session = Arc::new(TunSession::with_backend(backend.clone(), "fake"));
        let manager = Arc::new(ConnectionManager::for_tests(
            session.clone(),
            reqwest::Client::new(),
        ));
        manager.install_session_observer();
        manager.adopt_existing(None).await.expect("应当接手");

        let events = Arc::new(AtomicUsize::new(0));
        let seen = events.clone();
        manager.set_observer(Arc::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        }));

        backend.running.store(false, Ordering::SeqCst);
        backend.running_pid.store(0, Ordering::SeqCst);
        session.force_recheck_due_for_test();
        assert_eq!(session.status(), TunState::Stopped);

        assert!(
            matches!(manager.snapshot().state, ConnectionState::Idle),
            "会话发现的断开必须同步到界面状态"
        );
        assert_eq!(events.load(Ordering::SeqCst), 1);
    }

    /// 对账探测在途时用户重连：旧探测结果（已停）不能把新连接翻回未连接。
    #[tokio::test]
    async fn a_stale_stopped_probe_never_flips_a_newer_connection() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        let session = Arc::new(TunSession::with_backend(backend.clone(), "fake"));
        let manager = Arc::new(ConnectionManager::for_tests(
            session.clone(),
            reqwest::Client::new(),
        ));
        manager.adopt_existing(None).await.expect("应当接手");

        // 下一次复核读到「已停」，但先扣住不送回。
        backend.running.store(false, Ordering::SeqCst);
        backend.running_pid.store(0, Ordering::SeqCst);
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *backend.status_gate.lock().unwrap() = Some((entered_tx, release_rx));
        session.force_recheck_due_for_test();

        let reconciler = Arc::clone(&manager);
        let probe = std::thread::spawn(move || reconciler.reconcile(None));
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("对账探测应进入后端调用");

        // 探测在途时用户重连成功：新 pid。
        let mut reply = start_reply(&clash);
        reply.pid = 5555;
        *backend.reply.lock().unwrap() = Ok(reply);
        manager.connect(&profile(), &raw_config()).await.unwrap();
        backend.running_pid.store(5555, Ordering::SeqCst);

        release_tx.send(()).unwrap();
        probe.join().unwrap();

        match &manager.snapshot().state {
            ConnectionState::Connected { pid, .. } => {
                assert_eq!(*pid, 5555, "新连接不能被旧探测结果翻回未连接");
            }
            other => panic!("期望新连接仍已连接，拿到 {other:?}"),
        }
        assert_eq!(
            session.status_cached(),
            TunState::Running { pid: 5555 },
            "旧探测也不能把会话缓存写回旧连接"
        );
    }

    /// 对账探测在途时用户重连：旧结果里的旧 pid 不能写回新连接。
    #[tokio::test]
    async fn a_stale_running_probe_never_overwrites_a_newer_connection() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        let session = Arc::new(TunSession::with_backend(backend.clone(), "fake"));
        let manager = Arc::new(ConnectionManager::for_tests(
            session.clone(),
            reqwest::Client::new(),
        ));
        manager.adopt_existing(None).await.expect("应当接手");

        // 下一次复核读到旧连接仍在跑，但先扣住不送回。
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *backend.status_gate.lock().unwrap() = Some((entered_tx, release_rx));
        session.force_recheck_due_for_test();

        let reconciler = Arc::clone(&manager);
        let probe = std::thread::spawn(move || reconciler.reconcile(None));
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("对账探测应进入后端调用");

        let mut reply = start_reply(&clash);
        reply.pid = 5555;
        *backend.reply.lock().unwrap() = Ok(reply);
        manager.connect(&profile(), &raw_config()).await.unwrap();
        backend.running_pid.store(5555, Ordering::SeqCst);

        release_tx.send(()).unwrap();
        probe.join().unwrap();

        match &manager.snapshot().state {
            ConnectionState::Connected { pid, .. } => {
                assert_eq!(*pid, 5555, "旧结果的 pid 不能覆盖新连接");
            }
            other => panic!("期望新连接仍已连接，拿到 {other:?}"),
        }
        assert_eq!(
            session.status_cached(),
            TunState::Running { pid: 5555 },
            "旧探测结果不能把会话缓存写回旧 pid"
        );
    }

    /// 失败后的 60 秒内仍要持续对账：断开失败 / 启动失败时内核可能残留。
    #[test]
    fn a_failed_state_keeps_reconciling_inside_its_window() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let session = Arc::new(TunSession::with_backend(backend, "fake"));
        let mut manager = ConnectionManager::for_tests(session, reqwest::Client::new());
        // 把启动窗口拨到过去，只剩「失败窗口」这一条会命中。
        manager.created_at = Instant::now() - Duration::from_secs(120);
        assert!(!manager.needs_reconcile(), "空闲且过了启动窗口应零开销");

        manager.set_state(ConnectionState::Failed {
            code: "STOP_FAILED".into(),
            message: String::new(),
            reason: String::new(),
            hint: String::new(),
        });
        assert!(manager.needs_reconcile(), "失败后必须继续对账");

        manager.set_idle();
        assert!(!manager.needs_reconcile(), "回到空闲后恢复零开销");
    }

    /// 退出路径的同步收尾：不依赖 tokio，也必须真的停掉后端。
    #[test]
    fn blocking_disconnect_stops_the_backend() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        let manager = manager(backend.clone(), &clash);
        manager.inner.lock().unwrap().state = ConnectionState::Connected {
            config_id: "p1".into(),
            pid: 4242,
            since: String::new(),
            node: None,
        };

        manager.disconnect_blocking();

        assert_eq!(backend.stops.load(Ordering::SeqCst), 1, "同步收尾要停隧道");
        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));
        assert!(manager.closing.load(Ordering::SeqCst), "同步收尾也要拒新连接");
    }

    /// 退出路径上的同步收尾不能通知任何人：主线程正在销毁事件循环，
    /// 回调里任何「回到主线程」的动作都会和退出流程互等。
    #[test]
    fn blocking_disconnect_does_not_notify_the_observer() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        let manager = manager(backend, &clash);
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        manager.set_observer(Arc::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        }));

        manager.disconnect_blocking();

        assert_eq!(calls.load(Ordering::SeqCst), 0, "退出路径不该再发通知");
    }

    /// 本地状态还是 Idle，但后端已经在跑（刚点连接/接手的隧道）：断开必须真的停。
    #[tokio::test]
    async fn disconnecting_stops_a_backend_that_local_state_does_not_know_about() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        backend.running.store(true, Ordering::SeqCst);
        backend.running_pid.store(4242, Ordering::SeqCst);
        let manager = manager(backend.clone(), &clash);
        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));

        manager.disconnect().await.unwrap();
        assert_eq!(backend.stops.load(Ordering::SeqCst), 1, "后端在跑就必须停");
        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));
    }

    /// 退出开始后，迟到的连接请求不能再拉起隧道。
    #[tokio::test]
    async fn connect_is_refused_after_shutdown_begins() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend.clone(), &clash);
        manager.begin_shutdown();

        let error = manager.connect(&profile(), &raw_config()).await.unwrap_err();
        assert_eq!(error.code, "SHUTTING_DOWN");
        assert_eq!(backend.stops.load(Ordering::SeqCst), 0, "没启动就不用停");
    }

    /// 连接还在等就绪时用户点断开：不该干等整个期限，也不能留下隧道。
    #[tokio::test]
    async fn disconnecting_during_connect_cancels_and_cleans_up() {
        let clash = fake_clash(false);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = Arc::new(manager(backend.clone(), &clash));

        let connecting = {
            let manager = manager.clone();
            tokio::spawn(async move { manager.connect(&profile(), &raw_config()).await })
        };
        // 让它进入等待就绪的循环，再断开。
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        manager.disconnect().await.unwrap();

        let snapshot = connecting.await.unwrap().unwrap();
        assert!(matches!(snapshot.state, ConnectionState::Idle), "{:?}", snapshot.state);
        assert_eq!(backend.stops.load(Ordering::SeqCst), 1, "取消也要停掉隧道");
        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));
    }

    #[tokio::test]
    async fn a_silent_control_port_fails_and_stops_the_tunnel() {
        let clash = fake_clash(false);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend.clone(), &clash);

        let error = manager.connect(&profile(), &raw_config()).await.unwrap_err();
        assert_eq!(error.code, "READY_TIMEOUT");
        assert_eq!(backend.stops.load(Ordering::SeqCst), 1, "超时必须停掉隧道");
        assert_eq!(backend.restores.load(Ordering::SeqCst), 1, "超时必须还原 DNS");
        assert!(matches!(manager.snapshot().state, ConnectionState::Failed { .. }));
    }

    #[tokio::test]
    async fn a_start_failure_keeps_its_code_and_hint() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Err(TunError::new(
            TunErrorCode::TunDenied,
            "用户还没批准后台项",
        )));
        let manager = manager(backend, &clash);

        let error = manager.connect(&profile(), &raw_config()).await.unwrap_err();
        assert_eq!(error.code, "TUN_DENIED");
        assert!(error.hint.contains("登录项"));
    }

    /// 内核的 `detail` 是给日志与支持的诊断负载，不是用户文案：失败卡片不能显示
    /// `{"local_code":"timeout"}`，提示也不能把助手的问题引向换节点。
    #[tokio::test]
    async fn a_helper_timeout_keeps_the_detail_out_of_the_card() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Err(
            TunError::new(TunErrorCode::Timeout, "特权助手没有在限定时间内回复")
                .with_detail(serde_json::json!({ "local_code": "timeout" })),
        ));
        let manager = manager(backend, &clash);

        let error = manager.connect(&profile(), &raw_config()).await.unwrap_err();
        assert_eq!(error.code, "TUN_ERROR");
        assert_eq!(
            error.reason,
            user_reason(TunErrorCode::Timeout),
            "reason 是给用户看的码级说明，不是内核 detail"
        );
        assert!(
            !error.reason.contains("local_code"),
            "detail 只进日志：{}",
            error.reason
        );
        assert!(!error.hint.contains("换个节点"), "{}", error.hint);
    }

    #[tokio::test]
    async fn disconnecting_restores_dns_and_is_idempotent() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend.clone(), &clash);

        manager.connect(&profile(), &raw_config()).await.unwrap();
        manager.disconnect().await.unwrap();
        assert!(matches!(manager.snapshot().state, ConnectionState::Idle));
        assert_eq!(backend.restores.load(Ordering::SeqCst), 1);

        manager.disconnect().await.unwrap();
        assert_eq!(backend.stops.load(Ordering::SeqCst), 1, "重复断开不再调 stop");
    }

    #[tokio::test]
    async fn switching_a_node_puts_it_and_reads_it_back() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();

        let snapshot = manager.switch_node("新加坡").await.unwrap();
        assert!(matches!(
            snapshot.state,
            ConnectionState::Connected { node: Some(ref tag), .. } if tag == "新加坡"
        ));
        assert_eq!(clash.puts.load(Ordering::SeqCst), 1);
        assert_eq!(clash.now.lock().unwrap().as_str(), "新加坡");
    }

    #[tokio::test]
    async fn selector_members_read_the_groups_all_list() {
        let clash = fake_clash(true);
        *clash.members.lock().unwrap() = vec!["node-a".into(), "node-b".into()];
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();

        assert_eq!(
            manager.selector_members().await,
            Some(vec!["node-a".to_string(), "node-b".to_string()])
        );
    }

    #[tokio::test]
    async fn node_delay_comes_from_the_kernel() {
        let clash = fake_clash(true);
        clash.delays.lock().unwrap().insert("node-a".into(), 42);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();

        assert_eq!(manager.probe_node_delay("node-a").await, Ok(42));
        assert!(manager.probe_node_delay("missing").await.is_err());
    }

    #[tokio::test]
    async fn kernel_alive_follows_the_control_port() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();

        assert!(manager.kernel_alive().await);
        clash.health.store(false, Ordering::SeqCst);
        assert!(!manager.kernel_alive().await);
    }

    #[tokio::test]
    async fn probing_outside_a_connection_does_nothing() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);

        assert_eq!(manager.probe_after_wake(&[], None).await, WakeHealth::Healthy);
        assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_healthy_node_keeps_the_connection() {
        let clash = fake_clash(true);
        clash.delays.lock().unwrap().insert("悉尼".into(), 30);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();

        assert_eq!(manager.probe_after_wake(&[], None).await, WakeHealth::Healthy);
        assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_dead_current_node_switches_to_a_reachable_one() {
        let clash = fake_clash(true);
        *clash.members.lock().unwrap() = vec!["悉尼".into(), "node-b".into(), "node-c".into()];
        clash.delays.lock().unwrap().insert("node-b".into(), 40);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();
        // 连上之后节点才失效：连接探活不参与，唤醒探活负责处理。
        clash.delays.lock().unwrap().remove("悉尼");

        assert_eq!(
            manager.probe_after_wake(&[], None).await,
            WakeHealth::Recovered {
                tag: "node-b".into()
            }
        );
        assert_eq!(manager.selected_node().as_deref(), Some("node-b"));
        assert_eq!(clash.now.lock().unwrap().as_str(), "node-b");
        assert_eq!(
            clash.scope_now.lock().unwrap().as_str(),
            "direct",
            "不能碰流量范围选择器"
        );
    }

    #[tokio::test]
    async fn fallback_candidates_are_used_when_the_group_is_empty() {
        let clash = fake_clash(true);
        clash.delays.lock().unwrap().insert("node-b".into(), 50);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();
        clash.delays.lock().unwrap().remove("悉尼");

        assert_eq!(
            manager.probe_after_wake(&["node-b".to_string()], None).await,
            WakeHealth::Recovered {
                tag: "node-b".into()
            }
        );
    }

    /// 订阅模板常把 DIRECT 塞进节点组；自动切换只能选配置里的真实节点。
    #[tokio::test]
    async fn a_builtin_outbound_in_the_group_is_never_picked() {
        let clash = fake_clash(true);
        *clash.members.lock().unwrap() = vec!["悉尼".into(), "direct".into()];
        clash.delays.lock().unwrap().insert("direct".into(), 10);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();
        clash.delays.lock().unwrap().remove("悉尼");

        assert_eq!(
            manager
                .probe_after_wake(&["悉尼".to_string(), "node-b".to_string()], None)
                .await,
            WakeHealth::AllNodesDown
        );
        assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn all_nodes_down_reports_it_without_switching() {
        let clash = fake_clash(true);
        *clash.members.lock().unwrap() = vec!["悉尼".into(), "node-b".into()];
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();
        clash.delays.lock().unwrap().remove("悉尼");

        assert_eq!(manager.probe_after_wake(&[], None).await, WakeHealth::AllNodesDown);
        assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
        assert!(matches!(
            manager.snapshot().state,
            ConnectionState::Connected { .. }
        ));
    }

    /// 2026-12-18 真机：DarkWake 唤醒时底层链路还没起来，节点与直连出口
    /// 都探不通。这时「所有节点都不可用」是误判——拆掉隧道恢复不了网络，
    /// 反而把一条本来会自己好起来的连接丢了。单节点配置最容易撞上。
    #[tokio::test]
    async fn an_unreachable_underlay_is_not_all_nodes_down() {
        let clash = fake_clash(true);
        *clash.members.lock().unwrap() = vec!["悉尼".into()];
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();
        clash.delays.lock().unwrap().remove("悉尼");

        assert_eq!(
            manager.probe_after_wake(&[], Some("direct")).await,
            WakeHealth::UnderlayDown
        );
        assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
        assert!(matches!(
            manager.snapshot().state,
            ConnectionState::Connected { .. }
        ));
    }

    /// 直连出口探得通、节点却探不通：这才是节点真的不可用，照旧拆隧道。
    #[tokio::test]
    async fn a_reachable_underlay_still_reports_all_nodes_down() {
        let clash = fake_clash(true);
        *clash.members.lock().unwrap() = vec!["悉尼".into()];
        clash.delays.lock().unwrap().insert("direct".into(), 10);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();
        clash.delays.lock().unwrap().remove("悉尼");

        assert_eq!(
            manager.probe_after_wake(&[], Some("direct")).await,
            WakeHealth::AllNodesDown
        );
        assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_dead_kernel_reports_kernel_down() {
        let clash = fake_clash(true);
        clash.delays.lock().unwrap().insert("悉尼".into(), 30);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        manager.connect(&profile(), &raw_config()).await.unwrap();
        clash.health.store(false, Ordering::SeqCst);

        assert_eq!(manager.probe_after_wake(&[], None).await, WakeHealth::KernelDown);
    }

    /// 用户没点过任何节点时，「现在连的是哪个」只能问控制口；
    /// 不问就只能显示「已连接」，界面和托盘都说不出节点名。
    #[tokio::test]
    async fn connecting_without_a_choice_reports_the_node_in_use() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);

        let snapshot = manager.connect(&profile(), &raw_config()).await.unwrap();
        match &snapshot.state {
            ConnectionState::Connected { node, .. } => {
                assert_eq!(node.as_deref(), Some("悉尼"));
            }
            other => panic!("期望已连接，拿到 {other:?}"),
        }
        assert_eq!(snapshot.selected_node.as_deref(), Some("悉尼"));
        assert_eq!(manager.selected_node().as_deref(), Some("悉尼"));
    }

    #[tokio::test]
    async fn connecting_to_a_dead_node_disconnects_instead_of_blackholing() {
        let clash = fake_clash(true);
        clash.delays.lock().unwrap().remove("悉尼");
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend.clone(), &clash);

        let error = manager
            .connect(&profile(), &raw_config())
            .await
            .unwrap_err();
        assert_eq!(error.code, "NODE_UNREACHABLE");
        assert!(matches!(
            manager.snapshot().state,
            ConnectionState::Failed { .. }
        ));
        assert_eq!(backend.stops.load(Ordering::SeqCst), 1, "隧道必须被拆掉");
    }

    #[tokio::test]
    async fn connecting_switches_to_a_reachable_member_when_the_node_is_dead() {
        let clash = fake_clash(true);
        *clash.members.lock().unwrap() = vec!["悉尼".into(), "node-b".into()];
        clash.delays.lock().unwrap().remove("悉尼");
        clash.delays.lock().unwrap().insert("node-b".into(), 40);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        let raw = serde_json::json!({
            "dns": {
                "servers": [{"type": "udp", "tag": "dns-cn", "server": "223.5.5.5"}],
                "rules": [],
                "final": "dns-cn"
            },
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": ["悉尼", "node-b"], "default": "悉尼"},
                {"type": "shadowsocks", "tag": "悉尼", "server": "a.example.com", "server_port": 443},
                {"type": "shadowsocks", "tag": "node-b", "server": "b.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {"final": "proxy"}
        })
        .to_string();

        let snapshot = manager.connect(&profile(), &raw).await.unwrap();
        assert!(matches!(
            snapshot.state,
            ConnectionState::Connected { node: Some(ref tag), .. } if tag == "node-b"
        ));
        assert_eq!(clash.now.lock().unwrap().as_str(), "node-b");
    }

    #[tokio::test]
    async fn connecting_never_picks_a_builtin_outbound() {
        let clash = fake_clash(true);
        *clash.members.lock().unwrap() = vec!["悉尼".into(), "direct".into()];
        clash.delays.lock().unwrap().remove("悉尼");
        clash.delays.lock().unwrap().insert("direct".into(), 10);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);
        let raw = serde_json::json!({
            "dns": {
                "servers": [{"type": "udp", "tag": "dns-cn", "server": "223.5.5.5"}],
                "rules": [],
                "final": "dns-cn"
            },
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": ["悉尼", "direct"], "default": "悉尼"},
                {"type": "shadowsocks", "tag": "悉尼", "server": "a.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {"final": "proxy"}
        })
        .to_string();

        let error = manager.connect(&profile(), &raw).await.unwrap_err();
        assert_eq!(error.code, "NODE_UNREACHABLE");
        assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn choosing_a_node_while_idle_only_remembers_it() {
        let clash = fake_clash(true);
        let backend = FakeBackend::new(Ok(start_reply(&clash)));
        let manager = manager(backend, &clash);

        let snapshot = manager.switch_node("新加坡").await.unwrap();
        assert!(matches!(snapshot.state, ConnectionState::Idle));
        assert_eq!(manager.selected_node().as_deref(), Some("新加坡"));
        assert_eq!(clash.puts.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn node_tags_that_look_like_addresses_never_reach_the_log() {
        assert_eq!(loggable_tag("新加坡"), "新加坡");
        assert_eq!(loggable_tag("新加坡 01"), "新加坡 01");
        assert_eq!(loggable_tag("sg1.example.com"), "(已隐去)");
        assert_eq!(loggable_tag("1.2.3.4"), "(已隐去)");
        assert_eq!(loggable_tag("node.example.com:443"), "(已隐去)");
    }

    #[test]
    fn the_selector_is_the_final_outbound_when_it_is_one() {
        let config: Value = serde_json::from_str(&raw_config()).unwrap();
        assert_eq!(selector_of(&config).as_deref(), Some("proxy"));
    }

    /// helper 换新失败不提示换节点：原因码 → 稳定界面码，hint 里没有「节点」。
    #[test]
    fn helper_refresh_failures_never_point_at_nodes() {
        for reason in [
            "tun_denied",
            "helper_busy",
            "helper_admin_cancelled",
            "dev_unbundled",
            "helper_file_invalid",
            "helper_start_failed",
            "helper_missing",
            "helper_unavailable",
            "unsupported_platform",
        ] {
            let (code, why, hint) = refresh_failure_parts(reason);
            assert!(
                ["TUN_DENIED", "HELPER_MISSING", "HELPER_INSTALL_FAILED"].contains(&code),
                "{reason} → {code}"
            );
            assert!(!why.is_empty(), "{reason}");
            assert!(!hint.contains("节点"), "{reason} → {hint}");
        }
        assert_eq!(refresh_failure_parts("tun_denied").0, "TUN_DENIED");
        assert_eq!(
            refresh_failure_parts("helper_start_failed").0,
            "HELPER_INSTALL_FAILED"
        );
    }

    /// 打开系统代理的失败不能一律说成「设置失败，请重试」：每个原因码都要
    /// 落到正确的界面码与下一步动作。
    #[test]
    fn proxy_set_failures_point_at_the_real_next_step() {
        use crate::proxy::{
            PROXY_ADMIN_CANCELLED, PROXY_ADMIN_REQUIRED, PROXY_ADMIN_TIMEOUT, PROXY_FAILED,
            PROXY_HELPER_PROBE_FAILED, PROXY_HELPER_REPROBE_TIMEOUT, PROXY_HELPER_UNSUPPORTED,
            PROXY_TUN_RUNNING, PROXY_TUN_UNKNOWN,
        };
        let cases: &[(&'static str, &'static str, &'static str)] = &[
            (PROXY_ADMIN_REQUIRED, "PROXY_ADMIN_REQUIRED", ""),
            (PROXY_TUN_RUNNING, "PROXY_TUN_RUNNING", "先断开全部流量"),
            (PROXY_TUN_UNKNOWN, "PROXY_RETRY", "过几秒"),
            (PROXY_HELPER_REPROBE_TIMEOUT, "PROXY_RETRY", "过几秒"),
            (PROXY_HELPER_UNSUPPORTED, "HELPER_UNAVAILABLE", "重新安装"),
            (PROXY_HELPER_PROBE_FAILED, "PROXY_RETRY", "过几秒"),
            (PROXY_ADMIN_CANCELLED, "PROXY_ADMIN_DENIED", "再次请求授权"),
            (PROXY_ADMIN_TIMEOUT, "PROXY_ADMIN_DENIED", "再次请求授权"),
            (PROXY_FAILED, "PROXY_SET_FAILED", "确认系统设置"),
            ("helper_admin_cancelled", "HELPER_MISSING", "重启应用"),
            ("tun_denied", "TUN_DENIED", "系统设置"),
            ("dev_unbundled", "HELPER_MISSING", "打包"),
        ];
        for (reason, expected_code, hint_part) in cases.iter().copied() {
            let failure = crate::proxy::ProxyFailure {
                message: format!("{reason} 的原文"),
                reason,
            };
            let (code, message, why, hint) = proxy_enable_failure_parts(failure);
            assert_eq!(code, expected_code, "{reason}");
            assert!(!message.is_empty(), "{reason}");
            // 兜底码的内容在 message（「没能设置系统代理：…」），why 有意为空。
            if reason != PROXY_FAILED {
                assert!(!why.is_empty(), "{reason}");
            }
            assert!(hint.contains(hint_part), "{reason} → {hint}");
        }

        // 非管理员：正文已给动作，hint 不再重复同一句。
        let admin = crate::proxy::ProxyFailure {
            message: "需要管理员权限才能修改网络设置。当前账户权限不够，用管理员账户登录后再试。"
                .into(),
            reason: PROXY_ADMIN_REQUIRED,
        };
        let (_, message, _, hint) = proxy_enable_failure_parts(admin);
        assert!(message.contains("管理员账户"), "{message}");
        assert!(!hint.contains("管理员账户"), "hint 不要重复正文：{hint}");

        // 换新授权取消：进程内只请求一次，不能沿用「可以再试一次」。
        let cancelled = crate::proxy::ProxyFailure {
            message: "这次没有授权，可以再试一次".into(),
            reason: "helper_admin_cancelled",
        };
        let (code, message, _, hint) = proxy_enable_failure_parts(cancelled);
        assert_eq!(code, "HELPER_MISSING");
        assert_eq!(message, "这次没有授权换新后台组件。");
        assert!(hint.contains("重启应用"), "{hint}");
        assert!(!message.contains("再试一次"), "{message}");
    }

    /// 提示要落在用户真能做的动作上：装的东西不对就别让人去换节点，配置本身被拒就
    /// 别让人反复重试——那两类的兜底话术是误导，不是「不够具体」。
    ///
    /// 十七个变体每个都走一遍：`hint_for` 已经列全（没有 `_`），所以漏掉哪个这里
    /// 不会当场报错，但少了它就等于没钉住那一类。
    #[test]
    fn hints_match_what_the_user_can_actually_do() {
        assert!(hint_for(TunErrorCode::TunDenied).contains("登录项"));

        // 装 / 签这条线：对端没验过、助手没装成，换节点救不了。
        for code in [
            TunErrorCode::PeerUnverified,
            TunErrorCode::HelperInstallFailed,
            TunErrorCode::HelperMissing,
            TunErrorCode::HelperUnavailable,
            TunErrorCode::RuntimeMissing,
            TunErrorCode::RuleSetMissing,
        ] {
            let hint = hint_for(code);
            assert!(hint.contains("重新安装"), "{code:?} → {hint}");
        }

        // 配置本身被拒：换节点还是同一份配置，必然同样失败。
        for code in [
            TunErrorCode::BadRequest,
            TunErrorCode::ConfigInvalid,
            TunErrorCode::ConfigForbidden,
            TunErrorCode::ConfigTooLarge,
        ] {
            let hint = hint_for(code);
            assert!(hint.contains("重新导出"), "{code:?} → {hint}");
        }

        assert!(hint_for(TunErrorCode::UnsupportedPlatform).contains("不能接管"));
        assert!(hint_for(TunErrorCode::Cancelled).contains("已经结束"));

        // 助手侧的三类：换节点救不了，用户能做的只是让助手重来一次。
        for code in [
            TunErrorCode::Timeout,
            TunErrorCode::TransportError,
            TunErrorCode::Internal,
        ] {
            let hint = hint_for(code);
            assert!(!hint.contains("换个节点"), "{code:?} 不该引向换节点：{hint}");
            assert!(hint.contains("重启应用"), "{code:?} → {hint}");
        }

        // 内核没起来 / 没就绪：先重试（可能是后台组件被另一个应用占着适配器锁），
        // 节点只是「反复失败」之后的嫌疑，不能一上来就引导换节点。
        let hint = hint_for(TunErrorCode::TunStartFailed);
        assert!(hint.contains("重试"), "先重试：{hint}");
        assert!(hint.contains("被另一个应用占用"), "要点明锁竞争场景：{hint}");
        assert!(hint.contains("反复失败再换一个节点"), "{hint}");
    }

    // -----------------------------------------------------------------------
    // system proxy 模式
    // -----------------------------------------------------------------------

    struct ProxyFakeRuntime {
        addr: String,
        events: Arc<std::sync::Mutex<Vec<&'static str>>>,
        alive: AtomicBool,
        clash: std::sync::Mutex<Option<(String, String)>>,
        start_result: std::sync::Mutex<Result<(), String>>,
        cleanup_calls: AtomicUsize,
    }

    impl ProxyFakeRuntime {
        fn new(addr: &str, events: Arc<std::sync::Mutex<Vec<&'static str>>>) -> Arc<Self> {
            Arc::new(Self {
                addr: addr.to_string(),
                events,
                alive: AtomicBool::new(false),
                clash: std::sync::Mutex::new(None),
                start_result: std::sync::Mutex::new(Ok(())),
                cleanup_calls: AtomicUsize::new(0),
            })
        }
    }

    impl RuntimeProcess for ProxyFakeRuntime {
        fn start(
            &self,
            _profile_id: &str,
            _config: &Value,
            _clash_port: u16,
            clash_secret: &str,
            mixed_port: u16,
        ) -> Result<crate::proxy_runtime::StartedProxy, String> {
            self.start_result.lock().unwrap().clone()?;
            self.events.lock().unwrap().push("start");
            self.alive.store(true, Ordering::SeqCst);
            *self.clash.lock().unwrap() = Some((self.addr.clone(), clash_secret.to_string()));
            Ok(crate::proxy_runtime::StartedProxy {
                pid: 77,
                clash_addr: self.addr.clone(),
                clash_secret: clash_secret.to_string(),
                mixed_port,
            })
        }

        fn stop(&self) -> Result<(), String> {
            self.events.lock().unwrap().push("stop");
            self.alive.store(false, Ordering::SeqCst);
            *self.clash.lock().unwrap() = None;
            Ok(())
        }

        fn is_alive(&self) -> bool {
            self.alive.load(Ordering::SeqCst)
        }

        fn clash_api(&self) -> Option<(String, String)> {
            self.clash.lock().unwrap().clone()
        }

        fn cleanup_stale(&self) {
            self.cleanup_calls.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct RecordingProxy {
        events: Arc<std::sync::Mutex<Vec<&'static str>>>,
        current: std::sync::Mutex<Option<String>>,
        fail_apply: AtomicBool,
        fail_restore: AtomicBool,
        fail_clear: AtomicBool,
    }

    impl RecordingProxy {
        fn new(events: Arc<std::sync::Mutex<Vec<&'static str>>>) -> Self {
            Self {
                events,
                current: std::sync::Mutex::new(None),
                fail_apply: AtomicBool::new(false),
                fail_restore: AtomicBool::new(false),
                fail_clear: AtomicBool::new(false),
            }
        }
    }

    impl crate::proxy::ProxyBackend for RecordingProxy {
        fn capture(&self) -> Result<Value, String> {
            Ok(serde_json::json!({ "original": Value::Null }))
        }

        fn apply(&self, port: u16, _prompt: Prompt) -> crate::proxy::ApplyAttempt {
            self.events.lock().unwrap().push("enable");
            if self.fail_apply.load(Ordering::SeqCst) {
                // 无法判断写没写：按已写 1 条保守处理，让控制器走还原分支。
                return crate::proxy::ApplyAttempt {
                    written: 1,
                    result: Err("denied".into()),
                };
            }
            *self.current.lock().unwrap() = Some(format!("127.0.0.1:{port}"));
            crate::proxy::ApplyAttempt {
                written: 1,
                result: Ok(()),
            }
        }

        fn restore(&self, _payload: &Value, _prompt: Prompt) -> Result<(), String> {
            self.events.lock().unwrap().push("restore");
            if self.fail_restore.load(Ordering::SeqCst) {
                return Err("restore denied".into());
            }
            *self.current.lock().unwrap() = None;
            Ok(())
        }

        fn current(&self) -> Result<Option<String>, String> {
            Ok(self.current.lock().unwrap().clone())
        }

        fn active_endpoints(&self) -> Result<Vec<String>, String> {
            Ok(self.current.lock().unwrap().clone().into_iter().collect())
        }

        fn original_endpoint(&self, _payload: &Value) -> Option<String> {
            None
        }

        fn clear_stale_endpoints(&self, _prompt: Prompt) -> Result<usize, String> {
            self.events.lock().unwrap().push("clear_stale");
            if self.fail_clear.load(Ordering::SeqCst) {
                return Err("clear denied".into());
            }
            let mut current = self.current.lock().unwrap();
            if current.is_some() {
                *current = None;
                return Ok(1);
            }
            Ok(0)
        }
    }

    fn proxy_manager(
        clash: &FakeClash,
        events: Arc<std::sync::Mutex<Vec<&'static str>>>,
        proxy_dir: &std::path::Path,
        fail_apply: bool,
        fail_restore: bool,
    ) -> (ConnectionManager, Arc<ProxyFakeRuntime>) {
        let runtime = ProxyFakeRuntime::new(&clash.addr.to_string(), events.clone());
        let recorder = RecordingProxy::new(events);
        recorder.fail_apply.store(fail_apply, Ordering::SeqCst);
        recorder.fail_restore.store(fail_restore, Ordering::SeqCst);
        let proxy = Arc::new(crate::proxy::ProxyController::with_backend(
            proxy_dir,
            Box::new(recorder),
        ));
        let session = Arc::new(TunSession::new(veyl_tun::privilege::select()));
        let manager = ConnectionManager::for_tests_with(
            session,
            reqwest::Client::new(),
            runtime.clone(),
            proxy,
        );
        (manager, runtime)
    }

    fn proxy_profile() -> Profile {
        let mut profile = profile();
        profile.connect_mode = crate::models::ConnectMode::SystemProxy;
        profile
    }

    #[tokio::test]
    async fn proxy_mode_enables_after_start_and_restores_before_stop() {
        let clash = fake_clash(true);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dir = tempfile::tempdir().unwrap();
        let (manager, runtime) = proxy_manager(&clash, events.clone(), dir.path(), false, false);
        let snapshot = manager
            .connect(&proxy_profile(), &raw_config())
            .await
            .unwrap();
        assert!(matches!(
            snapshot.state,
            ConnectionState::Connected { pid: 77, .. }
        ));
        assert!(snapshot
            .proxy_endpoint
            .as_deref()
            .unwrap()
            .starts_with("127.0.0.1:"));
        // 启动时与启用前各扫一次本机端口段的残留；测试后端每次被调用都记一条。
        assert_eq!(
            *events.lock().unwrap(),
            vec!["clear_stale", "start", "clear_stale", "enable"]
        );

        manager.disconnect().await.unwrap();
        let log = events.lock().unwrap().clone();
        assert_eq!(&log[log.len() - 2..], &["restore", "stop"]);
        assert!(!runtime.is_alive());
    }

    #[tokio::test]
    async fn a_failed_proxy_start_never_touches_the_system_proxy() {
        let clash = fake_clash(true);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dir = tempfile::tempdir().unwrap();
        let (manager, runtime) = proxy_manager(&clash, events.clone(), dir.path(), false, false);
        *runtime.start_result.lock().unwrap() = Err("boom".into());

        let error = manager
            .connect(&proxy_profile(), &raw_config())
            .await
            .unwrap_err();
        assert_eq!(error.code, "PROXY_START_FAILED");
        assert!(!events.lock().unwrap().contains(&"enable"));
    }

    #[tokio::test]
    async fn a_failed_system_proxy_write_stops_the_runtime() {
        let clash = fake_clash(true);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dir = tempfile::tempdir().unwrap();
        let (manager, runtime) = proxy_manager(&clash, events.clone(), dir.path(), true, false);
        let error = manager
            .connect(&proxy_profile(), &raw_config())
            .await
            .unwrap_err();
        assert_eq!(error.code, "PROXY_SET_FAILED");
        let log = events.lock().unwrap().clone();
        // 写系统代理失败：先尝试还原原值，再停内核。
        assert!(log.contains(&"enable"));
        assert_eq!(&log[log.len() - 2..], &["restore", "stop"]);
        assert!(!runtime.is_alive());
    }

    #[tokio::test]
    async fn a_failed_restore_keeps_the_runtime_running() {
        let clash = fake_clash(true);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dir = tempfile::tempdir().unwrap();
        let (manager, runtime) = proxy_manager(&clash, events.clone(), dir.path(), false, true);
        manager
            .connect(&proxy_profile(), &raw_config())
            .await
            .unwrap();

        let error = manager.disconnect().await.unwrap_err();
        assert_eq!(error.code, "PROXY_RESTORE_FAILED");
        assert!(runtime.is_alive(), "还原失败时内核必须继续跑，否则流量会断");
    }

    /// 退出被中止后的兜底恢复只许碰系统代理：内核还活着，cleanup_stale 会
    /// 把它杀掉，系统代理却仍指向本机端口——流量全断。
    #[tokio::test]
    async fn the_cancelled_exit_fallback_does_not_clean_up_the_running_kernel() {
        let clash = fake_clash(true);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dir = tempfile::tempdir().unwrap();
        // 还原一直失败：模拟用户在授权框上点了取消。
        let (manager, runtime) = proxy_manager(&clash, events.clone(), dir.path(), false, true);
        manager
            .connect(&proxy_profile(), &raw_config())
            .await
            .unwrap();
        assert!(manager.disconnect().await.is_err());

        let _ = manager.recover_proxy_only(Prompt::Never);

        assert!(runtime.is_alive(), "兜底恢复不能杀还活着的内核");
        assert_eq!(
            runtime.cleanup_calls.load(Ordering::SeqCst),
            0,
            "兜底恢复不走 cleanup_stale"
        );
    }

    #[tokio::test]
    async fn a_broken_config_is_rejected_before_touching_the_system_proxy() {
        let clash = fake_clash(true);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dir = tempfile::tempdir().unwrap();
        let (manager, _runtime) = proxy_manager(&clash, events.clone(), dir.path(), false, false);

        let error = manager
            .connect(&proxy_profile(), "不是 JSON")
            .await
            .unwrap_err();
        assert_ne!(error.code, "PROXY_RESTORE_FAILED");
        assert!(
            events.lock().unwrap().is_empty(),
            "坏配置不能先弹授权：系统代理一次都不该被碰"
        );
    }

    #[tokio::test]
    async fn a_failed_pre_recovery_folds_into_a_failed_snapshot() {
        let clash = fake_clash(true);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dir = tempfile::tempdir().unwrap();
        let runtime = ProxyFakeRuntime::new(&clash.addr.to_string(), events.clone());
        let recorder = RecordingProxy::new(events.clone());
        recorder.fail_clear.store(true, Ordering::SeqCst);
        *recorder.current.lock().unwrap() = Some("127.0.0.1:17890".to_string());
        let proxy = Arc::new(crate::proxy::ProxyController::with_backend(
            dir.path(),
            Box::new(recorder),
        ));
        let session = Arc::new(TunSession::new(veyl_tun::privilege::select()));
        let manager =
            ConnectionManager::for_tests_with(session, reqwest::Client::new(), runtime, proxy);

        let error = manager
            .connect(&proxy_profile(), &raw_config())
            .await
            .unwrap_err();
        assert_eq!(error.code, "PROXY_RESTORE_FAILED");
        assert!(!error.hint.is_empty(), "要告诉用户下一步怎么办");
        match manager.snapshot().state {
            ConnectionState::Failed { code, .. } => {
                assert_eq!(code, "PROXY_RESTORE_FAILED", "状态要折叠成 Failed 快照");
            }
            _ => panic!("pre-recovery 失败后状态应停在 Failed"),
        }
        assert_eq!(
            events
                .lock()
                .unwrap()
                .iter()
                .filter(|event| **event == "clear_stale")
                .count(),
            1,
            "只尝试恢复一次，不重复弹授权"
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn startup_recovery_retries_admin_denials_only_when_visible_and_idle() {
        let denied = "networksetup -setwebproxy Wi-Fi 127.0.0.1 17890 失败：需要管理员权限，\
                      后台进程不会弹授权窗口";
        assert_eq!(
            startup_recovery_retry(Some(denied), true, true),
            StartupRecoveryRetry::Retry
        );
        assert_eq!(
            startup_recovery_retry(Some(denied), false, true),
            StartupRecoveryRetry::SkipWindowHidden,
            "窗口迟迟不可见（等待超时）就放弃，不在后台偷弹授权框"
        );
        assert_eq!(
            startup_recovery_retry(Some(denied), true, false),
            StartupRecoveryRetry::SkipBusy,
            "用户已经开始连接：不要用旧租约覆盖新连接"
        );
    }

    #[test]
    fn startup_recovery_leaves_other_failures_alone() {
        assert_eq!(
            startup_recovery_retry(Some("networksetup 执行失败：exit status 4"), true, true),
            StartupRecoveryRetry::SkipNotAdmin
        );
        assert_eq!(
            startup_recovery_retry(None, true, true),
            StartupRecoveryRetry::SkipNotAdmin,
            "上一次恢复成功时不需要重试"
        );
    }
}
