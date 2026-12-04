//! `veyl-cli-service --install` / `--uninstall`：服务自身与数据目录的安装路径。
//!
//! 与主客户端的 `veyl-service/install.rs` 同构，差别只在身份（服务名、安装目录、
//! 客户端镜像名、日志路径）与提权方式：`--install` / `--uninstall` 在非提权
//! 调用下都会自己用 UAC 重新拉起（`--elevated` 防递归），NSIS 钩子和普通窗口里
//! 的开发脚本都直接调用同一份二进制。规则投放与主客户端同一套：`--install` 把
//! sidecar 旁边 `resources/rules` 里的归档校验后平铺到 `%ProgramData%\veyl-cli\rules`
//! （`<id>.srs`），release 包缺归档失败关闭，dev 安装（target/debug 旁没有
//! resources）跳过。
//!
//! 只负责复制二进制、写客户端哈希钉住值、收紧 ACL、投放运行时与规则、注册/删除
//! 服务、清理安装目录与数据目录、尽力删除 Wintun 适配器。应用安装器、提权触发与
//! NSIS 钩子不在这里。

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use windows_sys::core::PWSTR;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST,
    ERROR_SERVICE_MARKED_FOR_DELETE, ERROR_SERVICE_NOT_ACTIVE, HANDLE,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileAttributesW, MoveFileExW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
    MOVEFILE_DELAY_UNTIL_REBOOT, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, StartServiceW, SC_ACTION,
    SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE,
    SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONTROL_STOP,
    SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_NO_CHANGE, SERVICE_RUNNING,
    SERVICE_STATUS, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, SHGetKnownFolderPath,
};

use crate::plan::{self, Command};
use crate::win::log::ServiceLog;

const DISPLAY_NAME: &str = "veyl-cli Privileged Service";
const STOP_TIMEOUT: Duration = Duration::from_secs(20);
const START_TIMEOUT: Duration = Duration::from_secs(30);
const DELETE_TIMEOUT: Duration = Duration::from_secs(15);

/// 停服务只保证 SCM 状态到 STOPPED，旧进程可能还没完全退出（映像仍被引用）。
/// 替换二进制遇到 ACCESS_DENIED/SHARING_VIOLATION 时按 200ms × 25 退避重试。
const REPLACE_MAX_RETRIES: u32 = 25;
const REPLACE_RETRY_DELAY: Duration = Duration::from_millis(200);

/// 提权进程的 stdout/stderr 随控制台消失；安装/卸载过程落一份持久日志。
struct InstallLog {
    path: Mutex<PathBuf>,
    file: Mutex<Option<std::fs::File>>,
}

fn open_append(path: &Path) -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

impl InstallLog {
    fn open(args: &[String]) -> Self {
        let mut path = install_log_path();
        let mut file = open_append(&path);
        if file.is_none() {
            // 首选路径不可写时再退一次；路径与提示保持一致。
            let fallback = std::env::temp_dir().join("veyl-cli-install.log");
            if fallback != path {
                if let Some(handle) = open_append(&fallback) {
                    path = fallback;
                    file = Some(handle);
                }
            }
        }
        let log = Self {
            path: Mutex::new(path),
            file: Mutex::new(file),
        };
        log.line("start", &format!("args={args:?}"));
        log
    }

    fn path(&self) -> PathBuf {
        self.path
            .lock()
            .map(|path| path.clone())
            .unwrap_or_else(|_| PathBuf::from("%ProgramData%\\veyl-cli\\logs\\install.log"))
    }

    fn line(&self, step: &str, detail: &str) {
        // 日志写失败不能影响安装/卸载。
        let Ok(mut guard) = self.file.lock() else {
            return;
        };
        let Some(file) = guard.as_mut() else {
            return;
        };
        let _ = writeln!(
            file,
            "{} {step} {detail}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f")
        );
        let _ = file.flush();
    }

    /// 卸载删数据目录前，把日志复制到 `%ProgramData%\VeylCli-uninstall-<时间>.log`
    /// 并把后续写入切到副本；原日志随目录删除。
    fn persist_before_data_removal(&self) -> Option<PathBuf> {
        let source = self.path();
        let root = known_folder(&FOLDERID_ProgramData).ok()?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let target = root.join(format!("VeylCli-uninstall-{stamp}.log"));
        std::fs::copy(&source, &target).ok()?;
        let file = open_append(&target);
        if let Ok(mut path) = self.path.lock() {
            *path = target.clone();
        }
        if let Ok(mut guard) = self.file.lock() {
            *guard = file;
        }
        Some(target)
    }
}

fn install_log_path() -> PathBuf {
    // 只有提权进程写共享目录：普通用户不该预先创建 %ProgramData%\veyl-cli，
    // 也避免用户预先放一个 reparse point 让管理员进程跟着写。
    if running_elevated() {
        if let Ok(root) = known_folder(&FOLDERID_ProgramData) {
            let data_root = plan::data_dir(&root);
            let logs = data_root.join("logs");
            // 不能用 create_dir_all：ProgramData 默认给 Users 继承写 ACE，
            // 裸建出来的目录随后会被 ACL 校验失败关闭（W5-01）。用受保护
            // DACL 创建；已存在的目录不改 ACL。
            if crate::win::acl::create_data_root_for_logging(&data_root).is_ok()
                && logs.is_dir()
                && !is_reparse_point(&data_root)
                && !is_reparse_point(&logs)
                && !is_reparse_point(&logs.join("install.log"))
            {
                return logs.join("install.log");
            }
            // 数据目录还没建/不可写时退到 ProgramData 根：管理员可写、用户可读；
            // 不落到管理员自己的 %TEMP%，否则 NSIS 提示的用户看不到。
            let fallback = root.join("VeylCli-install.log");
            if !is_reparse_point(&fallback) {
                return fallback;
            }
        }
    }
    std::env::temp_dir().join("veyl-cli-install.log")
}

/// 跨进程互斥：同一会话内两个实例、或安装器与卸载器同时改服务时只放一个进来。
///
/// 用 `Local\` 而不是 `Global\`：Global 需要管理员权限创建，而所有相关进程
/// （应用、提权安装器、NSIS 卸载器）都在同一交互会话里。非提权的卸载父进程
/// **不持有**它——它要等提权子进程结束，持有会自锁；真正做事的子进程取锁。
struct InstanceGuard(windows_sys::Win32::Foundation::HANDLE);

impl InstanceGuard {
    /// `Err("busy")` = 已有进程持有；其它错误值是 CreateMutexW 失败。
    fn acquire() -> Result<Self, &'static str> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let name = crate::win::wide(r"Local\VeylCliServiceInstall");
        let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err("create_failed");
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            return Err("busy");
        }
        Ok(Self(handle))
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

pub fn run(args: &[String]) -> i32 {
    let command = match plan::parse_command(args) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("{message}");
            eprintln!("用法：veyl-cli-service --install [--no-start] | --uninstall");
            return plan::EXIT_USAGE;
        }
    };
    let log = InstallLog::open(args);

    let elevated = running_elevated();
    let already_elevated_flag = match command {
        Command::Install {
            already_elevated, ..
        }
        | Command::Uninstall { already_elevated } => already_elevated,
    };
    log.line(
        "env",
        &format!(
            "elevated={elevated} command={command:?} log={}",
            log.path().display()
        ),
    );
    log::debug!(
        "veyl-cli-service: 参数={args:?} 已提权={elevated} elevated_flag={already_elevated_flag}"
    );

    if !elevated {
        // 安装与卸载都可能由非提权的调用方发起（NSIS 安装钩子、普通窗口里的
        // 开发脚本）：这里自己用 UAC 重新拉起并透传退出码。`--elevated` 是
        // 防递归标记——提权重启后仍没拿到权限就直接失败，不再套娃。
        if already_elevated_flag {
            log.line("abort", "elevated_flag_but_not_elevated");
            log::debug!("veyl-cli-service: 提权重启后仍未提权，中止");
            eprintln!("提权重启后仍没有管理员权限，已中止");
            return plan::EXIT_NOT_ELEVATED;
        }
        if matches!(command, Command::Uninstall { .. }) {
            // HKCU 必须属于发起卸载的普通用户。提权子进程若由另一管理员凭据
            // 启动，它的 HKCU 是那个管理员的；代理清理必须在父进程先做一次。
            log::debug!("veyl-cli-service: 父进程先清理当前用户 HKCU 的系统代理");
            match crate::win::proxy::reset_loopback_proxy() {
                Ok(crate::win::proxy::LoopbackReset::Cleared) => {
                    log.line("proxy", "parent=Cleared");
                    log::debug!("veyl-cli-service: 父进程代理清理=Cleared")
                }
                Ok(crate::win::proxy::LoopbackReset::NotApplicable) => {
                    log.line("proxy", "parent=NotApplicable");
                    log::debug!("veyl-cli-service: 父进程代理清理=NotApplicable")
                }
                Ok(crate::win::proxy::LoopbackReset::PortStillListening) => {
                    log.line("proxy", "parent=PortStillListening");
                    log::debug!("veyl-cli-service: 父进程代理清理=PortStillListening")
                }
                Err(error) => {
                    log.line("proxy", &format!("parent=failed: {error}"));
                    log::debug!("veyl-cli-service: 父进程代理清理失败：{error}")
                }
            }
        }
        return elevate_self(args, &log);
    }

    // 非提权父进程（安装/卸载）不取锁：它要等提权子进程，持有会自锁。
    let _guard = match InstanceGuard::acquire() {
        Ok(guard) => guard,
        Err("busy") => {
            log.line("busy", "Local\\VeylCliServiceInstall 已被占用");
            eprintln!("另一个 veyl-cli 后台服务安装/卸载正在进行，请稍后再试");
            eprintln!("日志：{}", log.path().display());
            return plan::EXIT_BUSY;
        }
        Err(reason) => {
            log.line("mutex", &format!("acquire_failed: {reason}"));
            eprintln!("无法创建安装互斥（{reason}），已中止");
            eprintln!("日志：{}", log.path().display());
            return plan::EXIT_FAILED;
        }
    };
    log.line("mutex", "acquired Local\\VeylCliServiceInstall");

    match command {
        Command::Install { start, .. } => install(start, &log),
        Command::Uninstall { .. } => uninstall(&log),
    }
}

