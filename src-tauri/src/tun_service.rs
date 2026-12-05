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

#[cfg(test)]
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
    let mut checked = Vec::with_capacity(candidates.len());
    for candidate in &candidates {
        let exists = candidate.is_file();
        // 路径只进本地日志，不进给界面的错误串（release 里可能有构建机路径）。
        log::debug!("后台服务候选：{} 存在={exists}", candidate.display());
        checked.push(candidate.clone());
        if exists {
            log::debug!("后台服务选中：{}", candidate.display());
            return Ok(candidate.clone());
        }
    }
    let visited = checked
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    log::debug!("找不到 veyl-service.exe；已检查：{visited}");
    Err("找不到随包的 veyl-service.exe；请重新安装 Veyl，或确认安装目录完整".into())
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

/// 随包 sidecar（主程序同目录），不带日志、不碰已安装目录。
fn sidecar_exe() -> Option<PathBuf> {
    let main_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))?;
    service_exe_candidates(&main_dir, None)
        .into_iter()
        .find(|path| path.is_file())
}

/// 已安装的服务二进制是否与随包 sidecar 不同。
///
/// 先比文件大小（不同即 stale，成本一次 metadata）；大小相同再流式比 SHA-256。
/// `sha2` 已是直接依赖。该判断会被 UI 多次按需调用（设置页加载/刷新、安装或
/// 重启后刷新、连接失败引导），所以哈希走 `file_sha256_cached`：按大小 +
/// 修改时间做进程级缓存，文件没变不重复读盘。找不到 sidecar 时按不 stale
/// 处理——真正的缺失由安装流程报 `service_binary_not_found`。
#[cfg(target_os = "windows")]
fn installed_binary_is_stale() -> bool {
    let Some(installed) = installed_service_dir().map(|dir| dir.join("veyl-service.exe")) else {
        return false;
    };
    if !installed.is_file() {
        return false;
    }
    let Some(sidecar) = sidecar_exe() else {
        return false;
    };
    if installed == sidecar {
        return false;
    }
    if let (Ok(installed), Ok(sidecar)) =
        (std::fs::metadata(&installed), std::fs::metadata(&sidecar))
    {
        if installed.len() != sidecar.len() {
            return true;
        }
    }
    match (file_sha256_cached(&installed), file_sha256_cached(&sidecar)) {
        (Ok(installed), Ok(sidecar)) => installed != sidecar,
        _ => false,
    }
}

#[cfg(not(target_os = "windows"))]
fn installed_binary_is_stale() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn file_sha256(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;

    use sha2::{Digest, Sha256};

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_vec())
}

/// 文件 SHA-256（原始摘要字节），进程级缓存。
///
/// 缓存键是「路径 + 大小 + 修改时间」：已安装服务被 `--install` 替换时文件
/// 大小或 mtime 会变，缓存自动失效；随包 sidecar 在 App 进程存活期间不会变，
/// 命中后无需再读盘。`tun_service_status` 会被 UI 多次按需调用（设置页加载/
/// 刷新、安装或重启后刷新、连接失败引导），正是靠这层缓存避免重复哈希两个
/// 约 1.5 MB 的文件。
///
/// 锁中毒或修改时间取不到时照常计算、只是不写缓存；metadata 失败直接返回
/// `Err`，与 `file_sha256` 的 `io::Result` 语义一致。
#[cfg(target_os = "windows")]
fn file_sha256_cached(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;

    struct Entry {
        len: u64,
        modified: SystemTime,
        digest: Vec<u8>,
    }

    /// 本场景只有已安装服务与 sidecar 两个路径，4 条绰绰有余。
    const CACHE_CAPACITY: usize = 4;

    static CACHE: OnceLock<Mutex<Vec<(PathBuf, Entry)>>> = OnceLock::new();

    let metadata = std::fs::metadata(path)?;
    let len = metadata.len();
    // 修改时间取不到时不写缓存：否则键退化为「路径 + 大小」，异常文件系统上
    // 可能误命中。
    let Some(modified) = metadata.modified().ok() else {
        return file_sha256(path);
    };

    let Ok(mut entries) = CACHE.get_or_init(|| Mutex::new(Vec::new())).lock() else {
        return file_sha256(path);
    };
    let hit = entries.iter().find(|(cached, entry)| {
        cached.as_path() == path && entry.len == len && entry.modified == modified
    });
    if let Some((_, entry)) = hit {
        return Ok(entry.digest.clone());
    }
    let digest = file_sha256(path)?;
    entries.retain(|(cached, _)| cached.as_path() != path);
    if entries.len() >= CACHE_CAPACITY {
        entries.remove(0);
    }
    entries.push((
        path.to_path_buf(),
        Entry {
            len,
            modified,
            digest: digest.clone(),
        },
    ));
    Ok(digest)
}

