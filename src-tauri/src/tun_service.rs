//! 后台（TUN 特权）服务的检查与提权安装。
//!
//! Windows 上服务由 `veyl-service.exe --install` 自己装卸（W5 第一批）；
//! 这里只负责：查状态、定位随包二进制、用 UAC 拉起安装进程并收集退出码。
//! macOS 的 TUN 后台组件走 SMAppService，不经过这套命令——界面只用它做
//! Windows 分支，所以 macOS 返回固定值，避免把两套生命周期混在一起。

// 安装相关逻辑只在 Windows 运行；macOS 上保留纯函数供单测。
#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// 给界面分平台用。
pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "other"
    }
}

/// 查找顺序：主程序同目录（打包形态）→ 开发构建的 `target/debug|release`
/// （仅 debug 构建）→ 已安装目录 `%ProgramFiles%\Veyl`。只在真实存在里挑。
fn service_exe_candidates(main_dir: &Path, installed_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates = vec![
        main_dir.join("veyl-service.exe"),
        // 打包工具若保留了目标三元组后缀，也认这个名字。
        main_dir.join("veyl-service-x86_64-pc-windows-msvc.exe"),
    ];
    // release 二进制不引用构建机路径：开发候选只编进 debug。
    #[cfg(debug_assertions)]
    {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        candidates.push(
            manifest
                .join("target")
                .join("debug")
                .join("veyl-service.exe"),
        );
        candidates.push(
            manifest
                .join("target")
                .join("release")
                .join("veyl-service.exe"),
        );
    }
    if let Some(dir) = installed_dir {
        candidates.push(dir.join("veyl-service.exe"));
    }
    // 开发形态下主程序就在 target/debug，去重后顺序仍是「主程序同目录优先」。
    let mut unique: Vec<PathBuf> = Vec::with_capacity(candidates.len());
    for candidate in candidates.drain(..) {
        if !unique.contains(&candidate) {
            unique.push(candidate);
        }
    }
    unique
}

fn pick_existing(candidates: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    candidates.iter().find(|path| exists(path)).cloned()
}

fn locate_service_exe() -> Result<PathBuf, String> {
    let main_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .ok_or_else(|| "无法定位主程序目录".to_string())?;
    let installed = installed_service_dir();
    let candidates = service_exe_candidates(&main_dir, installed.as_deref());
    // 路径只进本地日志，不进给界面的错误串（release 里可能有构建机路径）。
    log::debug!("后台服务二进制候选：{candidates:?}");
    pick_existing(&candidates, |path| path.is_file())
        .ok_or_else(|| "找不到随包的 veyl-service.exe；请重新安装 Veyl，或确认安装目录完整".into())
}

#[cfg(target_os = "windows")]
fn installed_service_dir() -> Option<PathBuf> {
    use windows_sys::core::PWSTR;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath};

    let mut raw: PWSTR = std::ptr::null_mut();
    let hr =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, std::ptr::null_mut(), &mut raw) };
    if hr < 0 || raw.is_null() {
        return None;
    }
    let mut len = 0usize;
    while unsafe { *raw.add(len) } != 0 {
        len += 1;
        if len > 32 * 1024 {
            break;
        }
    }
    let text = veyl_tun::windows::from_wide(unsafe { std::slice::from_raw_parts(raw, len) });
    unsafe { CoTaskMemFree(raw as *const std::ffi::c_void) };
    Some(PathBuf::from(text).join("Veyl"))
}

#[cfg(not(target_os = "windows"))]
fn installed_service_dir() -> Option<PathBuf> {
    None
}

/// UAC 取消是单独一种结果，不能混进普通失败。
fn shell_error(code: u32) -> (&'static str, String) {
    if code == 1223 {
        // ERROR_CANCELLED
        ("cancelled", "已取消管理员授权，后台服务未安装".into())
    } else {
        (
            "install_failed",
            format!("启动安装程序失败（Win32 {code}）"),
        )
    }
}