/// 以管理员身份重新运行自己（带 `--elevated` 防递归），等待并透传退出码。
/// 用户取消 UAC 时返回「未提权」而不是普通失败。
#[cfg(target_os = "windows")]
fn elevate_self(args: &[String], log: &InstallLog) -> i32 {
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::{GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };

    let exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            log::debug!("elevate_self: 读取自身路径失败：{error}");
            eprintln!("读取自身路径失败：{error}");
            return plan::EXIT_FAILED;
        }
    };
    let verb = crate::win::wide("runas");
    let file = crate::win::wide(&exe.to_string_lossy());
    let mut parameters = args.join(" ");
    parameters.push_str(" --elevated");
    log::debug!("elevate_self: {} {parameters}", exe.display());
    log.line(
        "elevate",
        &format!("relaunch={} params={parameters}", exe.display()),
    );
    let parameters = crate::win::wide(&parameters);

    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.hwnd = std::ptr::null_mut();
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    // SW_SHOWNORMAL
    info.nShow = 1;

    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code == 1223 {
            // ERROR_CANCELLED
            log.line("elevate", "uac_cancelled");
            log::debug!("elevate_self: 用户取消 UAC");
            eprintln!("已取消管理员授权，后台服务未卸载");
        } else {
            log.line("elevate", &format!("shell_execute_failed win32={code}"));
            log::debug!("elevate_self: ShellExecuteEx 失败 Win32={code}");
            eprintln!("无法请求管理员权限（Win32 {code}）");
        }
        return plan::EXIT_NOT_ELEVATED;
    }
    if info.hProcess.is_null() {
        log.line("elevate", "no_process_handle");
        log::debug!("elevate_self: 提权进程没有返回句柄");
        eprintln!("提权进程没有返回句柄");
        return plan::EXIT_FAILED;
    }

    log::debug!("elevate_self: 已拉起提权进程，等待结束");
    let waited = unsafe { WaitForSingleObject(info.hProcess, 10 * 60 * 1000) };
    let mut exit_code = 0u32;
    let read = unsafe { GetExitCodeProcess(info.hProcess, &mut exit_code) };
    unsafe { CloseHandle(info.hProcess) };
    match waited {
        WAIT_OBJECT_0 if read != 0 => {
            log.line("elevate", &format!("child_exit={exit_code}"));
            log::debug!("elevate_self: 子进程退出码 {exit_code}");
            exit_code as i32
        }
        WAIT_OBJECT_0 => {
            log::debug!("elevate_self: 读取子进程退出码失败");
            eprintln!("读取提权进程退出码失败（Win32 {}）", unsafe {
                GetLastError()
            });
            plan::EXIT_FAILED
        }
        WAIT_TIMEOUT => {
            log::debug!("elevate_self: 等待子进程超时（10 分钟）");
            eprintln!("等待提权进程超时（10 分钟）");
            plan::EXIT_FAILED
        }
        _ => {
            log::debug!("elevate_self: 等待子进程失败");
            eprintln!("等待提权进程失败（Win32 {}）", unsafe {
                GetLastError()
            });
            plan::EXIT_FAILED
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn elevate_self(_args: &[String], _log: &InstallLog) -> i32 {
    plan::EXIT_NOT_ELEVATED
}

// ---------------------------------------------------------------------------
// 安装
// ---------------------------------------------------------------------------

fn install(start: bool, log: &InstallLog) -> i32 {
    let source = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("读取自身路径失败：{error}");
            return plan::EXIT_FAILED;
        }
    };
    let files_root = match known_folder(&FOLDERID_ProgramFiles) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return plan::EXIT_FAILED;
        }
    };
    let data_root = match known_folder(&FOLDERID_ProgramData) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return plan::EXIT_FAILED;
        }
    };
    let target = plan::install_target(&files_root);
    let data_dir = plan::data_dir(&data_root);
    log::debug!(
        "install: ProgramFiles={} ProgramData={} target={} data={}",
        files_root.display(),
        data_root.display(),
        target.display(),
        data_dir.display()
    );
    log.line(
        "install-paths",
        &format!(
            "program_files={} program_data={} target={} data={}",
            files_root.display(),
            data_root.display(),
            target.display(),
            data_dir.display()
        ),
    );

    // 身份漂移护栏：见 `ensure_identity`。对不上就在动任何东西之前退出。
    if let Err(message) = ensure_identity(&data_dir) {
        eprintln!("{message}");
        log.line("install-identity", "mismatch");
        return plan::EXIT_FAILED;
    }

    let state = match service_state() {
        Ok(state) => state,
        Err(error) => {
            eprintln!("{error}");
            return plan::EXIT_FAILED;
        }
    };
    log::debug!(
        "install: 初始状态 installed={} running={}",
        state.installed,
        state.running
    );
    log.line(
        "install-state",
        &format!("installed={} running={}", state.installed, state.running),
    );
    println!(
        "[1/8] 服务状态：{}",
        if state.installed {
            if state.running {
                "已安装、运行中"
            } else {
                "已安装、已停止"
            }
        } else {
            "未安装"
        }
    );

    if state.installed {
        print!("[2/8] 停止现有服务 … ");
        log::debug!("install: step=停止现有服务");
        log.line("install-step", "stop-existing");
        if let Err(error) = stop_service() {
            println!("失败：{error}");
            log.line("install-stop", &format!("failed: {error}"));
            log::debug!("install: 停止旧服务失败，中止：{error}");
            eprintln!("安装中止：旧服务没有停下来，不能替换二进制");
            return plan::EXIT_FAILED;
        }
        log.line("install-stop", "stopped");
        println!("已停止");
    } else {
        println!("[2/8] 没有现有服务，跳过停止");
    }

    let target_existed = target.is_file();
    print!("[3/8] 复制 {} → {} … ", source.display(), target.display());
    log::debug!(
        "install: step=复制 source={} target={} target_existed={target_existed}",
        source.display(),
        target.display()
    );
    log.line(
        "install-copy",
        &format!(
            "source={} target={} target_existed={target_existed}",
            source.display(),
            target.display()
        ),
    );
    if let Err(error) = copy_self(&source, &target) {
        println!("失败：{error}");
        log.line("install-copy", &format!("failed: {error}"));
        log::debug!("install: 复制失败，回滚：{error}");
        return fail_install(target_existed, false, &target, state.running, true, log);
    }
    log.line("install-copy", "ok");
    println!("完成");

    print!("[4/8] 收紧数据目录 ACL … ");
    log::debug!("install: step=ACL {}", data_dir.display());
    if let Err(error) = crate::win::acl::ensure_data_layout(&data_dir) {
        println!("失败：{error}");
        log.line("install-acl", &format!("failed: {error}"));
        log::debug!("install: ACL 失败，回滚：{error}");
        return fail_install(target_existed, false, &target, state.running, true, log);
    }
    log.line("install-acl", "ok");
    log::debug!("install: ACL 完成");
    println!("完成");

    // 哈希钉住（`docs/design/platform-runtime/design.md`「Windows TUN」）：把 sidecar 同目录
    // 客户端 `veyl-cli.exe` 的 SHA-256 写进受保护的 `state/client.sha256`。之后
    // 服务端只接受字节与钉住值一致的客户端。失败即中止：服务起来了却谁都
    // 连不上，不如保持安装失败、让界面重试。
    print!("[5/8] 钉住客户端哈希 … ");
    log::debug!("install: step=钉住客户端哈希");
    let client = plan::client_exe_beside(&source);
    match pin_client_hash(&client, &data_dir) {
        Ok(hash) => {
            let short = &hash[..12];
            log.line(
                "install-client-pin",
                &format!("ok source={} hash={short}…", client.display()),
            );
            log::debug!("install: 客户端哈希已钉住（{short}…）");
            println!("完成（{short}…）");
        }
        Err(error) => {
            println!("失败：{error}");
            log.line(
                "install-client-pin",
                &format!("failed source={} error={error}", client.display()),
            );
            log::debug!("install: 钉住客户端哈希失败，回滚：{error}");
            // 升级场景下新服务二进制已覆盖旧文件，但钉住值还是旧的/缺失；
            // 重启服务只会让它拒绝所有客户端，保持停止，别留下一个谁也连不上的服务。
            return fail_install(target_existed, false, &target, state.running, false, log);
        }
    }

    // 服务 `runtime::resolve` 只从安装目录的 `runtime` 读 sing-box.exe / wintun.dll。
    // 随包运行时在 App 根的 `runtime/`（`tauri.windows.conf.json` 用映射式
    // `"resources/runtime/": "runtime/"`，与主客户端的数组式映射不同），这里搬到
    // 安装目录。不做哈希校验：TUN 启动时（`runtime::resolve`）会按编译进二进制的
    // 哈希核对，对不上就失败关闭。
    let runtime_source = plan::runtime_source_dir(&source);
    let runtime_target = plan::runtime_target_dir(&target);
    print!(
        "[6/8] 投放运行时 {} → {} … ",
        runtime_source.display(),
        runtime_target.display()
    );
    log::debug!(
        "install: step=投放运行时 source={} target={}",
        runtime_source.display(),
        runtime_target.display()
    );
    log.line(
        "install-runtime",
        &format!(
            "source={} target={}",
            runtime_source.display(),
            runtime_target.display()
        ),
    );
    if !runtime_source.is_dir() {
        if cfg!(debug_assertions) {
            // dev 安装（target/debug）旁边没有 resources/：兼容跳过。
            log.line("install-runtime", "skipped（运行时未随包提供）");
            log::debug!(
                "install: {} 不存在（运行时未随包提供），跳过",
                runtime_source.display()
            );
            println!("跳过（运行时未随包提供）");
        } else {
            // release 安装包必须携带运行时；目录缺失说明包装残缺，不能放行。
            println!(
                "失败：安装包里没有运行时目录（{}）",
                runtime_source.display()
            );
            log.line(
                "install-runtime",
                &format!("failed: 运行时未随包提供（{}）", runtime_source.display()),
            );
            log::debug!(
                "install: release 安装缺少运行时 {}，回滚",
                runtime_source.display()
            );
            return fail_install(target_existed, false, &target, state.running, true, log);
        }
    } else if same_file(&runtime_source, &runtime_target) {
        // 安装目录就是 App 目录（用户没改安装路径）：运行时本来就在位。此时
        // `std::fs::copy` 会把同一个文件当源和目标——先截断目标再读，运行时会被
        // 写坏，所以必须跳过。
        log.line("install-runtime", "already_in_place");
        log::debug!("install: 运行时源与目标同一目录，已在位");
        println!("已在位");
    } else {
        match copy_runtime(&runtime_source, &runtime_target) {
            Ok(()) => {
                log.line("install-runtime", "ok");
                log::debug!("install: 运行时已投放到 {}", runtime_target.display());
                println!("完成");
            }
            Err(error) => {
                println!("失败：{error}");
                log.line("install-runtime", &format!("failed: {error}"));
                log::debug!("install: 投放运行时失败，回滚：{error}");
                return fail_install(target_existed, false, &target, state.running, true, log);
            }
        }
    }

    // 服务端 `rule_index()` 只从 `%ProgramData%\veyl-cli\rules\*.srs` 取规则集
    // （非递归，文件名 stem 就是配置里的 rule_set tag）；随包归档在 sidecar
    // 旁边的 `resources/rules`。整包 sha256 校验后解压到数据目录内的 staging，
    // 逐项核对 manifest 再原子替换规则目录。
    print!("[7/8] 投放规则集 … ");
    log::debug!("install: step=投放规则集");
    // 上一轮中断可能留下 staging/备份目录：先清掉，免得与新一次投放混在一起。
    clean_stale_rules_dirs(&data_dir, log);
    let rules_target = plan::rules_target_dir(&data_dir);
    match plan::bundled_rules_archive(&source) {
        Some(archive) => {
            log.line(
                "install-rules",
                &format!(
                    "archive={} target={}",
                    archive.display(),
                    rules_target.display()
                ),
            );
            log::debug!(
                "install: 规则归档={} 目标={}",
                archive.display(),
                rules_target.display()
            );
            match install_rules(&archive, &data_dir) {
                Ok((version, count)) => {
                    log.line(
                        "install-rules",
                        &format!("ok version={version} count={count}"),
                    );
                    log::debug!(
                        "install: 规则集已投放到 {}（version={version} count={count}）",
                        rules_target.display()
                    );
                    println!("完成（{count} 项，版本 {version}）");
                }
                Err(error) => {
                    println!("失败：{error}");
                    log.line("install-rules", &format!("failed: {error}"));
                    log::debug!("install: 投放规则集失败，回滚：{error}");
                    return fail_install(target_existed, false, &target, state.running, true, log);
                }
            }
        }
        None => {
            let source_dir = plan::rules_source_dir(&source);
            if cfg!(debug_assertions) {
                // dev 安装（target/debug）旁边没有 resources/：兼容跳过；
                // 开发路径的规则由 dev-install-service.ps1 单独投放。
                log.line("install-rules", "skipped（规则归档未随包提供）");
                log::debug!(
                    "install: {} 下没有规则归档（dev 安装），跳过",
                    source_dir.display()
                );
                println!("跳过（规则归档未随包提供）");
            } else {
                // release 安装包必须携带规则归档：缺失说明包装残缺，不能放行。
                println!("失败：安装包里没有规则归档（{}）", source_dir.display());
                log.line(
                    "install-rules",
                    &format!("failed: 规则归档未随包提供（{}）", source_dir.display()),
                );
                log::debug!(
                    "install: release 安装缺少规则归档 {}，回滚",
                    source_dir.display()
                );
                return fail_install(target_existed, false, &target, state.running, true, log);
            }
        }
    }

    print!("[8/8] 注册服务 … ");
    log::debug!("install: step=注册服务");
    let created = match ensure_service(&target) {
        Ok(created) => created,
        Err(error) => {
            println!("失败：{error}");
            log.line("install-service", &format!("failed: {error}"));
            log::debug!("install: 注册服务失败，回滚：{error}");
            return fail_install(target_existed, false, &target, state.running, true, log);
        }
    };
    log.line("install-service", &format!("ok created={created}"));
    log::debug!("install: 服务注册完成 created={created}");
    println!("完成");

    // 不带 --no-start 时，安装成功的定义就是「服务在跑」：界面按退出码判成功，
    // 装完仍停着会被当成失败反复重试。原本停着的也在这里启动。
    if !plan::starts_after_install(start, state) {
        log.line("install-done", "--no-start exit=0");
        log::debug!("install: --no-start，注册后保持停止");
        println!("已安装但未启动（--no-start）");
        return plan::EXIT_OK;
    }

    print!("      启动服务 … ");
    log::debug!("install: step=启动服务");
    log.line("install-start", "starting");
    if let Err(error) = start_service() {
        println!("失败：{error}");
        log.line("install-start", &format!("failed: {error}"));
        log::debug!("install: 启动失败，回滚：{error}");
        // 失败回滚仍按「原本是否在运行」：别把原本停着的服务拉起来。
        return fail_install(target_existed, created, &target, state.running, true, log);
    }
    log.line("install-start", "ok");
    println!("运行中");

    // 哈希鉴权生效后不再做管道探活：`--install` 的调用方是 `veyl-cli-service.exe`
    // 自身（提权重启的安装进程），不是被钉住的 `veyl-cli.exe`；服务端会按哈希
    // 拒绝它，探活必然失败，打印「管道暂不可用」只会误导用户。首次连接由
    // 界面自己的请求完成（那时调用方才是 `veyl-cli.exe`）。
    log.line("install-ping", "skipped（哈希鉴权）");
    log::debug!("install: 跳过服务管道探活（调用方不是被钉住的 veyl-cli.exe）");

    log.line(
        "install-done",
        &format!(
            "exit=0 target={} data_logs={}",
            target.display(),
            data_dir.join("logs").display()
        ),
    );
    log::debug!("install: 完成 target={}", target.display());
    println!(
        "完成：服务 {} 已安装并在运行；日志 {}\\service.log",
        veyl_tun::identity::service_name(),
        data_dir.join("logs").display()
    );
    plan::EXIT_OK
}

