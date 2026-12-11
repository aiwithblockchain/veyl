//! 系统代理：备份、租约与看门狗（移植自主客户端 `src-tauri/src/proxy/`）。
//!
//! 与主客户端同一套结论：
//! - 改系统代理前先写租约（含原始状态），崩溃窗口里看门狗才有据可依；
//! - App 全程持 `flock(proxy-lease.lock)`，进程一死内核释放，看门狗据此判定；
//! - 还原只动「当前仍是我们写进去的端点」的情况，用户自己改过代理就不碰。
//!
//! 两个 APP 的隔离靠路径与标签：数据在 `~/.veyl-cli`，LaunchAgent 是
//! `com.veyl.cli.proxyguard`，混合端口段 17890–17899（主客户端 7890–7899）。
//! Windows 上没有 launchd：看门狗由 App 打开系统代理时拉起一个 detached 进程，
//! 判活同样靠租约锁（那边是 `LockFileEx`）。

pub mod guard;
#[cfg(target_os = "macos")]
pub mod guard_launch;
#[cfg(windows)]
pub mod guard_launch_win;
pub mod lease;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub mod macos;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub mod macos_wire;
pub mod recovery;
#[cfg(windows)]
pub mod windows;
#[cfg(windows)]
pub mod windows_wire;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "macos")]
use std::sync::Arc;
use std::sync::Mutex;

#[cfg(target_os = "macos")]
use veyl_tun::backend::TunBackend;
// 探测结论与错误码在非 macOS 也参与纯逻辑判定（测试与 Windows 分支），
// 只有真正调用 helper 的路径才是 macOS 专属。
use veyl_tun::backend::{ProxyExecCapability, TunErrorCode};

use serde_json::Value;

use lease::{FileLock, LeasePaths, ProxyLease, RecoveryStatus};
use macos::MacProxy;
use recovery::{decide, Decision};

/// 写系统代理被「需要管理员」拒绝时的授权策略，按调用路径显式传入。
/// macOS 据此决定弹不弹管理员授权框；Windows 没有提权概念，实现里忽略。
pub use macos_wire::Prompt;

/// 一次 `apply` 的结果：即使最终失败，也带回已经成功写进去的写命令条数。
/// `enable` 靠它区分「首写即失败」（一条都没写，可以当场作废备份）与
/// 「写了一半」（必须保留备份交给还原）。
pub struct ApplyAttempt {
    pub written: usize,
    pub result: Result<(), String>,
}

/// Windows 的两步注册表写入无法区分「完全没写」与「写了一半」：
/// 一律按已写一条保守处理，让调用方保留备份交给回滚还原。
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn conservative_attempt(result: Result<(), String>) -> ApplyAttempt {
    ApplyAttempt {
        written: 1,
        result,
    }
}

/// 连接失败归因用：授权框被取消或等待超时，返回稳定的取值。
#[cfg(target_os = "macos")]
pub fn admin_outcome(detail: &str) -> Option<&'static str> {
    macos_wire::admin_outcome(detail)
}

#[cfg(not(target_os = "macos"))]
pub fn admin_outcome(_detail: &str) -> Option<&'static str> {
    None
}

/// 启动阶段先用 `Never` 快速恢复；失败原因若是「需要管理员」，说明值得等
/// 窗口可见后再用 `Ask` 试一次，而不是对所有恢复失败都弹一次授权框。
#[cfg(target_os = "macos")]
pub fn recovery_needs_admin_retry(error: &str) -> bool {
    error.contains(macos_wire::ADMIN_DENIED_MARK)
}

#[cfg(not(target_os = "macos"))]
pub fn recovery_needs_admin_retry(_error: &str) -> bool {
    false
}

/// 启动恢复线程每一轮的判定。退出意图优先于窗口状态：
/// 用户已经开始退出，就不再等窗口、也不再弹授权框。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryGate {
    KeepWaiting,
    Retry,
    Abandon,
}

pub fn startup_recovery_gate(window_shown: bool, shutdown_requested: bool) -> RecoveryGate {
    if shutdown_requested {
        RecoveryGate::Abandon
    } else if window_shown {
        RecoveryGate::Retry
    } else {
        RecoveryGate::KeepWaiting
    }
}

/// 一次连接写系统代理走哪条路径。
///
/// 连接前选定后要一直沿用到断开：中途换路径会让两批 networksetup 交错，
/// 或者把 helper 已经写好的代理交给 osascript 去还原（又弹一次密码框）。
#[derive(Clone)]
enum ProxyRoute {
    /// 本机直连 `networksetup`（旧路径；dev 回退与启动/退出恢复走这里）。
    Direct,
    /// 常驻 helper 的 `proxy_exec` 代跑：安装/升级时授权一次，之后不再弹框。
    #[cfg(target_os = "macos")]
    Helper(Arc<dyn TunBackend>),
}

/// macOS 的 helper 批量通道与升级入口。
#[cfg(target_os = "macos")]
struct ProxyHelper {
    backend: Arc<dyn TunBackend>,
    updater: Arc<veyl_tun::helper_update::HelperUpdater>,
    /// 本次连接选定的路径；断开必须沿用它。
    route: Mutex<ProxyRoute>,
}

/// 打开系统代理失败：人话 + 稳定原因码。
///
/// 原因码不落盘、不跨线，只用于本次连接把「非管理员 / 授权取消 / 组件过旧」
/// 这类失败映射成正确的界面码与下一步——它们不能被一律包成
/// `PROXY_SET_FAILED`（那会提示「重试」或「检查系统设置」，而实际动作是
/// 换管理员账户或重启应用）。helper 换新失败沿用 `HelperUpdater` 自己的
/// reason（`helper_admin_cancelled` / `tun_denied` / `dev_unbundled` …），
/// connection 侧与 TUN 路径共用同一套映射。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyFailure {
    pub message: String,
    pub reason: &'static str,
}

impl ProxyFailure {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            reason,
        }
    }
}

/// 非管理员：系统授权框他们完不成，必须在安装/升级前拦下。
pub const PROXY_ADMIN_REQUIRED: &str = "proxy_admin_required";
/// 换旧 helper 前发现 TUN 正在运行 / 状态未知。
pub const PROXY_TUN_RUNNING: &str = "proxy_tun_running";
pub const PROXY_TUN_UNKNOWN: &str = "proxy_tun_unknown";
/// 这个构建没有 helper 代理通道 / 探测被拒 / 换新后复测超时。
pub const PROXY_HELPER_UNSUPPORTED: &str = "proxy_helper_unsupported";
pub const PROXY_HELPER_PROBE_FAILED: &str = "proxy_helper_probe_failed";
pub const PROXY_HELPER_REPROBE_TIMEOUT: &str = "proxy_helper_reprobe_timeout";
/// 直连（osascript）或 PAC 提权被取消 / 超时：下一次主动连接可以再试。
pub const PROXY_ADMIN_CANCELLED: &str = "proxy_admin_cancelled";
pub const PROXY_ADMIN_TIMEOUT: &str = "proxy_admin_timeout";
/// 其它写入失败：保持 1.0.8 的 `PROXY_SET_FAILED` 口径。
pub const PROXY_FAILED: &str = "proxy_failed";