#[tauri::command]
pub fn os_platform() -> &'static str {
    platform()
}

#[tauri::command]
pub fn tun_service_status() -> Result<Value, Value> {
    match service_state() {
        Ok((installed, running)) => Ok(json!({
            "installed": installed,
            "running": running,
        })),
        Err((code, message)) => Err(json!({ "code": code, "message": message })),
    }
}

#[tauri::command]
pub async fn install_tun_service(app: tauri::AppHandle) -> Result<Value, Value> {
    let hwnd = main_window_handle(&app);
    // 同步命令跑在主线程：UAC + 安装可能要几十秒，放到阻塞线程里等。
    tauri::async_runtime::spawn_blocking(move || install_impl(hwnd))
        .await
        .map_err(
            |error| json!({ "code": "INTERNAL", "message": format!("安装任务失败：{error}") }),
        )?
}

/// UAC 框挂在 App 主窗口上；拿不到就保持 null，不阻断安装。
#[cfg(target_os = "windows")]
fn main_window_handle(app: &tauri::AppHandle) -> isize {
    app.get_webview_window("main")
        .and_then(|window| window.hwnd().ok())
        .map(|hwnd| hwnd.0 as isize)
        .unwrap_or(0)
}

#[cfg(not(target_os = "windows"))]
fn main_window_handle(_app: &tauri::AppHandle) -> isize {
    0
}

/// 同时只允许一个安装进程：连点会让两个 `--install` 互相踩。
#[cfg(target_os = "windows")]
static INSTALL_IN_FLIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "windows")]
struct InstallGuard;

#[cfg(target_os = "windows")]
impl InstallGuard {
    fn acquire() -> Option<Self> {
        use std::sync::atomic::Ordering;
        INSTALL_IN_FLIGHT
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self)
    }
}

#[cfg(target_os = "windows")]
impl Drop for InstallGuard {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        INSTALL_IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

#[cfg(target_os = "windows")]
fn install_impl(hwnd: isize) -> Result<Value, Value> {
    let Some(_guard) = InstallGuard::acquire() else {
        return Err(json!({
            "code": "install_in_progress",
            "message": "后台服务安装正在进行，请稍候",
        }));
    };
    let exe = locate_service_exe()
        .map_err(|message| json!({ "code": "service_binary_not_found", "message": message }))?;
    let exit_code = run_elevated_install(&exe, hwnd)
        .map_err(|(code, message)| json!({ "code": code, "message": message }))?;
    let (installed, running) =
        service_state().map_err(|(code, message)| json!({ "code": code, "message": message }))?;
    Ok(json!({
        "ok": exit_code == 0,
        "installed": installed,
        "running": running,
        "exitCode": exit_code,
    }))
}

#[cfg(not(target_os = "windows"))]
fn install_impl(_hwnd: isize) -> Result<Value, Value> {
    Err(json!({
        "code": "unsupported",
        "message": "后台服务安装只在 Windows 上可用",
    }))
}

#[cfg(target_os = "windows")]
fn service_state() -> Result<(bool, bool), (&'static str, String)> {
    use windows_sys::Win32::System::Services::SERVICE_RUNNING;

    match veyl_tun::windows::scm::query(veyl_tun::defaults::SERVICE_NAME) {
        Ok(query) => Ok((true, query.state == SERVICE_RUNNING)),
        Err(veyl_tun::windows::scm::ScmError::NotFound(_)) => Ok((false, false)),
        Err(error) => Err(("INTERNAL", format!("查询后台服务状态失败：{error}"))),
    }
}

/// macOS / 其它平台不走这套安装流程。界面只在 Windows 分支读这两个字段。
#[cfg(not(target_os = "windows"))]
fn service_state() -> Result<(bool, bool), (&'static str, String)> {
    Ok((true, true))
}

#[cfg(target_os = "windows")]
fn run_elevated_install(exe: &Path, hwnd: isize) -> Result<u32, (&'static str, String)> {
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::{GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };

    // 10 分钟够 UAC + 安装 + 服务启动；超时就当失败，不无限等。
    const INSTALL_TIMEOUT_MS: u32 = 10 * 60 * 1000;
    // SW_SHOWNORMAL
    const SW_SHOWNORMAL: i32 = 1;

    let verb = veyl_tun::windows::wide("runas");
    let file = veyl_tun::windows::wide(&exe.to_string_lossy());
    let params = veyl_tun::windows::wide("--install");

    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.hwnd = hwnd as *mut std::ffi::c_void;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.nShow = SW_SHOWNORMAL;

    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok == 0 {
        return Err(shell_error(unsafe { GetLastError() }));
    }
    if info.hProcess.is_null() {
        return Err(("INTERNAL", "安装进程没有返回句柄".into()));
    }
    let process = ProcessHandle(info.hProcess);

    match unsafe { WaitForSingleObject(process.0, INSTALL_TIMEOUT_MS) } {
        WAIT_OBJECT_0 => {}
        WAIT_TIMEOUT => return Err(("install_timeout", "等待安装程序结束超时（10 分钟）".into())),
        _ => {
            return Err((
                "INTERNAL",
                format!("等待安装程序失败（Win32 {}）", unsafe {
                    GetLastError()
                }),
            ))
        }
    }

    let mut exit_code = 0u32;
    let ok = unsafe { GetExitCodeProcess(process.0, &mut exit_code) };
    if ok == 0 {
        return Err((
            "INTERNAL",
            format!("读取安装程序退出码失败（Win32 {}）", unsafe {
                GetLastError()
            }),
        ));
    }
    Ok(exit_code)
}

#[cfg(target_os = "windows")]
struct ProcessHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
impl Drop for ProcessHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(main_dir: &Path, installed: Option<&Path>) -> Vec<PathBuf> {
        service_exe_candidates(main_dir, installed)
    }