/// 失败回滚：只删除本次创建的东西；原本在运行的服务才恢复运行。
///
/// `restart_existing = false` 用于「新二进制已就位、但客户端钉住值没写成」
/// 的路径：此时重启服务只会拒绝所有客户端，保持停止比留下一个谁也连不上的
/// 服务好。其余失败路径传 `true`（若服务原本在运行则恢复运行）。
fn fail_install(
    target_existed: bool,
    created_service: bool,
    target: &Path,
    was_running: bool,
    restart_existing: bool,
    log: &InstallLog,
) -> i32 {
    let rollback = plan::rollback(target_existed, created_service);
    log.line(
        "rollback",
        &format!(
            "remove_binary={} delete_service={} was_running={was_running} restart={restart_existing}",
            rollback.remove_binary, rollback.delete_service
        ),
    );
    log::debug!(
        "fail_install: 回滚 remove_binary={} delete_service={} was_running={was_running} restart={restart_existing}",
        rollback.remove_binary,
        rollback.delete_service
    );

    if rollback.delete_service {
        match delete_service() {
            Ok(()) => {
                log::debug!("fail_install: 已删除本次注册的服务");
                eprintln!("回滚：已删除本次注册的服务");
            }
            Err(error) => {
                log::debug!("fail_install: 删除服务失败：{error}");
                eprintln!("回滚：删除服务失败：{error}");
            }
        }
    }
    if rollback.remove_binary {
        match std::fs::remove_file(target) {
            Ok(()) => {
                log::debug!("fail_install: 已删除本次复制的二进制");
                eprintln!("回滚：已删除本次复制的二进制");
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                log::debug!(
                    "fail_install: 删除二进制失败（{}）：{error}",
                    target.display()
                );
                eprintln!("回滚：删除二进制失败（{}）：{error}", target.display());
            }
        }
    }
    // 二进制被回滚删掉时不再拉起：服务指向的文件已经不在，启动只会再报一次错。
    if restart_existing && was_running && target.is_file() {
        match start_service() {
            Ok(()) => {
                log::debug!("fail_install: 已重新启动原有服务");
                eprintln!("回滚：已重新启动原有服务");
            }
            Err(error) => {
                log::debug!("fail_install: 原有服务未能重新启动：{error}");
                eprintln!("回滚：原有服务未能重新启动：{error}");
            }
        }
    }
    log::debug!("fail_install: 回滚完成");
    log.line("install-failed", "exit=3");
    eprintln!("安装失败，已按上述范围回滚");
    plan::EXIT_FAILED
}

fn copy_self(source: &Path, target: &Path) -> Result<(), String> {
    if same_file(source, target) {
        return Ok(());
    }
    let parent = target
        .parent()
        .ok_or_else(|| format!("{} 没有父目录", target.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("创建 {} 失败：{error}", parent.display()))?;

    // 先写到同目录临时文件：复制失败时目标文件保持原样，不会留下半截 exe。
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{} 不是有效文件名", target.display()))?;
    let temp = parent.join(format!("{name}.new"));
    let _ = std::fs::remove_file(&temp);
    if let Err(error) = std::fs::copy(source, &temp) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("复制到临时文件失败：{error}"));
    }

    let from = crate::win::wide(&temp.to_string_lossy());
    let to = crate::win::wide(&target.to_string_lossy());
    // 停服务只等到 SCM 状态 STOPPED，旧进程可能还没完全退出：映像仍被引用时
    // MoveFileExW 会短暂返回 ACCESS_DENIED(5)/SHARING_VIOLATION(32)（W5-07）。
    // 每次失败都保留 `.new`，重试成功时随 Move 消费，最终失败时清理。
    let mut code = 0u32;
    for retry in 0..=REPLACE_MAX_RETRIES {
        let ok = unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            return Ok(());
        }
        code = unsafe { GetLastError() };
        if !plan::replace_retryable(code) || retry == REPLACE_MAX_RETRIES {
            break;
        }
        std::thread::sleep(REPLACE_RETRY_DELAY);
    }
    let _ = std::fs::remove_file(&temp);
    Err(format!("替换目标文件失败（Win32 {code}）"))
}