impl From<String> for ProxyFailure {
    fn from(message: String) -> Self {
        let reason = match admin_outcome(&message) {
            Some("cancelled") => PROXY_ADMIN_CANCELLED,
            Some("timeout") => PROXY_ADMIN_TIMEOUT,
            _ => PROXY_FAILED,
        };
        Self { message, reason }
    }
}

/// 能力探测后的动作。抽成纯函数：四类结论与 dev/release 分支可直接单测。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProxyProbeAction {
    /// 新 helper：走批量 `proxy_exec`。
    UseHelper,
    /// 旧 helper 或没装好：先安装/升级一次再重新探测。
    /// `require_tun_stopped` 表示确实有一个活着的旧 helper 要换，升级前必须
    /// 确认 TUN 没在跑；首次安装时 helper 都不可用，不存在可被中断的隧道。
    PrepareHelper { require_tun_stopped: bool },
    /// 平台没有这条路径，但这是开发/未打包构建：允许退回本机直连。
    DirectForDevelopment,
    /// 平台没有这条路径（release）：明确报错，绝不静默退回直连。
    Unsupported,
    /// helper 认识方法但拒绝了探测，或其它传输失败：可重试的中文错误。
    ProbeFailed { message: String },
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn proxy_probe_action(
    capability: Result<ProxyExecCapability, veyl_tun::backend::TunError>,
    development: bool,
) -> ProxyProbeAction {
    match capability {
        Ok(ProxyExecCapability::Ready) => ProxyProbeAction::UseHelper,
        Ok(ProxyExecCapability::HelperTooOld) => ProxyProbeAction::PrepareHelper {
            require_tun_stopped: true,
        },
        Ok(ProxyExecCapability::Rejected { message, .. }) => {
            ProxyProbeAction::ProbeFailed { message }
        }
        Ok(ProxyExecCapability::Unsupported) => {
            if development {
                ProxyProbeAction::DirectForDevelopment
            } else {
                ProxyProbeAction::Unsupported
            }
        }
        Err(error) => match error.code {
            // 助手没装/没批准/起不来：走安装路径；这些状态不存在运行中的隧道。
            TunErrorCode::HelperMissing
            | TunErrorCode::HelperUnavailable
            | TunErrorCode::TunDenied => ProxyProbeAction::PrepareHelper {
                require_tun_stopped: false,
            },
            // 超时可能意味着 helper 正在忙（包括正在起 TUN）：准备前仍要确认。
            TunErrorCode::Timeout => ProxyProbeAction::PrepareHelper {
                require_tun_stopped: true,
            },
            TunErrorCode::UnsupportedPlatform => {
                if development {
                    ProxyProbeAction::DirectForDevelopment
                } else {
                    ProxyProbeAction::Unsupported
                }
            }
            _ => ProxyProbeAction::ProbeFailed {
                message: error.message,
            },
        },
    }
}

/// 是否允许现在换新 helper。`None`（状态拿不到）**不能**当成「没在跑」：
/// 在隧道运行期间重启 helper 会把用户正在用的连接拆掉。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelperUpgradeGate {
    Allowed,
    TunRunning,
    Unknown,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn helper_upgrade_gate(tun_running: Option<bool>) -> HelperUpgradeGate {
    match tun_running {
        Some(false) => HelperUpgradeGate::Allowed,
        Some(true) => HelperUpgradeGate::TunRunning,
        None => HelperUpgradeGate::Unknown,
    }
}

/// `dseditgroup -o checkmember` 的首个词是 `no` = 不在 admin 组。
///
/// 非管理员在安装/升级 helper 前就拦下：系统授权框他们完不成，白弹一次更糟。
/// 查不出来（`None`）一律放行，由真正的授权流程给出结论。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn admin_check_blocks(output: Option<&str>) -> bool {
    output
        .and_then(|output| output.split_whitespace().next())
        .is_some_and(|word| word.eq_ignore_ascii_case("no"))
}

/// 开发回退：裸 dev 进程装不了后台组件，Proxy 模式仍要可用。
///
/// 唯独非管理员不退回——那是真实用户限制，必须把明确文案交给界面，
/// 退回 osascript 只会再弹一次他们完不成的授权框。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn development_fallback_allowed(development: bool, reason: &str) -> bool {
    development && reason != PROXY_ADMIN_REQUIRED
}

#[cfg(target_os = "macos")]
const NON_ADMIN_MESSAGE: &str =
    "需要管理员权限才能修改网络设置。当前账户权限不够，用管理员账户登录后再试。";

/// 升级成功但复测仍不可用：明确是版本问题，不静默退回直连。
#[cfg(target_os = "macos")]
fn helper_update_required() -> String {
    "后台组件版本过旧，无法在不弹授权的情况下设置系统代理；请更新 Veyl CLI 或重启后台组件后重试。"
        .to_string()
}

/// helper 回包 → 批量执行器失败分类。
///
/// 与主客户端一致：只有超时特判。helper 回包作为错误时不带已写条数，
/// 其它失败一律按整批保守上报——备份因此一定保留，交给之后的还原。
/// 同一次调用里绝不重试，也绝不改走直连（超时后命令可能仍在 helper 里
/// 执行，两批会交错）。
#[cfg(target_os = "macos")]
fn helper_exec_error(error: veyl_tun::backend::TunError) -> macos::HelperExecError {
    match error.code {
        TunErrorCode::Timeout => macos::HelperExecError::Timeout,
        _ => macos::HelperExecError::Failed {
            written: usize::MAX,
            message: error.message,
        },
    }
}

/// helper 批量写手动代理；PAC 不在 helper 白名单里，按直连路径同样处理
/// （只对开着的服务关一条），保证「PAC 压过手动代理」的老问题不回归。
#[cfg(target_os = "macos")]
fn apply_via_helper(
    backend: &Arc<dyn TunBackend>,
    services: &[String],
    port: u16,
    prompt: Prompt,
) -> ApplyAttempt {
    let backend = Arc::clone(backend);
    let mut exec = macos::helper_batch_executor(move |commands: &[u8]| {
        backend.proxy_exec(commands).map_err(helper_exec_error)
    });
    let mut verify = |command: &macos_wire::BatchCommand| macos_wire::verify_batch_command(command);
    let (written, result) = macos_wire::apply_batch_with(services, port, &mut exec, &mut verify);
    if let Err(error) = result {
        return ApplyAttempt {
            written,
            result: Err(error),
        };
    }
    let mut write = macos_wire::direct_auto_proxy_writer(prompt);
    let mut read = |service: &str| macos_wire::read_auto_proxy(service);
    ApplyAttempt {
        written,
        result: macos_wire::disarm_auto_proxy_with(services, &mut read, &mut write),
    }
}

#[cfg(target_os = "macos")]
fn restore_via_helper(
    backend: &Arc<dyn TunBackend>,
    payload: &Value,
    prompt: Prompt,
) -> Result<(), String> {
    let backend = Arc::clone(backend);
    let mut exec = macos::helper_batch_executor(move |commands: &[u8]| {
        backend.proxy_exec(commands).map_err(helper_exec_error)
    });
    let mut verify = |command: &macos_wire::BatchCommand| macos_wire::verify_batch_command(command);
    let (_written, result) = macos_wire::restore_batch_with(payload, &mut exec, &mut verify);
    // PAC 是连接时我们关的，即使手动代理还原失败也要还回；两类错误都报，
    // 手动代理优先（更接近根因），租约会保留等待下次重试。被前一个错误
    // 遮住的 PAC 失败必须留下日志，否则下次重试会找不到线索。
    let mut write = macos_wire::direct_auto_proxy_writer(prompt);
    let mut read = |service: &str| macos_wire::read_auto_proxy(service);
    let pac = macos_wire::restore_auto_proxy_all(payload, &mut read, &mut write);
    if result.is_err() {
        if let Err(pac_error) = &pac {
            log::warn!("手动代理还原失败后 PAC 还原也失败（租约保留，下次重试）：{pac_error}");
        }
    }
    result.and(pac)
}

