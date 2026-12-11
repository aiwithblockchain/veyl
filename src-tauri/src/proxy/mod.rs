pub mod backup;
pub mod lease;
pub mod recovery;

#[cfg(target_os = "macos")]
pub mod guard;
#[cfg(target_os = "macos")]
pub mod guard_launch;
#[cfg(target_os = "macos")]
pub mod macos_wire;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "macos")]
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tokio::sync::watch;

use crate::runtime::RuntimeError;
use crate::runtime::RuntimeResult;
use backup::{BackupStore, Endpoint, FileBackupStore, ProxyBackup};
use lease::{
    FileLock, LeasePaths, ProxyLease, RecoveryReport, RecoverySource, RecoveryStatus,
};
use recovery::{decide, Decision};

pub use backup::{BackupStore as ProxyBackupStore, Endpoint as ProxyEndpoint, ProxyBackup as ProxyBackupSnapshot, SqliteBackupStore};
pub use lease::RecoveryReport as ProxyRecoveryReport;

/// 写系统代理被「需要管理员」拒绝时的授权策略，按调用路径显式传入。
/// macOS 会据此决定弹不弹管理员授权框；Windows 没有提权概念，实现里忽略。
#[cfg(target_os = "macos")]
pub use macos_wire::Prompt;
#[cfg(not(target_os = "macos"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompt {
    Ask,
    Never,
}

/// 一次系统代理写入走哪条执行路径。
///
/// 连接前由 Host 用能力探测选定：新 helper 走 `ProxyRoute::Helper`，
/// 只有开发/未打包构建才对 `Unsupported` 退回直连；其余调用方
/// （启动恢复、退出清理、看门狗之外的旧入口）仍用 `Direct`。
#[derive(Clone)]
pub enum ProxyRoute {
    /// 本机直连 `networksetup`（旧路径；非 macOS 与 dev 构建走这里）。
    Direct,
    /// 常驻 helper 的 `proxy_exec` 代跑：安装/升级时授权一次，之后不再弹框。
    #[cfg(target_os = "macos")]
    Helper(Arc<dyn crate::tun::backend::TunBackend>),
}

/// 连接失败时把「用户取消授权 / 等待授权超时」带给前端（`details.admin`）。
/// 只认 `macos_wire` 自己生成的完整错误串。
#[cfg(target_os = "macos")]
pub fn admin_outcome(error: &RuntimeError) -> Option<&'static str> {
    match error {
        RuntimeError::Proxy(detail) => macos_wire::admin_outcome(detail),
        _ => None,
    }
}

#[cfg(not(target_os = "macos"))]
pub fn admin_outcome(_error: &RuntimeError) -> Option<&'static str> {
    None
}

/// 启动恢复先用 `Prompt::Never` 快速跑一遍；失败原因若是「需要管理员」，
/// 说明这次恢复值得在窗口起来后用 `Prompt::Ask` 再试一次。
#[cfg(target_os = "macos")]
pub fn recovery_needs_admin_retry(report: &RecoveryReport) -> bool {
    report.status == RecoveryStatus::Failed
        && report
            .error
            .as_deref()
            .is_some_and(|text| text.contains(macos_wire::ADMIN_DENIED_MARK))
}

#[cfg(not(target_os = "macos"))]
pub fn recovery_needs_admin_retry(_report: &RecoveryReport) -> bool {
    false
}

/// 启动恢复线程每一轮的判定。退出意图优先于窗口状态：
/// 用户已经开始退出，就不再等窗口、也不再弹授权框（`Abandon`），
/// 调用方按 `Abandoned` 收尾，绝不进入 `Retried`。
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

/// 后台重试为什么结束，决定最终发布哪份恢复报告。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryRetryOutcome {
    /// 主窗口 30 秒内没显示出来：用户还没操作，最初的失败提示仍然成立。
    WindowMissing,
    /// 窗口已显示后用户开始退出：不再重试，沿用最初结果。
    Abandoned,
    /// 窗口起来了但运行时已不空闲：用户已经连上，连接路径自己处理了残留代理，
    /// 此时再报「恢复失败」是假警报。
    RuntimeBusy,
    /// 已用 `Prompt::Ask` 重试过一次。
    Retried,
}

/// 后台重试结束后该发布哪份恢复报告：
/// - `Retried` 且拿到报告 → 用重试报告；
/// - `Retried` 但没拿到（Ok(None) / 失败）→ 沿用最初结果；
/// - `WindowMissing` / `Abandoned` → 沿用最初结果；
/// - `RuntimeBusy` → `None`。
pub fn startup_recovery_publication(
    outcome: RecoveryRetryOutcome,
    retry_report: Option<RecoveryReport>,
    original: Option<RecoveryReport>,
) -> Option<RecoveryReport> {
    match outcome {
        RecoveryRetryOutcome::Retried => retry_report.or(original),
        RecoveryRetryOutcome::WindowMissing | RecoveryRetryOutcome::Abandoned => original,
        RecoveryRetryOutcome::RuntimeBusy => None,
    }
}

/// 一次 `apply` 的结果：即使最终失败，也带回已经成功写进去的条数。
/// `enable` 靠它区分「首写即失败」（一条都没写，可以当场作废备份）与
/// 「写了一半」（必须保留备份交给调用方的 `disable` 去还原）。
pub struct ApplyAttempt {
    pub written: usize,
    pub result: RuntimeResult<()>,
}

/// 用户动作等启动恢复的上限：30 秒等窗口 + 120 秒授权框 + 30 秒余量。
/// 命令面（读恢复结果）与连接/断开等入口共用这一个值，不要各写一遍。
pub const STARTUP_RECOVERY_WAIT_CAP: Duration = Duration::from_secs(180);

/// Windows 的两步注册表写入无法区分「完全没写」与「写了一半」：
/// 一律按已写一条保守处理，让调用方保留备份交给回滚还原。
/// 抽成不依赖 cfg 的纯函数，Windows 之外也能单测这层映射。
#[cfg_attr(not(windows), allow(dead_code))]
fn conservative_attempt(result: RuntimeResult<()>) -> ApplyAttempt {
    ApplyAttempt {
        written: 1,
        result,
    }
}

pub trait PlatformProxy: Send + Sync {
    fn platform(&self) -> &'static str;
    fn capture(&self) -> RuntimeResult<serde_json::Value>;
    fn apply(&self, port: u16, prompt: Prompt) -> ApplyAttempt;
    fn restore(&self, payload: &serde_json::Value, prompt: Prompt) -> RuntimeResult<()>;
    fn current(&self) -> RuntimeResult<Option<String>>;

    /// 当前所有已启用的系统代理端点（`server:port`）。退出前用它确认
    /// 我们写进去的端口已经没有任何服务在用。默认只查主代理。
    fn active_endpoints(&self) -> RuntimeResult<Vec<String>> {
        Ok(self.current()?.into_iter().collect())
    }

    /// 备份载荷里的「原始状态」在 `current()` 口径下的读数。
    /// 平台实现负责解析各自的载荷；解析不了就返回 `None`（按用户改过处理）。
    fn original_endpoint(&self, _payload: &serde_json::Value) -> Option<String> {
        None
    }
}

#[cfg(target_os = "macos")]
fn backend() -> &'static dyn PlatformProxy {
    &macos::MacProxy
}

#[cfg(windows)]
fn backend() -> &'static dyn PlatformProxy {
    &windows::WindowsProxy
}

#[cfg(not(any(target_os = "macos", windows)))]
struct UnsupportedProxy;

#[cfg(not(any(target_os = "macos", windows)))]
impl PlatformProxy for UnsupportedProxy {
    fn platform(&self) -> &'static str {
        std::env::consts::OS
    }

    fn capture(&self) -> RuntimeResult<serde_json::Value> {
        Ok(serde_json::Value::Null)
    }

    fn apply(&self, _port: u16, _prompt: Prompt) -> ApplyAttempt {
        ApplyAttempt {
            written: 0,
            result: Err(crate::runtime::RuntimeError::Proxy(format!(
                "system proxy is not supported on {}",
                std::env::consts::OS
            ))),
        }
    }

    fn restore(&self, _payload: &serde_json::Value, _prompt: Prompt) -> RuntimeResult<()> {
        Ok(())
    }

    fn current(&self) -> RuntimeResult<Option<String>> {
        Ok(None)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn backend() -> &'static dyn PlatformProxy {
    &UnsupportedProxy
}

