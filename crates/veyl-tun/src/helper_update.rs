//! 后台助手（TUN helper）的构建检查与自助升级。
//!
//! 判定依据是 **cdhash**，不是版本号：同一份代码在 App 降级后依然相等，
//! 而重打包但版本号没变时也能被发现。旧 helper 是否支持 `restart` 只看它
//! 认不认识这个方法（`bad_request` = 旧版），不看它自报的构建号。
//!
//! 原则（PM 2026-11-05）：
//! - 磁盘文件验签不过 → 绝不重启、不执行，报 `file_invalid`；
//! - 运行中 helper 的 cdhash 用 pid 从系统取，不信它自己报的值；
//! - 不自动回滚特权二进制；失败就标记，本次不再重试。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::backend::{TunBackend, TunLease};

const POLL_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// 等隧道断开再换 helper 时，多久问一次后端。
///
/// 必须独立于 `POLL_INTERVAL`：那个同时被 `poll_until_fresh` 用，10 秒期限内
/// 要保持 1 秒粒度。这条等待是**无上限**的（pending-until-disconnect：TUN
/// 一直连着就一直等），所以每分钟只该问几次后端——每次都走 XPC `status`，
/// 1 秒一拍会在稳态持续几小时（2026-11-25 Tess 定位到这条噪音）。
const DISCONNECT_POLL_INTERVAL: Duration = Duration::from_secs(5);
/// TUN 断开后再等这么久才换 helper，避开连接刚结束的清理窗口。
const PENDING_AFTER_DISCONNECT: Duration = Duration::from_secs(5);
const PERIODIC_CHECK: Duration = Duration::from_secs(6 * 60 * 60);
/// 启动时登记 presence 的快速重试次数与间隔。
///
/// helper 的宽限期从**旧租约断开**那一刻开始算，而 App 冷启动本身要约 3 秒。
/// 晚登记就可能落进「旧 helper 已判租约丢失」的窗口，隧道被拆（2026-11-25）。
/// 首轮放在后台线程最前面，失败（未安装/未批准/launchd 正在拉起）只快速重试
/// 几次就交给 6 小时周期：不拖慢启动，也不弹任何窗口。
const PRESENCE_RETRY_ATTEMPTS: u32 = 3;
const PRESENCE_RETRY_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HelperState {
    Running,
    NotRunning,
    Stale,
    StartFailed,
    FileInvalid,
}