/// 计算客户端镜像的 SHA-256，并按 `v1 <hex>` 格式原子写入钉住文件。
/// 返回小写 hex 供日志打印短前缀。
fn pin_client_hash(client: &Path, data_dir: &Path) -> Result<String, String> {
    if !client.is_file() {
        return Err(format!("找不到客户端镜像 {}", client.display()));
    }
    let hash = client_sha256_hex(client)?;
    let content = plan::format_client_pin(&hash).ok_or_else(|| "客户端哈希格式非法".to_string())?;
    write_client_pin(&plan::client_pin_path(data_dir), content.as_bytes())?;
    Ok(hash)
}

/// 小写十六进制在 `plan::hex_lower`（那里能在 macOS 上跑单测）。

/// 流式计算客户端镜像的 SHA-256（64 KiB 缓冲），返回小写 hex。
fn client_sha256_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|error| format!("打开客户端镜像失败：{error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("读取客户端镜像失败：{error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(plan::hex_lower(&hasher.finalize()))
}

/// 同目录 `.tmp` + rename：读者永远看到完整的一行，不会读到半截值。
fn write_client_pin(pin: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = pin
        .parent()
        .ok_or_else(|| "钉住文件没有父目录".to_string())?;
    let temp = parent.join("client.sha256.tmp");
    let _ = std::fs::remove_file(&temp);
    std::fs::write(&temp, bytes).map_err(|error| format!("写入临时钉住文件失败：{error}"))?;
    std::fs::rename(&temp, pin).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!("替换钉住文件失败：{error}")
    })
}

/// 把随包运行时复制进安装目录；目标已有旧文件时直接覆盖（升级场景）。
/// 先核对两个文件都在，避免复制一半才发现包装不完整。
fn copy_runtime(source_dir: &Path, target_dir: &Path) -> Result<(), String> {
    for name in plan::RUNTIME_FILES {
        let source = source_dir.join(name);
        if !source.is_file() {
            return Err(format!("随包运行时缺少 {}", source.display()));
        }
    }
    std::fs::create_dir_all(target_dir)
        .map_err(|error| format!("创建 {} 失败：{error}", target_dir.display()))?;
    for name in plan::RUNTIME_FILES {
        let source = source_dir.join(name);
        let target = target_dir.join(name);
        std::fs::copy(&source, &target).map_err(|error| {
            format!(
                "复制 {} → {} 失败：{error}",
                source.display(),
                target.display()
            )
        })?;
    }
    Ok(())
}

/// 随包规则归档的 manifest 条目。归档由 `scripts/rules/fetch-rules.mjs` 生成，
/// `id` 即服务端配置里的 rule_set tag，`file` 是归档内相对路径。
#[derive(serde::Deserialize)]
struct RulesManifest {
    items: Vec<RulesManifestItem>,
}

#[derive(serde::Deserialize)]
struct RulesManifestItem {
    id: String,
    file: String,
    sha256: String,
    bytes: u64,
}

/// 把随包规则归档投放到 `<data>/rules/`（平铺 `<id>.srs`）并原子替换旧目录。
///
/// 安全链路：整包 sha256（SOURCE.txt + 编译期锚点）→ 解压到数据目录内的
/// staging（只接受普通文件/目录条目，拒绝绝对路径与 `..`）→ 逐项核对
/// manifest 的 id、文件路径、字节数与 sha256 → 平铺后改名替换，最后复核
/// 数据目录的所有者/ACL。任何一步失败都清理 staging 并上报，由调用方按
/// 安装失败回滚（release 下 fail-closed）。
fn install_rules(archive: &Path, data_dir: &Path) -> Result<(String, usize), String> {
    let version = plan::rules_archive_version(archive)
        .ok_or_else(|| format!("规则归档文件名不合法：{}", archive.display()))?;
    verify_archive_sha256(archive)?;
    let count = deploy_rules(archive, data_dir)?;
    Ok((version, count))
}

/// 解压、逐项校验、平铺与原子替换；不含整包哈希/SOURCE.txt 校验。
/// 独立成函数是为了让合成归档的单测能跳过「编译期锚点」。
fn deploy_rules(archive: &Path, data_dir: &Path) -> Result<usize, String> {
    let staging = plan::rules_staging_dir(data_dir, std::process::id());
    let result = deploy_rules_staged(archive, data_dir, &staging);
    // 无论成败都清理 staging（成功时只剩解压目录；失败时可能还有半成品）。
    if let Err(error) = remove_tree(&staging) {
        log::debug!(
            "install: 清理规则 staging {} 失败：{error}",
            staging.display()
        );
    }
    result
}

fn deploy_rules_staged(archive: &Path, data_dir: &Path, staging: &Path) -> Result<usize, String> {
    // 上一轮中断留下的 staging（同一 pid）先清掉，避免混入旧内容。
    remove_tree(staging).map_err(|error| format!("清理旧规则 staging 失败：{error}"))?;
    // 所有者钉成 Administrators：staging 里的 flat 会改名为 rules，若机器策略
    // 把所有者设成创建者，服务启动时的 ACL 复核才会失败（安装却已报成功）。
    crate::win::acl::create_private_dir(staging, "规则 staging 目录")?;
    let extract = staging.join("extract");
    let flat = staging.join("flat");
    std::fs::create_dir_all(&extract)
        .map_err(|error| format!("创建规则 staging 失败（{}）：{error}", staging.display()))?;
    crate::win::acl::create_private_dir(&flat, "规则 staging 目录")?;

    extract_rules_archive(archive, &extract)?;
    let count = build_flat_rules(&extract, &flat)?;
    swap_rules_dir(&flat, &plan::rules_target_dir(data_dir))?;

    // 改名后复核整个布局（所有者 + DACL）：宁可安装失败，也不要服务启动时
    // 才发现规则目录不合规。
    crate::win::acl::ensure_data_layout(data_dir)?;
    Ok(count)
}

/// 清理上一轮中断留下的规则 staging/备份目录（只认这两个前缀，别的目录不碰）。
fn clean_stale_rules_dirs(data_dir: &Path, log: &InstallLog) {
    let Ok(entries) = std::fs::read_dir(data_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with("rules.staging-") && !name.starts_with("rules.old-") {
            continue;
        }
        let path = entry.path();
        // 不跟随 reparse point：链接可能指向别处，宁可留着人工处理。
        if is_reparse_point(&path) {
            log.line(
                "install-rules",
                &format!("stale_refused_reparse={}", path.display()),
            );
            continue;
        }
        match remove_tree(&path) {
            Ok(()) => {
                log.line(
                    "install-rules",
                    &format!("stale_removed={}", path.display()),
                );
                log::debug!("install: 已清理规则残留 {}", path.display());
            }
            Err(error) => {
                log.line(
                    "install-rules",
                    &format!("stale_failed={} error={error}", path.display()),
                );
                log::debug!("install: 清理规则残留 {} 失败：{error}", path.display());
            }
        }
    }
}

/// 校验归档整包 sha256：同目录 `SOURCE.txt` 的 `archive_sha256:` 与编译期
/// 锚点（构建时编进二进制的值）都必须与归档一致。
///
/// 锚点挡住「归档与 SOURCE.txt 一起被替换」的场景；dev 构建没带归档时
/// 锚点为空，跳过。
fn verify_archive_sha256(archive: &Path) -> Result<(), String> {
    let actual = archive_sha256(archive)?;
    verify_source_hash(archive, &actual)?;
    // 锚点最后取：先让 SOURCE.txt 与归档互证，再要求与编译期值一致。
    verify_anchor(veyl_tun::identity::rules_archive_sha256(), &actual)
}

