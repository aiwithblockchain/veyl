//! `veyl-service --install` / `--uninstall`：W5 第一批。
//!
//! 只负责服务自身与数据目录：复制二进制、收紧 ACL、注册/删除服务、
//! 清理安装目录与数据目录、尽力删除 Wintun 适配器。应用安装器、提权触发与
//! NSIS 钩子都不在这里（第二、三批）。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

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

const DISPLAY_NAME: &str = "Veyl Privileged Service";
const STOP_TIMEOUT: Duration = Duration::from_secs(20);
const START_TIMEOUT: Duration = Duration::from_secs(30);
const DELETE_TIMEOUT: Duration = Duration::from_secs(15);

pub fn run(args: &[String]) -> i32 {
    let command = match plan::parse_command(args) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("{message}");
            eprintln!("用法：veyl-service --install [--no-start] | --uninstall");
            return plan::EXIT_USAGE;
        }
    };

    if !running_elevated() {
        // 卸载可以由安装器（非提权）直接调用：自己用 UAC 重新拉起并透传退出码。
        return match command {
            Command::Uninstall {
                already_elevated: false,
            } => elevate_self(args),
            Command::Uninstall {
                already_elevated: true,
            } => {
                eprintln!("提权重启后仍没有管理员权限，已中止");
                plan::EXIT_NOT_ELEVATED
            }
            Command::Install { .. } => {
                eprintln!("需要管理员权限：请以管理员身份运行（UAC 提权后重试）");
                plan::EXIT_NOT_ELEVATED
            }
        };
    }

    match command {
        Command::Install { start } => install(start),
        Command::Uninstall { .. } => uninstall(),
    }
}