#[cfg(target_os = "macos")]
fn clear_stale_via_helper(backend: &Arc<dyn TunBackend>) -> Result<usize, String> {
    let backend = Arc::clone(backend);
    let mut exec = macos::helper_batch_executor(move |commands: &[u8]| {
        backend.proxy_exec(commands).map_err(helper_exec_error)
    });
    let mut verify = |command: &macos_wire::BatchCommand| macos_wire::verify_batch_command(command);
    let (cleared, result) = macos_wire::clear_stale_batch_with(
        crate::proxy_ports::MIXED_PORT_RANGE,
        &mut exec,
        &mut verify,
    );
    // 每一项残留是「地址 + 开关」两条命令。
    result.map(|()| cleared / 2)
}

/// 非管理员在安装/升级 helper 前就拦下：系统授权框他们完不成，白弹一次更糟。
/// 查不出来一律放行，由真正的授权流程给出结论。
#[cfg(target_os = "macos")]
fn admin_allowed() -> bool {
    let user = std::env::var("USER").unwrap_or_default();
    if user.trim().is_empty() {
        return true;
    }
    !admin_check_blocks(checkmember_output(&user).as_deref())
}

#[cfg(target_os = "macos")]
fn checkmember_output(user: &str) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    const TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1000);
    let mut child = Command::new("/usr/bin/dseditgroup")
        .args(["-o", "checkmember", "-m", user, "admin"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut stdout = String::new();
    child.stdout.take()?.read_to_string(&mut stdout).ok()?;
    Some(stdout)
}

/// 系统代理的读写接口。测试用假实现，生产用 [`MacProxy`]。
pub trait ProxyBackend: Send + Sync {
    fn capture(&self) -> Result<Value, String>;
    fn apply(&self, port: u16, prompt: Prompt) -> ApplyAttempt;
    fn restore(&self, payload: &Value, prompt: Prompt) -> Result<(), String>;
    fn current(&self) -> Result<Option<String>, String>;
    fn active_endpoints(&self) -> Result<Vec<String>, String>;
    fn original_endpoint(&self, payload: &Value) -> Option<String>;
    /// 清掉指向本机代理端口段的残留设置，返回清掉的条数（只在没有租约时用）。
    fn clear_stale_endpoints(&self, prompt: Prompt) -> Result<usize, String>;
}

impl ProxyBackend for MacProxy {
    fn capture(&self) -> Result<Value, String> {
        MacProxy::capture(self)
    }

    fn apply(&self, port: u16, prompt: Prompt) -> ApplyAttempt {
        MacProxy::apply(self, port, prompt)
    }

    fn restore(&self, payload: &Value, prompt: Prompt) -> Result<(), String> {
        MacProxy::restore(self, payload, prompt)
    }

    fn current(&self) -> Result<Option<String>, String> {
        MacProxy::current(self)
    }

    fn active_endpoints(&self) -> Result<Vec<String>, String> {
        MacProxy::active_endpoints(self)
    }

    fn original_endpoint(&self, payload: &Value) -> Option<String> {
        MacProxy::original_endpoint(self, payload)
    }

    fn clear_stale_endpoints(&self, prompt: Prompt) -> Result<usize, String> {
        MacProxy::clear_stale_endpoints(self, prompt)
    }
}

#[cfg(windows)]
impl ProxyBackend for windows::WindowsProxy {
    fn capture(&self) -> Result<Value, String> {
        windows::WindowsProxy::capture(self)
    }

    fn apply(&self, port: u16, prompt: Prompt) -> ApplyAttempt {
        windows::WindowsProxy::apply(self, port, prompt)
    }

    fn restore(&self, payload: &Value, prompt: Prompt) -> Result<(), String> {
        windows::WindowsProxy::restore(self, payload, prompt)
    }

    fn current(&self) -> Result<Option<String>, String> {
        windows::WindowsProxy::current(self)
    }

    fn active_endpoints(&self) -> Result<Vec<String>, String> {
        windows::WindowsProxy::active_endpoints(self)
    }

    fn original_endpoint(&self, payload: &Value) -> Option<String> {
        windows::WindowsProxy::original_endpoint(self, payload)
    }

    fn clear_stale_endpoints(&self, prompt: Prompt) -> Result<usize, String> {
        windows::WindowsProxy::clear_stale_endpoints(self, prompt)
    }
}

/// 本平台要用的后端。macOS 走 `networksetup`，Windows 走注册表。
fn platform_backend() -> Box<dyn ProxyBackend> {
    #[cfg(windows)]
    {
        Box::new(windows::WindowsProxy)
    }
    #[cfg(not(windows))]
    {
        Box::new(MacProxy)
    }
}

/// 写进租约文件的平台名，只用于回溯是哪一版写下的，不参与判定。
fn platform_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else {
        "macos"
    }
}

pub struct ProxyController {
    /// 拉起看门狗时要用（macOS 的 LaunchAgent 与 Windows 的 detached 进程都读它）。
    data_dir: PathBuf,
    paths: LeasePaths,
    backend: Box<dyn ProxyBackend>,
    /// 持有 `proxy-lease.lock`：只要 App 活着，看门狗就抢不到它。
    held: Mutex<Option<FileLock>>,
    /// 退出流程已经开始：启动恢复线程据此尽快收尾，不再等窗口、不再弹授权框。
    shutdown_requested: AtomicBool,
    /// macOS 批量代理：常驻 helper 的 `proxy_exec` 通道与升级入口。
    /// 测试与其它平台为 `None`，全部走本机直连。
    #[cfg(target_os = "macos")]
    helper: Option<ProxyHelper>,
}

impl ProxyController {
    pub fn new(data_dir: &Path) -> Self {
        Self::with_backend(data_dir, platform_backend())
    }