/// 流式计算归档 sha256。
fn archive_sha256(archive: &Path) -> Result<String, String> {
    let mut file = File::open(archive).map_err(|error| format!("打开规则归档失败：{error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("读取规则归档失败：{error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(plan::hex_lower(&hasher.finalize()))
}

fn verify_source_hash(archive: &Path, actual: &str) -> Result<(), String> {
    let source_path = archive
        .parent()
        .ok_or_else(|| "规则归档没有父目录".to_string())?
        .join("SOURCE.txt");
    let source = std::fs::read_to_string(&source_path)
        .map_err(|error| format!("读取 {} 失败：{error}", source_path.display()))?;
    let recorded = source
        .lines()
        .find_map(|line| line.strip_prefix("archive_sha256:"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "SOURCE.txt 缺少 archive_sha256".to_string())?;
    if !recorded.eq_ignore_ascii_case(actual) {
        return Err(format!(
            "规则归档 sha256 不匹配：SOURCE.txt {recorded}，实际 {actual}"
        ));
    }
    Ok(())
}

/// 编译期锚点只在非空且是 64 位 hex 时生效（空串 = dev 构建没带归档）。
fn verify_anchor(anchor: &str, actual: &str) -> Result<(), String> {
    let anchor = anchor.trim();
    if is_sha256_hex(anchor) && !anchor.eq_ignore_ascii_case(actual) {
        return Err(format!(
            "规则归档 sha256 与编译期锚点不一致：锚点 {anchor}，实际 {actual}"
        ));
    }
    Ok(())
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// 解压归档到 staging。只接受普通文件与目录条目；symlink/hardlink 等其它
/// 类型一律拒绝。条目路径必须落在 staging 内（`unpack_in` 的返回值也要检查）。
fn extract_rules_archive(archive: &Path, staging: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|error| format!("打开规则归档失败：{error}"))?;
    let decoder = zstd::stream::read::Decoder::new(file)
        .map_err(|error| format!("解压规则归档失败：{error}"))?;
    let mut tar = tar::Archive::new(decoder);
    let entries = tar
        .entries()
        .map_err(|error| format!("读取规则归档失败：{error}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|error| format!("读取规则归档条目失败：{error}"))?;
        let kind = entry.header().entry_type();
        if !kind.is_file() && !kind.is_dir() {
            return Err(format!(
                "规则归档含不允许的条目类型，拒绝解压：{}",
                String::from_utf8_lossy(&entry.path_bytes())
            ));
        }
        let path = entry
            .path()
            .map_err(|error| format!("规则归档条目路径非法：{error}"))?
            .into_owned();
        if !is_safe_archive_path(&path) {
            return Err(format!("规则归档条目路径不安全：{}", path.display()));
        }
        let unpacked = entry
            .unpack_in(staging)
            .map_err(|error| format!("展开 {} 失败：{error}", path.display()))?;
        if !unpacked {
            return Err(format!("规则归档条目越出 staging：{}", path.display()));
        }
    }
    Ok(())
}

/// 归档条目路径只允许普通成分与 `.`：绝对路径、盘符前缀、`..` 都拒绝。
fn is_safe_archive_path(path: &Path) -> bool {
    let mut saw_normal = false;
    for component in path.components() {
        match component {
            Component::Normal(_) => saw_normal = true,
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => return false,
        }
    }
    saw_normal
}

/// manifest 的 `file` 必须是 staging 内的相对路径：只允许普通路径成分。
fn is_safe_relative_file(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let mut saw_normal = false;
    for component in Path::new(path).components() {
        match component {
            Component::Normal(_) => saw_normal = true,
            _ => return false,
        }
    }
    saw_normal
}

/// 读 staging 里的 `manifest.json`，逐项校验后把规则平铺成 `<id>.srs`。
fn build_flat_rules(extract: &Path, flat: &Path) -> Result<usize, String> {
    let manifest_bytes = std::fs::read(extract.join("manifest.json"))
        .map_err(|error| format!("读取 manifest.json 失败：{error}"))?;
    let manifest: RulesManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("解析 manifest.json 失败：{error}"))?;
    if manifest.items.is_empty() {
        return Err("manifest.json 没有任何规则项".into());
    }
    // flat 由调用方用 create_private_dir 建好（所有者/ACL 已钉住）。
    for item in &manifest.items {
        let file_name = plan::rule_file_name(&item.id)
            .ok_or_else(|| format!("manifest 里的规则 id 不合法：{:?}", item.id))?;
        if !is_safe_relative_file(&item.file) {
            return Err(format!(
                "manifest 里 {} 的文件路径不安全：{:?}",
                item.id, item.file
            ));
        }
        let path = extract.join(&item.file);
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("读取 {} 失败：{error}", path.display()))?;
        if bytes.len() as u64 != item.bytes {
            return Err(format!(
                "{} 大小不匹配：manifest {}，实际 {}",
                item.id,
                item.bytes,
                bytes.len()
            ));
        }
        if !sha256_hex(&bytes).eq_ignore_ascii_case(&item.sha256) {
            return Err(format!("{} sha256 不匹配", item.id));
        }
        std::fs::write(flat.join(&file_name), &bytes)
            .map_err(|error| format!("写入 {file_name} 失败：{error}"))?;
    }
    Ok(manifest.items.len())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    plan::hex_lower(&hasher.finalize())
}

/// 用 staging 里的平铺目录原子替换 `<data>/rules`：旧目录改名备份 →
/// 新目录改名就位 → 删除备份。前两步失败都尽力恢复旧目录原名。
fn swap_rules_dir(flat: &Path, rules: &Path) -> Result<(), String> {
    let parent = rules
        .parent()
        .ok_or_else(|| format!("{} 没有父目录", rules.display()))?;
    let backup = parent.join(format!("rules.old-{}", std::process::id()));
    remove_tree(&backup)
        .map_err(|error| format!("清理旧规则备份 {} 失败：{error}", backup.display()))?;

    // symlink_metadata 不跟随链接：rules 是 junction/symlink 时移动的是链接本身。
    let had_old = std::fs::symlink_metadata(rules).is_ok();
    if had_old {
        std::fs::rename(rules, &backup)
            .map_err(|error| format!("备份旧规则目录 {} 失败：{error}", rules.display()))?;
    }
    if let Err(error) = std::fs::rename(flat, rules) {
        if had_old {
            let _ = std::fs::rename(&backup, rules);
        }
        return Err(format!("切换规则目录 {} 失败：{error}", rules.display()));
    }
    if had_old {
        if let Err(error) = remove_tree(&backup) {
            // 旧目录还没删干净：把新目录退回 staging，旧目录恢复原名。
            let rollback =
                std::fs::rename(rules, flat).and_then(|()| std::fs::rename(&backup, rules));
            return Err(match rollback {
                Ok(()) => format!("删除旧规则备份失败：{error}"),
                Err(restore) => {
                    format!("删除旧规则备份失败：{error}；恢复旧规则目录也失败：{restore}")
                }
            });
        }
    }
    Ok(())
}

/// 删除文件、目录或符号链接本身（不跟随链接）；不存在视为成功。
fn remove_tree(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// 身份漂移护栏：`plan` 里的安装目录名是重写的一份（纯逻辑模块要跨平台编译），
/// 与服务端真正读的位置没有编译期绑定。**安装与卸载都必须在动任何东西之前过一遍**
/// ——卸载尤其要紧：目录名漂移时它删掉的是另一个 APP 的数据目录。
///
/// 比的是服务端将要读的钉住文件路径。安装器用 `SHGetKnownFolderPath`，服务端用
/// `program_data_dir()`（读 `ProgramData` 环境变量）：两者指向不同根时，服务端读的
/// 就是另一个位置，安装本来就是坏的——所以这里报出来是真阳性，不是误报。
fn ensure_identity(data_dir: &Path) -> Result<(), String> {
    let written = plan::client_pin_path(data_dir);
    let read = veyl_tun::windows::program_data_dir()
        .join("state")
        .join("client.sha256");
    if same_path(&written, &read) {
        return Ok(());
    }
    Err(format!(
        "钉住值写出的位置与服务端要读的位置不一致：写入 {}，服务端读 {}",
        written.display(),
        read.display()
    ))
}

/// Windows 路径大小写不敏感，还可能带 `\\?\` 前缀或混用分隔符。共享 crate 的
/// `path_within` 已做这套规范化，双向包含即等价于「同一路径」。
fn same_path(left: &Path, right: &Path) -> bool {
    veyl_tun::windows::path_within(left, right) && veyl_tun::windows::path_within(right, left)
}

/// 两个路径是否指向同一个文件/目录。
///
/// `canonicalize` 失败（ACL 不给 `FILE_READ_ATTRIBUTES`、路径超长、源是坏 junction）
/// 时**不能直接判 false**：运行时投放那一步里源与目标确实可能是同一个目录，漏判就
/// 会走 `std::fs::copy` 自拷——先截断目标再读，把运行时写坏。退回规范化比较。
fn same_file(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => same_path(left, right),
    }
}

fn ensure_service(target: &Path) -> Result<bool, String> {
    let scm = open_scm(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    let name = crate::win::wide(veyl_tun::identity::service_name());
    let display = crate::win::wide(DISPLAY_NAME);
    let binary = crate::win::wide(&format!("\"{}\"", target.display()));

    let existing = unsafe { OpenServiceW(scm.0, name.as_ptr(), SERVICE_ALL_ACCESS) };
    if existing.is_null() {
        let code = unsafe { GetLastError() };
        if code != ERROR_SERVICE_DOES_NOT_EXIST {
            return Err(format!("打开服务失败（Win32 {code}）"));
        }
        let handle = unsafe {
            CreateServiceW(
                scm.0,
                name.as_ptr(),
                display.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                binary.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if handle.is_null() {
            return Err(format!("注册服务失败（Win32 {}）", unsafe {
                GetLastError()
            }));
        }
        let service = ScHandle(handle);
        // 新建后立刻配恢复策略；失败就把刚建的服务删掉，别留半配置的服务。
        if let Err(error) = apply_failure_actions(service.0) {
            unsafe { DeleteService(service.0) };
            return Err(error);
        }
        return Ok(true);
    }

    let service = ScHandle(existing);
    let ok = unsafe {
        ChangeServiceConfigW(
            service.0,
            SERVICE_NO_CHANGE,
            SERVICE_AUTO_START,
            SERVICE_NO_CHANGE,
            binary.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            display.as_ptr(),
        )
    };
    if ok == 0 {
        return Err(format!("更新现有服务失败（Win32 {}）", unsafe {
            GetLastError()
        }));
    }
    apply_failure_actions(service.0)?;
    Ok(false)
}

/// 恢复策略与旧脚本一致：一天重置一次，连续两次失败各等 60 秒后重启。
fn apply_failure_actions(service: SC_HANDLE) -> Result<(), String> {
    let mut actions = [
        SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 60_000,
        },
        SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 60_000,
        },
    ];
    let params = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 86_400,
        lpRebootMsg: std::ptr::null_mut(),
        lpCommand: std::ptr::null_mut(),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    let ok = unsafe {
        ChangeServiceConfig2W(
            service,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            &params as *const SERVICE_FAILURE_ACTIONSW as *const std::ffi::c_void,
        )
    };
    if ok == 0 {
        return Err(format!("设置恢复策略失败（Win32 {}）", unsafe {
            GetLastError()
        }));
    }
    Ok(())
}

fn start_service() -> Result<(), String> {
    let scm = open_scm(SC_MANAGER_CONNECT)?;
    let service = open_service(scm.0, SERVICE_ALL_ACCESS)?;
    let ok = unsafe { StartServiceW(service.0, 0, std::ptr::null()) };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code != ERROR_SERVICE_ALREADY_RUNNING {
            return Err(format!("StartServiceW 失败（Win32 {code}）"));
        }
    }
    wait_for_state(SERVICE_RUNNING, START_TIMEOUT, "启动")
}

fn stop_service() -> Result<(), String> {
    let scm = open_scm(SC_MANAGER_CONNECT)?;
    let Some(service) = open_service_optional(scm.0, SERVICE_ALL_ACCESS)? else {
        return Ok(());
    };
    let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    let ok = unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code != ERROR_SERVICE_NOT_ACTIVE {
            return Err(format!("ControlService(STOP) 失败（Win32 {code}）"));
        }
        return Ok(());
    }
    wait_for_state(SERVICE_STOPPED, STOP_TIMEOUT, "停止")
}

fn delete_service() -> Result<(), String> {
    let scm = open_scm(SC_MANAGER_CONNECT)?;
    {
        let Some(service) = open_service_optional(scm.0, SERVICE_ALL_ACCESS)? else {
            return Ok(());
        };
        let ok = unsafe { DeleteService(service.0) };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            if code != ERROR_SERVICE_MARKED_FOR_DELETE {
                return Err(format!("DeleteService 失败（Win32 {code}）"));
            }
        }
        // 句柄在这里释放：DeleteService 只做标记，服务对象要等所有句柄关闭才消失。
    }
    let deadline = Instant::now() + DELETE_TIMEOUT;
    loop {
        match crate::win::scm::query(veyl_tun::identity::service_name()) {
            Err(crate::win::scm::ScmError::NotFound(_)) => return Ok(()),
            _ if Instant::now() >= deadline => return Err("服务仍在删除中，稍后重试卸载".into()),
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn wait_for_state(wanted: u32, timeout: Duration, verb: &str) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        match crate::win::scm::query(veyl_tun::identity::service_name()) {
            Ok(query) if query.state == wanted => return Ok(()),
            Ok(_) if Instant::now() >= deadline => {
                return Err(format!("等待服务{verb}超时（{timeout:?}）"))
            }
            Err(error) if Instant::now() >= deadline => {
                return Err(format!("查询服务状态失败：{error}"))
            }
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn service_state() -> Result<plan::ServiceState, String> {
    match crate::win::scm::query(veyl_tun::identity::service_name()) {
        Ok(query) => Ok(plan::ServiceState {
            installed: true,
            running: query.state == SERVICE_RUNNING,
        }),
        Err(crate::win::scm::ScmError::NotFound(_)) => Ok(plan::ServiceState {
            installed: false,
            running: false,
        }),
        Err(error) => Err(format!("查询服务状态失败：{error}")),
    }
}

fn open_scm(access: u32) -> Result<ScHandle, String> {
    let handle = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), access) };
    if handle.is_null() {
        return Err(format!("打开服务控制管理器失败（Win32 {}）", unsafe {
            GetLastError()
        }));
    }
    Ok(ScHandle(handle))
}

fn open_service(scm: SC_HANDLE, access: u32) -> Result<ScHandle, String> {
    open_service_optional(scm, access)?
        .ok_or_else(|| format!("服务 {} 未安装", veyl_tun::identity::service_name()))
}

/// 服务不存在时返回 `None`；其余错误照常上抛，不能把权限问题当成「没装」。
fn open_service_optional(scm: SC_HANDLE, access: u32) -> Result<Option<ScHandle>, String> {
    let name = crate::win::wide(veyl_tun::identity::service_name());
    let handle = unsafe { OpenServiceW(scm, name.as_ptr(), access) };
    if handle.is_null() {
        let code = unsafe { GetLastError() };
        if code == ERROR_SERVICE_DOES_NOT_EXIST {
            return Ok(None);
        }
        return Err(format!("打开服务失败（Win32 {code}）"));
    }
    Ok(Some(ScHandle(handle)))
}

struct ScHandle(SC_HANDLE);

impl Drop for ScHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseServiceHandle(self.0) };
        }
    }
}