/// 以管理员身份重新运行自己（带 `--elevated` 防递归），等待并透传退出码。
/// 用户取消 UAC 时返回「未提权」而不是普通失败。
#[cfg(target_os = "windows")]
fn elevate_self(args: &[String]) -> i32 {
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::{GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };

    let exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("读取自身路径失败：{error}");
            return plan::EXIT_FAILED;
        }
    };
    let verb = crate::win::wide("runas");
    let file = crate::win::wide(&exe.to_string_lossy());
    let mut parameters = args.join(" ");
    parameters.push_str(" --elevated");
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
            eprintln!("已取消管理员授权，后台服务未卸载");
        } else {
            eprintln!("无法请求管理员权限（Win32 {code}）");
        }
        return plan::EXIT_NOT_ELEVATED;
    }
    if info.hProcess.is_null() {
        eprintln!("提权进程没有返回句柄");
        return plan::EXIT_FAILED;
    }

    let waited = unsafe { WaitForSingleObject(info.hProcess, 10 * 60 * 1000) };
    let mut exit_code = 0u32;
    let read = unsafe { GetExitCodeProcess(info.hProcess, &mut exit_code) };
    unsafe { CloseHandle(info.hProcess) };
    match waited {
        WAIT_OBJECT_0 if read != 0 => exit_code as i32,
        WAIT_OBJECT_0 => {
            eprintln!("读取提权进程退出码失败（Win32 {}）", unsafe {
                GetLastError()
            });
            plan::EXIT_FAILED
        }
        WAIT_TIMEOUT => {
            eprintln!("等待提权进程超时（10 分钟）");
            plan::EXIT_FAILED
        }
        _ => {
            eprintln!("等待提权进程失败（Win32 {}）", unsafe {
                GetLastError()
            });
            plan::EXIT_FAILED
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn elevate_self(_args: &[String]) -> i32 {
    plan::EXIT_NOT_ELEVATED
}

// ---------------------------------------------------------------------------
// 安装
// ---------------------------------------------------------------------------

fn install(start: bool) -> i32 {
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

    let state = match service_state() {
        Ok(state) => state,
        Err(error) => {
            eprintln!("{error}");
            return plan::EXIT_FAILED;
        }
    };
    println!(
        "[1/5] 服务状态：{}",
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
        print!("[2/5] 停止现有服务 … ");
        if let Err(error) = stop_service() {
            println!("失败：{error}");
            eprintln!("安装中止：旧服务没有停下来，不能替换二进制");
            return plan::EXIT_FAILED;
        }
        println!("已停止");
    } else {
        println!("[2/5] 没有现有服务，跳过停止");
    }

    let target_existed = target.is_file();
    print!("[3/5] 复制 {} → {} … ", source.display(), target.display());
    if let Err(error) = copy_self(&source, &target) {
        println!("失败：{error}");
        return fail_install(target_existed, false, &target, state.running);
    }
    println!("完成");

    print!("[4/5] 收紧数据目录 ACL … ");
    if let Err(error) = crate::win::acl::ensure_data_layout(&data_dir) {
        println!("失败：{error}");
        return fail_install(target_existed, false, &target, state.running);
    }
    println!("完成");

    print!("[5/5] 注册服务 … ");
    let created = match ensure_service(&target) {
        Ok(created) => created,
        Err(error) => {
            println!("失败：{error}");
            return fail_install(target_existed, false, &target, state.running);
        }
    };
    println!("完成");

    // 不带 --no-start 时，安装成功的定义就是「服务在跑」：界面按退出码判成功，
    // 装完仍停着会被当成失败反复重试。原本停着的也在这里启动。
    if !plan::starts_after_install(start, state) {
        println!("已安装但未启动（--no-start）");
        return plan::EXIT_OK;
    }

    print!("      启动服务 … ");
    if let Err(error) = start_service() {
        println!("失败：{error}");
        // 失败回滚仍按「原本是否在运行」：别把原本停着的服务拉起来。
        return fail_install(target_existed, created, &target, state.running);
    }
    println!("运行中");

    println!(
        "完成：服务 {} 已安装并在运行；日志 {}\\service.log",
        crate::defaults::SERVICE_NAME,
        data_dir.join("logs").display()
    );
    plan::EXIT_OK
}

/// 失败回滚：只删除本次创建的东西；原本在运行的服务才恢复运行。
fn fail_install(
    target_existed: bool,
    created_service: bool,
    target: &Path,
    was_running: bool,
) -> i32 {
    let rollback = plan::rollback(target_existed, created_service);

    if rollback.delete_service {
        match delete_service() {
            Ok(()) => eprintln!("回滚：已删除本次注册的服务"),
            Err(error) => eprintln!("回滚：删除服务失败：{error}"),
        }
    }
    if rollback.remove_binary {
        match std::fs::remove_file(target) {
            Ok(()) => eprintln!("回滚：已删除本次复制的二进制"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("回滚：删除二进制失败（{}）：{error}", target.display()),
        }
    }
    // 二进制被回滚删掉时不再拉起：服务指向的文件已经不在，启动只会再报一次错。
    if was_running && target.is_file() {
        match start_service() {
            Ok(()) => eprintln!("回滚：已重新启动原有服务"),
            Err(error) => eprintln!("回滚：原有服务未能重新启动：{error}"),
        }
    }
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
    let ok = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        let _ = std::fs::remove_file(&temp);
        return Err(format!("替换目标文件失败（Win32 {code}）"));
    }
    Ok(())
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn ensure_service(target: &Path) -> Result<bool, String> {
    let scm = open_scm(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    let name = crate::win::wide(crate::defaults::SERVICE_NAME);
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
        match crate::win::scm::query(crate::defaults::SERVICE_NAME) {
            Err(crate::win::scm::ScmError::NotFound(_)) => return Ok(()),
            _ if Instant::now() >= deadline => return Err("服务仍在删除中，稍后重试卸载".into()),
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn wait_for_state(wanted: u32, timeout: Duration, verb: &str) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        match crate::win::scm::query(crate::defaults::SERVICE_NAME) {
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
    match crate::win::scm::query(crate::defaults::SERVICE_NAME) {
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
        .ok_or_else(|| format!("服务 {} 未安装", crate::defaults::SERVICE_NAME))
}

/// 服务不存在时返回 `None`；其余错误照常上抛，不能把权限问题当成「没装」。
fn open_service_optional(scm: SC_HANDLE, access: u32) -> Result<Option<ScHandle>, String> {
    let name = crate::win::wide(crate::defaults::SERVICE_NAME);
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

fn uninstall() -> i32 {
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

    println!("[1/8] 停止并删除服务");
    let state = match service_state() {
        Ok(state) => state,
        Err(error) => {
            eprintln!("{error}");
            return plan::EXIT_FAILED;
        }
    };
    if state.installed {
        if let Err(error) = stop_service() {
            eprintln!("停止服务失败：{error}");
            eprintln!("卸载中止：服务仍在运行，不能删除二进制");
            return plan::EXIT_FAILED;
        }
        if let Err(error) = delete_service() {
            eprintln!("删除服务失败：{error}");
            return plan::EXIT_FAILED;
        }
        println!("      已停止并删除 {}", crate::defaults::SERVICE_NAME);
    } else {
        println!("      服务未安装，跳过");
    }

    // 日志在删除数据目录之前写：之后目录整棵删掉，控制台是唯一的长期记录。
    let log = Arc::new(ServiceLog::open(false));

    // 服务被强杀时 sing-box 可能还活着：按 pid + 镜像核对后收掉，再动适配器。
    println!("[2/8] 清理遗留 sing-box");
    crate::server::Server::new(Arc::clone(&log)).sweep_stale();
    println!("      已按 pid 记录核对并清理");

    println!("[3/8] 检查 Wintun 适配器残留");
    let present = crate::win::wintun::adapter_present(crate::win::wintun::ADAPTER_NAME);
    // 设备删除是异步的：先给它一点时间自己消失，再按标记清 phantom 设备。
    let _ = crate::win::wintun::wait_until_gone(
        crate::win::wintun::ADAPTER_NAME,
        Duration::from_secs(5),
    );
    match crate::win::wintun::remove_adapter() {
        Ok(true) => {
            println!("      已移除残留的 Wintun 适配器");
            log.warn("卸载：已移除残留的 Wintun 适配器");
        }
        Ok(false) if present => {
            println!("      适配器仍存在，但没能从 PnP 列表移除");
            log.warn("卸载：Wintun 适配器仍在，PnP 移除未命中");
            eprintln!("警告：Wintun 适配器可能残留（tun0）");
        }
        Ok(false) => println!("      没有残留"),
        Err(error) => {
            println!("      移除失败：{error}");
            log.error(format!("卸载：Wintun 适配器移除失败，可能残留：{error}"));
            eprintln!("警告：Wintun 适配器可能残留：{error}");
        }
    }

    println!("[4/8] 清理系统代理与 DNS 缓存");
    match crate::win::proxy::reset_loopback_proxy() {
        Ok(crate::win::proxy::LoopbackReset::Cleared) => {
            println!("      已关闭仍指向本机回环的系统代理");
            log.warn("卸载：已清理残留的系统代理");
        }
        Ok(crate::win::proxy::LoopbackReset::NotApplicable) => {
            println!("      没有指向本机回环的系统代理")
        }
        Ok(crate::win::proxy::LoopbackReset::PortStillListening) => {
            println!("      系统代理指向的本机端口仍有进程监听，未改动");
            log.warn("卸载：系统代理指向的本机端口仍被占用，代理设置保留未动");
            eprintln!(
                "警告：系统代理仍指向本机端口，可能有残留；确认该端口不是其它代理后再手工关闭"
            );
        }
        Err(error) => {
            println!("      清理系统代理失败：{error}");
            log.error(format!("卸载：清理系统代理失败：{error}"));
            eprintln!("警告：系统代理可能仍有残留：{error}");
        }
    }
    // 适配器删掉后刷新解析缓存：避免已删网卡的地址在缓存里短暂残留。
    flush_dns_cache(&log);

    println!("[5/8] 删除服务二进制与空安装目录");
    let mut pending_reboot = false;
    if target.exists() {
        match remove_image(&target) {
            Ok(Removal::Deleted) => println!("      已删除 {}", target.display()),
            Ok(Removal::PendingReboot) => {
                pending_reboot = true;
                println!(
                    "      文件正在使用（卸载程序自身），已安排在下次重启时删除：{}",
                    target.display()
                );
            }
            Err(error) => {
                eprintln!("删除 {} 失败：{error}", target.display());
                return plan::EXIT_FAILED;
            }
        }
    }
    if pending_reboot {
        // 重启时的删除操作按登记顺序执行：先删文件，再删空目录。
        schedule_delete_at_reboot(&install_dir);
    }
    match std::fs::remove_dir(&install_dir) {
        Ok(()) => println!("      已删除空目录 {}", install_dir.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => println!(
            "      目录非空（可能残留 runtime 或待重启删除的二进制），保留：{}",
            install_dir.display()
        ),
    }

    println!("[6/8] 删除数据目录（含日志）");
    // 不跟随 reparse point：junction / symlink 会把删除指到别处。
    if is_reparse_point(&data) {
        eprintln!(
            "拒绝删除 reparse point {}：请人工确认后处理",
            data.display()
        );
        return plan::EXIT_FAILED;
    }
    if let Err(error) = std::fs::remove_dir_all(&data) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("删除 {} 失败：{error}", data.display());
            return plan::EXIT_FAILED;
        }
    } else {
        println!("      已删除 {}", data.display());
    }

    println!("[7/8] 卸载完成");
    println!("[8/8] 应用目录与快捷方式由 NSIS 卸载器删除；服务、代理与数据目录已在此清理");
    plan::EXIT_OK
}

fn flush_dns_cache(log: &ServiceLog) {
    use std::os::windows::process::CommandExt;

    // 提权进程里不能依赖 PATH：固定 System32\ipconfig.exe。
    let Some(system_dir) = system_directory() else {
        log.warn("卸载：无法定位系统目录，跳过刷新 DNS 缓存");
        eprintln!("警告：无法定位系统目录，跳过刷新 DNS 缓存");
        return;
    };

    match std::process::Command::new(system_dir.join("ipconfig.exe"))
        .arg("/flushdns")
        .creation_flags(crate::win::CREATE_NO_WINDOW)
        .status()
    {
        Ok(status) if status.success() => println!("      已刷新 DNS 解析缓存"),
        Ok(status) => {
            let code = status.code();
            log.warn(format!("卸载：刷新 DNS 缓存失败（退出码 {code:?}）"));
            eprintln!("警告：刷新 DNS 缓存失败（退出码 {code:?}）");
        }
        Err(error) => {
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