#[derive(Debug, Clone, Serialize)]
pub struct ProxyStatus {
    pub platform: String,
    pub current: Option<String>,
    pub endpoint: Option<String>,
    pub has_backup: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RecoveryOutcome {
    Nothing,
    Recovered { endpoint: String },
    LeftAlone { current: String, endpoint: String },
}

/// 启动恢复「后台处理中」的守卫：Drop 时 settle。
/// 后台线程的提前 return 与 panic 都不会漏掉放行。
pub struct StartupRecoveryGuard {
    settled: watch::Sender<bool>,
}

impl Drop for StartupRecoveryGuard {
    fn drop(&mut self) {
        self.settled.send_replace(true);
    }
}

pub struct ProxyController {
    store: Box<dyn BackupStore>,
    backend: &'static dyn PlatformProxy,
    /// `None` = 不写租约（测试与旧构造路径）；`Some` = 生产路径。
    lease: Option<LeasePaths>,
    /// 拿到后全程持有：看门狗靠它判断 App 死没死。
    lease_lock: Mutex<Option<FileLock>>,
    /// 启动恢复闸门：`false` = 后台还在等窗口/授权，读恢复结果与连接入口
    /// 都要先等它 settle。默认 `true`，只有 lib.rs 计划后台重试时才置 pending。
    startup_recovery: watch::Sender<bool>,
    /// 退出流程已经开始的标记：启动恢复线程据此尽快收尾，不再等窗口、不再弹框。
    shutdown_requested: AtomicBool,
    /// 系统代理写操作的进程内串行闸门：helper 批次与直连 osascript 绝不能交错，
    /// 否则两批 `networksetup` 会写出混合状态。连接、断开、退出清理经过
    /// `enable` / `disable`（即本闸门）；启动与信号恢复走 `attempt_recovery`，
    /// 由 `begin_startup_recovery` / `wait_startup_recovery_settled` 闸门串行
    /// （连接、repair 入口都会先等它 settle），**不经过** `write_gate`。
    ///
    /// **锁序**：Host 层的 `runtime_ops` 可以先于本闸门持有（典型：退出/断开
    /// 在 `runtime_ops` 内调用 `disable`）；反向绝不允许——持有本闸门期间不会
    /// 等待 `runtime_ops` 或任何异步锁，也不会回调 Host 的写入口。本闸门只包住
    /// 一次 enable/disable 内部的同步系统写入。
    write_gate: Mutex<()>,
    /// 每次 `enable()` 安装/唤醒 LaunchAgent。测试为 false。
    #[cfg(target_os = "macos")]
    install_guard: bool,
}

impl ProxyController {
    pub fn new(store: Box<dyn BackupStore>) -> Self {
        Self {
            store,
            backend: backend(),
            lease: None,
            lease_lock: Mutex::new(None),
            startup_recovery: watch::Sender::new(true),
            shutdown_requested: AtomicBool::new(false),
            write_gate: Mutex::new(()),
            #[cfg(target_os = "macos")]
            install_guard: false,
        }
    }

    pub fn with_file_store(app_data_dir: impl AsRef<Path>) -> Self {
        Self::new(Box::new(FileBackupStore::in_app_data(app_data_dir)))
    }

    pub fn with_backend(store: Box<dyn BackupStore>, backend: &'static dyn PlatformProxy) -> Self {
        Self {
            store,
            backend,
            lease: None,
            lease_lock: Mutex::new(None),
            startup_recovery: watch::Sender::new(true),
            shutdown_requested: AtomicBool::new(false),
            write_gate: Mutex::new(()),
            #[cfg(target_os = "macos")]
            install_guard: false,
        }
    }

    /// 生产路径：租约与恢复报告落在数据目录（`.veyl` 或 `.veyl-dev`）。
    pub fn with_lease(mut self, app_data_dir: impl Into<PathBuf>) -> Self {
        self.lease = Some(LeasePaths::in_dir(app_data_dir));
        self
    }

    /// 每次 `enable()` 安装并唤醒用户级看门狗（只在正式路径启用）。
    #[cfg(target_os = "macos")]
    pub fn with_guard(mut self) -> Self {
        self.install_guard = true;
        self
    }

    pub fn platform(&self) -> &'static str {
        self.backend.platform()
    }

    /// 启动恢复进入「后台处理中」。返回的守卫在 Drop 时 settle，
    /// 提前 return / panic 也不会把等待者永远锁住。
    ///
    /// **不支持嵌套**：第二次 `begin` 会让第一次的守卫提前 settle。
    /// 只有 lib.rs 启动时的一处调用，不要并发调用。
    pub fn begin_startup_recovery(&self) -> StartupRecoveryGuard {
        debug_assert!(
            self.startup_recovery_is_settled(),
            "begin_startup_recovery 不支持嵌套：上一次守卫尚未 settle"
        );
        self.startup_recovery.send_replace(false);
        StartupRecoveryGuard {
            settled: self.startup_recovery.clone(),
        }
    }

    pub fn startup_recovery_is_settled(&self) -> bool {
        *self.startup_recovery.borrow()
    }