/// 系统已知目录（Program Files / ProgramData）。不走环境变量：提权进程的
/// 环境继承自发起方，`ProgramFiles` 可被上层指定到用户可写的位置。
fn known_folder(id: &windows_sys::core::GUID) -> Result<PathBuf, String> {
    let mut raw: PWSTR = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) };
    if hr < 0 || raw.is_null() {
        return Err(format!("读取系统目录失败（HRESULT {hr:#x}）"));
    }
    let mut len = 0usize;
    while unsafe { *raw.add(len) } != 0 {
        len += 1;
        if len > 32 * 1024 {
            break;
        }
    }
    let text = crate::win::from_wide(unsafe { std::slice::from_raw_parts(raw, len) });
    unsafe { CoTaskMemFree(raw as *const std::ffi::c_void) };
    Ok(PathBuf::from(text))
}

// ---------------------------------------------------------------------------
// 卸载
// ---------------------------------------------------------------------------

fn uninstall(install_log: &InstallLog) -> i32 {
    let files_root = match known_folder(&FOLDERID_ProgramFiles) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return plan::EXIT_FAILED;
        }
    };
    let data_root = match known_folder(&FOLDERID_ProgramData) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return plan::EXIT_FAILED;
        }
    };
    let data = plan::data_dir(&data_root);
    let target = plan::install_target(&files_root);
    let install_dir = plan::install_dir(&files_root);
    log::debug!(
        "uninstall: ProgramFiles={} ProgramData={} target={} data={} install_dir={}",
        files_root.display(),
        data_root.display(),
        target.display(),
        data.display(),
        install_dir.display()
    );
    install_log.line(
        "uninstall-paths",
        &format!(
            "program_files={} program_data={} target={} data={} install_dir={}",
            files_root.display(),
            data_root.display(),
            target.display(),
            data.display(),
            install_dir.display()
        ),
    );

    // 与 `install()` 同一道护栏，但这里更要紧：漂移时下面要删的是另一个 APP 的
    // 数据目录。
    if let Err(message) = ensure_identity(&data) {
        eprintln!("{message}");
        install_log.line("uninstall-identity", "mismatch");
        return plan::EXIT_FAILED;
    }

    println!("[1/8] 停止并删除服务");
    let state = match service_state() {
        Ok(state) => state,
        Err(error) => {
            eprintln!("{error}");
            return plan::EXIT_FAILED;
        }
    };
    log::debug!(
        "uninstall: step=服务状态 installed={} running={}",
        state.installed,
        state.running
    );
    install_log.line(
        "uninstall-state",
        &format!("installed={} running={}", state.installed, state.running),
    );
    if state.installed {
        if let Err(error) = stop_service() {
            install_log.line("uninstall-stop", &format!("failed: {error}"));
            log::debug!("uninstall: 停止服务失败，中止：{error}");
            eprintln!("停止服务失败：{error}");
            eprintln!("卸载中止：服务仍在运行，不能删除二进制");
            return plan::EXIT_FAILED;
        }
        install_log.line("uninstall-stop", "ok");
        if let Err(error) = delete_service() {
            install_log.line("uninstall-delete-service", &format!("failed: {error}"));
            log::debug!("uninstall: 删除服务失败，中止：{error}");
            eprintln!("删除服务失败：{error}");
            return plan::EXIT_FAILED;
        }
        install_log.line("uninstall-delete-service", "ok");
        log::debug!("uninstall: 已停止并删除服务");
        println!("      已停止并删除 {}", veyl_tun::identity::service_name());
    } else {
        println!("      服务未安装，跳过");
    }

    // 日志在删除数据目录之前写：之后目录整棵删掉，控制台是唯一的长期记录。
    let log = Arc::new(ServiceLog::open(false));

    // 服务被强杀时 sing-box 可能还活着：按 pid + 镜像核对后收掉，再动适配器。
    println!("[2/8] 清理遗留 sing-box");
    log::debug!("uninstall: step=清理遗留 sing-box");
    crate::win::server::Server::new(Arc::clone(&log)).sweep_stale();
    install_log.line("uninstall-sweep", "ok");
    log::debug!("uninstall: 遗留 sing-box 清理完成");
    println!("      已按 pid 记录核对并清理");

    println!("[3/8] 检查 Wintun 适配器残留");
    log::debug!("uninstall: step=Wintun 适配器");
    let present = crate::win::wintun::adapter_present(crate::win::wintun::ADAPTER_NAME);
    log::debug!("uninstall: Wintun 适配器存在={present}");
    // 设备删除是异步的：先给它一点时间自己消失，再按标记清 phantom 设备。
    let _ = crate::win::wintun::wait_until_gone(
        crate::win::wintun::ADAPTER_NAME,
        Duration::from_secs(5),
    );
    match crate::win::wintun::remove_adapter() {
        Ok(true) => {
            install_log.line("uninstall-wintun", "removed");
            log::debug!("uninstall: 已移除残留的 Wintun 适配器");
            println!("      已移除残留的 Wintun 适配器");
            log.warn("卸载：已移除残留的 Wintun 适配器");
        }
        Ok(false) if present => {
            install_log.line("uninstall-wintun", "still_present");
            log::debug!("uninstall: Wintun 适配器仍在，PnP 移除未命中");
            println!("      适配器仍存在，但没能从 PnP 列表移除");
            log.warn("卸载：Wintun 适配器仍在，PnP 移除未命中");
            eprintln!("警告：Wintun 适配器可能残留（tun0）");
        }
        Ok(false) => {
            install_log.line("uninstall-wintun", "absent");
            log::debug!("uninstall: 没有 Wintun 残留");
            println!("      没有残留");
        }
        Err(error) => {
            install_log.line("uninstall-wintun", &format!("failed: {error}"));
            log::debug!("uninstall: Wintun 适配器移除失败：{error}");
            println!("      移除失败：{error}");
            log.error(format!("卸载：Wintun 适配器移除失败，可能残留：{error}"));
            eprintln!("警告：Wintun 适配器可能残留：{error}");
        }
    }

    println!("[4/8] 清理系统代理与 DNS 缓存");
    log::debug!("uninstall: step=系统代理与 DNS");
    match crate::win::proxy::reset_loopback_proxy() {
        Ok(crate::win::proxy::LoopbackReset::Cleared) => {
            install_log.line("uninstall-proxy", "child=Cleared");
            log::debug!("uninstall: 系统代理已清理");
            println!("      已关闭仍指向本机回环的系统代理");
            log.warn("卸载：已清理残留的系统代理");
        }
        Ok(crate::win::proxy::LoopbackReset::NotApplicable) => {
            install_log.line("uninstall-proxy", "child=NotApplicable");
            log::debug!("uninstall: 没有指向本机回环的系统代理");
            println!("      没有指向本机回环的系统代理")
        }
        Ok(crate::win::proxy::LoopbackReset::PortStillListening) => {
            install_log.line("uninstall-proxy", "child=PortStillListening");
            log::debug!("uninstall: 系统代理端口仍被监听，保留未动");
            println!("      系统代理指向的本机端口仍有进程监听，未改动");
            log.warn("卸载：系统代理指向的本机端口仍被占用，代理设置保留未动");
            eprintln!(
                "警告：系统代理仍指向本机端口，可能有残留；确认该端口不是其它代理后再手工关闭"
            );
        }
        Err(error) => {
            install_log.line("uninstall-proxy", &format!("child_failed: {error}"));
            log::debug!("uninstall: 清理系统代理失败：{error}");
            println!("      清理系统代理失败：{error}");
            log.error(format!("卸载：清理系统代理失败：{error}"));
            eprintln!("警告：系统代理可能仍有残留：{error}");
        }
    }
    // 适配器删掉后刷新解析缓存：避免已删网卡的地址在缓存里短暂残留。
    flush_dns_cache(&log, install_log);

    println!("[5/8] 删除服务二进制与空安装目录");
    log::debug!("uninstall: step=删除服务二进制与空安装目录");
    let mut pending_reboot = false;
    if target.exists() {
        match remove_image(&target) {
            Ok(Removal::Deleted) => {
                install_log.line("uninstall-image", &format!("deleted {}", target.display()));
                log::debug!("uninstall: 已删除 {}", target.display());
                println!("      已删除 {}", target.display());
            }
            Ok(Removal::PendingReboot) => {
                pending_reboot = true;
                install_log.line(
                    "uninstall-image",
                    &format!("pending_reboot {}", target.display()),
                );
                log::debug!("uninstall: 文件占用，登记重启删除 {}", target.display());
                println!(
                    "      文件正在使用（卸载程序自身），已安排在下次重启时删除：{}",
                    target.display()
                );
            }
            Err(error) => {
                install_log.line(
                    "uninstall-image",
                    &format!("failed {}: {error}", target.display()),
                );
                log::debug!("uninstall: 删除 {} 失败：{error}", target.display());
                eprintln!("删除 {} 失败：{error}", target.display());
                return plan::EXIT_DATA_FAILED;
            }
        }
    }
    if pending_reboot {
        // 重启时的删除操作按登记顺序执行：先删文件，再删空目录。
        schedule_delete_at_reboot(&install_dir);
    }
    // `--install` 投放到安装目录的运行时（约 78 MB）也要清掉；删除前拒绝
    // reparse point，避免顺着 junction/symlink 删到别处。
    let runtime_dir = install_dir.join("runtime");
    if runtime_dir.exists() {
        if is_reparse_point(&runtime_dir) {
            install_log.line("uninstall-runtime", "refused_reparse_point");
            log::debug!(
                "uninstall: 拒绝删除 reparse point {}",
                runtime_dir.display()
            );
            eprintln!(
                "拒绝删除 reparse point {}：请人工确认后处理",
                runtime_dir.display()
            );
            return plan::EXIT_DATA_FAILED;
        }
        match std::fs::remove_dir_all(&runtime_dir) {
            Ok(()) => {
                install_log.line(
                    "uninstall-runtime",
                    &format!("removed {}", runtime_dir.display()),
                );
                log::debug!("uninstall: 已删除 {}", runtime_dir.display());
                println!("      已删除 {}", runtime_dir.display());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                install_log.line("uninstall-runtime", &format!("failed: {error}"));
                log::debug!("uninstall: 删除 {} 失败：{error}", runtime_dir.display());
                eprintln!("删除 {} 失败：{error}", runtime_dir.display());
                return plan::EXIT_DATA_FAILED;
            }
        }
    }
    match std::fs::remove_dir(&install_dir) {
        Ok(()) => println!("      已删除空目录 {}", install_dir.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => println!(
            "      目录仍非空（可能是待重启删除的二进制），保留：{}",
            install_dir.display()
        ),
    }

    println!("[6/8] 删除数据目录（含日志）");
    log::debug!("uninstall: step=删除数据目录 {}", data.display());
    // 日志在数据目录里，删目录会一起消失：先复制到 ProgramData 根，后续终态
    // 写进副本，用户卸载后仍能看到。原日志随目录删除是可接受的。
    if let Some(copy) = install_log.persist_before_data_removal() {
        install_log.line("uninstall-copy", &format!("log_copy={}", copy.display()));
        println!("      安装日志副本：{}", copy.display());
    }
    install_log.line(
        "uninstall-final",
        &format!(
            "about_to_delete data={} pending_reboot={pending_reboot} exit=0",
            data.display()
        ),
    );
    // 不跟随 reparse point：junction / symlink 会把删除指到别处。
    if is_reparse_point(&data) {
        install_log.line("uninstall-data", "refused_reparse_point");
        log::debug!("uninstall: 拒绝删除 reparse point {}", data.display());
        eprintln!(
            "拒绝删除 reparse point {}：请人工确认后处理",
            data.display()
        );
        return plan::EXIT_DATA_FAILED;
    }
    if let Err(error) = std::fs::remove_dir_all(&data) {
        if error.kind() != std::io::ErrorKind::NotFound {
            install_log.line("uninstall-data", &format!("failed: {error}"));
            log::debug!("uninstall: 删除 {} 失败：{error}", data.display());
            eprintln!("删除 {} 失败：{error}", data.display());
            return plan::EXIT_DATA_FAILED;
        }
    } else {
        log::debug!("uninstall: 已删除 {}", data.display());
        println!("      已删除 {}", data.display());
    }

    println!("[7/8] 卸载完成");
    log::debug!("uninstall: 完成");
    install_log.line("uninstall-done", "exit=0");
    println!("[8/8] 应用目录与快捷方式由 NSIS 卸载器删除；服务、代理与数据目录已在此清理");
    plan::EXIT_OK
}