#[cfg(target_os = "windows")]
fn file_sha256_hex(path: &Path) -> std::io::Result<String> {
    file_sha256(path).map(|digest| hex::encode(digest))
}

/// 钉住文本与当前客户端哈希是否构成 stale（纯函数，便于单测）。
///
/// 读取失败（文件缺失 / 权限 / IO）由调用方传 `None`；解析失败、任一侧缺失
/// 都按 stale 处理——与 `client_pin_matches` 的约定一致：**「不确定」不能静默
/// 当成「一致」**，否则服务端持续拒绝客户端时界面永远不提示更新。
fn client_pin_stale(pin_text: Option<&str>, actual: Option<&str>) -> bool {
    let pinned = pin_text.and_then(parse_client_pin);
    !client_pin_matches(pinned.as_deref(), actual)
}

/// 客户端钉住是否过期（`docs/design/platform-runtime/design.md`「Windows TUN」）：
/// `state/client.sha256` 缺失/不可读/格式错，或与当前客户端镜像的 SHA-256 不同。
///
/// 这个命令由非提权 App 调用；`state` 目录对 Users 只读，读取应成功。
#[cfg(target_os = "windows")]
fn client_pin_is_stale() -> bool {
    let pin_text = std::fs::read_to_string(
        veyl_tun::windows::program_data_dir()
            .join("state")
            .join("client.sha256"),
    )
    .ok();
    client_pin_stale(pin_text.as_deref(), current_client_hash())
}

#[cfg(not(target_os = "windows"))]
fn client_pin_is_stale() -> bool {
    false
}

/// 当前客户端镜像的 SHA-256（小写 hex），进程级缓存。
///
/// App 运行期间自身镜像不会变：首次计算成功后复用（约 57 MB，只读一次盘）。
/// 失败（取不到 exe / 哈希出错）**不写缓存**，下次调用重试；由
/// `client_pin_matches` 按 stale 处理，不会把临时失败钉死到进程结束。
#[cfg(target_os = "windows")]
fn current_client_hash() -> Option<&'static str> {
    static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(hash) = CACHE.get() {
        return Some(hash.as_str());
    }
    let hash = current_client_exe().and_then(|path| file_sha256_hex(&path).ok())?;
    let _ = CACHE.set(hash);
    CACHE.get().map(String::as_str)
}

/// 当前客户端镜像：优先进程自身；取不到时退回 sidecar 同目录的 `veyl.exe`。
#[cfg(target_os = "windows")]
fn current_client_exe() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .filter(|path| path.is_file())
        .or_else(|| {
            sidecar_exe().and_then(|sidecar| {
                let client = sidecar.parent()?.join("veyl.exe");
                client.is_file().then_some(client)
            })
        })
}