    /// 等启动恢复发布最终结果；超过 `cap` 返回 `false`（调用方记 warn 后继续）。
    pub async fn wait_startup_recovery_settled(&self, cap: Duration) -> bool {
        if self.startup_recovery_is_settled() {
            return true;
        }
        let mut receiver = self.startup_recovery.subscribe();
        let wait = async {
            loop {
                if *receiver.borrow_and_update() {
                    return;
                }
                if receiver.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::time::timeout(cap, wait).await.is_ok()
    }

    /// 退出流程开始：启动恢复线程据此尽快收尾，不再等窗口、不再弹授权框。
    pub fn note_shutdown(&self) {
        self.shutdown_requested.store(true, Ordering::SeqCst);
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested.load(Ordering::SeqCst)
    }

    /// 退出作废（用户取消 / 重启调度失败 / panic 收尾）：应用继续运行，
    /// 清掉退出标记，避免后台恢复线程一直被劝退。
    pub fn clear_shutdown(&self) {
        self.shutdown_requested.store(false, Ordering::SeqCst);
    }

    /// 首次启用时先备份；重复调用不会覆盖原始备份。
    ///
    /// 固定顺序（设计 §2.3）：`capture() → 写表 → flock → 写租约 → apply()`。
    /// 任一步崩溃都有兜底：没有租约时看门狗不动；下次启动按表恢复。
    ///
    /// `prompt` 传给平台写入：用户主动连接/断开用 `Ask`，信号清理、强制退出、
    /// 看门狗这类没有 UI 的路径用 `Never`。
    pub fn enable(&self, port: u16, prompt: Prompt) -> RuntimeResult<()> {
        self.enable_via(port, prompt, ProxyRoute::Direct)
    }

    /// 连接路径选定的执行方式；`route` 由 Host 在能力探测/升级后给出。
    pub fn enable_via(&self, port: u16, prompt: Prompt, route: ProxyRoute) -> RuntimeResult<()> {
        self.enable_inner(port, prompt, route)
    }

    fn enable_inner(&self, port: u16, prompt: Prompt, route: ProxyRoute) -> RuntimeResult<()> {
        // helper 批次与直连 osascript 互斥：两批 networksetup 同时跑会写出混合状态。
        let _write = self
            .write_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let endpoint = Endpoint::loopback(port);
        // 进入时表里已有备份 = 旧代理可能还挂在系统里（上次 restore 失败、
        // 启动恢复失败、repair_set_proxy 重设）。这种情况下首写失败也不能
        // 作废备份，否则旧代理还在却再也无法还原。
        // 取舍：macOS 上这种重连失败的回滚 restore 可能再弹一次授权框——
        // 这是为了还原用户旧代理的有意行为，不要当成 bug 去掉。
        let had_backup = self.store.load()?.is_some();
        if !had_backup {
            let payload = self.backend.capture()?;
            self.store.save(&ProxyBackup::new(
                self.backend.platform(),
                endpoint.clone(),
                payload,
            ))?;
        }

        if let Some(paths) = &self.lease {
            self.ensure_lease_lock(paths)?;
        }

        // 表里的 applied 必须记录「这次真正写进去的端点」：端口回退后重新连接时，
        // 表里可能还是上一次的端点，看门狗会把当前值当成用户改的。
        // 这段与有没有租约无关——没有租约的测试 / selftest 同样要让表与系统一致。
        let mut backup = self.store
            .load()?
            .ok_or_else(|| RuntimeError::Proxy("代理备份在写入前消失了".into()))?;
        if backup.applied != endpoint {
            backup.applied = endpoint.clone();
            if let Err(error) = self.store.save(&backup) {
                log::warn!("更新代理备份端点失败：{error}");
            }
        }

        if let Some(paths) = &self.lease {
            // 写租约用的端点必须与表刚更新的一致。
            let lease = ProxyLease::new(
                backup.platform.clone(),
                endpoint.to_string(),
                backup.payload.clone(),
            );
            if let Err(error) = lease::write_lease(&paths.lease(), &lease) {
                // 租约写不出来只影响「崩溃后 2 秒内恢复」，不阻断连接；
                // `proxy_backup` 表仍能覆盖下次启动。
                log::warn!("写代理租约失败，崩溃后只能等下次启动恢复：{error}");
            }
            #[cfg(target_os = "macos")]
            if self.install_guard {
                if let Err(error) = guard_launch::ensure_running() {
                    log::warn!("注册代理看门狗失败，崩溃后只能等下次启动恢复：{error}");
                }
            }
        }

        let attempt = match route {
            ProxyRoute::Direct => self.backend.apply(port, prompt),
            #[cfg(target_os = "macos")]
            ProxyRoute::Helper(backend) => self.apply_via_helper(&backup.payload, port, &backend),
        };
        // 一条都没写进去（典型：用户在管理员授权框里点了取消）且本次 enable 之前
        // 没有现存备份时，系统里没有任何我们的改动，备份留着只会让之后的 disable
        // 去还原一个没被破坏的状态，还可能再弹一次授权框；当场作废备份与租约。
        // 只要写过一条，或进来之前已有备份，就必须保留备份交给调用方的 disable
        // 走 restore——未启用的服务也可能已经被写入了地址，靠活动端点嗅探会漏掉它。
        if attempt.written == 0 && attempt.result.is_err() && !had_backup {
            log::info!("首次写入即失败且没有现存备份，作废本次代理备份与租约");
            if let Err(clear_error) = self.store.clear() {
                log::warn!("首写失败后清理代理备份失败：{clear_error}");
            }
            self.remove_lease();
        }
        attempt.result
    }

    pub fn disable(&self, prompt: Prompt) -> RuntimeResult<()> {
        self.disable_via(prompt, ProxyRoute::Direct)
    }

    /// 连接路径选定的执行方式；与 [`enable_via`](Self::enable_via) 成对使用，
    /// 保证还原与写入走同一条路径（helper 写的就由 helper 撤）。
    pub fn disable_via(&self, prompt: Prompt, route: ProxyRoute) -> RuntimeResult<()> {
        self.disable_inner(prompt, route)
    }

    fn disable_inner(&self, prompt: Prompt, route: ProxyRoute) -> RuntimeResult<()> {
        let _write = self
            .write_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // 仅 debug 构建：验收「退出时撤代理失败必须中止退出」用的故障注入。
        // release 构建里整段被编掉，运行时完全不认这个变量。
        #[cfg(debug_assertions)]
        if std::env::var("VEYL_FAULT_PROXY_DISABLE").ok().as_deref() == Some("1") {
            log::warn!(
                "故障注入已生效：VEYL_FAULT_PROXY_DISABLE=1，disable() 直接失败且未执行任何 networksetup"
            );
            return Err(RuntimeError::Proxy(
                "fault injection: VEYL_FAULT_PROXY_DISABLE=1".into(),
            ));
        }

        let Some(backup) = self.store.load()? else {
            self.remove_lease();
            return Ok(());
        };

        // restore → 校验 → 清表 → 删租约。中途失败时租约还在，看门狗会重放一次。
        match route {
            ProxyRoute::Direct => self.backend.restore(&backup.payload, prompt)?,
            #[cfg(target_os = "macos")]
            ProxyRoute::Helper(backend) => self.restore_via_helper(&backup.payload, &backend)?,
        }
        let endpoint = backup.applied.to_string();
        if self
            .backend
            .active_endpoints()?
            .iter()
            .any(|value| value == &endpoint)
        {
            return Err(RuntimeError::Proxy(format!(
                "{endpoint} 仍被网络服务使用"
            )));
        }
        self.store.clear()?;
        self.remove_lease();
        Ok(())
    }

    /// helper 批量写：服务列表**现取**（与直连路径的 `list_services` 等价），
    /// 避免用旧备份里的服务列表漏掉两次连接之间新增的网络服务。
    ///
    /// 失败按「未知已写条数」保守上报（见 [`helper_exec_error`]），备份必须保留：
    /// helper 在写了一半后失败时，客户端拿不到真实条数，把它当成首写失败作废备份
    /// 会让系统停在一个没有还原依据的半改状态。
    #[cfg(target_os = "macos")]
    fn apply_via_helper(
        &self,
        payload: &serde_json::Value,
        port: u16,
        backend: &Arc<dyn crate::tun::backend::TunBackend>,
    ) -> ApplyAttempt {
        // 现取失败（个别服务读不出设置）时退回备份里的服务列表：宁可覆盖旧清单，
        // 也不要因为一次读取失败让连接完全写不了代理。
        let services = match macos_wire::capture() {
            Ok(current) => services_from_payload(&current),
            Err(error) => {
                log::warn!("现取网络服务列表失败，改用备份载荷：{error}");
                services_from_payload(payload)
            }
        };
        let services = match services {
            Ok(services) => services,
            Err(error) => {
                return ApplyAttempt {
                    written: 0,
                    result: Err(error),
                }
            }
        };
        let backend = Arc::clone(backend);
        apply_batch_via_helper(&services, port, move |commands| {
            backend.proxy_exec(commands).map_err(helper_exec_error)
        })
    }

    #[cfg(target_os = "macos")]
    fn restore_via_helper(
        &self,
        payload: &serde_json::Value,
        backend: &Arc<dyn crate::tun::backend::TunBackend>,
    ) -> RuntimeResult<()> {
        let backend = Arc::clone(backend);
        let mut exec = macos::helper_batch_executor(move |commands: &[u8]| {
            backend.proxy_exec(commands).map_err(helper_exec_error)
        });
        let mut verify =
            |command: &macos_wire::BatchCommand| macos_wire::verify_batch_command(command);
        let (_written, result) = macos_wire::restore_batch_with(payload, &mut exec, &mut verify);
        result.map_err(RuntimeError::Proxy)
    }

    /// 我们最近一次写进系统的代理端点；没有备份时为 `None`。
    pub fn applied_endpoint(&self) -> RuntimeResult<Option<Endpoint>> {
        Ok(self.store.load()?.map(|backup| backup.applied))
    }

    /// 仍在使用指定端点的网络服务列表。退出流程用它做「确实已恢复」的校验。
    pub fn endpoint_in_use(&self, endpoint: &Endpoint) -> RuntimeResult<Vec<String>> {
        let target = endpoint.to_string();
        Ok(self
            .backend
            .active_endpoints()?
            .into_iter()
            .filter(|value| value == &target)
            .collect())
    }

    /// 当前系统代理端点（`server:port`），用于修复后的复读校验。
    pub fn current_endpoint(&self) -> RuntimeResult<Option<String>> {
        self.backend.current()
    }

    /// 只按 `proxy_backup` 表恢复（旧的入口，测试与 `recover_after_crash` 在用）。
    ///
    /// 生产启动路径用 [`recover_on_startup`](Self::recover_on_startup)：
    /// 它先消费看门狗报告、优先用租约，再回落到这张表。
    pub fn recover_stale(&self, prompt: Prompt) -> RuntimeResult<RecoveryOutcome> {
        let Some(backup) = self.store.load()? else {
            return Ok(RecoveryOutcome::Nothing);
        };
        let report = self.attempt_recovery(
            self.lease.as_ref(),
            RecoveryInput::Backup(backup),
            RecoverySource::Startup,
            false,
            prompt,
        )?;
        Ok(match report.status {
            RecoveryStatus::Restored => RecoveryOutcome::Recovered {
                endpoint: report.endpoint,
            },
            RecoveryStatus::AlreadyRestored => RecoveryOutcome::Nothing,
            RecoveryStatus::LeftAlone => RecoveryOutcome::LeftAlone {
                current: report.current.unwrap_or_default(),
                endpoint: report.endpoint,
            },
            RecoveryStatus::Failed => {
                return Err(RuntimeError::Proxy(
                    report
                        .error
                        .unwrap_or_else(|| "系统代理恢复失败".into()),
                ))
            }
        })
    }

    /// 启动时的完整恢复（设计 §4.1）：先锁、再读报告、再租约优先 / 表兜底。
    ///
    /// 返回本次启动的恢复结果给界面；**不落报告文件**（启动恢复当下就有
    /// App 在跑，写文件只会在正常退出后留下过期报告，下次启动误报）。
    ///
    /// `prompt` 由调用方决定：启动时不能在 setup 主线程等授权框，所以先用
    /// `Never` 快速试；确认是管理员拒绝后再在窗口起来后用 `Ask` 重试一次。
    pub fn recover_on_startup(&self, prompt: Prompt) -> RuntimeResult<Option<RecoveryReport>> {
        let Some(paths) = &self.lease else {
            return Ok(match self.recover_stale(prompt)? {
                RecoveryOutcome::Nothing => None,
                RecoveryOutcome::Recovered { endpoint } => Some(RecoveryReport::new(
                    RecoveryStatus::Restored,
                    endpoint,
                    self.backend.current().ok().flatten(),
                    None,
                    RecoverySource::Startup,
                )),
                RecoveryOutcome::LeftAlone { current, endpoint } => Some(RecoveryReport::new(
                    RecoveryStatus::LeftAlone,
                    endpoint,
                    Some(current),
                    None,
                    RecoverySource::Startup,
                )),
            });
        };

        // 1. 拿锁：拿不到说明看门狗正在收尸。它要跑约 18 次 networksetup，
        //    3 秒可能不够；超时后再等一轮，避免两边并发恢复，也避免它随后
        //    写出的报告漏在磁盘上、被下次正常启动误读。
        let lock_held = match self.ensure_lease_lock(paths) {
            Ok(()) => true,
            Err(error) => {
                log::warn!("启动时未拿到代理租约锁（看门狗可能仍在还原），再等一轮：{error}");
                match self.ensure_lease_lock(paths) {
                    Ok(()) => true,
                    Err(error) => {
                        log::warn!("仍未拿到代理租约锁，继续恢复；稍后会清掉迟到的报告：{error}");
                        false
                    }
                }
            }
        };

        // 2. 读看门狗留下的报告，并按它处理备份表。
        let prior = match lease::take_report(&paths.report()) {
            Ok(report) => report,
            Err(error) => {
                log::warn!("读取代理恢复报告失败：{error}");
                None
            }
        };
        let mut table_settled = false;
        if let Some(report) = &prior {
            match report.status {
                RecoveryStatus::Restored | RecoveryStatus::AlreadyRestored => {
                    self.store.clear()?;
                    table_settled = true;
                }
                RecoveryStatus::LeftAlone => {
                    // 归档是证据，不是前置条件：写不进去也必须清表（§4.2）。
                    if let Err(error) = self.archive_table_backup(paths) {
                        log::warn!("归档 LeftAlone 备份失败（继续清表）：{error}");
                    }
                    self.store.clear()?;
                    table_settled = true;
                }
                RecoveryStatus::Failed => {}
            }
        }

        // 3. 租约优先，表兜底。
        let input = match lease::read_lease(&paths.lease()) {
            Ok(Some(entry)) => Some(RecoveryInput::Lease(entry)),
            Ok(None) => {
                if table_settled {
                    None
                } else {
                    self.store.load()?.map(RecoveryInput::Backup)
                }
            }
            Err(error) => {
                // 租约损坏：删掉它，交给表（表是应用侧事实源）。
                log::warn!("读代理租约失败，改按备份表恢复：{error}");
                let _ = lease::remove_if_exists(&paths.lease());
                self.store.load()?.map(RecoveryInput::Backup)
            }
        };

        let outcome = (|| -> RuntimeResult<Option<RecoveryReport>> {
            let Some(input) = input else {
                return Ok(prior);
            };
            let report = self.attempt_recovery(
                Some(paths),
                input,
                RecoverySource::Startup,
                false,
                prompt,
            )?;
            if let Some(prior) = prior {
                // 第二步已经确认过一次，这次只是幂等复读；保留信息量更大的那份。
                if prior.status != RecoveryStatus::Failed
                    && report.status == RecoveryStatus::AlreadyRestored
                {
                    return Ok(Some(prior));
                }
            }
            Ok(Some(report))
        })();

        // 没拿到锁：看门狗可能在我们处理完之后才写完报告。它描述的是同一场崩溃，
        // App 已经自己恢复过；这份报告若留到下次启动，就会在正常退出后误弹提示。
        if !lock_held {
            drain_late_reports(paths);
        }
        outcome
    }

    /// `SIGTERM` / `SIGINT` / `SIGHUP` 的进程内兜底：按同一套判定还原一次。
    /// 结果写报告文件，供下次启动提示（看门狗没跑或被信号打断时）。
    ///
    /// 信号清理线程 2 秒后硬退出，绝不能弹授权框——调用方传 `Never`。
    pub fn recover_on_signal(&self, prompt: Prompt) -> RuntimeResult<Option<RecoveryReport>> {
        let Some(paths) = &self.lease else {
            return Ok(None);
        };
        let input = match lease::read_lease(&paths.lease()) {
            Ok(Some(entry)) => Some(RecoveryInput::Lease(entry)),
            Ok(None) => self.store.load()?.map(RecoveryInput::Backup),
            Err(error) => {
                log::warn!("信号清理读到损坏的租约，改按备份表恢复：{error}");
                let _ = lease::remove_if_exists(&paths.lease());
                self.store.load()?.map(RecoveryInput::Backup)
            }
        };
        let Some(input) = input else {
            return Ok(None);
        };
        let report =
            self.attempt_recovery(Some(paths), input, RecoverySource::Signal, true, prompt)?;
        Ok(Some(report))
    }

    pub fn status(&self) -> RuntimeResult<ProxyStatus> {
        let backup = self.store.load()?;
        Ok(ProxyStatus {
            platform: self.backend.platform().to_string(),
            current: self.backend.current()?,
            endpoint: backup.as_ref().map(|b| b.applied.to_string()),
            has_backup: backup.is_some(),
        })
    }

    fn ensure_lease_lock(&self, paths: &LeasePaths) -> RuntimeResult<()> {
        self.ensure_lease_lock_for(paths, Duration::from_secs(3))
    }

    fn ensure_lease_lock_for(&self, paths: &LeasePaths, timeout: Duration) -> RuntimeResult<()> {
        let mut held = self
            .lease_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if held.is_some() {
            return Ok(());
        }
        match FileLock::exclusive_with_timeout(&paths.lease_lock(), timeout) {
            Ok(Some(lock)) => {
                *held = Some(lock);
                Ok(())
            }
            Ok(None) => Err(RuntimeError::Proxy(
                "代理看门狗仍在还原上次的系统代理，请稍后重试".into(),
            )),
            Err(error) => Err(RuntimeError::Proxy(format!(
                "获取代理租约锁失败：{error}"
            ))),
        }
    }

    /// 失败报告里的 `current`：契约 §7.13 要求它是「失败那刻的值」。
    fn current_now(&self) -> Option<String> {
        self.backend.current().ok().flatten()
    }

    fn remove_lease(&self) {
        let Some(paths) = &self.lease else {
            return;
        };
        if let Err(error) = lease::remove_if_exists(&paths.lease()) {
            log::warn!("删除代理租约失败：{error}");
        }
    }

    /// 恢复的核心：判定 → 还原/保留 → 清表删租约 → 出报告。
    ///
    /// 看门狗与启动/信号恢复都走这一份（看门狗直接调 `recovery::decide`，
    /// 通过 `guard::check_once`）；这里只负责 App 侧对 `proxy_backup` 的收尾。
    fn attempt_recovery(
        &self,
        paths: Option<&LeasePaths>,
        input: RecoveryInput,
        source: RecoverySource,
        write_report_file: bool,
        prompt: Prompt,
    ) -> RuntimeResult<RecoveryReport> {
        let (payload, endpoint, platform) = match &input {
            RecoveryInput::Lease(entry) => (
                entry.payload.clone(),
                entry.endpoint.clone(),
                entry.platform.clone(),
            ),
            RecoveryInput::Backup(backup) => (
                backup.payload.clone(),
                backup.applied.to_string(),
                backup.platform.clone(),
            ),
        };

        let current = match self.backend.current() {
            Ok(current) => current,
            Err(error) => {
                return Ok(RecoveryReport::new(
                    RecoveryStatus::Failed,
                    endpoint,
                    None,
                    Some(format!("读取系统代理失败：{error}")),
                    source,
                ))
            }
        };
        let original = self.backend.original_endpoint(&payload);

        let report = match decide(current.as_deref(), original.as_deref(), &endpoint) {
            Decision::Restored => match self.backend.restore(&payload, prompt) {
                Ok(()) => match self.backend.active_endpoints() {
                    Ok(endpoints) if !endpoints.iter().any(|value| value == &endpoint) => {
                        self.retire(paths, &input)?;
                        RecoveryReport::new(
                            RecoveryStatus::Restored,
                            endpoint,
                            self.backend.current().ok().flatten(),
                            None,
                            source,
                        )
                    }
                    Ok(_) => RecoveryReport::new(
                        RecoveryStatus::Failed,
                        endpoint.clone(),
                        self.current_now(),
                        Some(format!("还原后 {endpoint} 仍被网络服务使用")),
                        source,
                    ),
                    Err(error) => RecoveryReport::new(
                        RecoveryStatus::Failed,
                        endpoint.clone(),
                        self.current_now(),
                        Some(format!("校验系统代理失败：{error}")),
                        source,
                    ),
                },
                Err(error) => RecoveryReport::new(
                    RecoveryStatus::Failed,
                    endpoint.clone(),
                    self.current_now(),
                    Some(format!("还原系统代理失败：{error}")),
                    source,
                ),
            },
            Decision::AlreadyRestored => {
                self.retire(paths, &input)?;
                RecoveryReport::new(
                    RecoveryStatus::AlreadyRestored,
                    endpoint,
                    current,
                    None,
                    source,
                )
            }
            Decision::LeftAlone { current } => {
                if let Some(paths) = paths {
                    // 归档失败不能挡住清表（§4.2 修正必须生效）。
                    if let Err(error) = self.archive_left_alone(paths, &input, &platform) {
                        log::warn!("归档 LeftAlone 备份失败（继续清表）：{error}");
                    }
                }
                self.retire(paths, &input)?;
                RecoveryReport::new(
                    RecoveryStatus::LeftAlone,
                    endpoint,
                    current,
                    None,
                    source,
                )
            }
        };

        if write_report_file {
            if let Some(paths) = paths {
                if let Err(error) = lease::write_report(&paths.report(), &report) {
                    log::warn!("写代理恢复报告失败：{error}");
                }
            }
        }
        Ok(report)
    }

    /// 备份已经有了结论：清表、删租约。`failed` 不会走到这里。
    fn retire(&self, paths: Option<&LeasePaths>, input: &RecoveryInput) -> RuntimeResult<()> {
        self.store.clear()?;
        if let Some(paths) = paths {
            if matches!(input, RecoveryInput::Lease(_)) {
                lease::remove_if_exists(&paths.lease()).map_err(|error| {
                    RuntimeError::State(format!("删除代理租约失败：{error}"))
                })?;
            } else {
                // 表兜底时也可能留着一个坏租约，一并清掉。
                let _ = lease::remove_if_exists(&paths.lease());
            }
        }
        Ok(())
    }

    /// §4.2：`LeftAlone` 时把旧备份移走后清表，避免下次断开时覆盖用户的新设置。
    fn archive_left_alone(
        &self,
        paths: &LeasePaths,
        input: &RecoveryInput,
        platform: &str,
    ) -> RuntimeResult<()> {
        let backup = match input {
            RecoveryInput::Backup(backup) => Some(backup.clone()),
            RecoveryInput::Lease(entry) => self.store.load()?.or_else(|| {
                Endpoint::parse(&entry.endpoint).map(|applied| {
                    ProxyBackup::new(platform.to_string(), applied, entry.payload.clone())
                })
            }),
        };
        match backup {
            Some(backup) => write_left_alone(paths, &backup),
            None => Ok(()),
        }
    }

    /// 表格兜底的 `LeftAlone`：把表里的备份归档后清表。
    fn archive_table_backup(&self, paths: &LeasePaths) -> RuntimeResult<()> {
        match self.store.load()? {
            Some(backup) => write_left_alone(paths, &backup),
            None => Ok(()),
        }
    }
}

/// 拿锁超时后清掉看门狗「迟到」的报告。
///
/// 这种报告描述的是启动时同一场崩溃，App 已经自己恢复过；若留到下一次启动，
/// 就会在一次正常退出之后误弹「上次没退出干净」。立即清一次，再用一个短线程
/// 兜住「恰好晚于这次清理」的写入（看门狗写完报告才放锁，之后不会再有新报告）。
fn drain_late_reports(paths: &LeasePaths) {
    match lease::take_report(&paths.report()) {
        Ok(Some(report)) => log::warn!("丢弃看门狗迟到的恢复报告：{:?}", report.status),
        Ok(None) => {}
        Err(error) => log::warn!("清理迟到的代理恢复报告失败：{error}"),
    }

    let report_path = paths.report();
    std::thread::spawn(move || {
        for delay in [2u64, 5, 10] {
            std::thread::sleep(Duration::from_secs(delay));
            match lease::take_report(&report_path) {
                Ok(Some(report)) => {
                    log::warn!("丢弃看门狗迟到的恢复报告：{:?}", report.status);
                    return;
                }
                Ok(None) => {}
                Err(error) => {
                    log::warn!("清理迟到的代理恢复报告失败：{error}");
                    return;
                }
            }
        }
    });
}

fn write_left_alone(paths: &LeasePaths, backup: &ProxyBackup) -> RuntimeResult<()> {
    let bytes = serde_json::to_vec_pretty(backup)
        .map_err(|error| RuntimeError::State(format!("序列化左置备份失败：{error}")))?;
    lease::write_atomic_private(&paths.left_alone(), &bytes)
        .map_err(|error| RuntimeError::State(format!("归档左置备份失败：{error}")))
}

enum RecoveryInput {
    Lease(ProxyLease),
    Backup(ProxyBackup),
}

#[cfg(target_os = "macos")]
fn services_from_payload(payload: &serde_json::Value) -> RuntimeResult<Vec<String>> {
    let services = payload
        .get("services")
        .and_then(|value| value.as_array())
        .ok_or_else(|| RuntimeError::Proxy("macOS 代理备份缺少服务列表".into()))?;
    Ok(services
        .iter()
        .filter_map(|item| item.get("service").and_then(|value| value.as_str()))
        .map(str::to_string)
        .collect())
}

#[cfg(target_os = "macos")]
fn apply_batch_via_helper<F>(services: &[String], port: u16, call: F) -> ApplyAttempt
where
    F: FnMut(&[u8]) -> Result<u32, macos::HelperExecError>,
{
    let mut exec = macos::helper_batch_executor(call);
    let mut verify =
        |command: &macos_wire::BatchCommand| macos_wire::verify_batch_command(command);
    let (written, result) = macos_wire::apply_batch_with(services, port, &mut exec, &mut verify);
    ApplyAttempt {
        written,
        result: result.map_err(RuntimeError::Proxy),
    }
}

/// helper 回包 → 批量执行器失败分类。
///
/// 非超时失败**不暴露已写条数**（`TunError` 只有 code/message），按整批保守上报：
/// 备份因此一定保留，交给之后的 disable 还原。这不是「重发」——同一次调用里
/// 绝不重试，也绝不改走直连（超时后命令可能仍在 helper 里执行，两批会交错）。
#[cfg(target_os = "macos")]
fn helper_exec_error(error: crate::tun::backend::TunError) -> macos::HelperExecError {
    match error.code {
        crate::tun::backend::TunErrorCode::Timeout => macos::HelperExecError::Timeout,
        _ => macos::HelperExecError::Failed {
            written: usize::MAX,
            message: error.message,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::sync::Mutex;

    use super::*;

    struct Fake {
        current: Mutex<Option<String>>,
        applied: Mutex<Vec<u16>>,
        fail_apply: AtomicBool,
        /// 写进去之后再报错：模拟「写了一半」。
        fail_after_write: bool,
        /// 地址写进去了、开关没打开：活动端点为空，但已经写过一条。
        write_without_enabling: bool,
        /// Windows 两步注册表写入中途失败：调用方只能拿到 written=1 + 错误。
        windows_partial_failure: bool,
        /// 备份载荷里的「原始状态」，可与 `current` 不同（服务关闭但配了地址）。
        captured_original: Option<String>,
        last_written: Mutex<Option<usize>>,
        restored: Mutex<usize>,
        lease_path: Mutex<Option<PathBuf>>,
        lease_seen_at_apply: Mutex<bool>,
    }

    impl Fake {
        fn new(current: Option<&str>) -> Self {
            Self {
                current: Mutex::new(current.map(str::to_string)),
                applied: Mutex::new(vec![]),
                fail_apply: AtomicBool::new(false),
                fail_after_write: false,
                write_without_enabling: false,
                windows_partial_failure: false,
                captured_original: None,
                last_written: Mutex::new(None),
                restored: Mutex::new(0),
                lease_path: Mutex::new(None),
                lease_seen_at_apply: Mutex::new(false),
            }
        }

        fn original(&self) -> Option<String> {
            self.captured_original
                .clone()
                .or_else(|| self.current.lock().unwrap().clone())
        }

        fn last_written(&self) -> Option<usize> {
            *self.last_written.lock().unwrap()
        }
    }

    impl PlatformProxy for Fake {
        fn platform(&self) -> &'static str {
            "fake"
        }

        fn capture(&self) -> RuntimeResult<serde_json::Value> {
            Ok(serde_json::json!({ "original": self.original() }))
        }

        fn apply(&self, port: u16, _prompt: Prompt) -> ApplyAttempt {
            if self.fail_apply.load(Ordering::SeqCst) {
                *self.last_written.lock().unwrap() = Some(0);
                return ApplyAttempt {
                    written: 0,
                    result: Err(crate::runtime::RuntimeError::Proxy("denied".into())),
                };
            }
            if self.windows_partial_failure {
                // Windows 两步写入：第一步已落盘、第二步失败，只能报 written=1。
                *self.last_written.lock().unwrap() = Some(1);
                return ApplyAttempt {
                    written: 1,
                    result: Err(crate::runtime::RuntimeError::Proxy(
                        "write ProxyServer: access denied".into(),
                    )),
                };
            }
            *self.lease_seen_at_apply.lock().unwrap() = self
                .lease_path
                .lock()
                .unwrap()
                .as_ref()
                .map(|path| path.exists())
                .unwrap_or(false);
            self.applied.lock().unwrap().push(port);
            *self.last_written.lock().unwrap() = Some(1);
            if self.write_without_enabling {
                return ApplyAttempt {
                    written: 1,
                    result: Err(crate::runtime::RuntimeError::Proxy("state denied".into())),
                };
            }
            *self.current.lock().unwrap() = Some(format!("127.0.0.1:{port}"));
            if self.fail_after_write {
                return ApplyAttempt {
                    written: 1,
                    result: Err(crate::runtime::RuntimeError::Proxy("denied halfway".into())),
                };
            }
            ApplyAttempt {
                written: 1,
                result: Ok(()),
            }
        }

        fn restore(&self, payload: &serde_json::Value, _prompt: Prompt) -> RuntimeResult<()> {
            *self.restored.lock().unwrap() += 1;
            let original = payload
                .get("original")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            *self.current.lock().unwrap() = original;
            Ok(())
        }

        fn current(&self) -> RuntimeResult<Option<String>> {
            Ok(self.current.lock().unwrap().clone())
        }

        fn original_endpoint(&self, payload: &serde_json::Value) -> Option<String> {
            payload.get("original").and_then(|v| v.as_str()).map(str::to_string)
        }
    }

    fn controller(fake: &'static Fake) -> ProxyController {
        ProxyController::with_backend(Box::new(backup::MemoryBackupStore::new()), fake)
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("veyl-proxy-{tag}-{:016x}", rand::random::<u64>()))
    }

    #[test]
    fn enabling_then_disabling_restores_the_original() {
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));
        let ctrl = controller(fake);

        ctrl.enable(2080, Prompt::Ask).unwrap();
        assert_eq!(fake.current().unwrap().as_deref(), Some("127.0.0.1:2080"));
        assert!(ctrl.status().unwrap().has_backup);

        ctrl.disable(Prompt::Ask).unwrap();
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(!ctrl.status().unwrap().has_backup);
    }