fn flush_dns_cache(log: &ServiceLog, install_log: &InstallLog) {
    use std::os::windows::process::CommandExt;

    // 提权进程里不能依赖 PATH：固定 System32\ipconfig.exe。
    let Some(system_dir) = system_directory() else {
        install_log.line("uninstall-dns", "system_dir_missing");
        log.warn("卸载：无法定位系统目录，跳过刷新 DNS 缓存");
        eprintln!("警告：无法定位系统目录，跳过刷新 DNS 缓存");
        return;
    };

    match std::process::Command::new(system_dir.join("ipconfig.exe"))
        .arg("/flushdns")
        .creation_flags(crate::win::CREATE_NO_WINDOW)
        .status()
    {
        Ok(status) if status.success() => {
            install_log.line("uninstall-dns", "ok");
            log::debug!("uninstall: DNS 缓存已刷新");
            println!("      已刷新 DNS 解析缓存")
        }
        Ok(status) => {
            let code = status.code();
            install_log.line("uninstall-dns", &format!("failed exit={code:?}"));
            log::debug!("uninstall: 刷新 DNS 缓存失败（退出码 {code:?}）");
            log.warn(format!("卸载：刷新 DNS 缓存失败（退出码 {code:?}）"));
            eprintln!("警告：刷新 DNS 缓存失败（退出码 {code:?}）");
        }
        Err(error) => {
            install_log.line("uninstall-dns", &format!("exec_failed: {error}"));
            log::debug!("uninstall: 无法执行 ipconfig /flushdns：{error}");
            log.warn(format!("卸载：无法执行 ipconfig /flushdns：{error}"));
            eprintln!("警告：无法刷新 DNS 缓存：{error}");
        }
    }
}

fn system_directory() -> Option<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    let mut buffer = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if len == 0 || len as usize >= buffer.len() {
        return None;
    }
    Some(PathBuf::from(veyl_tun::windows::from_wide(
        &buffer[..len as usize],
    )))
}