    pub fn with_backend(data_dir: &Path, backend: Box<dyn ProxyBackend>) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            paths: LeasePaths::in_dir(data_dir),
            backend,
            held: Mutex::new(None),
            shutdown_requested: AtomicBool::new(false),
            #[cfg(target_os = "macos")]
            helper: None,
        }
    }

    /// 接入常驻 helper：连接/断开改走批量 `proxy_exec`，安装/升级至多一次授权。
    #[cfg(target_os = "macos")]
    pub fn with_helper_support(
        mut self,
        backend: Arc<dyn TunBackend>,
        updater: Arc<veyl_tun::helper_update::HelperUpdater>,
    ) -> Self {
        self.helper = Some(ProxyHelper {
            backend,
            updater,
            route: Mutex::new(ProxyRoute::Direct),
        });
        self
    }

    /// 退出流程开始：启动恢复线程据此尽快收尾，不再等窗口、不再弹授权框。
    pub fn note_shutdown(&self) {
        self.shutdown_requested.store(true, Ordering::SeqCst);
    }

    /// 退出被中止（应用继续运行）：清掉标记，别让后台恢复一直被劝退。
    pub fn clear_shutdown(&self) {
        self.shutdown_requested.store(false, Ordering::SeqCst);
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested.load(Ordering::SeqCst)
    }

    /// 打开系统代理。调用方必须先确认没有别的 Veyl 客户端在占用。
    ///
    /// 失败带回稳定原因码：非管理员、授权取消、组件过旧这类问题不能一律
    /// 报成「设置系统代理失败，请重试」。
    /// `prompt` 只用于直连回退路径：macOS 正常走常驻 helper 的批量写入，
    /// 不再逐条弹授权框。
    pub fn enable(&self, port: u16, prompt: Prompt) -> Result<(), ProxyFailure> {
        let route = self.resolve_proxy_route()?;
        self.enable_with_route(port, prompt, route)
    }

    fn enable_with_route(
        &self,
        port: u16,
        prompt: Prompt,
        route: ProxyRoute,
    ) -> Result<(), ProxyFailure> {
        let mut held = self.held.lock().unwrap();
        if held.is_some() {
            return Err("系统代理已经在这次连接里打开过".to_string().into());
        }
        // 上次没还原干净（崩溃后看门狗也没来得及跑）：先收尾再叠新的。
        self.recover_stale_with(prompt, &route)?;

        let payload = self.backend.capture()?;
        let endpoint = format!("127.0.0.1:{port}");
        let lease_entry = ProxyLease::new(platform_name(), &endpoint, payload);
        let lock = FileLock::try_exclusive(&self.paths.lease_lock())
            .map_err(|error| format!("打开代理租约锁失败：{error}"))?
            .ok_or_else(|| "另一个实例正持有代理租约".to_string())?;

        // 先写租约、再改系统代理：中间崩溃时看门狗拿得到原始状态。
        lease::write_lease(&self.paths.lease(), &lease_entry)
            .map_err(|error| format!("写代理租约失败：{error}"))?;

        // 看门狗要在改注册表**之前**就位：否则「注册表已经改了、看门狗还没起」
        // 这段窗口里挂掉就没人还原。此时 App 还握着租约锁，它只会看到 Waiting。
        #[cfg(target_os = "macos")]
        if let Err(error) = guard_launch::ensure_running(&self.data_dir) {
            log::warn!("代理看门狗没起来（异常退出时只能等下次启动还原）：{error}");
        }
        #[cfg(windows)]
        {
            if let Err(error) = guard_launch_win::ensure_running(&self.data_dir) {
                log::warn!("代理看门狗没起来（异常退出时只能等下次启动还原）：{error}");
            }
            // 登录兜底：机器重启会把看门狗一起带走，而系统代理还指着我们的端口。
            if let Err(error) = guard_launch_win::register_logon_recovery() {
                log::warn!("注册登录兜底失败（重启后只能等下次启动应用还原）：{error}");
            }
        }

        // 从这一刻起系统里可能有 helper 写进去的改动：先记住路径，后续
        // 还原（本进程的 disable / 启动恢复）必须沿用同一条，不能中途换道。
        self.store_route(&route);
        let attempt = self.apply_with_route(port, prompt, &route, &lease_entry.payload);
        if let Err(error) = attempt.result {
            if attempt.written == 0 {
                // 一条写命令都没成功：系统里没有本次改动，作废租约并直接返回。
                // 不能调用 restore——那会在用户刚取消授权后再弹一次授权框。
                log::info!("首次写入即失败，作废本次代理租约");
                let _ = lease::remove_if_exists(&self.paths.lease());
                self.clear_route();
                #[cfg(windows)]
                guard_launch_win::clear_logon_recovery();
                return Err(error.into());
            }
            // 已经写过一部分：必须还原。这次还原可能再弹一次授权框（用户刚在
            // 写入时取消过授权），这是有意的取舍——不还原就会把用户原来的代理
            // 永久丢掉。还原失败时保留租约与路径，交给看门狗与下次启动。
            match self.restore_with_route(&lease_entry.payload, prompt, &route) {
                Ok(()) => {
                    let _ = lease::remove_if_exists(&self.paths.lease());
                    self.clear_route();
                    #[cfg(windows)]
                    guard_launch_win::clear_logon_recovery();
                }
                Err(restore_error) => {
                    log::warn!("代理写了一半后还原失败，保留租约等待下次恢复：{restore_error}");
                }
            }
            return Err(error.into());
        }
        *held = Some(lock);
        Ok(())
    }

    /// 本机直连或 helper 批量写入。
    ///
    /// `payload` 只有 helper 路径要用来取服务列表；Windows 上没有 helper。
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    fn apply_with_route(
        &self,
        port: u16,
        prompt: Prompt,
        route: &ProxyRoute,
        payload: &Value,
    ) -> ApplyAttempt {
        match route {
            ProxyRoute::Direct => self.backend.apply(port, prompt),
            #[cfg(target_os = "macos")]
            ProxyRoute::Helper(backend) => {
                let services = match macos_wire::services_from_payload(payload) {
                    Ok(services) => services,
                    Err(error) => {
                        return ApplyAttempt {
                            written: 0,
                            result: Err(error),
                        }
                    }
                };
                apply_via_helper(backend, &services, port, prompt)
            }
        }
    }

    fn restore_with_route(
        &self,
        payload: &Value,
        prompt: Prompt,
        route: &ProxyRoute,
    ) -> Result<(), String> {
        match route {
            ProxyRoute::Direct => self.backend.restore(payload, prompt),
            #[cfg(target_os = "macos")]
            ProxyRoute::Helper(backend) => restore_via_helper(backend, payload, prompt),
        }
    }

    /// 当前连接选定的路径；没有连接过时直连。
    #[cfg(target_os = "macos")]
    fn current_route(&self) -> ProxyRoute {
        self.helper
            .as_ref()
            .map(|helper| {
                helper
                    .route
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone()
            })
            .unwrap_or(ProxyRoute::Direct)
    }

    #[cfg(not(target_os = "macos"))]
    fn current_route(&self) -> ProxyRoute {
        ProxyRoute::Direct
    }

    /// 连接前的执行路径判定：探测 → （必要时）安装/升级一次 → 再探测。
    ///
    /// 只在用户主动连接时调用；启动恢复与退出清理不探测、不升级。
    #[cfg(not(target_os = "macos"))]
    fn resolve_proxy_route(&self) -> Result<ProxyRoute, ProxyFailure> {
        Ok(ProxyRoute::Direct)
    }

    #[cfg(target_os = "macos")]
    fn resolve_proxy_route(&self) -> Result<ProxyRoute, ProxyFailure> {
        let Some(helper) = &self.helper else {
            return Ok(ProxyRoute::Direct);
        };
        // 只有 `.app` 之外的真 dev 进程才允许直连回退；签名/打包的 debug 包
        // 与 release 一样必须走 helper，不能静默回退。
        let development = !veyl_tun::privilege::smappservice::runs_in_app_bundle();
        match proxy_probe_action(helper.backend.probe_proxy_exec(), development) {
            ProxyProbeAction::UseHelper => Ok(ProxyRoute::Helper(Arc::clone(&helper.backend))),
            ProxyProbeAction::DirectForDevelopment => {
                log::info!("后台组件不支持 proxy_exec（开发构建），系统代理写入走本机直连");
                Ok(ProxyRoute::Direct)
            }
            ProxyProbeAction::PrepareHelper {
                require_tun_stopped,
            } => self.prepare_helper_for_proxy(helper, require_tun_stopped, development),
            ProxyProbeAction::Unsupported => Err(ProxyFailure::new(
                PROXY_HELPER_UNSUPPORTED,
                helper_update_required(),
            )),
            ProxyProbeAction::ProbeFailed { message } => Err(ProxyFailure::new(
                PROXY_HELPER_PROBE_FAILED,
                format!("后台组件的代理能力暂时不可用：{message}。请稍后重试。"),
            )),
        }
    }

    /// 安装/升级 helper；只在能力探测判定需要时调用。
    ///
    /// `require_tun_stopped` 为真（确有旧 helper 要换）时，TUN 必须在跑的一律
    /// 拒绝并明确要求先断开；状态拿不到同样拒绝，不能赌它没在跑。
    ///
    /// `development`（裸 dev 进程）下装不了也换不了后台组件：除了非管理员
    /// 这条真实用户限制，其余失败都退回本机直连，Proxy 模式在 `tauri dev`
    /// 里仍然可用。签名/打包的 debug 包与 release 一样不回退。
    #[cfg(target_os = "macos")]
    fn prepare_helper_for_proxy(
        &self,
        helper: &ProxyHelper,
        require_tun_stopped: bool,
        development: bool,
    ) -> Result<ProxyRoute, ProxyFailure> {
        let prepared = (|| -> Result<ProxyRoute, ProxyFailure> {
            if require_tun_stopped {
                let tun_running = helper
                    .backend
                    .status()
                    .ok()
                    .map(|snapshot| snapshot.running);
                match helper_upgrade_gate(tun_running) {
                    HelperUpgradeGate::Allowed => {}
                    HelperUpgradeGate::TunRunning => {
                        return Err(ProxyFailure::new(
                            PROXY_TUN_RUNNING,
                            "后台组件需要升级，请先断开全部流量（TUN）再连接代理。",
                        ))
                    }
                    HelperUpgradeGate::Unknown => {
                        return Err(ProxyFailure::new(
                            PROXY_TUN_UNKNOWN,
                            "暂时无法确认全部流量是否在运行；为避免中断正在使用的隧道，请稍后重试。",
                        ));
                    }
                }
            }
            if !admin_allowed() {
                return Err(ProxyFailure::new(PROXY_ADMIN_REQUIRED, NON_ADMIN_MESSAGE));
            }
            helper
                .updater
                .ensure_current_for_connect()
                .map_err(|(message, reason)| ProxyFailure { message, reason })?;
            // 升级已成功但复测超时：可重试，不能报成「需要更新」。
            let capability = helper.backend.probe_proxy_exec();
            if matches!(
                &capability,
                Err(error) if error.code == TunErrorCode::Timeout
            ) {
                return Err(ProxyFailure::new(
                    PROXY_HELPER_REPROBE_TIMEOUT,
                    "后台组件刚刚更新，暂时没有响应；请稍后重试。",
                ));
            }
            match proxy_probe_action(capability, development) {
                ProxyProbeAction::UseHelper => Ok(ProxyRoute::Helper(Arc::clone(&helper.backend))),
                ProxyProbeAction::DirectForDevelopment => Ok(ProxyRoute::Direct),
                _ if development => Ok(ProxyRoute::Direct),
                _ => Err(ProxyFailure::new(
                    PROXY_HELPER_UNSUPPORTED,
                    helper_update_required(),
                )),
            }
        })();
        match prepared {
            // 非管理员必须看到明确文案，不能借「开发回退」把它吞掉。
            Err(failure) if development_fallback_allowed(development, failure.reason) => {
                log::warn!(
                    "开发构建未能安装/升级后台组件，系统代理写入退回本机直连：{}",
                    failure.message
                );
                Ok(ProxyRoute::Direct)
            }
            other => other,
        }
    }

    /// 关闭系统代理并还原。失败时租约保留，看门狗 / 下次启动会再试。
    ///
    /// 走本次连接选定的路径：helper 写进去的代理必须由 helper 还原，
    /// 不能退到 osascript（又弹一次密码框），也不能两批交错。
    pub fn disable(&self, prompt: Prompt) -> Result<(), String> {
        let mut held = self.held.lock().unwrap();
        let route = self.current_route();
        // 租约锁就在自己手里：同一进程换个 fd 再 flock 会冲突，不能再拿一次。
        let result = self.recover_inner_with(held.is_some(), prompt, &route);
        if result.is_ok() {
            // 干净收尾了：把登录兜底撤掉，免得下次登录白跑一个看门狗。
            #[cfg(windows)]
            guard_launch_win::clear_logon_recovery();
            *held = None;
            self.clear_route();
        }
        result
    }

    #[cfg(target_os = "macos")]
    fn store_route(&self, route: &ProxyRoute) {
        if let Some(helper) = &self.helper {
            *helper
                .route
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = route.clone();
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn store_route(&self, _route: &ProxyRoute) {}

    #[cfg(target_os = "macos")]
    fn clear_route(&self) {
        if let Some(helper) = &self.helper {
            *helper
                .route
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = ProxyRoute::Direct;
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn clear_route(&self) {}

    /// 启动时收尾上一次留下的系统代理。返回失败原因，供调用方决定是否在
    /// 窗口可见后用 `Ask` 重试一次；启动阶段没有错误面，失败同时记一条 warn。
    ///
    /// 这里始终走本机直连：启动时进程里没有「上次连接选定的 helper 路线」
    /// 可沿用，也不在启动阶段探测/升级 helper。因此进程外的恢复路径
    /// （这里与代理看门狗）在需要管理员时仍可能走 osascript；看门狗是
    /// `Never`（只留日志），启动恢复由调用方在窗口可见后用 `Ask` 补一次。
    /// 这是本版接受的行为，不在启动阶段触发授权或换新后台组件。
    ///
    /// 同一进程可能还握着租约锁（`enable` 成功后、或 `disable` 失败保留了
    /// `held`）：此时再 flock 同一个文件会 EWOULDBLOCK，被误判成「另一个实例
    /// 持有」。口径与 `disable` 一致：全程持 `held` 互斥量，已持有就按
    /// `lock_held` 进恢复，顺便和 enable/disable 串行化。
    pub fn recover_on_startup(&self, prompt: Prompt) -> Result<(), String> {
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let lock_held = held.is_some();
        let route = self.current_route();
        let result = if lock_held {
            self.recover_inner_with(true, prompt, &route)
        } else {
            self.recover_stale_with(prompt, &ProxyRoute::Direct)
        };
        if result.is_ok() && lock_held {
            // 自己把上次没拆干净的代理还原掉了：这份 held 对应的租约已经没了，
            // 放掉它，否则下次 enable 会误判成「本次连接已经打开过代理」。
            *held = None;
        }
        if let Err(error) = &result {
            log::warn!("清理上次的系统代理失败：{error}");
        }
        // 启动兜底：上次留下的登录条目该撤了——要么已经还原干净，要么这次启动
        // 会接着处理。留着它只会在下次登录白跑一个看门狗。
        #[cfg(windows)]
        if !self.paths.lease().exists() {
            guard_launch_win::clear_logon_recovery();
        }
        result
    }

    /// 我们写进去的端点（`server:port`）；没有租约时为 None。
    pub fn applied_endpoint(&self) -> Option<String> {
        lease::read_lease(&self.paths.lease())
            .ok()
            .flatten()
            .map(|entry| entry.endpoint)
    }

    pub fn current_endpoint(&self) -> Option<String> {
        self.backend.current().ok().flatten()
    }

    /// 系统代理是否被本机另一个代理占着（主客户端 7890–7899 / 我们自己的残留段）。
    ///
    /// 这两个端口段只是启发式：常见本机代理工具也落在 7890 段，所以文案只说
    /// 「本机另一个代理」，不假定是哪款软件。别的普通代理不拦：那和主客户端
    /// 一样，捕获后原样还原即可。
    pub fn conflicting_owner(&self) -> Option<String> {
        let current = self.backend.current().ok().flatten()?;
        if self.applied_endpoint().as_deref() == Some(current.as_str()) {
            return None;
        }
        let port = current.rsplit_once(':')?.1.parse::<u16>().ok()?;
        let loopback = current.starts_with("127.0.0.1:") || current.starts_with("localhost:");
        let veyl_range = (7890..=7899).contains(&port) || crate::proxy_ports::MIXED_PORT_RANGE.contains(&port);
        (loopback && veyl_range).then_some(current)
    }

    /// 有租约且锁能拿到 = 上一次没拆干净。按与看门狗相同的判定还原。
    fn recover_stale_with(&self, prompt: Prompt, route: &ProxyRoute) -> Result<(), String> {
        if !self.paths.lease().exists() {
            return self.clear_own_stale_endpoint_with(prompt, route);
        }
        self.recover_inner_with(false, prompt, route)
    }

    /// 没有租约，但系统代理还指着我们自己的端口段：上次没收尾干净的残留。
    ///
    /// 不清掉的话，`conflicting_owner()` 会把它当成「另一个 Veyl 客户端」，
    /// 用户会卡在一个永远连不上、也解释不通的状态里。
    /// 只动指向我们端口段的那几项，别的服务（公司代理等）原样保留。
    fn clear_own_stale_endpoint_with(
        &self,
        prompt: Prompt,
        route: &ProxyRoute,
    ) -> Result<(), String> {
        let cleared = match route {
            ProxyRoute::Direct => self.backend.clear_stale_endpoints(prompt)?,
            #[cfg(target_os = "macos")]
            ProxyRoute::Helper(backend) => clear_stale_via_helper(backend)?,
        };
        if cleared > 0 {
            log::warn!("清掉 {cleared} 项指向本机代理端口的残留设置（没有对应的租约）");
        }
        Ok(())
    }

    /// `lock_held` 表示调用方（disable）正持有租约锁。
    fn recover_inner_with(
        &self,
        lock_held: bool,
        prompt: Prompt,
        route: &ProxyRoute,
    ) -> Result<(), String> {
        if !self.paths.lease().exists() {
            return Ok(());
        }
        let Some(entry) = lease::read_lease(&self.paths.lease())
            .map_err(|error| format!("读代理租约失败：{error}"))?
        else {
            return Ok(());
        };
        // 锁在别的进程手里 = 另一个实例正用着系统代理，绝不能动。
        let lock = if lock_held {
            None
        } else {
            Some(
                FileLock::try_exclusive(&self.paths.lease_lock())
                    .map_err(|error| format!("检查代理租约锁失败：{error}"))?
                    .ok_or_else(|| "代理租约正被另一个实例持有".to_string())?,
            )
        };

        let current = self.backend.current()?;
        let original = self.backend.original_endpoint(&entry.payload);
        let status = match decide(current.as_deref(), original.as_deref(), &entry.endpoint) {
            Decision::Restored => {
                self.restore_with_route(&entry.payload, prompt, route)?;
                let still = self
                    .backend
                    .active_endpoints()?
                    .iter()
                    .any(|value| value == &entry.endpoint);
                if still {
                    return Err(format!("还原后 {} 仍被系统代理使用", entry.endpoint));
                }
                RecoveryStatus::Restored
            }
            Decision::AlreadyRestored => RecoveryStatus::AlreadyRestored,
            Decision::LeftAlone { .. } => {
                log::warn!("系统代理已被其他程序改过，保留现状");
                RecoveryStatus::LeftAlone
            }
        };
        lease::remove_if_exists(&self.paths.lease())
            .map_err(|error| format!("删除代理租约失败：{error}"))?;
        drop(lock);
        log::info!(
            "系统代理收尾：{:?}（当前 {:?}）",
            status,
            self.backend.current().ok().flatten()
        );
        Ok(())
    }

    #[cfg(test)]
    fn current_lease(&self) -> Option<ProxyLease> {
        lease::read_lease(&self.paths.lease()).ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    struct FakeProxy {
        current: StdMutex<Option<String>>,
        original: Option<String>,
        applied: StdMutex<Option<u16>>,
        /// `Some(written)` = 本次 apply 失败并报这个已写条数。
        fail_apply: StdMutex<Option<usize>>,
        fail_restore: StdMutex<bool>,
        restores: StdMutex<usize>,
    }

    impl FakeProxy {
        fn new(original: Option<&str>) -> Self {
            Self {
                current: StdMutex::new(original.map(str::to_string)),
                original: original.map(str::to_string),
                applied: StdMutex::new(None),
                fail_apply: StdMutex::new(None),
                fail_restore: StdMutex::new(false),
                restores: StdMutex::new(0),
            }
        }

        fn set_current(&self, value: Option<&str>) {
            *self.current.lock().unwrap() = value.map(str::to_string);
        }
    }

    impl ProxyBackend for FakeProxy {
        fn capture(&self) -> Result<Value, String> {
            Ok(serde_json::json!({ "original": self.original }))
        }

        fn apply(&self, port: u16, _prompt: Prompt) -> ApplyAttempt {
            if let Some(written) = *self.fail_apply.lock().unwrap() {
                return ApplyAttempt {
                    written,
                    result: Err("apply denied".into()),
                };
            }
            *self.applied.lock().unwrap() = Some(port);
            self.set_current(Some(&format!("127.0.0.1:{port}")));
            ApplyAttempt {
                written: 1,
                result: Ok(()),
            }
        }

        fn restore(&self, payload: &Value, _prompt: Prompt) -> Result<(), String> {
            *self.restores.lock().unwrap() += 1;
            if *self.fail_restore.lock().unwrap() {
                return Err("restore denied".into());
            }
            let value = payload.get("original").and_then(Value::as_str);
            self.set_current(value);
            Ok(())
        }

        fn current(&self) -> Result<Option<String>, String> {
            Ok(self.current.lock().unwrap().clone())
        }

        fn active_endpoints(&self) -> Result<Vec<String>, String> {
            Ok(self
                .current
                .lock()
                .unwrap()
                .clone()
                .into_iter()
                .collect())
        }

        fn original_endpoint(&self, payload: &Value) -> Option<String> {
            payload.get("original").and_then(Value::as_str).map(str::to_string)
        }

        fn clear_stale_endpoints(&self, _prompt: Prompt) -> Result<usize, String> {
            let mut current = self.current.lock().unwrap();
            let ours = current
                .as_deref()
                .and_then(|value| value.rsplit_once(':'))
                .and_then(|(_, port)| port.parse::<u16>().ok())
                .map(|port| crate::proxy_ports::MIXED_PORT_RANGE.contains(&port))
                .unwrap_or(false);
            if ours {
                *current = None;
                return Ok(1);
            }
            Ok(0)
        }
    }

    #[derive(Clone)]
    struct Shared(std::sync::Arc<FakeProxy>);

    impl ProxyBackend for Shared {
        fn capture(&self) -> Result<Value, String> {
            self.0.capture()
        }
        fn apply(&self, port: u16, prompt: Prompt) -> ApplyAttempt {
            self.0.apply(port, prompt)
        }
        fn restore(&self, payload: &Value, prompt: Prompt) -> Result<(), String> {
            self.0.restore(payload, prompt)
        }
        fn current(&self) -> Result<Option<String>, String> {
            self.0.current()
        }
        fn active_endpoints(&self) -> Result<Vec<String>, String> {
            self.0.active_endpoints()
        }
        fn original_endpoint(&self, payload: &Value) -> Option<String> {
            self.0.original_endpoint(payload)
        }
        fn clear_stale_endpoints(&self, prompt: Prompt) -> Result<usize, String> {
            self.0.clear_stale_endpoints(prompt)
        }
    }

    fn controller(
        original: Option<&str>,
    ) -> (tempfile::TempDir, ProxyController, std::sync::Arc<FakeProxy>) {
        let dir = tempfile::tempdir().unwrap();
        let fake = std::sync::Arc::new(FakeProxy::new(original));
        let controller =
            ProxyController::with_backend(dir.path(), Box::new(Shared(fake.clone())));
        (dir, controller, fake)
    }

    /// 上次没收尾干净的系统代理（指着我们自己的端口段、又没有租约）要被清掉，
    /// 而不是被冲突判定当成「另一个 Veyl 客户端」——那样用户永远连不上。
    #[test]
    fn a_stale_own_endpoint_without_a_lease_is_cleared() {
        let (_dir, controller, fake) = controller(None);
        fake.set_current(Some("127.0.0.1:17890"));

        controller.recover_on_startup(Prompt::Never).unwrap();

        assert_eq!(ProxyBackend::current(&*fake).unwrap(), None);
    }

    /// 清理只认我们自己的端口段：别人的代理原样留着。
    #[test]
    fn clearing_stale_endpoints_leaves_other_proxies_alone() {
        let (_dir, controller, fake) = controller(Some("corp-proxy:8080"));
        fake.set_current(Some("corp-proxy:8080"));

        controller.recover_on_startup(Prompt::Never).unwrap();

        assert_eq!(
            ProxyBackend::current(&*fake).unwrap(),
            Some("corp-proxy:8080".to_string())
        );
    }

    #[test]
    fn enable_writes_a_lease_and_disable_restores() {
        let (_dir, controller, fake) = controller(Some("corp-proxy:8080"));
        controller.enable(17890, Prompt::Ask).unwrap();
        assert_eq!(*fake.applied.lock().unwrap(), Some(17890));
        assert_eq!(controller.applied_endpoint().as_deref(), Some("127.0.0.1:17890"));
        assert!(controller.current_lease().is_some());

        controller.disable(Prompt::Ask).unwrap();
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(controller.current_lease().is_none(), "断开后租约必须清掉");
    }

    #[test]
    fn an_original_empty_proxy_is_cleared() {
        let (_dir, controller, fake) = controller(None);
        controller.enable(17891, Prompt::Ask).unwrap();
        controller.disable(Prompt::Ask).unwrap();
        assert_eq!(fake.current().unwrap(), None);
    }

    #[test]
    fn a_stale_lease_is_restored_on_startup() {
        let dir = tempfile::tempdir().unwrap();
        let fake = std::sync::Arc::new(FakeProxy::new(Some("corp-proxy:8080")));
        fake.set_current(Some("127.0.0.1:17893"));
        let payload = fake.capture().unwrap();
        lease::write_lease(
            &LeasePaths::in_dir(dir.path()).lease(),
            &ProxyLease::new("macos", "127.0.0.1:17893", payload),
        )
        .unwrap();

        let controller = ProxyController::with_backend(dir.path(), Box::new(Shared(fake.clone())));
        controller.recover_on_startup(Prompt::Never).unwrap();
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(controller.current_lease().is_none());
    }

    #[test]
    fn user_changes_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let fake = std::sync::Arc::new(FakeProxy::new(Some("corp-proxy:8080")));
        fake.set_current(Some("user-proxy:3128"));
        let payload = fake.capture().unwrap();
        lease::write_lease(
            &LeasePaths::in_dir(dir.path()).lease(),
            &ProxyLease::new("macos", "127.0.0.1:17894", payload),
        )
        .unwrap();

        let controller = ProxyController::with_backend(dir.path(), Box::new(Shared(fake.clone())));
        controller.recover_on_startup(Prompt::Never).unwrap();
        assert_eq!(fake.current().unwrap().as_deref(), Some("user-proxy:3128"));
        assert!(controller.current_lease().is_none());
    }

    #[test]
    fn a_local_proxy_in_the_known_range_is_reported_as_a_conflict() {
        let (_dir, controller, fake) = controller(None);
        fake.set_current(Some("127.0.0.1:7890"));
        assert_eq!(
            controller.conflicting_owner().as_deref(),
            Some("127.0.0.1:7890")
        );
        // 普通公司代理不拦：捕获后原样还原即可。
        fake.set_current(Some("10.0.0.2:8080"));
        assert_eq!(controller.conflicting_owner(), None);
    }

    /// 首写即失败（典型：用户在授权框里点了取消）：系统里没有本次改动，
    /// 作废租约、不再调用 restore——否则取消后立刻弹第二次授权框。
    #[test]
    fn a_first_write_failure_discards_the_lease_without_restoring() {
        let (_dir, controller, fake) = controller(Some("corp-proxy:8080"));
        *fake.fail_apply.lock().unwrap() = Some(0);

        assert!(controller.enable(17890, Prompt::Ask).is_err());

        assert!(controller.current_lease().is_none(), "首写失败必须作废租约");
        assert_eq!(*fake.restores.lock().unwrap(), 0, "首写失败不能调用 restore");
        assert_eq!(
            fake.current().unwrap().as_deref(),
            Some("corp-proxy:8080"),
            "系统代理必须保持原样"
        );
    }

    /// 写了一半（地址已写、开关失败）：必须还原；还原成功才清租约。
    #[test]
    fn a_half_written_failure_restores_the_original_and_clears_the_lease() {
        let (_dir, controller, fake) = controller(Some("corp-proxy:8080"));
        *fake.fail_apply.lock().unwrap() = Some(1);

        assert!(controller.enable(17890, Prompt::Ask).is_err());

        assert_eq!(*fake.restores.lock().unwrap(), 1, "半写必须还原一次");
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(controller.current_lease().is_none());
    }

    /// 半写后还原也失败（用户又取消了授权）：保留租约，交给下次启动 / 看门狗，
    /// 绝不能把用户原来的代理丢掉。
    #[test]
    fn a_half_written_failure_keeps_the_lease_when_the_restore_fails() {
        let (_dir, controller, fake) = controller(Some("corp-proxy:8080"));
        *fake.fail_apply.lock().unwrap() = Some(1);
        *fake.fail_restore.lock().unwrap() = true;

        assert!(controller.enable(17890, Prompt::Ask).is_err());

        assert_eq!(*fake.restores.lock().unwrap(), 1);
        assert!(
            controller.current_lease().is_some(),
            "还原失败必须保留租约"
        );
    }

    #[test]
    fn the_startup_recovery_gate_prefers_a_pending_shutdown() {
        use RecoveryGate::{Abandon, KeepWaiting, Retry};
        assert_eq!(startup_recovery_gate(false, false), KeepWaiting);
        assert_eq!(startup_recovery_gate(true, false), Retry);
        assert_eq!(
            startup_recovery_gate(true, true),
            Abandon,
            "即使窗口可见，开始退出后也不能再弹授权框"
        );
        assert_eq!(startup_recovery_gate(false, true), Abandon);
    }

    #[test]
    fn a_cancelled_exit_reopens_the_startup_gate() {
        let (_dir, controller, _fake) = controller(None);
        assert_eq!(
            startup_recovery_gate(true, controller.shutdown_requested()),
            RecoveryGate::Retry
        );
        controller.note_shutdown();
        assert_eq!(
            startup_recovery_gate(true, controller.shutdown_requested()),
            RecoveryGate::Abandon
        );
        controller.clear_shutdown();
        assert_eq!(
            startup_recovery_gate(true, controller.shutdown_requested()),
            RecoveryGate::Retry,
            "退出被中止后恢复线程应能重新工作"
        );
    }

    /// 本进程已持有租约锁（enable 之后、或 disable 失败保留了 held）：
    /// 启动恢复必须按「已持有」口径进去，不能再 flock 一次把自己当成另一个实例。
    #[test]
    fn startup_recovery_restores_while_this_process_holds_the_lease() {
        let (_dir, controller, fake) = controller(Some("corp-proxy:8080"));
        controller.enable(17890, Prompt::Ask).unwrap();
        assert!(controller.current_lease().is_some());

        controller.recover_on_startup(Prompt::Never).unwrap();

        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(controller.current_lease().is_none(), "还原成功要清掉租约");
        // held 已归还：再次 enable 不能报「已经打开过」。
        controller.enable(17891, Prompt::Ask).unwrap();
    }

    // ---- 连接前的 helper 探测与安装门禁（纯逻辑） ----

    #[test]
    fn a_ready_helper_is_used_directly() {
        assert_eq!(
            proxy_probe_action(Ok(ProxyExecCapability::Ready), false),
            ProxyProbeAction::UseHelper
        );
    }

    #[test]
    fn an_old_helper_is_upgraded_only_after_confirming_tun_is_stopped() {
        assert_eq!(
            proxy_probe_action(Ok(ProxyExecCapability::HelperTooOld), false),
            ProxyProbeAction::PrepareHelper {
                require_tun_stopped: true
            }
        );
    }

    #[test]
    fn a_rejected_probe_surfaces_the_helper_message_and_stays_retryable() {
        let action = proxy_probe_action(
            Ok(ProxyExecCapability::Rejected {
                code: "internal".into(),
                message: "helper 正忙".into(),
            }),
            false,
        );
        assert_eq!(
            action,
            ProxyProbeAction::ProbeFailed {
                message: "helper 正忙".into()
            }
        );
    }

    #[test]
    fn missing_helpers_are_prepared_without_a_tun_gate() {
        for code in [
            TunErrorCode::HelperMissing,
            TunErrorCode::HelperUnavailable,
            TunErrorCode::TunDenied,
        ] {
            assert_eq!(
                proxy_probe_action(Err(veyl_tun::backend::TunError::new(code, "x")), false),
                ProxyProbeAction::PrepareHelper {
                    require_tun_stopped: false
                },
                "{code:?} 不存在运行中的隧道"
            );
        }
    }

    #[test]
    fn a_timed_out_probe_still_requires_tun_to_be_stopped() {
        assert_eq!(
            proxy_probe_action(
                Err(veyl_tun::backend::TunError::new(
                    TunErrorCode::Timeout,
                    "等回复超时"
                )),
                false
            ),
            ProxyProbeAction::PrepareHelper {
                require_tun_stopped: true
            }
        );
    }

    #[test]
    fn an_absent_proxy_path_falls_back_to_direct_only_in_development() {
        assert_eq!(
            proxy_probe_action(Ok(ProxyExecCapability::Unsupported), true),
            ProxyProbeAction::DirectForDevelopment
        );
        assert_eq!(
            proxy_probe_action(Ok(ProxyExecCapability::Unsupported), false),
            ProxyProbeAction::Unsupported
        );
        assert_eq!(
            proxy_probe_action(
                Err(veyl_tun::backend::TunError::new(
                    TunErrorCode::UnsupportedPlatform,
                    "平台不支持"
                )),
                true
            ),
            ProxyProbeAction::DirectForDevelopment
        );
    }

    #[test]
    fn other_transport_errors_are_reported_for_retry() {
        let action = proxy_probe_action(
            Err(veyl_tun::backend::TunError::new(
                TunErrorCode::TransportError,
                "XPC 断开",
            )),
            false,
        );
        assert_eq!(
            action,
            ProxyProbeAction::ProbeFailed {
                message: "XPC 断开".into()
            }
        );
    }

    #[test]
    fn the_upgrade_gate_refuses_when_tun_state_cannot_be_read() {
        assert_eq!(helper_upgrade_gate(Some(false)), HelperUpgradeGate::Allowed);
        assert_eq!(
            helper_upgrade_gate(Some(true)),
            HelperUpgradeGate::TunRunning
        );
        assert_eq!(helper_upgrade_gate(None), HelperUpgradeGate::Unknown);
    }

    #[test]
    fn only_a_first_word_of_no_marks_the_account_as_non_admin() {
        assert!(admin_check_blocks(Some("no")));
        assert!(admin_check_blocks(Some("NO\n")));
        assert!(!admin_check_blocks(Some("yes user is a member of admin")));
        assert!(!admin_check_blocks(None), "查不出来就交给授权流程");
        assert!(!admin_check_blocks(Some("")));
    }

    #[test]
    fn development_fallback_never_swallows_the_non_admin_message() {
        assert!(
            !development_fallback_allowed(true, PROXY_ADMIN_REQUIRED),
            "非管理员必须看到明确文案，开发构建也不能退回 osascript"
        );
        assert!(development_fallback_allowed(true, "dev_unbundled"));
        assert!(development_fallback_allowed(true, "helper_admin_cancelled"));
        assert!(!development_fallback_allowed(false, "dev_unbundled"));
    }

    /// 与主客户端一致：只有超时单列，其余错误都按整批已写保守上报。
    #[cfg(target_os = "macos")]
    #[test]
    fn helper_failures_map_timeout_separately_from_everything_else() {
        use veyl_tun::backend::TunError;
        assert_eq!(
            helper_exec_error(TunError::new(TunErrorCode::Timeout, "等回复超时")),
            macos::HelperExecError::Timeout
        );
        for code in [TunErrorCode::BadRequest, TunErrorCode::Internal] {
            assert_eq!(
                helper_exec_error(TunError::new(code, "失败")),
                macos::HelperExecError::Failed {
                    written: usize::MAX,
                    message: "失败".into(),
                },
                "{code:?} 不带已写条数，必须按整批保守上报"
            );
        }
    }
}
