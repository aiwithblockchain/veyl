//! 设置页后端：开机自启、日志读取、关于信息（技术设计 §3.4）。
//!
//! 日志有两个来源：
//! - 应用日志：`<data_dir>/logs/app-YYYY-MM-DD.log`（本进程写，见 `logging`）；
//! - 助手与内核：`~/.veyl-cli/helper-logs/{helper,sing-box}.log`（helper 写）。
//!
//! 前端只拿到 `(source, name)`，不拿到绝对路径；读取前按白名单校验文件名，
//! 避免一条命令就能读任意文件。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// 日志来源。`app` 与 `helper`/`singbox` 的目录不同。
pub const SOURCE_APP: &str = "app";
pub const SOURCE_HELPER: &str = "helper";
pub const SOURCE_SINGBOX: &str = "singbox";

/// 一次最多返回多少行、多少字节：日志页是排障视图，不是全量导出。
const MAX_TAIL_LINES: usize = 500;
const TAIL_BYTES: u64 = 256 * 1024;

#[derive(Debug, Serialize)]
pub struct SettingsInfo {
    pub version: String,
    pub identifier: String,
    pub autostart: bool,
    /// 启动时自动连接当前配置（FR-9），默认关。
    pub auto_connect: bool,
    /// 特权助手状态：`enabled` / `requires_approval` / `not_registered` / …
    pub helper_status: &'static str,
    pub data_dir: String,
    pub app_logs_dir: String,
    pub helper_logs_dir: String,
}

#[derive(Debug, Serialize)]
pub struct LogFile {
    pub source: String,
    pub name: String,
    pub size: u64,
    /// 修改时间（毫秒时间戳）；读不到时为 0。
    pub modified: i64,
}

fn home_dir(app: &AppHandle) -> AppResult<PathBuf> {
    app.path()
        .home_dir()
        .map_err(|error| AppError::internal(format!("找不到用户主目录：{error}")))
}

fn helper_logs_dir(app: &AppHandle) -> AppResult<PathBuf> {
    Ok(home_dir(app)?
        .join(crate::tun_identity::DATA_DIR_NAME)
        .join("helper-logs"))
}

fn logs_dir_of(app: &AppHandle, state: &AppState, source: &str) -> AppResult<PathBuf> {
    match source {
        SOURCE_APP => Ok(crate::logging::log_dir(&state.data_dir)),
        SOURCE_HELPER | SOURCE_SINGBOX => helper_logs_dir(app),
        other => Err(AppError::invalid(format!("未知的日志来源：{other}"))),
    }
}

/// 日志页只认这三种来源，且只认单层文件名。
fn safe_log_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.contains('/')
        && !name.contains('\\')
        && name != "."
        && name != ".."
}

/// 该来源下允许读的文件名前缀。
fn source_accepts(source: &str, name: &str) -> bool {
    match source {
        SOURCE_APP => name.starts_with("app-") && name.ends_with(".log"),
        SOURCE_HELPER => name.starts_with("helper.log"),
        SOURCE_SINGBOX => name == "sing-box.log" || name.starts_with("sing-box.log."),
        _ => false,
    }
}

fn timestamp_millis(time: std::io::Result<std::time::SystemTime>) -> i64 {
    time.ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn list_dir(dir: &Path, source: &str) -> Vec<LogFile> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<LogFile> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !source_accepts(source, &name) {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() {
                return None;
            }
            Some(LogFile {
                source: source.to_string(),
                size: metadata.len(),
                modified: timestamp_millis(metadata.modified()),
                name,
            })
        })
        .collect();
    files.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.name.cmp(&a.name)));
    files
}

/// 读文件尾部：最多 `max_lines` 行、最多 `TAIL_BYTES` 字节。
fn read_tail(path: &Path, max_lines: usize) -> std::io::Result<Vec<String>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    if start > 0 {
        file.seek(SeekFrom::Start(start))?;
    }
    let mut buffer = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut buffer)?;

    let text = String::from_utf8_lossy(&buffer);
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    // 从中间开始读时第一行可能被截断，丢掉。
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let skip = lines.len().saturating_sub(max_lines);
    Ok(lines.split_off(skip))
}

// ---------------------------------------------------------------------------
// 命令
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub fn settings_get(app: AppHandle, state: State<'_, AppState>) -> AppResult<SettingsInfo> {
    let autostart = crate::autostart::is_enabled(&app);
    Ok(SettingsInfo {
        version: app.package_info().version.to_string(),
        identifier: app.config().identifier.clone(),
        autostart,
        auto_connect: state.settings.auto_connect(),
        helper_status: state.inner().connection.helper_status().as_str(),
        data_dir: state.data_dir.to_string_lossy().into_owned(),
        app_logs_dir: crate::logging::log_dir(&state.data_dir)
            .to_string_lossy()
            .into_owned(),
        helper_logs_dir: helper_logs_dir(&app)?.to_string_lossy().into_owned(),
    })
}