fn is_reparse_point(path: &Path) -> bool {
    let path = crate::win::wide(&path.to_string_lossy());
    let attributes = unsafe { GetFileAttributesW(path.as_ptr()) };
    attributes != INVALID_FILE_ATTRIBUTES && attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

enum Removal {
    Deleted,
    /// 卸载程序自己就是那个文件：Windows 不允许删除运行中的映像，
    /// 登记到重启后的 PendingFileRenameOperations。
    PendingReboot,
}

fn remove_image(target: &Path) -> Result<Removal, String> {
    match std::fs::remove_file(target) {
        Ok(()) => Ok(Removal::Deleted),
        Err(error) => {
            let busy = matches!(error.raw_os_error(), Some(5) | Some(32));
            if !busy {
                return Err(error.to_string());
            }
            if !schedule_delete_at_reboot(target) {
                return Err(format!("{error}；登记重启后删除也失败"));
            }
            Ok(Removal::PendingReboot)
        }
    }
}

/// 登记到重启时删除；失败返回 false，由调用方给出明确错误。
fn schedule_delete_at_reboot(path: &Path) -> bool {
    let path = crate::win::wide(&path.to_string_lossy());
    unsafe { MoveFileExW(path.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) != 0 }
}

// ---------------------------------------------------------------------------
// 权限
// ---------------------------------------------------------------------------

/// 当前进程是否已提权。拿不到令牌一律按未提权处理。
fn running_elevated() -> bool {
    struct Token(HANDLE);

    impl Drop for Token {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let token = Token(token);
    let mut elevation: TOKEN_ELEVATION = unsafe { std::mem::zeroed() };
    let mut size = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            &mut elevation as *mut TOKEN_ELEVATION as *mut std::ffi::c_void,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    };
    ok != 0 && elevation.TokenIsElevated != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 钉住值走同目录临时文件 + rename：读者永远看到完整的一行，升级时覆盖写要能
    /// 换掉旧值，且不能留下 `.tmp`（否则下次安装会先删它，读者可能正好读到半截）。
    ///
    /// 只在 Windows 目标上编译运行（整个 `install.rs` 都是 `cfg(windows)`），
    /// macOS 上跑不到。
    #[test]
    fn write_client_pin_replaces_atomically_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().expect("临时目录");
        let pin = dir.path().join("state").join("client.sha256");
        std::fs::create_dir_all(pin.parent().expect("父目录")).expect("建 state 目录");

        let first = plan::format_client_pin(&"ab".repeat(32)).expect("合法哈希");
        write_client_pin(&pin, first.as_bytes()).expect("首次写入");
        assert_eq!(std::fs::read_to_string(&pin).expect("读回"), first);
        let temp = pin.parent().expect("父目录").join("client.sha256.tmp");
        assert!(!temp.exists(), "临时文件必须被 rename 消费掉");

        let second = plan::format_client_pin(&"cd".repeat(32)).expect("合法哈希");
        write_client_pin(&pin, second.as_bytes()).expect("覆盖写");
        assert_eq!(std::fs::read_to_string(&pin).expect("读回"), second);
        assert!(!temp.exists(), "覆盖写也不该留下临时文件");
    }

    // ── 规则投放 ────────────────────────────────────────────────────────

    use serde_json::json;

    /// staging/flat 用 `create_private_dir` 创建（所有者钉成 Administrators），
    /// 非提权进程做不到；非提权时跳过并说出来，不静默放行。
    fn require_elevated(tag: &str) -> bool {
        if running_elevated() {
            return true;
        }
        eprintln!("跳过 {tag}：需要管理员权限设置目录所有者与 DACL");
        false
    }

    /// 在 `dir` 下生成一个最小规则归档（manifest.json + 条目 + SOURCE.txt）。
    fn write_archive(dir: &Path, items: &[(&str, &str, &[u8])]) -> PathBuf {
        write_archive_with(dir, items, |_| {}, &[])
    }

    /// `mutate` 在写 manifest 前改 JSON（模拟被篡改的 manifest）；
    /// `links` 追加 symlink/hardlink 条目（模拟恶意归档）。
    fn write_archive_with(
        dir: &Path,
        items: &[(&str, &str, &[u8])],
        mutate: impl FnOnce(&mut serde_json::Value),
        links: &[(&str, &str, tar::EntryType)],
    ) -> PathBuf {
        let payload = dir.join("payload");
        std::fs::create_dir_all(&payload).unwrap();
        let mut manifest_items = Vec::new();
        for (id, relative, bytes) in items {
            let path = payload.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            manifest_items.push(json!({
                "id": id,
                "kind": "geosite",
                "file": relative,
                "sha256": sha256_hex(bytes),
                "bytes": bytes.len(),
            }));
        }
        let mut manifest = json!({"schema": 1, "version": "2026-01-01.1", "items": manifest_items});
        mutate(&mut manifest);
        let manifest_path = payload.join("manifest.json");
        std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

        let archive = dir.join("veyl-rules-2026-01-01.1.tar.zst");
        let file = File::create(&archive).unwrap();
        let encoder = zstd::Encoder::new(file, 3).unwrap();
        let mut builder = tar::Builder::new(encoder);
        builder
            .append_path_with_name(&manifest_path, "manifest.json")
            .unwrap();
        for (_, relative, _) in items {
            builder
                .append_path_with_name(payload.join(relative), relative)
                .unwrap();
        }
        for (path, target, kind) in links {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_size(0);
            header.set_mode(0o777);
            builder.append_link(&mut header, path, target).unwrap();
        }
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap();

        let hash = sha256_hex(&std::fs::read(&archive).unwrap());
        std::fs::write(dir.join("SOURCE.txt"), format!("archive_sha256: {hash}\n")).unwrap();
        archive
    }

    /// 端到端：解压 → 逐项校验 → 平铺 `<id>.srs` → 原子替换旧目录 →
    /// 复核数据目录 ACL；成功/失败都不留 staging 与备份。
    #[test]
    fn deploy_rules_replaces_the_rules_directory_with_flat_srs() {
        if !require_elevated("deploy-rules") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let archive = write_archive(
            dir.path(),
            &[
                ("geosite-cn", "geosite/cn.srs", b"geosite"),
                ("geoip-cn", "geoip/cn.srs", b"geoip"),
            ],
        );
        let data = dir.path().join("data");
        crate::win::acl::ensure_data_layout(&data).expect("准备数据目录布局失败");
        std::fs::write(data.join("rules/stale.srs"), b"old").unwrap();

        let count = deploy_rules(&archive, &data).expect("投放规则集失败");
        assert_eq!(count, 2);
        assert_eq!(
            std::fs::read(data.join("rules/geosite-cn.srs")).unwrap(),
            b"geosite"
        );
        assert_eq!(
            std::fs::read(data.join("rules/geoip-cn.srs")).unwrap(),
            b"geoip"
        );
        assert!(!data.join("rules/stale.srs").exists(), "旧规则必须被替换");
        assert!(!data.join("rules/geosite").exists(), "规则必须平铺");
        let leftovers: Vec<String> = std::fs::read_dir(&data)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| {
                !matches!(
                    name.as_str(),
                    "rules" | "runtime" | "tun" | "logs" | "state"
                )
            })
            .collect();
        assert!(leftovers.is_empty(), "staging/备份未清理：{leftovers:?}");
    }

    #[test]
    fn install_rules_refuses_a_tampered_source_hash() {
        let dir = tempfile::tempdir().unwrap();
        let archive = write_archive(dir.path(), &[("geosite-cn", "geosite/cn.srs", b"geosite")]);
        std::fs::write(dir.path().join("SOURCE.txt"), "archive_sha256: 00\n").unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(data.join("rules")).unwrap();
        std::fs::write(data.join("rules/keep.srs"), b"keep").unwrap();

        let error = install_rules(&archive, &data).unwrap_err();
        assert!(error.contains("sha256 不匹配"), "{error}");
        assert_eq!(
            std::fs::read(data.join("rules/keep.srs")).unwrap(),
            b"keep",
            "失败时旧规则必须保持原样"
        );
    }

    #[test]
    fn install_rules_refuses_a_missing_source_txt() {
        let dir = tempfile::tempdir().unwrap();
        let archive = write_archive(dir.path(), &[("geosite-cn", "geosite/cn.srs", b"geosite")]);
        std::fs::remove_file(dir.path().join("SOURCE.txt")).unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();

        let error = install_rules(&archive, &data).unwrap_err();
        assert!(error.contains("SOURCE.txt"), "{error}");
    }

    /// 编译期锚点：非空且是 64 位 hex 时必须与归档一致（挡住归档与
    /// SOURCE.txt 一起被替换）；空/非法值视为 dev 构建没有锚点，跳过。
    #[test]
    fn the_compile_time_anchor_must_match_the_archive() {
        let actual = "ab".repeat(32);
        assert!(verify_anchor("", &actual).is_ok(), "空锚点跳过");
        assert!(
            verify_anchor(&actual.to_uppercase(), &actual).is_ok(),
            "大小写不敏感"
        );
        let wrong = "00".repeat(32);
        let error = verify_anchor(&wrong, &actual).unwrap_err();
        assert!(error.contains("锚点"), "{error}");
        assert!(verify_anchor("not-a-sha256", &actual).is_ok(), "非法值跳过");
        assert!(
            verify_anchor(&"z".repeat(64), &actual).is_ok(),
            "非 hex 不算锚点"
        );
    }

    /// 合成归档的普通 staging（不需要提权；生产 staging 的 ACL 由
    /// `deploy_rules_replaces_the_rules_directory_with_flat_srs` 覆盖）。
    fn staging_dirs(dir: &Path) -> (PathBuf, PathBuf) {
        let extract = dir.join("extract");
        let flat = dir.join("flat");
        std::fs::create_dir_all(&extract).unwrap();
        std::fs::create_dir_all(&flat).unwrap();
        (extract, flat)
    }

    /// manifest 的 id 会直接成为文件名：路径成分一律失败关闭。
    #[test]
    fn build_flat_rules_refuses_unsafe_manifest_ids() {
        let dir = tempfile::tempdir().unwrap();
        let archive = write_archive(dir.path(), &[("../evil", "geosite/cn.srs", b"geosite")]);
        let (extract, flat) = staging_dirs(dir.path());
        extract_rules_archive(&archive, &extract).unwrap();
        let error = build_flat_rules(&extract, &flat).unwrap_err();
        assert!(error.contains("id 不合法"), "{error}");
        assert!(!dir.path().join("evil.srs").exists());
    }

    /// manifest 的 sha256/bytes 被篡改、但归档整包哈希与 SOURCE.txt 一致：
    /// 逐项校验必须失败关闭（依赖的正是这两道独立的校验）。
    #[test]
    fn build_flat_rules_refuses_tampered_manifest_entries() {
        for (field, value, expected) in [
            ("sha256", json!("00".repeat(32)), "sha256 不匹配"),
            ("bytes", json!(999), "大小不匹配"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let archive = write_archive_with(
                dir.path(),
                &[("geosite-cn", "geosite/cn.srs", b"geosite")],
                |manifest| manifest["items"][0][field] = value.clone(),
                &[],
            );
            let (extract, flat) = staging_dirs(dir.path());
            extract_rules_archive(&archive, &extract).unwrap();
            let error = build_flat_rules(&extract, &flat).unwrap_err();
            assert!(error.contains(expected), "{field} 篡改：{error}");
        }
    }

    /// manifest 的 file 必须是 staging 内的相对路径：`..` 一律失败关闭。
    #[test]
    fn build_flat_rules_refuses_manifest_file_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let archive = write_archive_with(
            dir.path(),
            &[("geosite-cn", "geosite/cn.srs", b"geosite")],
            |manifest| manifest["items"][0]["file"] = json!("../escape.srs"),
            &[],
        );
        let (extract, flat) = staging_dirs(dir.path());
        extract_rules_archive(&archive, &extract).unwrap();
        let error = build_flat_rules(&extract, &flat).unwrap_err();
        assert!(error.contains("文件路径不安全"), "{error}");
    }

    /// symlink/hardlink 条目一律拒绝解压。
    #[test]
    fn extract_rules_archive_refuses_link_entries() {
        for (tag, kind) in [
            ("symlink", tar::EntryType::Symlink),
            ("hardlink", tar::EntryType::Link),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let archive = write_archive_with(
                dir.path(),
                &[("geosite-cn", "geosite/cn.srs", b"geosite")],
                |_| {},
                &[("geosite/evil", "cn.srs", kind)],
            );
            let (extract, _) = staging_dirs(dir.path());
            let error = extract_rules_archive(&archive, &extract).unwrap_err();
            assert!(error.contains("不允许的条目类型"), "{tag}：{error}");
        }
    }
}