/// 严格解析钉住文件：只接受单行 `v1 <64 位 hex>`（可带一个结尾换行），
/// 大小写均可、返回小写 hex；缺失前缀 / 长度不符 / 非 hex / 多余行 → `None`。
/// 与服务端 `peer::parse_client_pin`、安装器的 `plan::parse_client_pin` 同一契约。
fn parse_client_pin(text: &str) -> Option<String> {
    let line = text.strip_suffix('\n').unwrap_or(text);
    if line.contains('\n') || line.contains('\r') {
        return None;
    }
    let hash = line.strip_prefix("v1 ")?;
    if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(hash.to_ascii_lowercase())
}

/// 钉住值与实际哈希是否一致；任一侧缺失都按不一致（stale）处理。
fn client_pin_matches(pinned: Option<&str>, actual: Option<&str>) -> bool {
    matches!(
        (pinned, actual),
        (Some(pinned), Some(actual)) if pinned.eq_ignore_ascii_case(actual)
    )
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
        Ok((installed, running)) => {
            // stale = 服务二进制与随包 sidecar 不同，或客户端哈希钉住过期。
            // 两者分开算再 OR：日志要能区分「旧 exe」与「pin 失配」，
            // 后者正是服务端拒绝客户端（哈希不符）时界面必须引导更新的原因。
            let binary_stale = installed_binary_is_stale();
            let pin_stale = client_pin_is_stale();
            let stale = installed && (binary_stale || pin_stale);
            log::debug!(
                "tun_service_status: installed={installed} running={running} stale={stale} \
                 binary_stale={binary_stale} pin_stale={pin_stale}"
            );
            Ok(json!({
                "installed": installed,
                "running": running,
                "stale": stale,
            }))
        }
        Err((code, message)) => Err(json!({ "code": code, "message": message })),
    }
}

#[tauri::command]
pub async fn install_tun_service(app: tauri::AppHandle) -> Result<Value, Value> {
    let hwnd = main_window_handle(&app);
    log::debug!("install_tun_service: 平台={} hwnd={hwnd}", platform());
    let started = std::time::Instant::now();
    // 同步命令跑在主线程：UAC + 安装可能要几十秒，放到阻塞线程里等。
    let result = tauri::async_runtime::spawn_blocking(move || install_impl(hwnd))
        .await
        .map_err(
            |error| json!({ "code": "INTERNAL", "message": format!("安装任务失败：{error}") }),
        )?;
    log::debug!("install_tun_service: 总耗时={:?}", started.elapsed());
    result
}