#[tauri::command(async)]
pub fn settings_set_autostart(app: AppHandle, enabled: bool) -> AppResult<()> {
    crate::autostart::set_enabled(&app, enabled).map_err(|message| {
        AppError::new("AUTOSTART_FAILED", format!("没能修改开机自启：{message}"))
            .with_hint("到「系统设置 › 通用 › 登录项与扩展」里手动调整。")
    })?;
    log::info!("开机自启 -> {enabled}");
    Ok(())
}

/// 把用户送到能允许 helper 的「登录项与扩展」。
#[tauri::command(async)]
pub fn settings_open_login_items() {
    veyl_tun::privilege::open_login_items();
}

/// 启动时是否自动连接当前配置（FR-9）。
#[tauri::command(async)]
pub fn settings_set_auto_connect(state: State<'_, AppState>, enabled: bool) -> AppResult<()> {
    state.settings.set_auto_connect(enabled)?;
    log::info!("启动时自动连接 -> {enabled}");
    Ok(())
}

#[tauri::command(async)]
pub fn logs_list(app: AppHandle, state: State<'_, AppState>) -> AppResult<Vec<LogFile>> {
    let mut files = list_dir(
        &crate::logging::log_dir(&state.data_dir),
        SOURCE_APP,
    );
    let helper_dir = helper_logs_dir(&app)?;
    files.extend(list_dir(&helper_dir, SOURCE_HELPER));
    files.extend(list_dir(&helper_dir, SOURCE_SINGBOX));
    Ok(files)
}

#[tauri::command(async)]
pub fn logs_tail(
    app: AppHandle,
    state: State<'_, AppState>,
    source: String,
    name: String,
    lines: Option<usize>,
) -> AppResult<Vec<String>> {
    if !safe_log_name(&name) || !source_accepts(&source, &name) {
        return Err(AppError::invalid("这个日志文件不在可读范围内"));
    }
    let dir = logs_dir_of(&app, &state, &source)?;
    let path = dir.join(&name);
    let max_lines = lines.unwrap_or(MAX_TAIL_LINES).min(MAX_TAIL_LINES);
    read_tail(&path, max_lines).map_err(|error| {
        AppError::internal(format!("读日志失败：{error}")).with_hint("刷新日志列表再试。")
    })
}

/// 在系统文件管理器里打开日志目录。
#[tauri::command(async)]
pub fn logs_open_folder(app: AppHandle, state: State<'_, AppState>, source: String) -> AppResult<()> {
    let dir = logs_dir_of(&app, &state, &source)?;
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(&dir);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("explorer");
        command.arg(&dir);
        command
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut command = {
        let _ = dir;
        return Err(AppError::new("UNSUPPORTED", "这个平台还打不开日志目录"));
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| AppError::internal(format!("打不开日志目录：{error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_names_are_accepted() {
        assert!(safe_log_name("app-2026-11-30.log"));
        assert!(safe_log_name("helper.log"));
        assert!(!safe_log_name("../secrets.enc"));
        assert!(!safe_log_name("a/b.log"));
        assert!(!safe_log_name(".."));
        assert!(!safe_log_name(""));
    }

    #[test]
    fn each_source_only_reads_its_own_files() {
        assert!(source_accepts(SOURCE_APP, "app-2026-11-30.log"));
        assert!(!source_accepts(SOURCE_APP, "helper.log"));
        assert!(source_accepts(SOURCE_HELPER, "helper.log"));
        assert!(source_accepts(SOURCE_HELPER, "helper.log.1"));
        assert!(!source_accepts(SOURCE_HELPER, "sing-box.log"));
        assert!(source_accepts(SOURCE_SINGBOX, "sing-box.log"));
        // 轮转出来的那份也要能看到（helper 保留 1 份）。
        assert!(source_accepts(SOURCE_SINGBOX, "sing-box.log.1"));
        assert!(!source_accepts(SOURCE_SINGBOX, "helper.log"));
        assert!(!source_accepts("unknown", "app-2026-11-30.log"));
    }

    #[test]
    fn tail_returns_the_last_lines_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app-2026-11-30.log");
        let body: Vec<String> = (0..50).map(|index| format!("line {index}")).collect();
        std::fs::write(&path, body.join("\n")).unwrap();

        let lines = read_tail(&path, 10).unwrap();
        assert_eq!(lines.len(), 10);
        assert_eq!(lines.first().unwrap(), "line 40");
        assert_eq!(lines.last().unwrap(), "line 49");
    }

    #[test]
    fn listing_sorts_newest_first_and_skips_unknown_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app-2026-11-29.log"), b"a").unwrap();
        std::fs::write(dir.path().join("app-2026-11-30.log"), b"b").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"c").unwrap();

        let files = list_dir(dir.path(), SOURCE_APP);
        let names: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, vec!["app-2026-11-30.log", "app-2026-11-29.log"]);
    }
}