    #[test]
    fn enabling_twice_keeps_the_first_backup() {
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));
        let ctrl = controller(fake);

        ctrl.enable(2080, Prompt::Ask).unwrap();
        ctrl.enable(2090, Prompt::Ask).unwrap();
        // 再次成功只是改端点：原始备份仍指向用户原来的代理。
        assert_eq!(fake.current().unwrap().as_deref(), Some("127.0.0.1:2090"));
        assert_eq!(
            ctrl.applied_endpoint().unwrap(),
            Some(Endpoint::loopback(2090))
        );

        ctrl.disable(Prompt::Ask).unwrap();
        assert_eq!(
            *fake.restored.lock().unwrap(),
            1,
            "两次成功 enable 后断开只需要还原一次"
        );
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(!ctrl.status().unwrap().has_backup);
    }

    #[test]
    fn the_windows_conservative_mapping_always_reports_one_written() {
        let ok = conservative_attempt(Ok(()));
        assert_eq!(ok.written, 1, "成功按写了一条");
        assert!(ok.result.is_ok());

        let err = conservative_attempt(Err(RuntimeError::Proxy(
            "write ProxyServer: access denied".into(),
        )));
        assert_eq!(err.written, 1, "失败也按写了一条，交给回滚还原");
        assert!(err.result.is_err());
    }

    #[test]
    fn recovery_leaves_user_changes_alone() {
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));
        let ctrl = controller(fake);
        ctrl.enable(2080, Prompt::Ask).unwrap();
        *fake.current.lock().unwrap() = Some("user-proxy:3128".into());

        let outcome = ctrl.recover_stale(Prompt::Ask).unwrap();
        assert_eq!(
            outcome,
            RecoveryOutcome::LeftAlone {
                current: "user-proxy:3128".into(),
                endpoint: "127.0.0.1:2080".into()
            }
        );
        assert_eq!(fake.current().unwrap().as_deref(), Some("user-proxy:3128"));
        // §4.2：用户改过之后旧备份必须作废，不能再覆盖用户的新设置。
        assert!(!ctrl.status().unwrap().has_backup);
    }

    #[test]
    fn recovery_restores_our_own_leftover() {
        let fake = Box::leak(Box::new(Fake::new(None)));
        let ctrl = controller(fake);
        ctrl.enable(2080, Prompt::Ask).unwrap();

        let outcome = ctrl.recover_stale(Prompt::Ask).unwrap();
        assert_eq!(
            outcome,
            RecoveryOutcome::Recovered {
                endpoint: "127.0.0.1:2080".into()
            }
        );
        assert_eq!(fake.current().unwrap(), None);
    }

    #[test]
    fn a_leftover_backup_in_sqlite_is_recovered_on_startup() {
        use std::sync::Arc;

        let store = Arc::new(crate::store::Store::open_in_memory().unwrap());
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));

        let first = ProxyController::with_backend(
            Box::new(crate::proxy::SqliteBackupStore::new(Arc::clone(&store))),
            fake,
        );
        first.enable(2080, Prompt::Ask).unwrap();
        assert_eq!(fake.current().unwrap().as_deref(), Some("127.0.0.1:2080"));
        // 模拟异常退出：不调用 disable，直接构造新的控制器走启动恢复。
        drop(first);

        let second = ProxyController::with_backend(
            Box::new(crate::proxy::SqliteBackupStore::new(store)),
            fake,
        );
        assert_eq!(
            second.recover_stale(Prompt::Ask).unwrap(),
            RecoveryOutcome::Recovered {
                endpoint: "127.0.0.1:2080".into()
            }
        );
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(!second.status().unwrap().has_backup);
    }

    #[test]
    fn recovery_clears_a_backup_when_proxy_is_already_off() {
        let mut fake = Fake::new(None);
        fake.fail_apply = AtomicBool::new(true);
        let fake = Box::leak(Box::new(fake));
        let ctrl = controller(fake);
        assert!(ctrl.enable(2080, Prompt::Ask).is_err());
        assert_eq!(ctrl.recover_stale(Prompt::Ask).unwrap(), RecoveryOutcome::Nothing);
        assert!(!ctrl.status().unwrap().has_backup);
    }

    #[test]
    fn a_first_write_cancelled_rolls_back_without_calling_restore() {
        let mut fake = Fake::new(Some("corp-proxy:8080"));
        fake.fail_apply = AtomicBool::new(true);
        let fake = Box::leak(Box::new(fake));
        let ctrl = controller(fake);

        assert!(ctrl.enable(2080, Prompt::Ask).is_err());
        assert_eq!(fake.last_written(), Some(0), "首写失败必须报 0 条");
        assert!(
            !ctrl.status().unwrap().has_backup,
            "一条都没写进去时必须当场清表，不能留给回滚"
        );
        assert_eq!(
            *fake.restored.lock().unwrap(),
            0,
            "首写即取消不能再走 restore 弹第二次授权框"
        );
        // 调用方的回滚（disable）找不到备份，直接成功，也不会调 restore。
        ctrl.disable(Prompt::Ask).unwrap();
        assert_eq!(*fake.restored.lock().unwrap(), 0);
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
    }

    #[test]
    fn a_half_written_apply_keeps_the_backup_for_restore_rollback() {
        let mut fake = Fake::new(Some("corp-proxy:8080"));
        fake.fail_after_write = true;
        let fake = Box::leak(Box::new(fake));
        let ctrl = controller(fake);

        assert!(ctrl.enable(2080, Prompt::Ask).is_err());
        assert!(
            matches!(fake.last_written(), Some(n) if n > 0),
            "半写必须报「写过」，具体条数由平台实现决定"
        );
        assert!(
            ctrl.status().unwrap().has_backup,
            "已经写了一半：备份必须留给回滚去还原"
        );
        ctrl.disable(Prompt::Ask).unwrap();
        assert_eq!(*fake.restored.lock().unwrap(), 1);
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
    }

    #[test]
    fn a_partial_write_to_a_disabled_service_keeps_the_backup_for_restore() {
        let mut fake = Fake::new(None);
        // 用户的网络服务原本是关闭的，但配了地址：活动端点为空，
        // 端点嗅探会误判成「一条没写」，此时绝不能清备份。
        fake.captured_original = Some("corp-proxy:8080".into());
        fake.write_without_enabling = true;
        let fake = Box::leak(Box::new(fake));
        let ctrl = controller(fake);

        assert!(ctrl.enable(2080, Prompt::Ask).is_err());
        assert!(
            matches!(fake.last_written(), Some(n) if n > 0),
            "地址已经写进去，必须报「写过」"
        );
        assert!(
            ctrl.status().unwrap().has_backup,
            "没有活动端点也不能当没写过：备份必须保留"
        );
        // 回滚走 restore，用户原来的地址被写回。
        ctrl.disable(Prompt::Ask).unwrap();
        assert_eq!(*fake.restored.lock().unwrap(), 1);
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(!ctrl.status().unwrap().has_backup);
    }

    #[test]
    fn a_failed_reapply_keeps_an_existing_backup() {
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));
        let ctrl = controller(fake);
        ctrl.enable(2080, Prompt::Ask).unwrap();

        // 第二次 enable 首条就被拒（旧代理可能还在系统里）：表里已有原始备份，
        // 绝不能按「一条没写」作废。
        fake.fail_apply.store(true, Ordering::SeqCst);
        assert!(ctrl.enable(2090, Prompt::Ask).is_err());
        assert!(
            ctrl.status().unwrap().has_backup,
            "进入 enable 前已有备份时必须保留"
        );

        ctrl.disable(Prompt::Ask).unwrap();
        assert_eq!(*fake.restored.lock().unwrap(), 1);
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(!ctrl.status().unwrap().has_backup);
    }

    // 走代理租约锁（flock 只在 Unix 可用）。
    #[cfg(unix)]
    #[test]
    fn a_failed_reapply_keeps_the_existing_backup_and_lease() {
        let dir = temp_dir("reapply-lease");
        let paths = LeasePaths::in_dir(&dir);
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));
        let ctrl = controller(fake).with_lease(&dir);
        ctrl.enable(2080, Prompt::Ask).unwrap();
        assert!(paths.lease().exists(), "首次 enable 应写出租约");

        // 进入前已有备份：本次首写失败不能删租约，看门狗还得据此还原旧代理。
        fake.fail_apply.store(true, Ordering::SeqCst);
        assert!(ctrl.enable(2090, Prompt::Ask).is_err());
        assert!(ctrl.status().unwrap().has_backup, "已有备份必须保留");
        assert!(paths.lease().exists(), "已有备份时不能删租约");

        ctrl.disable(Prompt::Ask).unwrap();
        assert!(!paths.lease().exists(), "还原成功后才删租约");
        assert!(!ctrl.status().unwrap().has_backup);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_windows_style_partial_failure_keeps_the_backup_for_restore() {
        let mut fake = Fake::new(Some("corp-proxy:8080"));
        // Windows 两步注册表写入：第二步失败，调用方只拿到 written=1 + 错误。
        fake.windows_partial_failure = true;
        let fake = Box::leak(Box::new(fake));
        let ctrl = controller(fake);

        assert!(ctrl.enable(2080, Prompt::Ask).is_err());
        assert!(
            ctrl.status().unwrap().has_backup,
            "Windows 部分写入必须保留备份"
        );
        ctrl.disable(Prompt::Ask).unwrap();
        assert_eq!(*fake.restored.lock().unwrap(), 1);
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
    }

    #[test]
    fn endpoint_in_use_follows_the_applied_endpoint() {
        let fake = Box::leak(Box::new(Fake::new(None)));
        let ctrl = controller(fake);
        ctrl.enable(4321, Prompt::Ask).unwrap();

        assert_eq!(
            ctrl.applied_endpoint().unwrap(),
            Some(Endpoint::loopback(4321))
        );
        assert_eq!(
            ctrl.endpoint_in_use(&Endpoint::loopback(4321)).unwrap().len(),
            1
        );
        assert!(ctrl
            .endpoint_in_use(&Endpoint::loopback(9999))
            .unwrap()
            .is_empty());

        ctrl.disable(Prompt::Ask).unwrap();
        assert!(ctrl
            .endpoint_in_use(&Endpoint::loopback(4321))
            .unwrap()
            .is_empty());
    }

    // 走代理租约锁（flock 只在 Unix 可用）。
    #[cfg(unix)]
    #[test]
    fn the_lease_is_written_before_apply_and_removed_after_disable() {
        let dir = temp_dir("lease-order");
        let paths = LeasePaths::in_dir(&dir);
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));
        *fake.lease_path.lock().unwrap() = Some(paths.lease());
        let ctrl = controller(fake).with_lease(&dir);

        ctrl.enable(2080, Prompt::Ask).unwrap();
        assert!(
            *fake.lease_seen_at_apply.lock().unwrap(),
            "apply 之前必须已经写好租约"
        );
        let lease = lease::read_lease(&paths.lease()).unwrap().unwrap();
        assert_eq!(lease.endpoint, "127.0.0.1:2080");

        ctrl.disable(Prompt::Ask).unwrap();
        assert!(!paths.lease().exists(), "正常断开后租约必须删除");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 走代理租约锁（flock 只在 Unix 可用）。
    #[cfg(unix)]
    #[test]
    fn left_alone_archives_the_backup_and_clears_the_table() {
        let dir = temp_dir("left-alone");
        let paths = LeasePaths::in_dir(&dir);
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));
        let ctrl = controller(fake).with_lease(&dir);
        ctrl.enable(2080, Prompt::Ask).unwrap();
        *fake.current.lock().unwrap() = Some("user-proxy:3128".into());
        // 模拟崩溃：把租约写出来。
        let backup = ctrl.store.load().unwrap().unwrap();
        lease::write_lease(
            &paths.lease(),
            &ProxyLease::new("fake", "127.0.0.1:2080", backup.payload),
        )
        .unwrap();

        let report = ctrl.recover_on_startup(Prompt::Ask).unwrap().unwrap();
        assert_eq!(report.status, RecoveryStatus::LeftAlone);
        assert_eq!(report.current.as_deref(), Some("user-proxy:3128"));
        assert!(paths.left_alone().exists(), "旧备份必须留证据");
        assert!(!ctrl.status().unwrap().has_backup, "旧备份必须作废");
        assert!(!paths.lease().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 走代理租约锁（flock 只在 Unix 可用）。
    #[cfg(unix)]
    #[test]
    fn startup_consumes_the_watchdog_report_and_clears_the_backup() {
        let dir = temp_dir("watchdog-report");
        let paths = LeasePaths::in_dir(&dir);
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));
        let ctrl = controller(fake).with_lease(&dir);
        ctrl.enable(2080, Prompt::Ask).unwrap();
        ctrl.disable(Prompt::Ask).unwrap();
        // 再造一份“看门狗已经修好”的表与报告。
        ctrl.enable(2080, Prompt::Ask).unwrap();
        *fake.current.lock().unwrap() = Some("corp-proxy:8080".into());
        lease::write_report(
            &paths.report(),
            &RecoveryReport::new(
                RecoveryStatus::Restored,
                "127.0.0.1:2080",
                Some("corp-proxy:8080".into()),
                None,
                RecoverySource::Watchdog,
            ),
        )
        .unwrap();
        let _ = lease::remove_if_exists(&paths.lease());

        let report = ctrl.recover_on_startup(Prompt::Ask).unwrap().unwrap();
        assert_eq!(report.status, RecoveryStatus::Restored);
        assert_eq!(report.source, RecoverySource::Watchdog);
        assert!(!ctrl.status().unwrap().has_backup, "报告已处理，表必须清掉");
        assert!(!paths.report().exists(), "报告只消费一次");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 走代理租约锁（flock 只在 Unix 可用）。
    #[cfg(unix)]
    #[test]
    fn startup_restores_from_the_lease_without_leaving_a_report() {
        let dir = temp_dir("lease-recovery");
        let paths = LeasePaths::in_dir(&dir);
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));
        let ctrl = controller(fake).with_lease(&dir);
        ctrl.enable(2080, Prompt::Ask).unwrap();
        assert_eq!(fake.current().unwrap().as_deref(), Some("127.0.0.1:2080"));
        // 模拟进程被杀：不 disable，租约还在。换一个控制器（等价于下次启动）。
        drop(ctrl);
        let ctrl = ProxyController::with_backend(
            Box::new(backup::MemoryBackupStore::new()),
            fake,
        )
        .with_lease(&dir);
        // 用同一个存储模拟表里还有备份：直接把租约读出来恢复即可。
        let report = ctrl.recover_on_startup(Prompt::Ask).unwrap().unwrap();
        assert_eq!(report.status, RecoveryStatus::Restored);
        assert_eq!(report.source, RecoverySource::Startup);
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(!paths.lease().exists());
        assert!(
            !paths.report().exists(),
            "启动恢复不落报告文件（正常退出后会变成过期提示）"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 走代理租约锁（flock 只在 Unix 可用）。
    #[cfg(unix)]
    #[test]
    fn startup_settles_an_already_restored_lease() {
        let dir = temp_dir("startup-already");
        let paths = LeasePaths::in_dir(&dir);
        let fake = Box::leak(Box::new(Fake::new(Some("corp-proxy:8080"))));
        let ctrl = controller(fake).with_lease(&dir);
        ctrl.enable(2080, Prompt::Ask).unwrap();
        // 模拟「租约写了、apply 没写成功」（或已经回到原值）。
        *fake.current.lock().unwrap() = Some("corp-proxy:8080".into());

        let report = ctrl.recover_on_startup(Prompt::Ask).unwrap().unwrap();
        assert_eq!(report.status, RecoveryStatus::AlreadyRestored);
        assert_eq!(report.source, RecoverySource::Startup);
        assert!(!paths.lease().exists(), "already_restored 必须删租约");
        assert!(!ctrl.status().unwrap().has_backup, "already_restored 必须清表");
        assert!(!paths.report().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 走代理租约锁（flock 只在 Unix 可用）。
    #[cfg(unix)]
    #[test]
    fn the_lease_lock_times_out_while_the_watchdog_holds_it() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        use std::time::Instant;

        let dir = temp_dir("lock-timeout");
        std::fs::create_dir_all(&dir).unwrap();
        let paths = LeasePaths::in_dir(&dir);
        let fake = Box::leak(Box::new(Fake::new(None)));
        let ctrl = controller(fake).with_lease(&dir);

        // 用子进程持有锁：同一进程内 macOS 的 flock 会复用/转换，测不出争用。
        let mut child = match Command::new("python3")
            .arg("-c")
            .arg(
                "import fcntl,sys,time\n\
                 f=open(sys.argv[1],'w')\n\
                 fcntl.flock(f, fcntl.LOCK_EX)\n\
                 print('locked', flush=True)\n\
                 time.sleep(1.0)",
            )
            .arg(paths.lease_lock())
            .stdout(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                eprintln!("跳过：没有 python3（{error}）");
                return;
            }
        };
        {
            let stdout = child.stdout.take().unwrap();
            let mut line = String::new();
            BufReader::new(stdout).read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "locked");
        }

        let started = Instant::now();
        let error = ctrl
            .ensure_lease_lock_for(&paths, Duration::from_millis(120))
            .unwrap_err();
        assert!(
            started.elapsed() >= Duration::from_millis(100),
            "必须等满超时才失败"
        );
        assert!(error.to_string().contains("看门狗"));

        child.wait().unwrap();
        ctrl.ensure_lease_lock_for(&paths, Duration::from_millis(500))
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_startup_recovery_gate_blocks_until_the_guard_settles() {
        let ctrl = controller(Box::leak(Box::new(Fake::new(None))));
        assert!(ctrl.startup_recovery_is_settled(), "默认已 settle");

        let guard = ctrl.begin_startup_recovery();
        assert!(!ctrl.startup_recovery_is_settled(), "挂闸门后未 settle");
        let blocked = tokio::time::timeout(
            Duration::from_millis(50),
            ctrl.wait_startup_recovery_settled(Duration::from_secs(5)),
        )
        .await;
        assert!(blocked.is_err(), "pending 时等待不应返回");

        drop(guard);
        assert!(
            ctrl.wait_startup_recovery_settled(Duration::from_secs(5))
                .await,
            "settle 后等待应立即返回"
        );
    }

    #[tokio::test]
    async fn the_startup_recovery_wait_honours_its_cap() {
        let ctrl = controller(Box::leak(Box::new(Fake::new(None))));
        let _guard = ctrl.begin_startup_recovery();

        let started = std::time::Instant::now();
        let settled = ctrl
            .wait_startup_recovery_settled(Duration::from_millis(30))
            .await;
        assert!(!settled, "闸门一直 pending 时超时应返回 false");
        assert!(started.elapsed() >= Duration::from_millis(20));
    }

    #[test]
    fn the_startup_recovery_gate_settles_when_the_guard_unwinds() {
        let ctrl = controller(Box::leak(Box::new(Fake::new(None))));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = ctrl.begin_startup_recovery();
            panic!("boom");
        }));
        assert!(result.is_err());
        assert!(
            ctrl.startup_recovery_is_settled(),
            "panic 路径也必须 settle，否则前端永远等不到结果"
        );
    }

    #[test]
    fn the_startup_recovery_gate_settles_when_a_real_thread_panics() {
        let proxy = std::sync::Arc::new(controller(Box::leak(Box::new(Fake::new(None)))));
        assert!(proxy.startup_recovery_is_settled());

        let worker = {
            let proxy = std::sync::Arc::clone(&proxy);
            std::thread::spawn(move || {
                let _guard = proxy.begin_startup_recovery();
                panic!("boom");
            })
        };
        assert!(worker.join().is_err(), "线程应当 panic");
        assert!(
            proxy.startup_recovery_is_settled(),
            "真实线程 panic 也必须 settle"
        );
    }

    fn recovery_report(status: RecoveryStatus, source: RecoverySource) -> RecoveryReport {
        RecoveryReport::new(status, "127.0.0.1:2080", None, None, source)
    }

    #[test]
    fn startup_publication_uses_the_retry_report_when_it_exists() {
        let original = Some(recovery_report(
            RecoveryStatus::Failed,
            RecoverySource::Startup,
        ));
        let retried = recovery_report(RecoveryStatus::Restored, RecoverySource::Startup);
        let published = startup_recovery_publication(
            RecoveryRetryOutcome::Retried,
            Some(retried),
            original,
        );
        assert_eq!(published.unwrap().status, RecoveryStatus::Restored);
    }

    #[test]
    fn startup_publication_keeps_the_original_when_the_window_never_showed() {
        let original = Some(recovery_report(
            RecoveryStatus::Failed,
            RecoverySource::Startup,
        ));
        let published =
            startup_recovery_publication(RecoveryRetryOutcome::WindowMissing, None, original);
        assert_eq!(published.unwrap().status, RecoveryStatus::Failed);
    }

    #[test]
    fn startup_publication_keeps_the_original_when_the_retry_produced_nothing() {
        let original = Some(recovery_report(
            RecoveryStatus::Failed,
            RecoverySource::Startup,
        ));
        let published =
            startup_recovery_publication(RecoveryRetryOutcome::Retried, None, original);
        assert_eq!(published.unwrap().status, RecoveryStatus::Failed);
    }

    #[test]
    fn startup_publication_keeps_the_original_when_shutdown_abandoned_the_retry() {
        let original = Some(recovery_report(
            RecoveryStatus::Failed,
            RecoverySource::Startup,
        ));
        // 即使重试线程手里有一份结果，退出作废也不发布它。
        let retried = recovery_report(RecoveryStatus::Restored, RecoverySource::Startup);
        let published = startup_recovery_publication(
            RecoveryRetryOutcome::Abandoned,
            Some(retried),
            original,
        );
        assert_eq!(
            published.unwrap().status,
            RecoveryStatus::Failed,
            "退出作废时必须沿用最初的失败结果，不能报 Retried"
        );
    }

    #[test]
    fn startup_publication_drops_the_report_when_the_runtime_was_busy() {
        let original = Some(recovery_report(
            RecoveryStatus::Failed,
            RecoverySource::Startup,
        ));
        let published =
            startup_recovery_publication(RecoveryRetryOutcome::RuntimeBusy, None, original);
        assert!(published.is_none(), "用户已连上时不能再报恢复失败");
    }

    #[test]
    fn a_shutdown_request_abandons_a_pending_recovery_instead_of_retrying() {
        let ctrl = controller(Box::leak(Box::new(Fake::new(None))));
        assert!(!ctrl.shutdown_requested());
        assert_eq!(
            startup_recovery_gate(false, false),
            RecoveryGate::KeepWaiting
        );
        assert_eq!(startup_recovery_gate(true, false), RecoveryGate::Retry);

        ctrl.note_shutdown();
        assert!(ctrl.shutdown_requested());
        // 即使窗口已经显示，退出标记也必须优先：不进入 Retried、不弹 Ask。
        assert_eq!(startup_recovery_gate(true, true), RecoveryGate::Abandon);
        assert_eq!(startup_recovery_gate(false, true), RecoveryGate::Abandon);

        // 退出作废（用户取消 / 重启失败 / panic）必须能清掉标记，
        // 否则下一次恢复会被一直劝退。
        ctrl.clear_shutdown();
        assert!(!ctrl.shutdown_requested());
        assert_eq!(startup_recovery_gate(true, false), RecoveryGate::Retry);
    }

    /// 超时后命令可能仍在 helper 里执行：同一次调用绝不重发，也绝不改走直连。
    /// 已写条数未知，按整批保守上报，让调用方保留备份。
    #[cfg(target_os = "macos")]
    #[test]
    fn a_helper_timeout_is_neither_resent_nor_rewritten_directly() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let attempt = apply_batch_via_helper(&["Wi-Fi".to_string()], 2080, move |_: &[u8]| {
            counter.fetch_add(1, Ordering::SeqCst);
            Err(macos::HelperExecError::Timeout)
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1, "超时后不得重发");
        assert!(attempt.result.is_err());
        // 一条服务 3 类 × 2 条命令（地址 + 开关）。
        assert_eq!(attempt.written, 6, "超时按整批已写保守上报，备份必须保留");
    }

    /// 非超时失败同样拿不到真实条数：保守上报整批，绝不按「首写失败」作废备份。
    #[cfg(target_os = "macos")]
    #[test]
    fn a_helper_error_is_reported_conservatively() {
        let attempt = apply_batch_via_helper(&["Wi-Fi".to_string()], 2080, |_: &[u8]| {
            Err(macos::HelperExecError::Failed {
                written: usize::MAX,
                message: "写了一半".into(),
            })
        });
        assert!(attempt.result.is_err());
        assert_eq!(attempt.written, 6);

        use crate::tun::backend::{TunError, TunErrorCode};
        assert_eq!(
            helper_exec_error(TunError::new(TunErrorCode::Timeout, "超时")),
            macos::HelperExecError::Timeout
        );
        match helper_exec_error(TunError::new(TunErrorCode::Internal, "写了一半")) {
            macos::HelperExecError::Failed { written, message } => {
                assert_eq!(written, usize::MAX);
                assert_eq!(message, "写了一半");
            }
            other => panic!("非超时失败必须按未知条数上报：{other:?}"),
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn services_come_from_the_backup_payload_in_order() {
        let payload = serde_json::json!({
            "services": [
                { "service": "Wi-Fi" },
                { "service": "USB 10/100/1000 LAN" },
            ]
        });
        assert_eq!(
            services_from_payload(&payload).unwrap(),
            vec!["Wi-Fi".to_string(), "USB 10/100/1000 LAN".to_string()]
        );
        assert!(services_from_payload(&serde_json::json!({})).is_err());
    }

    /// 写入时阻塞的直连假后端：用来证明两批 enable 不会同时进入 apply。
    struct BlockingProxy {
        entered: Mutex<std::sync::mpsc::Sender<()>>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl PlatformProxy for BlockingProxy {
        fn platform(&self) -> &'static str {
            "blocking"
        }

        fn capture(&self) -> RuntimeResult<serde_json::Value> {
            Ok(serde_json::json!({ "original": null }))
        }

        fn apply(&self, _port: u16, _prompt: Prompt) -> ApplyAttempt {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let _ = self
                .entered
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .send(());
            let _ = self
                .release
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .recv();
            ApplyAttempt {
                written: 2,
                result: Ok(()),
            }
        }

        fn restore(&self, _payload: &serde_json::Value, _prompt: Prompt) -> RuntimeResult<()> {
            Ok(())
        }

        fn current(&self) -> RuntimeResult<Option<String>> {
            Ok(None)
        }
    }

    /// `write_gate` 是进程内唯一的代理写串行点：第二批必须等第一批离开 apply。
    #[test]
    fn the_write_gate_serializes_proxy_writes() {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let backend: &'static BlockingProxy = Box::leak(Box::new(BlockingProxy {
            entered: Mutex::new(entered_tx),
            release: Mutex::new(release_rx),
            calls: std::sync::atomic::AtomicUsize::new(0),
        }));
        let controller = Arc::new(ProxyController::with_backend(
            Box::new(backup::MemoryBackupStore::new()),
            backend,
        ));

        let first = {
            let controller = Arc::clone(&controller);
            std::thread::spawn(move || controller.enable(2080, Prompt::Never))
        };
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("第一次 enable 应进入 apply");

        let second = {
            let controller = Arc::clone(&controller);
            std::thread::spawn(move || controller.enable(2081, Prompt::Never))
        };
        assert!(
            entered_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "第二次写入不得与第一次并行"
        );

        release_tx.send(()).unwrap();
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("第一次释放后第二次才能进入 apply");
        release_tx.send(()).unwrap();

        first.join().unwrap().unwrap();
        second.join().unwrap().unwrap();
        assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
    }
}