impl HelperState {
    pub fn as_str(self) -> &'static str {
        match self {
            HelperState::Running => "running",
            HelperState::NotRunning => "not_running",
            HelperState::Stale => "stale",
            HelperState::StartFailed => "start_failed",
            HelperState::FileInvalid => "file_invalid",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HelperInfo {
    pub running_build: Option<String>,
    pub expected_build: String,
    pub stale: bool,
    pub state: HelperState,
    pub needs_admin_restart: bool,
    /// SMAppService 注册态，取值同 `privilege::HelperStatus::as_str()`：
    /// `enabled` / `requires_approval` / `not_registered` / `not_found` / `unsupported`。
    /// 只读查询，不触发注册；非 macOS 恒为 `unsupported`。
    pub registration: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HelperRestartReport {
    pub ok: bool,
    pub restarted: bool,
    pub needs_admin_restart: bool,
    /// helper 正在执行 start，restart 被拒；稍后重试即可，不是故障。
    pub busy: bool,
}

#[derive(Default)]
struct PendingGate {
    /// TUN 已经断开的时刻；TUN 重新跑起来就清空。
    stopped_at: Option<Instant>,
}

impl PendingGate {
    /// TUN 在跑 → 不执行；断开后等满 `after` 才允许执行。
    fn ready(&mut self, tun_running: bool, now: Instant, after: Duration) -> bool {
        if tun_running {
            self.stopped_at = None;
            return false;
        }
        let stopped = *self.stopped_at.get_or_insert(now);
        now.saturating_duration_since(stopped) >= after
    }
}

#[derive(Default)]
struct Flags {
    /// 本次进程生命周期内已经失败过：不再自动重试。
    start_failed: bool,
    /// 管理员授权只尝试一次。
    #[cfg(target_os = "macos")]
    admin_attempted: bool,
    /// 静默路径发现旧 helper 不认识 `restart`：等用户真正请求 TUN 时再要授权。
    #[cfg(target_os = "macos")]
    admin_required: bool,
    /// 最近一次换新的失败原因。连接路径原样带回，不再统一说成「需要管理员授权」。
    last_failure: Option<(String, &'static str)>,
}

pub struct HelperUpdater {
    backend: Arc<dyn TunBackend>,
    flags: Mutex<Flags>,
    /// App 启动到退出的 presence 租约。进程结束时内核关闭连接，helper 据此
    /// 在宽限期（helper 侧 `LEASE_LOSS_GRACE`，当前 20 秒）后停隧道并退出——
    /// 崩溃/强杀也一样。
    presence: Mutex<Option<TunLease>>,
    /// 串行化「查了没有 → 去建」这一段。没有它，并发调用会各建一条连接、
    /// 后写的那条把前一条挤掉，日志里出现两条「租约已建立」而 helper 侧
    /// 实际只该看到一条（2026-11-25 启动自检就带着两个租约）。
    presence_gate: Mutex<()>,
    /// 弹管理员授权对话框的唯一出口；测试里换成计数器。
    #[cfg(target_os = "macos")]
    admin_restart: Arc<dyn Fn() -> bool + Send + Sync>,
    /// 进程是否跑在打包后的 `.app` 里；只在构造时取一次，进程生命周期内不会变。
    #[cfg(target_os = "macos")]
    in_app_bundle: Mutex<bool>,
    #[cfg(test)]
    poll_timeout: Duration,
    /// 测试可调：等待断开后的静默期（生产固定 `PENDING_AFTER_DISCONNECT`）。
    #[cfg(test)]
    pending_after_disconnect: Duration,
    /// 测试可调：等待循环的轮询间隔（生产固定 `DISCONNECT_POLL_INTERVAL`）。
    #[cfg(test)]
    disconnect_poll_interval: Duration,
    #[cfg(test)]
    info_override: Mutex<Option<HelperInfo>>,
}

impl HelperUpdater {
    pub fn new(backend: Arc<dyn TunBackend>) -> Self {
        Self {
            backend,
            flags: Mutex::new(Flags::default()),
            presence: Mutex::new(None),
            presence_gate: Mutex::new(()),
            #[cfg(target_os = "macos")]
            admin_restart: Arc::new(macos::run_admin_restart),
            #[cfg(target_os = "macos")]
            in_app_bundle: Mutex::new(crate::privilege::smappservice::runs_in_app_bundle()),
            #[cfg(test)]
            poll_timeout: POLL_TIMEOUT,
            #[cfg(test)]
            pending_after_disconnect: PENDING_AFTER_DISCONNECT,
            #[cfg(test)]
            disconnect_poll_interval: DISCONNECT_POLL_INTERVAL,
            #[cfg(test)]
            info_override: Mutex::new(None),
        }
    }

    #[cfg(all(test, target_os = "macos"))]
    fn for_test(
        backend: Arc<dyn TunBackend>,
        admin_restart: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            backend,
            flags: Mutex::new(Flags::default()),
            presence: Mutex::new(None),
            presence_gate: Mutex::new(()),
            admin_restart,
            // 测试进程本身是裸二进制；默认按「打包后」跑，专门的用例再改。
            in_app_bundle: Mutex::new(true),
            poll_timeout: Duration::ZERO,
            pending_after_disconnect: PENDING_AFTER_DISCONNECT,
            disconnect_poll_interval: DISCONNECT_POLL_INTERVAL,
            info_override: Mutex::new(None),
        }
    }

    /// 建立 presence 租约（幂等）。helper 未安装/未批准时只记 debug，不打扰用户。
    ///
    /// 整段「查 → 建 → 写」都在 `presence_gate` 里，任何时刻最多一条租约；
    /// 并发调用只有一个会真正建连接。
    pub fn ensure_presence(&self) {
        let _gate = self.presence_gate.lock().unwrap();
        if self.presence.lock().unwrap().is_some() {
            return;
        }
        match self.backend.acquire_lease() {
            Ok(Some(lease)) => {
                *self.presence.lock().unwrap() = Some(lease);
                log::info!("presence 租约已建立");
            }
            Ok(None) => {}
            Err(error) => log::debug!("presence 租约暂时不可用：{}", error.message),
        }
    }

    /// 续租/换租但**不制造空窗**：先建新连接，成功后再放旧的。
    ///
    /// 先放后建会有一小段时间 helper 看到 0 条租约；它若正好在判「租约丢失」，
    /// 就会进入宽限期并置「正在关闭」，用户正在用的隧道随后被拆。旧连接已经
    /// 死了（helper 被外部重启）时，新连接能建起来就自动补上；建不起来则保留
    /// 旧对象，等下一轮/连接路径再换。
    ///
    /// 返回**是否新建成功**，不是「当前有没有租约」：连接路径必须知道这次
    /// 真的换到了新租约，不能拿一条可能已经失效的旧连接冒充。
    fn renew_presence(&self) -> bool {
        let _gate = self.presence_gate.lock().unwrap();
        match self.backend.acquire_lease() {
            Ok(Some(lease)) => {
                let previous = self.presence.lock().unwrap().replace(lease);
                if previous.is_none() {
                    log::info!("presence 租约已建立");
                }
                // 旧连接在锁外释放：Drop 会 cancel，helper 侧看到「一条连接断开，
                // 但租约集合仍非空」，不会触发拆隧判定。
                drop(previous);
                true
            }
            Ok(None) => false,
            Err(error) => {
                log::debug!("presence 续租暂时不可用：{}", error.message);
                false
            }
        }
    }

    /// 当前是否持有 presence 租约（只读）。
    fn has_presence(&self) -> bool {
        self.presence.lock().unwrap().is_some()
    }

    /// 随包的 helper 路径：与主程序同目录。
    pub fn expected_helper_path() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let path = exe.parent()?.join(crate::identity::helper_binary_name());
        path.is_file().then_some(path)
    }

    /// 当前状态。只读、不写盘；status 调用本身会让 launchd 按需拉起 helper。
    pub fn info(&self) -> HelperInfo {
        #[cfg(test)]
        if let Some(info) = self.info_override.lock().unwrap().clone() {
            return info;
        }

        #[cfg(not(target_os = "macos"))]
        {
            HelperInfo {
                running_build: None,
                expected_build: String::new(),
                stale: false,
                state: HelperState::NotRunning,
                needs_admin_restart: false,
                registration: "unsupported".into(),
            }
        }

        #[cfg(target_os = "macos")]
        {
            // 只读注册态：界面据此区分「待批准」与其他不可用状态。
            let registration = crate::privilege::select().status().as_str().to_string();
            let Some(path) = Self::expected_helper_path() else {
                return file_invalid(registration);
            };
            let expected = match macos::helper_file_build(&path) {
                Ok(build) => build,
                Err(detail) => {
                    log::warn!("helper 文件校验未通过（{}）：{detail}", path.display());
                    return file_invalid(registration);
                }
            };

            match self.backend.status() {
                Ok(snapshot) => {
                    // 只信系统按 pid 取到的 cdhash。helper 自报的 helper_build
                    // 只能用于诊断——用被检查方的说法当证据等于不检查。
                    let running_build = snapshot
                        .helper_pid
                        .and_then(macos::running_helper_build);
                    let (stale, state) = match running_build.as_deref() {
                        Some(build) if !cdhash_eq(build, &expected) => {
                            (true, HelperState::Stale)
                        }
                        Some(_) => (false, HelperState::Running),
                        None => {
                            log::warn!(
                                "无法确认运行中 helper 的 cdhash（pid={:?}），按需要更新处理",
                                snapshot.helper_pid
                            );
                            (true, HelperState::Stale)
                        }
                    };
                    let needs_admin_restart = match state {
                        HelperState::Running => false,
                        // 静默换不动（旧 helper）或上次失败：界面要能提前说
                        // 「连接全部流量时会请求授权」，别等点了才弹。
                        _ => {
                            let flags = self.flags.lock().unwrap();
                            flags.admin_required || flags.start_failed
                        }
                    };
                    HelperInfo {
                        running_build,
                        expected_build: expected,
                        stale,
                        state,
                        needs_admin_restart,
                        registration: registration.clone(),
                    }
                }
                Err(error) => {
                    let (start_failed, admin_required) = {
                        let flags = self.flags.lock().unwrap();
                        (flags.start_failed, flags.admin_required)
                    };
                    log::debug!("helper status 不可用：{error}");
                    HelperInfo {
                        running_build: None,
                        expected_build: expected,
                        stale: false,
                        state: if start_failed {
                            HelperState::StartFailed
                        } else {
                            HelperState::NotRunning
                        },
                        needs_admin_restart: start_failed || admin_required,
                        registration,
                    }
                }
            }
        }
    }

    /// 静默换新：启动检查与 6 小时轮询只走这条路。
    /// 旧 helper 不认识 `restart` 时**不弹管理员授权**，只记下待授权状态。
    pub fn restart_silent(&self) -> HelperRestartReport {
        let info = self.info();
        self.restart_with(info, false)
    }

    /// 用户主动请求 TUN、或显式点「重启」时才允许走这条路：旧 helper 会弹一次授权。
    pub fn restart_with_admin(&self) -> HelperRestartReport {
        let info = self.info();
        self.restart_with(info, true)
    }

    fn restart_with(&self, info: HelperInfo, allow_admin: bool) -> HelperRestartReport {
        self.flags.lock().unwrap().last_failure = None;
        if info.state == HelperState::FileInvalid {
            return HelperRestartReport {
                ok: false,
                restarted: false,
                needs_admin_restart: true,
                busy: false,
            };
        }
        let was_running = matches!(info.state, HelperState::Running | HelperState::Stale);

        match self.backend.restart() {
            Ok(()) => {}
            Err(error) if is_bad_request(&error) => {
                // 只有旧 helper 不认识 restart 才值得走管理员授权：
                // 服务没注册/未批准时 kickstart 必然失败，不能白弹一次密码框。
                log::warn!("旧 helper 不认识 restart：{}", error.message);
                if !allow_admin {
                    log::info!("后台组件待更新，需要管理员授权；等用户连接全部流量时再请求");
                    self.mark_admin_required();
                    return HelperRestartReport {
                        ok: false,
                        restarted: false,
                        needs_admin_restart: true,
                        busy: false,
                    };
                }
                #[cfg(target_os = "macos")]
                let granted = self.try_admin_restart();
                #[cfg(not(target_os = "macos"))]
                let granted = false;
                if !granted {
                    self.mark_admin_required();
                    self.flags.lock().unwrap().start_failed = true;
                    // 用户取消密码框：不是「去系统设置允许」能解决的事，单独给 reason。
                    self.record_failure(
                        "这次没有授权换新后台组件，可以再试一次。代理模式与直连仍可用。",
                        "helper_admin_cancelled",
                    );
                    return HelperRestartReport {
                        ok: false,
                        restarted: false,
                        needs_admin_restart: true,
                        busy: false,
                    };
                }
            }
            Err(error) if is_precondition_failed(&error) => {
                // helper 正在执行 start：这是暂时的忙，不是故障。
                // 不置 start_failed、不置 needs_admin；下一次检查/用户重试即可。
                log::info!("restart 被正在进行的 start 拒绝，按 busy 处理，稍后重试");
                return HelperRestartReport {
                    ok: false,
                    restarted: false,
                    needs_admin_restart: false,
                    busy: true,
                };
            }
            Err(error) => {
                log::warn!(
                    "helper restart 失败（不走管理员授权）：{}",
                    error.message
                );
                self.flags.lock().unwrap().start_failed = true;
                // 连不上特权助手、系统拒绝重启这类失败，去系统设置也解决不了：
                // 原样带回底层 message 与 code，别统一说成「需要管理员重新授权」。
                self.record_failure(error.message.clone(), error.code.ui_reason());
                return HelperRestartReport {
                    ok: false,
                    restarted: false,
                    needs_admin_restart: true,
                    busy: false,
                };
            }
        }

        let ok = self.poll_until_fresh();
        // 换映像后旧 presence 连接已断：给新 helper 续一条。先建后放，新 helper
        // 的租约集本来就是空的，失败也只是保留旧对象，不制造 0 租约窗口。
        let _ = self.renew_presence();
        {
            let mut flags = self.flags.lock().unwrap();
            if ok {
                flags.start_failed = false;
                flags.last_failure = None;
                #[cfg(target_os = "macos")]
                {
                    flags.admin_required = false;
                }
            } else {
                flags.start_failed = true;
                // 换新成功但 daemon 没起来（launchd 拉不起、崩溃循环）：
                // 这是启动失败，不是权限问题。
                flags.last_failure = Some((
                    "后台组件换新后没有启动起来，暂时不能接管全部流量。代理模式与直连仍可用。"
                        .into(),
                    "helper_start_failed",
                ));
            }
        }
        HelperRestartReport {
            ok,
            restarted: was_running,
            needs_admin_restart: !ok,
            busy: false,
        }
    }

    #[cfg(target_os = "macos")]
    fn mark_admin_required(&self) {
        self.flags.lock().unwrap().admin_required = true;
    }

    #[cfg(not(target_os = "macos"))]
    fn mark_admin_required(&self) {}

    fn record_failure(&self, message: impl Into<String>, reason: &'static str) {
        self.flags.lock().unwrap().last_failure = Some((message.into(), reason));
    }

    /// 取走最近一次换新的失败原因，供连接路径原样带回给界面。
    ///
    /// 返回 `(给用户看的中文, details.reason)`；取走即清空，同一次失败不会被
    /// 多个调用方各报一遍。`helper_admin_cancelled` 等具体归因靠它保留，
    /// 调用方不得再套一层 `proxy_*_failed` 或 `details.admin`。
    #[cfg(target_os = "macos")]
    pub fn take_failure(&self) -> Option<(String, &'static str)> {
        self.flags.lock().unwrap().last_failure.take()
    }

    /// 用户显式点「重试授权」时调用：允许再尝试一次管理员授权。
    pub fn restart_from_user(&self) -> HelperRestartReport {
        #[cfg(target_os = "macos")]
        {
            self.flags.lock().unwrap().admin_attempted = false;
        }
        self.restart_with_admin()
    }

    /// 连接 TUN 之前再比对一次：不一致就先升级；升级不成让本次连接失败。
    /// 返回 `(给用户看的中文, details.reason)`。
    pub fn ensure_current_for_connect(&self) -> Result<(), (String, &'static str)> {
        // 其它平台没有「包内 helper 映像」这回事，不参与这套检查。
        #[cfg(not(target_os = "macos"))]
        {
            return Ok(());
        }

        #[cfg(target_os = "macos")]
        {
            // 裸二进制（`tauri dev`）没有 `.app` 外壳，系统按 main bundle 解析不到
            // 这份 daemon，去系统设置点「允许」永远点不出结果。先如实说清楚，
            // 不要让它落到底下那些安装/授权文案里。
            if !*self.in_app_bundle.lock().unwrap() {
                return Err((
                    "当前是未打包的调试进程，系统不认这个后台助手；请用 bash scripts/dev/tun-dev.sh 启动打包后的 Veyl.app。代理模式与直连仍可用。"
                        .into(),
                    "dev_unbundled",
                ));
            }
            // 连接是用户主动行为：先确保注册/批准，再确认 helper 在跑。
            // 不先这一步的话，未注册时 status 失败会被误判成「需要管理员重启」。
            if let Err(error) = self.backend.ensure_available() {
                log::warn!(
                    "后台组件不可用：{}（detail={:?}）",
                    error.message,
                    error.detail
                );
                // 保留底层原因：只有确实未批准（`tun_denied`）才该引导去系统设置；
                // 安装失败、缺组件、系统不支持都在这里被打开设置也解决不了。
                return Err((error.message, error.code.ui_reason()));
            }
            // 强制换一条新租约，避免 helper 被外部重启后「有隧道、无租约」。
            // 先建后放：换失败时旧租约还在，隧道不会因为短暂 0 租约被宽限拆掉；
            // 但连接路径必须确认**这次新建成功**，否则本次连接失败（不是拿旧
            // 连接冒充——它可能正是 helper 重启前的那条死连接）。
            let info = self.info();
            match info.state {
                HelperState::Running => {
                    if !self.renew_presence() {
                        return Err((
                            "无法建立后台组件会话租约，暂时不能接管全部流量。代理模式与直连仍可用。"
                                .into(),
                            "helper_lease_unavailable",
                        ));
                    }
                    Ok(())
                }
                HelperState::FileInvalid => Err((
                    "后台组件文件不可用（验签未通过），请重新安装 Veyl。代理模式与直连仍可用。"
                        .into(),
                    "helper_file_invalid",
                )),
                // 用户这次确实要用全部流量：允许在这里弹一次管理员授权。
                // 静默路径失败过（旧 helper）时，正是这一下把它换新。
                HelperState::StartFailed | HelperState::NotRunning | HelperState::Stale => {
                    let report = self.restart_with_admin();
                    if report.ok {
                        Ok(())
                    } else if report.busy {
                        Err((
                            "后台组件正在准备，请稍后再试。代理模式与直连仍可用。".into(),
                            "helper_busy",
                        ))
                    } else {
                        // 用户取消授权、daemon 起不来、连不上特权助手是不同的问题，
                        // 各带各的 message 与 reason，不要再统一说成「需要管理员授权」。
                        Err(self.take_failure().unwrap_or_else(|| {
                            (
                                "后台组件没能换新，暂时不能接管全部流量。代理模式与直连仍可用。"
                                    .into(),
                                "helper_start_failed",
                            )
                        }))
                    }
                }
            }
        }
    }

    /// 后台检查：启动后一次 + 每 6 小时一次。TUN 在跑时等断开 5 秒再换。
    ///
    /// **只走静默路径**：用户可能根本不用全部流量，不能因为 helper 待更新就在
    /// 启动时弹 root 密码框。旧 helper 只记 `needs_admin_restart`，等用户请求
    /// TUN（或自己点「重启」）时再授权。
    pub fn check_and_upgrade(&self) {
        // 每轮都续租：helper 被外部重启/空闲退出过也能自动补上。
        // 必须用 renew（先建后放）：先放后建的那一瞬 helper 会看到 0 条租约，
        // 正在跑的隧道就可能被按「租约丢失」拆掉。
        let _ = self.renew_presence();
        let info = self.info();
        if info.state != HelperState::Stale {
            return;
        }

        // 状态未知时不能猜成「没在跑」：猜错就会在隧道运行时重启 helper。
        let running = match self.tun_running() {
            Some(running) => running,
            None => {
                log::warn!("无法确认 TUN 运行状态，跳过本轮 helper 换新");
                return;
            }
        };
        if running {
            log::info!("helper 需要升级，TUN 正在运行；等断开 5 秒后执行");
            // 没有上限：TUN 一直连着就一直等，用户断开满静默期后才换 helper
            // （pending-until-disconnect，§3.4）。因此按 `DISCONNECT_POLL_INTERVAL`
            // 慢拍，别用 1 秒的 `POLL_INTERVAL`——那是 start 升级判定的粒度。
            #[cfg(test)]
            let after = self.pending_after_disconnect;
            #[cfg(not(test))]
            let after = PENDING_AFTER_DISCONNECT;
            #[cfg(test)]
            let poll = self.disconnect_poll_interval;
            #[cfg(not(test))]
            let poll = DISCONNECT_POLL_INTERVAL;
            let mut gate = PendingGate::default();
            loop {
                let current = self.tun_running();
                if current.is_none() {
                    log::debug!("等待断开时无法确认 TUN 状态，按仍在运行处理");
                }
                // 未知按「可能在跑」处理：宁可多等一轮，也不在隧道跑着时换 helper。
                if gate.ready(current.unwrap_or(true), Instant::now(), after) {
                    break;
                }
                std::thread::sleep(poll);
            }
            // 等待期间可能已经换过：再判一次，避免无谓重启。
            if self.info().state == HelperState::Running {
                return;
            }
        }

        let report = self.restart_silent();
        log::info!(
            "helper 自助升级 ok={} restarted={} needs_admin={} busy={}",
            report.ok,
            report.restarted,
            report.needs_admin_restart,
            report.busy
        );
    }

    /// 启动后台检查线程：**先登记 presence**，之后每 6 小时一次。
    ///
    /// 不再先等 3 秒：旧租约在旧 App 收到 SIGTERM 时就开始计时，App 冷启动本身
    /// 又要 3 秒左右，晚登记会把新实例落到实处（2026-11-25：新租约比 helper 的
    /// 宽限晚 0.69 秒，隧道被拆、启动自检测速全部失败）。这里立刻建，建不上
    /// （未安装/未批准/launchd 正在拉起）只快速重试几次，整段都在后台线程，
    /// 不阻塞 UI、不弹窗。
    pub fn spawn_background(self: &Arc<Self>) {
        let updater = Arc::clone(self);
        std::thread::spawn(move || {
            for attempt in 0..PRESENCE_RETRY_ATTEMPTS {
                updater.ensure_presence();
                if updater.has_presence() {
                    break;
                }
                if attempt + 1 < PRESENCE_RETRY_ATTEMPTS {
                    std::thread::sleep(PRESENCE_RETRY_INTERVAL);
                }
            }
            loop {
                updater.check_and_upgrade();
                std::thread::sleep(PERIODIC_CHECK);
            }
        });
    }

    /// TUN 是否在运行。`None` = 状态拿不到（XPC 瞬时失败/助手不在），
    /// 调用方不能把它当成「没在跑」——那会在隧道运行时误触发换新。
    fn tun_running(&self) -> Option<bool> {
        self.backend
            .status()
            .ok()
            .map(|snapshot| snapshot.running)
    }

    fn poll_until_fresh(&self) -> bool {
        #[cfg(test)]
        let timeout = self.poll_timeout;
        #[cfg(not(test))]
        let timeout = POLL_TIMEOUT;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            std::thread::sleep(POLL_INTERVAL);
            if self.info().state == HelperState::Running {
                return true;
            }
        }
        false
    }

    /// 唯一一次管理员授权。密码由系统弹窗收集，不落盘、不进参数、不进日志。
    #[cfg(target_os = "macos")]
    fn try_admin_restart(&self) -> bool {
        {
            let mut flags = self.flags.lock().unwrap();
            if flags.admin_attempted {
                return false;
            }
            flags.admin_attempted = true;
        }
        (self.admin_restart)()
    }
}

#[cfg(target_os = "macos")]
fn file_invalid(registration: String) -> HelperInfo {
    HelperInfo {
        running_build: None,
        expected_build: String::new(),
        stale: false,
        state: HelperState::FileInvalid,
        needs_admin_restart: true,
        registration,
    }
}

/// cdhash 比较：只比内容，不用版本号；大小写归一。
pub fn cdhash_eq(left: &str, right: &str) -> bool {
    !left.is_empty()
        && !right.is_empty()
        && left.trim().eq_ignore_ascii_case(right.trim())
}

fn wire_code(error: &crate::backend::TunError) -> Option<&str> {
    error
        .detail
        .as_ref()
        .and_then(|detail| detail.get("wire_code"))
        .and_then(|code| code.as_str())
}

fn is_bad_request(error: &crate::backend::TunError) -> bool {
    wire_code(error) == Some("bad_request")
}

fn is_precondition_failed(error: &crate::backend::TunError) -> bool {
    wire_code(error) == Some("precondition_failed")
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{c_char, c_void, CString};
    use std::path::Path;

    /// 授权对话框正文，`docs/design/platform-runtime/design.md`「后台组件更新与看门狗」定稿。
    /// 标题从 Monterey 起固定是 "osascript"（经 osascript 调用的已知限制），
    /// 所以身份说明和「哪些功能不受影响」必须写在正文里。
    pub(super) const ADMIN_PROMPT: &str = "Veyl 更新后台组件，它负责让「全部流量」走 VPN。不是新权限，只用于这个功能，这次之后不再需要手动授权；代理模式不需要授权。";

    /// AppleScript 字符串字面量：`"` 与 `\` 必须转义；中文引号「」是普通字符。
    pub(super) fn applescript_quote(text: &str) -> String {
        let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    }

    /// 管理员重启：唯一会弹系统密码框的地方。
    ///
    /// 密码只进系统对话框；这里只根据退出码与「用户取消」标记记录，
    /// 绝不把 stderr 原文写进日志。
    pub(super) fn run_admin_restart() -> bool {
        let script = format!(
            "do shell script \"/bin/launchctl kickstart -k system/{}\" with prompt {} with administrator privileges",
            crate::identity::mach_service(),
            applescript_quote(ADMIN_PROMPT)
        );
        match std::process::Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(&script)
            .output()
        {
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let cancelled = stderr.contains("-128") || stderr.contains("User canceled");
                if cancelled {
                    log::info!("管理员授权被用户取消（-128），本次不自动重试；界面可重试授权");
                } else {
                    log::info!("管理员重启 helper 结束 exit={:?}", output.status.code());
                }
                output.status.success()
            }
            Err(error) => {
                log::warn!("调用 osascript 失败：{error}");
                false
            }
        }
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: *const c_void,
            buffer: *const u8,
            buf_len: isize,
            is_directory: bool,
        ) -> *const c_void;
        fn CFStringCreateWithCString(
            allocator: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFStringGetLength(value: *const c_void) -> isize;
        fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
        fn CFStringGetCString(
            value: *const c_void,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> bool;
        fn CFNumberCreate(
            allocator: *const c_void,
            number_type: i32,
            value: *const c_void,
        ) -> *const c_void;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            count: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFDictionaryGetValue(dictionary: *const c_void, key: *const c_void) -> *const c_void;
        fn CFDataGetLength(data: *const c_void) -> isize;
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFRelease(value: *const c_void);
    }

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SecStaticCodeCreateWithPath(
            path: *const c_void,
            flags: u32,
            code: *mut *const c_void,
        ) -> i32;
        fn SecStaticCodeCheckValidity(
            code: *const c_void,
            flags: u32,
            requirement: *const c_void,
        ) -> i32;
        fn SecRequirementCreateWithString(
            text: *const c_void,
            flags: u32,
            requirement: *mut *const c_void,
        ) -> i32;
        fn SecCodeCopyGuestWithAttributes(
            host: *const c_void,
            attributes: *const c_void,
            flags: u32,
            code: *mut *const c_void,
        ) -> i32;
        fn SecCodeCopySigningInformation(
            code: *const c_void,
            flags: u32,
            information: *mut *const c_void,
        ) -> i32;
        // Security 按 CFString 键查字典，依赖字典本身带键回调；传 null 回调的
        // 字典它查不到 pid，直接返回 errSecCSGuestInvalid(-67067)。
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
    }