    #[test]
    fn the_program_directory_is_tried_first() {
        let main = Path::new("/Applications/Veyl.app/Contents/MacOS");
        let installed = Path::new("/Program Files/Veyl");
        let candidates = fake(main, Some(installed));
        assert_eq!(candidates.first().unwrap(), &main.join("veyl-service.exe"));
        assert!(candidates.contains(&installed.join("veyl-service.exe")));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn debug_builds_fall_back_to_target_directories() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let main = manifest.join("target").join("debug");
        let candidates = fake(&main, None);
        assert!(candidates.contains(&manifest.join("target/debug/veyl-service.exe")));
        assert!(candidates.contains(&manifest.join("target/release/veyl-service.exe")));
        // 主程序同目录与 target/debug 是同一个路径，只保留一次。
        assert_eq!(
            candidates
                .iter()
                .filter(|path| *path == &main.join("veyl-service.exe"))
                .count(),
            1
        );
    }

    #[test]
    fn an_installed_binary_is_found_when_the_app_does_not_carry_one() {
        let candidates = fake(
            Path::new("/missing/app"),
            Some(Path::new("/Program Files/Veyl")),
        );
        let picked = pick_existing(&candidates, |path| {
            path.ends_with("Program Files/Veyl/veyl-service.exe")
        });
        assert_eq!(
            picked,
            Some(PathBuf::from("/Program Files/Veyl/veyl-service.exe"))
        );
    }

    #[test]
    fn no_existing_binary_is_reported_instead_of_guessed() {
        let candidates = fake(Path::new("/missing/one"), Some(Path::new("/missing/two")));
        assert_eq!(pick_existing(&candidates, |_| false), None);
    }

    #[test]
    fn uac_cancel_is_its_own_kind() {
        assert_eq!(shell_error(1223).0, "cancelled");
        assert_eq!(shell_error(5).0, "install_failed");
        assert_ne!(shell_error(1223).0, shell_error(5).0);
    }

    #[test]
    fn platform_is_one_of_the_three_known_values() {
        assert!(["macos", "windows", "other"].contains(&platform()));
    }
}
