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
use std::sync::Mutex;

use serde_json::Value;

use lease::{FileLock, LeasePaths, ProxyLease, RecoveryStatus};
use macos::MacProxy;
use recovery::{decide, Decision};

/// 系统代理的读写接口。测试用假实现，生产用 [`MacProxy`]。
pub trait ProxyBackend: Send + Sync {
    fn capture(&self) -> Result<Value, String>;
    fn apply(&self, port: u16) -> Result<(), String>;
    fn restore(&self, payload: &Value) -> Result<(), String>;
    fn current(&self) -> Result<Option<String>, String>;
    fn active_endpoints(&self) -> Result<Vec<String>, String>;
    fn original_endpoint(&self, payload: &Value) -> Option<String>;
    /// 清掉指向本机代理端口段的残留设置，返回清掉的条数（只在没有租约时用）。
    fn clear_stale_endpoints(&self) -> Result<usize, String>;
}

impl ProxyBackend for MacProxy {
    fn capture(&self) -> Result<Value, String> {
        MacProxy::capture(self)
    }

    fn apply(&self, port: u16) -> Result<(), String> {
        MacProxy::apply(self, port)
    }

    fn restore(&self, payload: &Value) -> Result<(), String> {
        MacProxy::restore(self, payload)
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

    fn clear_stale_endpoints(&self) -> Result<usize, String> {
        macos_wire::clear_stale_endpoints(crate::proxy_ports::MIXED_PORT_RANGE)
    }
}

#[cfg(windows)]
impl ProxyBackend for windows::WindowsProxy {
    fn capture(&self) -> Result<Value, String> {
        windows::WindowsProxy::capture(self)
    }

    fn apply(&self, port: u16) -> Result<(), String> {
        windows::WindowsProxy::apply(self, port)
    }

    fn restore(&self, payload: &Value) -> Result<(), String> {
        windows::WindowsProxy::restore(self, payload)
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

    fn clear_stale_endpoints(&self) -> Result<usize, String> {
        windows::WindowsProxy::clear_stale_endpoints(self)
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
        }
    }

    /// 打开系统代理。调用方必须先确认没有别的 Veyl 客户端在占用。
    pub fn enable(&self, port: u16) -> Result<(), String> {
        let mut held = self.held.lock().unwrap();
        if held.is_some() {
            return Err("系统代理已经在这次连接里打开过".into());
        }
        // 上次没还原干净（崩溃后看门狗也没来得及跑）：先收尾再叠新的。
        self.recover_stale()?;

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

        if let Err(error) = self.backend.apply(port) {
            let _ = self.backend.restore(&lease_entry.payload);
            let _ = lease::remove_if_exists(&self.paths.lease());
            // 注册表没改成功，登录兜底也撤掉，别留一条白跑的条目。
            #[cfg(windows)]
            guard_launch_win::clear_logon_recovery();
            return Err(error);
        }
        *held = Some(lock);
        Ok(())
    }

    /// 关闭系统代理并还原。失败时租约保留，看门狗 / 下次启动会再试。
    pub fn disable(&self) -> Result<(), String> {
        let mut held = self.held.lock().unwrap();
        // 租约锁就在自己手里：同一进程换个 fd 再 flock 会冲突，不能再拿一次。
        let result = self.recover_inner(held.is_some());
        if result.is_ok() {
            // 干净收尾了：把登录兜底撤掉，免得下次登录白跑一个看门狗。
            #[cfg(windows)]
            guard_launch_win::clear_logon_recovery();
            *held = None;
        }
        result
    }

    /// 启动时收尾上一次留下的系统代理。不弹错误，只记日志。
    pub fn recover_on_startup(&self) {
        match self.recover_stale() {
            Ok(()) => {}
            Err(error) => log::warn!("清理上次的系统代理失败：{error}"),
        }
        // 启动兜底：上次留下的登录条目该撤了——要么已经还原干净，要么这次启动
        // 会接着处理。留着它只会在下次登录白跑一个看门狗。
        #[cfg(windows)]
        if !self.paths.lease().exists() {
            guard_launch_win::clear_logon_recovery();
        }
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
    fn recover_stale(&self) -> Result<(), String> {
        if !self.paths.lease().exists() {
            return self.clear_own_stale_endpoint();
        }
        self.recover_inner(false)
    }

    /// 没有租约，但系统代理还指着我们自己的端口段：上次没收尾干净的残留。
    ///
    /// 不清掉的话，`conflicting_owner()` 会把它当成「另一个 Veyl 客户端」，
    /// 用户会卡在一个永远连不上、也解释不通的状态里。
    /// 只动指向我们端口段的那几项，别的服务（公司代理等）原样保留。
    fn clear_own_stale_endpoint(&self) -> Result<(), String> {
        let cleared = self.backend.clear_stale_endpoints()?;
        if cleared > 0 {
            log::warn!("清掉 {cleared} 项指向本机代理端口的残留设置（没有对应的租约）");
        }
        Ok(())
    }

    /// `lock_held` 表示调用方（disable）正持有租约锁。
    fn recover_inner(&self, lock_held: bool) -> Result<(), String> {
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
                self.backend.restore(&entry.payload)?;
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
    }

    impl FakeProxy {
        fn new(original: Option<&str>) -> Self {
            Self {
                current: StdMutex::new(original.map(str::to_string)),
                original: original.map(str::to_string),
                applied: StdMutex::new(None),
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

        fn apply(&self, port: u16) -> Result<(), String> {
            *self.applied.lock().unwrap() = Some(port);
            self.set_current(Some(&format!("127.0.0.1:{port}")));
            Ok(())
        }

        fn restore(&self, payload: &Value) -> Result<(), String> {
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

        fn clear_stale_endpoints(&self) -> Result<usize, String> {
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
        fn apply(&self, port: u16) -> Result<(), String> {
            self.0.apply(port)
        }
        fn restore(&self, payload: &Value) -> Result<(), String> {
            self.0.restore(payload)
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
        fn clear_stale_endpoints(&self) -> Result<usize, String> {
            self.0.clear_stale_endpoints()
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

        controller.recover_on_startup();

        assert_eq!(ProxyBackend::current(&*fake).unwrap(), None);
    }

    /// 清理只认我们自己的端口段：别人的代理原样留着。
    #[test]
    fn clearing_stale_endpoints_leaves_other_proxies_alone() {
        let (_dir, controller, fake) = controller(Some("corp-proxy:8080"));
        fake.set_current(Some("corp-proxy:8080"));

        controller.recover_on_startup();

        assert_eq!(
            ProxyBackend::current(&*fake).unwrap(),
            Some("corp-proxy:8080".to_string())
        );
    }

    #[test]
    fn enable_writes_a_lease_and_disable_restores() {
        let (_dir, controller, fake) = controller(Some("corp-proxy:8080"));
        controller.enable(17890).unwrap();
        assert_eq!(*fake.applied.lock().unwrap(), Some(17890));
        assert_eq!(controller.applied_endpoint().as_deref(), Some("127.0.0.1:17890"));
        assert!(controller.current_lease().is_some());

        controller.disable().unwrap();
        assert_eq!(fake.current().unwrap().as_deref(), Some("corp-proxy:8080"));
        assert!(controller.current_lease().is_none(), "断开后租约必须清掉");
    }

    #[test]
    fn an_original_empty_proxy_is_cleared() {
        let (_dir, controller, fake) = controller(None);
        controller.enable(17891).unwrap();
        controller.disable().unwrap();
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
        controller.recover_on_startup();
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
        controller.recover_on_startup();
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
}