    const UTF8: u32 = 0x0800_0100;
    /// kSecCSSigningInformation
    const SIGNING_INFORMATION: u32 = 2;
    /// kCFNumberSInt32Type
    const SINT32: i32 = 3;

    fn cfstring(value: &str) -> *const c_void {
        let Ok(text) = CString::new(value) else {
            return std::ptr::null();
        };
        unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) }
    }

    fn cfstring_value(value: *const c_void) -> Option<String> {
        if value.is_null() {
            return None;
        }
        unsafe {
            let length = CFStringGetLength(value);
            if length <= 0 {
                return None;
            }
            let size = CFStringGetMaximumSizeForEncoding(length, UTF8) + 1;
            let mut buffer = vec![0u8; size as usize];
            let ok = CFStringGetCString(value, buffer.as_mut_ptr() as *mut c_char, size, UTF8);
            if !ok {
                return None;
            }
            let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
            String::from_utf8(buffer[..end].to_vec()).ok()
        }
    }

    fn dict_string(dict: *const c_void, key: &str) -> Option<String> {
        if dict.is_null() {
            return None;
        }
        let key_ref = cfstring(key);
        if key_ref.is_null() {
            return None;
        }
        let value = unsafe { CFDictionaryGetValue(dict, key_ref) };
        let text = cfstring_value(value);
        unsafe { CFRelease(key_ref) };
        text
    }

    fn unique_hex(info: *const c_void) -> Option<String> {
        if info.is_null() {
            return None;
        }
        let key = cfstring("unique");
        if key.is_null() {
            return None;
        }
        let data = unsafe { CFDictionaryGetValue(info, key) };
        unsafe { CFRelease(key) };
        if data.is_null() {
            return None;
        }
        unsafe {
            let length = CFDataGetLength(data);
            if length <= 0 {
                return None;
            }
            let bytes = CFDataGetBytePtr(data);
            if bytes.is_null() {
                return None;
            }
            Some(
                (0..length as usize)
                    .map(|index| format!("{:02x}", *bytes.add(index)))
                    .collect(),
            )
        }
    }

    fn signing_info(code: *const c_void) -> Option<*const c_void> {
        let mut info: *const c_void = std::ptr::null();
        let status = unsafe { SecCodeCopySigningInformation(code, SIGNING_INFORMATION, &mut info) };
        (status == 0 && !info.is_null()).then_some(info)
    }

    fn helper_requirement() -> String {
        format!(
            "anchor apple generic and identifier \"{}\" and certificate leaf[subject.OU] = \"{}\"",
            crate::identity::helper_binary_name(),
            crate::protocol::team_id()
        )
    }

    /// 磁盘文件：先验签（Team + identifier），再取 cdhash。
    pub(super) fn helper_file_build(path: &Path) -> Result<String, String> {
        use std::os::unix::fs::PermissionsExt;

        let metadata = std::fs::metadata(path).map_err(|error| format!("读不到文件：{error}"))?;
        if !metadata.is_file() {
            return Err("不是普通文件".into());
        }
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err("没有可执行权限".into());
        }

        let text = path.to_string_lossy().to_string();
        // SAFETY: 所有 CF/Sec 对象都在本函数内释放。
        unsafe {
            let url = CFURLCreateFromFileSystemRepresentation(
                std::ptr::null(),
                text.as_ptr(),
                text.len() as isize,
                false,
            );
            if url.is_null() {
                return Err("无法构造文件 URL".into());
            }
            let mut code: *const c_void = std::ptr::null();
            let status = SecStaticCodeCreateWithPath(url, 0, &mut code);
            CFRelease(url);
            if status != 0 || code.is_null() {
                return Err(format!("读不到代码签名（OSStatus {status}）"));
            }

            let requirement_text = cfstring(&helper_requirement());
            let mut requirement: *const c_void = std::ptr::null();
            let status = if requirement_text.is_null() {
                -1
            } else {
                SecRequirementCreateWithString(requirement_text, 0, &mut requirement)
            };
            if !requirement_text.is_null() {
                CFRelease(requirement_text);
            }
            if status != 0 || requirement.is_null() {
                CFRelease(code);
                return Err(format!("签名要求字符串无效（OSStatus {status}）"));
            }
            // kSecCSCheckAllArchitectures
            let valid = SecStaticCodeCheckValidity(code, 1, requirement);
            CFRelease(requirement);
            if valid != 0 {
                CFRelease(code);
                return Err(format!("签名不满足我们的要求（OSStatus {valid}）"));
            }

            let info = signing_info(code);
            let build = info.and_then(unique_hex);
            if let Some(info) = info {
                CFRelease(info);
            }
            CFRelease(code);
            build.ok_or_else(|| "取不到 cdhash".into())
        }
    }

    /// 运行中的 helper：按 pid 取 cdhash，并核对 identifier 与 Team。
    pub(super) fn running_helper_build(pid: u32) -> Option<String> {
        let pid_value = pid as i32;
        unsafe {
            let key = cfstring("pid");
            let value = CFNumberCreate(
                std::ptr::null(),
                SINT32,
                &pid_value as *const i32 as *const c_void,
            );
            if key.is_null() || value.is_null() {
                if !key.is_null() {
                    CFRelease(key);
                }
                if !value.is_null() {
                    CFRelease(value);
                }
                return None;
            }
            let keys = [key];
            let values = [value];
            // 必须用 CFType 回调。传 null 回调时字典没有键比较能力，Security 按
            // "pid" 查不到，直接返回 errSecCSGuestInvalid(-67067)——命令行探针对
            // 同一个 pid 用标准回调就能正常取到签名，是这段差异暴露了原因。
            // 回调会 retain，所以两个对象在调用后再释放是安全的。
            let attributes = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks),
                std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks),
            );
            if attributes.is_null() {
                CFRelease(key);
                CFRelease(value);
                return None;
            }

            let mut code: *const c_void = std::ptr::null();
            let status =
                SecCodeCopyGuestWithAttributes(std::ptr::null(), attributes, 0, &mut code);
            CFRelease(attributes);
            CFRelease(value);
            CFRelease(key);
            if status != 0 || code.is_null() {
                // 这个调用失败会直接导致「判定为过期 → 重启 → 仍读不到 → 连接失败」，
                // 必须把 OSStatus 留下，否则只能看到「无法确认 cdhash」这一句。
                log::warn!(
                    "读取运行中 helper 的代码签名失败 pid={pid} status={status} null={}",
                    code.is_null()
                );
                return None;
            }

            let info = signing_info(code);
            let build = info.and_then(|info| {
                let identifier = dict_string(info, "identifier");
                let team = dict_string(info, "teamid");
                let matches = identifier.as_deref() == Some(crate::identity::helper_binary_name())
                    && team.as_deref() == Some(crate::protocol::team_id());
                if matches {
                    unique_hex(info)
                } else {
                    log::warn!(
                        "运行中 helper 的签名对不上 identifier={identifier:?} team={team:?}"
                    );
                    None
                }
            });
            if let Some(info) = info {
                CFRelease(info);
            }
            CFRelease(code);
            build
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cdhash_comparison_ignores_case_but_not_content() {
        assert!(cdhash_eq("AABB", "aabb"));
        assert!(cdhash_eq(" aabb ", "aabb"));
        assert!(!cdhash_eq("aabb", "aacc"));
        assert!(!cdhash_eq("", ""));
        assert!(!cdhash_eq("aabb", ""));
    }

    /// 注册态五个取值原样透出，界面按它区分「待批准」。
    #[test]
    fn helper_info_serializes_registration_verbatim() {
        for registration in [
            "enabled",
            "requires_approval",
            "not_registered",
            "not_found",
            "unsupported",
        ] {
            let info = HelperInfo {
                running_build: None,
                expected_build: "build".into(),
                stale: false,
                state: HelperState::NotRunning,
                needs_admin_restart: false,
                registration: registration.into(),
            };
            let value = serde_json::to_value(&info).unwrap();
            assert_eq!(value["registration"], registration);
        }
    }

    /// 升级必须等 TUN 断开 5 秒，不能在连接期间换 helper。
    #[test]
    fn helper_upgrade_waits_for_disconnect_then_five_seconds() {
        let base = Instant::now();
        let mut gate = PendingGate::default();

        assert!(!gate.ready(true, base, PENDING_AFTER_DISCONNECT), "TUN 在跑时不能升级");
        assert!(!gate.ready(false, base, PENDING_AFTER_DISCONNECT), "刚断开，开始计时");
        assert!(
            !gate.ready(false, base + Duration::from_secs(4), PENDING_AFTER_DISCONNECT),
            "不到 5 秒不执行"
        );
        assert!(
            gate.ready(false, base + PENDING_AFTER_DISCONNECT, PENDING_AFTER_DISCONNECT),
            "满 5 秒才执行"
        );

        // 又连上了：重新计时。
        assert!(!gate.ready(true, base + Duration::from_secs(6), PENDING_AFTER_DISCONNECT));
        assert!(!gate.ready(false, base + Duration::from_secs(7), PENDING_AFTER_DISCONNECT));
        assert!(!gate.ready(false, base + Duration::from_secs(11), PENDING_AFTER_DISCONNECT));
        assert!(gate.ready(false, base + Duration::from_secs(12), PENDING_AFTER_DISCONNECT));
    }

    /// 旧 helper 的 `bad_request` 必须被识别成版本协商，不是内部错误。
    #[test]
    fn a_bad_request_marks_an_old_helper() {
        let error = crate::backend::TunError::new(
            crate::backend::TunErrorCode::BadRequest,
            "未知方法 restart",
        )
        .with_detail(serde_json::json!({ "wire_code": "bad_request" }));
        assert!(is_bad_request(&error));

        let other = crate::backend::TunError::new(
            crate::backend::TunErrorCode::TunStartFailed,
            "启动失败",
        )
        .with_detail(serde_json::json!({ "wire_code": "tun_start_failed" }));
        assert!(!is_bad_request(&other));
    }

    /// helper 正在 start 时 restart 被拒：busy/可重试，绝不能当成需要管理员授权。
    #[test]
    fn precondition_failed_is_busy_not_an_admin_problem() {
        let error = crate::backend::TunError::new(
            crate::backend::TunErrorCode::TunStartFailed,
            "正在启动连接",
        )
        .with_detail(serde_json::json!({ "wire_code": "precondition_failed" }));

        assert!(is_precondition_failed(&error));
        assert!(!is_bad_request(&error), "不能被当成旧 helper");
    }

    /// 授权弹窗正文必须自带身份说明（标题固定是 osascript），且能安全嵌进 AppleScript。
    #[cfg(target_os = "macos")]
    #[test]
    fn the_admin_prompt_is_an_identity_statement() {
        let prompt = macos::ADMIN_PROMPT;
        assert!(prompt.contains("Veyl"));
        assert!(prompt.contains("后台组件"));
        assert!(
            prompt.contains("代理模式不需要授权"),
            "要明确说出不受影响的功能，用户才不会以为自己装了什么"
        );
        assert!(
            !prompt.contains('"') && !prompt.contains('\\'),
            "正文里的引号/反斜杠要转义，别直接拼进脚本"
        );
        assert_eq!(macos::applescript_quote(prompt), format!("\"{prompt}\""));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn applescript_strings_escape_quotes_and_backslashes() {
        assert_eq!(macos::applescript_quote(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    /// 授权时机（PM 2026-11-06）：只用代理模式的用户，启动时不能被弹 root 密码。
    #[cfg(target_os = "macos")]
    mod admin_restart_tests {
        use super::super::*;
        use crate::backend::{StartReply, TunError, TunErrorCode, TunSnapshot};
        use crate::privilege::HelperStatus;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum RestartReply {
            /// 新 helper，认识 `restart`。
            Supported,
            /// 旧 helper，回 `bad_request`。
            OldHelper,
            /// daemon 崩了 / launchd 拉不起：连不上特权助手。
            Unreachable,
        }

        struct FakeBackend {
            reply: RestartReply,
            /// `None` = 组件可用；`Some(code)` = `ensure_available` 报这个错误。
            ensure_error: Option<TunErrorCode>,
            /// status 的脚本：依次弹出；空了回 `running=false`。
            status_script: std::sync::Mutex<std::collections::VecDeque<Result<bool, TunErrorCode>>>,
            /// `restart` 被调用的次数。
            restarts: Arc<AtomicUsize>,
        }

        fn fake_backend(reply: RestartReply) -> FakeBackend {
            FakeBackend {
                reply,
                ensure_error: None,
                status_script: std::sync::Mutex::new(std::collections::VecDeque::new()),
                restarts: Arc::new(AtomicUsize::new(0)),
            }
        }

        fn fake_backend_with(reply: RestartReply, ensure_error: Option<TunErrorCode>) -> FakeBackend {
            let mut backend = fake_backend(reply);
            backend.ensure_error = ensure_error;
            backend
        }

        fn snapshot_with_running(running: bool) -> TunSnapshot {
            TunSnapshot {
                running,
                pid: None,
                clash_api: None,
                since: None,
                last_error: None,
                dns_hijack: Default::default(),
                helper_build: None,
                helper_version: None,
                helper_pid: None,
            }
        }

        impl TunBackend for FakeBackend {
            fn availability(&self) -> Result<HelperStatus, TunError> {
                Ok(HelperStatus::Enabled)
            }

            fn ensure_available(&self) -> Result<HelperStatus, TunError> {
                match self.ensure_error {
                    Some(code) => Err(TunError::new(code, "安装后台助手失败")),
                    None => Ok(HelperStatus::Enabled),
                }
            }

            fn start(&self, _config: &str) -> Result<StartReply, TunError> {
                unreachable!("测试不启动隧道")
            }

            fn stop(&self) -> Result<(), TunError> {
                Ok(())
            }

            fn status(&self) -> Result<TunSnapshot, TunError> {
                let next = self.status_script.lock().unwrap().pop_front();
                match next {
                    Some(Ok(running)) => Ok(snapshot_with_running(running)),
                    Some(Err(code)) => Err(TunError::new(code, "status 暂时不可用")),
                    None => Ok(snapshot_with_running(false)),
                }
            }

            fn restart(&self) -> Result<(), TunError> {
                self.restarts.fetch_add(1, Ordering::SeqCst);
                match self.reply {
                    RestartReply::Supported => Ok(()),
                    RestartReply::OldHelper => {
                        Err(TunError::new(TunErrorCode::BadRequest, "未知方法 restart")
                            .with_detail(serde_json::json!({ "wire_code": "bad_request" })))
                    }
                    RestartReply::Unreachable => Err(TunError::new(
                        TunErrorCode::HelperMissing,
                        "连不上特权助手，接管全部流量需要它",
                    )),
                }
            }
        }

        /// cdhash 不一致、且还不知道 helper 认不认识 `restart`。
        fn stale_info() -> HelperInfo {
            HelperInfo {
                running_build: Some("old".into()),
                expected_build: "new".into(),
                stale: true,
                state: HelperState::Stale,
                needs_admin_restart: false,
                registration: "enabled".into(),
            }
        }

        /// 返回更新器与「管理员授权被调用次数」。授权一律模拟用户取消，
        /// 好验证「一次会话只弹一次」。
        fn updater_with_backend(
            reply: RestartReply,
        ) -> (HelperUpdater, Arc<FakeBackend>, Arc<AtomicUsize>) {
            let calls = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&calls);
            let backend = Arc::new(fake_backend(reply));
            let updater = HelperUpdater::for_test(
                backend.clone(),
                Arc::new(move || {
                    counter.fetch_add(1, Ordering::SeqCst);
                    false
                }),
            );
            *updater.info_override.lock().unwrap() = Some(stale_info());
            (updater, backend, calls)
        }

        fn updater(reply: RestartReply) -> (HelperUpdater, Arc<AtomicUsize>) {
            let (updater, _backend, calls) = updater_with_backend(reply);
            (updater, calls)
        }

        /// 启动时与 6 小时轮询：旧 helper 也绝不调用 osascript，只记待授权。
        #[test]
        fn background_checks_never_ask_for_admin_on_an_old_helper() {
            let (updater, calls) = updater(RestartReply::OldHelper);
            updater.check_and_upgrade();
            assert_eq!(calls.load(Ordering::SeqCst), 0, "启动检查不能弹密码框");
            assert!(
                updater.flags.lock().unwrap().admin_required,
                "静默换不动时要记下 needs_admin_restart，界面才能提前提示"
            );
        }

        /// 状态拿不到时不能猜成「没在跑」：跳过本轮换新，不重启、不弹授权。
        #[test]
        fn an_unknown_tun_state_skips_the_upgrade() {
            let (updater, backend, calls) = updater_with_backend(RestartReply::Supported);
            backend
                .status_script
                .lock()
                .unwrap()
                .push_back(Err(TunErrorCode::TransportError));

            updater.check_and_upgrade();

            assert_eq!(
                backend.restarts.load(Ordering::SeqCst),
                0,
                "状态未知时不能重启 helper"
            );
            assert_eq!(calls.load(Ordering::SeqCst), 0);
        }

        /// 等待断开期间状态短暂拿不到：按「仍在跑」继续等，真的断开后才换新。
        #[test]
        fn an_unknown_state_while_waiting_still_waits_for_disconnect() {
            let (mut updater, backend, _calls) = updater_with_backend(RestartReply::Supported);
            // 把静默期与轮询压到毫秒级，测试不必真等 5 秒。
            updater.pending_after_disconnect = Duration::from_millis(1);
            updater.disconnect_poll_interval = Duration::from_millis(1);
            {
                let mut script = backend.status_script.lock().unwrap();
                script.push_back(Ok(true)); // 初始：正在跑
                script.push_back(Err(TunErrorCode::TransportError)); // 等待中：状态未知
                script.push_back(Ok(false)); // 真的断开了
            }

            updater.check_and_upgrade();

            assert_eq!(
                backend.restarts.load(Ordering::SeqCst),
                1,
                "未知不能阻止等待；断开后应换新"
            );
        }

        /// 用户真正请求 TUN 时允许弹一次；用户取消后不再反复弹。
        #[test]
        fn connecting_all_traffic_asks_for_admin_exactly_once() {
            let (updater, calls) = updater(RestartReply::OldHelper);
            let first = updater.ensure_current_for_connect();
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            let (message, reason) = first.expect_err("授权被取消时本次连接要失败");
            // 取消密码框不是「去系统设置允许」，两者不能共用一个 reason。
            assert_eq!(reason, "helper_admin_cancelled");
            assert_ne!(reason, "tun_denied");
            assert!(message.contains("这次没有授权"));

            let second = updater.ensure_current_for_connect();
            assert_eq!(calls.load(Ordering::SeqCst), 1, "同一次会话不再弹第二次");
            assert!(second.is_err());

            // 设置页显式点「重试授权」是用户主动行为，允许再弹一次。
            let _ = updater.restart_from_user();
            assert_eq!(calls.load(Ordering::SeqCst), 2);
        }

        /// daemon 起不来时 `restart` 直接报错：底层 message 与码要原样带回，
        /// 不能报成「需要管理员去系统设置授权」——开关本来就是开的。
        #[test]
        fn a_failed_restart_keeps_the_backend_reason() {
            let (updater, _calls) = updater(RestartReply::Unreachable);
            let (message, reason) = updater
                .ensure_current_for_connect()
                .expect_err("连不上特权助手时连接必须失败");
            assert_eq!(reason, "helper_missing");
            assert_ne!(reason, "helper_admin_cancelled");
            assert_eq!(message, "连不上特权助手，接管全部流量需要它");
        }

        /// 用户还没批准：保留 `tun_denied`，界面据此弹「打开系统设置」引导。
        #[test]
        fn a_pending_approval_keeps_tun_denied() {
            let updater = HelperUpdater::for_test(
                Arc::new(fake_backend_with(
                    RestartReply::Supported,
                    Some(TunErrorCode::TunDenied),
                )),
                Arc::new(|| false),
            );
            let (_message, reason) = updater
                .ensure_current_for_connect()
                .expect_err("未批准时连接必须失败");
            assert_eq!(reason, "tun_denied");
        }

        /// 缺组件 / 安装失败都不能伪装成「未批准」：去系统设置点了也没用。
        #[test]
        fn a_missing_or_uninstallable_helper_keeps_its_own_reason() {
            for code in [
                TunErrorCode::HelperMissing,
                TunErrorCode::HelperInstallFailed,
            ] {
                let updater = HelperUpdater::for_test(
                    Arc::new(fake_backend_with(RestartReply::Supported, Some(code))),
                    Arc::new(|| false),
                );
                let (_message, reason) = updater
                    .ensure_current_for_connect()
                    .expect_err("组件不可用时连接必须失败");
                assert_eq!(reason, code.ui_reason(), "底层原因不能被吞掉");
                assert_ne!(reason, "tun_denied", "这不是权限问题，不要引导去系统设置");
            }
        }

        /// 裸二进制（`tauri dev`）下系统不认这份 daemon：必须独立成一个 reason，
        /// 并且抢在前面——否则会被「安装失败」的文案盖住，用户照做还是连不上。
        #[test]
        fn an_unbundled_dev_process_reports_dev_unbundled() {
            let updater = HelperUpdater::for_test(
                Arc::new(fake_backend_with(
                    RestartReply::Supported,
                    Some(TunErrorCode::HelperInstallFailed),
                )),
                Arc::new(|| false),
            );
            *updater.in_app_bundle.lock().unwrap() = false;
            let (message, reason) = updater
                .ensure_current_for_connect()
                .expect_err("未打包时连接必须失败");
            assert_eq!(reason, "dev_unbundled");
            assert!(message.contains("bash scripts/dev/tun-dev.sh"));
            assert!(!message.contains("系统设置"), "未打包时点系统设置没用");
        }

        /// 组件在跑但租约建立失败：这是会话问题，不是权限问题，
        /// 不能复用权限类 reason 让界面去弹「打开系统设置」。
        #[test]
        fn a_lost_lease_has_its_own_reason() {
            let updater = HelperUpdater::for_test(
                Arc::new(fake_backend(RestartReply::Supported)),
                Arc::new(|| false),
            );
            *updater.info_override.lock().unwrap() = Some(HelperInfo {
                running_build: Some("new".into()),
                expected_build: "new".into(),
                stale: false,
                state: HelperState::Running,
                needs_admin_restart: false,
                registration: "enabled".into(),
            });
            // FakeBackend 走默认 acquire_lease：返回 Ok(None)，租约建立不起来。
            let (message, reason) = updater
                .ensure_current_for_connect()
                .expect_err("租约失败时连接必须失败");
            assert_eq!(reason, "helper_lease_unavailable");
            assert_ne!(reason, "tun_denied", "这不是权限问题");
            assert!(message.contains("无法建立后台组件会话租约"));
        }

        /// helper 认识 `restart` 时，两条路径都不该弹授权。
        #[test]
        fn a_current_helper_never_asks_for_admin() {
            let (updater, calls) = updater(RestartReply::Supported);
            updater.check_and_upgrade();
            let _ = updater.ensure_current_for_connect();
            assert_eq!(calls.load(Ordering::SeqCst), 0);
        }
    }
}
