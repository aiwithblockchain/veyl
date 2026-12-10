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
pub mod macos;
pub mod macos_wire;
pub mod recovery;
#[cfg(windows)]
pub mod windows;
#[cfg(windows)]
pub mod windows_wire;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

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
        }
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
    /// `prompt` 传给平台写入：用户主动连接用 `Ask`，启动首次恢复与看门狗用
    /// `Never`（没有可见窗口，不能弹授权框）。
    pub fn enable(&self, port: u16, prompt: Prompt) -> Result<(), String> {
        let mut held = self.held.lock().unwrap();
        if held.is_some() {
            return Err("系统代理已经在这次连接里打开过".into());
        }
        // 上次没还原干净（崩溃后看门狗也没来得及跑）：先收尾再叠新的。
        self.recover_stale(prompt)?;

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

        let attempt = self.backend.apply(port, prompt);
        if let Err(error) = attempt.result {
            if attempt.written == 0 {
                // 一条写命令都没成功：系统里没有本次改动，作废租约并直接返回。
                // 不能调用 restore——那会在用户刚取消授权后再弹一次授权框。
                log::info!("首次写入即失败，作废本次代理租约");
                let _ = lease::remove_if_exists(&self.paths.lease());
                #[cfg(windows)]
                guard_launch_win::clear_logon_recovery();
                return Err(error);
            }
            // 已经写过一部分：必须还原。这次还原可能再弹一次授权框（用户刚在
            // 写入时取消过授权），这是有意的取舍——不还原就会把用户原来的代理
            // 永久丢掉。还原失败时保留租约，交给看门狗与下次启动。
            match self.backend.restore(&lease_entry.payload, prompt) {
                Ok(()) => {
                    let _ = lease::remove_if_exists(&self.paths.lease());
                    #[cfg(windows)]
                    guard_launch_win::clear_logon_recovery();
                }
                Err(restore_error) => {
                    log::warn!("代理写了一半后还原失败，保留租约等待下次恢复：{restore_error}");
                }
            }
            return Err(error);
        }
        *held = Some(lock);
        Ok(())
    }

    /// 关闭系统代理并还原。失败时租约保留，看门狗 / 下次启动会再试。
    pub fn disable(&self, prompt: Prompt) -> Result<(), String> {
        let mut held = self.held.lock().unwrap();
        // 租约锁就在自己手里：同一进程换个 fd 再 flock 会冲突，不能再拿一次。
        let result = self.recover_inner(held.is_some(), prompt);
        if result.is_ok() {
            // 干净收尾了：把登录兜底撤掉，免得下次登录白跑一个看门狗。
            #[cfg(windows)]
            guard_launch_win::clear_logon_recovery();
            *held = None;
        }
        result
    }

    /// 启动时收尾上一次留下的系统代理。返回失败原因，供调用方决定是否在
    /// 窗口可见后用 `Ask` 重试一次；启动阶段没有错误面，失败同时记一条 warn。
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
        let result = if lock_held {
            self.recover_inner(true, prompt)
        } else {
            self.recover_stale(prompt)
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
    fn recover_stale(&self, prompt: Prompt) -> Result<(), String> {
        if !self.paths.lease().exists() {
            return self.clear_own_stale_endpoint(prompt);
        }
        self.recover_inner(false, prompt)
    }

    /// 没有租约，但系统代理还指着我们自己的端口段：上次没收尾干净的残留。
    ///
    /// 不清掉的话，`conflicting_owner()` 会把它当成「另一个 Veyl 客户端」，
    /// 用户会卡在一个永远连不上、也解释不通的状态里。
    /// 只动指向我们端口段的那几项，别的服务（公司代理等）原样保留。
    fn clear_own_stale_endpoint(&self, prompt: Prompt) -> Result<(), String> {
        let cleared = self.backend.clear_stale_endpoints(prompt)?;
        if cleared > 0 {
            log::warn!("清掉 {cleared} 项指向本机代理端口的残留设置（没有对应的租约）");
        }
        Ok(())
    }

    /// `lock_held` 表示调用方（disable）正持有租约锁。
    fn recover_inner(&self, lock_held: bool, prompt: Prompt) -> Result<(), String> {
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
                self.backend.restore(&entry.payload, prompt)?;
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
}