/// UAC 框挂在 App 主窗口上；拿不到就保持 null，不阻断安装。
#[cfg(target_os = "windows")]
fn main_window_handle(app: &tauri::AppHandle) -> isize {
    use tauri::Manager;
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
    let started = std::time::Instant::now();
    let Some(_guard) = InstallGuard::acquire() else {
        return Err(json!({
            "code": "install_in_progress",
            "message": "后台服务安装正在进行，请稍候",
        }));
    };
    let exe = locate_service_exe()
        .map_err(|message| json!({ "code": "service_binary_not_found", "message": message }))?;
    log::debug!("install_impl: 使用 {}", exe.display());
    let exit_code = match run_elevated_install(&exe, hwnd) {
        Ok(code) => {
            log::debug!("install_impl: 安装进程退出码 {code}");
            code
        }
        Err((code, message)) => {
            log::debug!("install_impl: 拉起安装失败 code={code} message={message}");
            return Err(json!({ "code": code, "message": message }));
        }
    };
    let (installed, running) =
        service_state().map_err(|(code, message)| json!({ "code": code, "message": message }))?;
    log::debug!(
        "install_impl: 完成 installed={installed} running={running} exitCode={exit_code} 耗时={:?}",
        started.elapsed()
    );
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
        let error = unsafe { GetLastError() };
        let (code, message) = shell_error(error);
        log::debug!("run_elevated_install: ShellExecuteEx 失败 Win32={error} code={code}");
        return Err((code, message));
    }
    if info.hProcess.is_null() {
        return Err(("INTERNAL", "安装进程没有返回句柄".into()));
    }
    let process = ProcessHandle(info.hProcess);
    log::debug!("run_elevated_install: 已拉起提权安装进程，等待结束");

    match unsafe { WaitForSingleObject(process.0, INSTALL_TIMEOUT_MS) } {
        WAIT_OBJECT_0 => {}
        WAIT_TIMEOUT => {
            log::debug!("run_elevated_install: 等待超时（10 分钟）");
            return Err(("install_timeout", "等待安装程序结束超时（10 分钟）".into()));
        }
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
    log::debug!("run_elevated_install: 退出码 {exit_code}");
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

    /// 钉住文件解析：单行 `v1 <64 位 hex>`，大写归一为小写，其余一律拒绝。
    #[test]
    fn client_pin_parses_only_a_single_well_formed_line() {
        let hash = "ab".repeat(32);
        assert_eq!(
            parse_client_pin(&format!("v1 {hash}\n")).as_deref(),
            Some(hash.as_str())
        );
        assert_eq!(
            parse_client_pin(&format!("v1 {}\n", hash.to_uppercase())).as_deref(),
            Some(hash.as_str())
        );
        for bad in [
            String::new(),
            hash.clone(),
            format!("v2 {hash}\n"),
            format!("v1{}\n", hash),
            format!("v1  {hash}\n"),
            format!("v1 {}\n", "ab".repeat(31)),
            format!("v1 {}\n", "ab".repeat(33)),
            format!("v1 {}\n", "zz".repeat(32)),
            format!("v1 {hash}\nv1 {hash}\n"),
            format!("v1 {hash}\r\n"),
            format!("v1 {hash} \n"),
        ] {
            assert_eq!(parse_client_pin(&bad), None, "{bad:?} 必须被拒绝");
        }
    }

    /// 缺失钉住值或两侧不同都按 stale 处理；大小写不算差异。
    #[test]
    fn a_missing_or_different_pin_is_stale() {
        let hash = "ab".repeat(32);
        assert!(client_pin_matches(Some(&hash), Some(&hash)));
        assert!(client_pin_matches(Some(&hash), Some(&hash.to_uppercase())));
        assert!(!client_pin_matches(None, Some(&hash)));
        assert!(!client_pin_matches(Some(&hash), None));
        assert!(!client_pin_matches(Some(&hash), Some(&"cd".repeat(32))));
    }

    /// `tun_service_status.stale` 的 pin 半边：只有「合法钉住且与当前客户端
    /// 哈希一致」才不是 stale。`client.sha256` 缺失 / 不可读（调用方传 None）、
    /// 格式错、当前 exe 哈希取不到（actual=None）一律按 stale——「不确定」不能
    /// 静默当成「一致」，否则服务端拒绝客户端时界面永远不会引导更新。
    #[test]
    fn client_pin_staleness_covers_mismatch_and_unreadable_pin() {
        let hash = "ab".repeat(32);
        let pinned = format!("v1 {hash}\n");
        assert!(!client_pin_stale(Some(&pinned), Some(&hash)));
        assert!(!client_pin_stale(Some(&pinned), Some(&hash.to_uppercase())));
        // pin 失配：服务端会拒绝当前客户端，必须 stale。
        assert!(client_pin_stale(Some(&format!("v1 {}\n", "cd".repeat(32))), Some(&hash)));
        // client.sha256 缺失或读取失败：read_to_string 失败 → None。
        assert!(client_pin_stale(None, Some(&hash)));
        // 文件在但格式错（含被截断、多行）。
        assert!(client_pin_stale(Some("garbage"), Some(&hash)));
        assert!(client_pin_stale(Some(&format!("v1 {hash}\nv1 {hash}\n")), Some(&hash)));
        // 当前客户端镜像哈希取不到：无法确认一致，按 stale。
        assert!(client_pin_stale(Some(&pinned), None));
        // 两侧都缺：stale。
        assert!(client_pin_stale(None, None));
    }
}
