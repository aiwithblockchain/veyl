//! 应用日志：写数据目录 `logs/`，按天命名、2 MiB 轮转、保留 7 天。
//!
//! 隐私边界（需求 §8 FR-11 / CA-11）：日志只记事件、状态码与耗时，
//! **不写订阅链接、令牌、节点地址或密码**。命令层把节点只看作 tag，
//! 订阅来源只看作主机名；这条约定由调用方遵守，模块本身不做猜测式脱敏。
//!
//! 与主客户端 `logging.rs` 同一套结论：任何 IO 失败都吞掉，日志不能拖垮应用。

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use log::{LevelFilter, Log, Metadata, Record};

/// 需求 §8：按天轮转，最多保留 7 天。
pub const LOG_KEEP_DAYS: i64 = 7;
/// 单文件写满阈值：7 天 × 3 份 × 2 MiB 最坏 42 MiB。
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ROTATED_PER_DAY: u32 = 2;

const FILE_LEVEL: LevelFilter = LevelFilter::Info;

#[cfg(debug_assertions)]
const CONSOLE_LEVEL: LevelFilter = LevelFilter::Info;

/// 应用日志目录：`<data_dir>/logs`。
pub fn log_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

struct Logger {
    inner: Mutex<Inner>,
    file_level: LevelFilter,
    console_level: LevelFilter,
}

struct Inner {
    dir: PathBuf,
    date: chrono::NaiveDate,
    file: Option<File>,
    written: u64,
    max_bytes: u64,
}

impl Logger {
    fn write_file(&self, line: &str) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };

        let today = chrono::Local::now().date_naive();
        if inner.date != today {
            cleanup_old_logs(&inner.dir, LOG_KEEP_DAYS);
        }
        if inner.date != today || inner.file.is_none() {
            inner.open(today);
        }

        if inner.written + line.len() as u64 > inner.max_bytes {
            inner.rotate();
        }

        if let Some(file) = inner.file.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() {
                let _ = file.flush();
                inner.written += line.len() as u64;
            }
        }
    }
}

impl Inner {
    fn open(&mut self, date: chrono::NaiveDate) {
        self.date = date;
        let path = log_path_for(&self.dir, date);
        self.file = OpenOptions::new().create(true).append(true).open(&path).ok();
        self.written = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    }

    fn rotate(&mut self) {
        self.file = None;
        let _ = std::fs::remove_file(rotated_path_for(
            &self.dir,
            self.date,
            MAX_ROTATED_PER_DAY,
        ));
        for index in (1..MAX_ROTATED_PER_DAY).rev() {
            let from = rotated_path_for(&self.dir, self.date, index);
            let to = rotated_path_for(&self.dir, self.date, index + 1);
            let _ = std::fs::rename(from, to);
        }
        let _ = std::fs::rename(
            log_path_for(&self.dir, self.date),
            rotated_path_for(&self.dir, self.date, 1),
        );
        self.open(self.date);
        self.written = 0;
    }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= self.file_level || metadata.level() <= self.console_level
    }

    fn log(&self, record: &Record<'_>) {
        let level = record.level();
        let write_file = level <= self.file_level;
        let write_console = level <= self.console_level;
        if !write_file && !write_console {
            return;
        }

        let line = format!(
            "{} {:<5} {} {}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            level,
            record.target(),
            record.args()
        );

        if write_file {
            self.write_file(&line);
        }

        // debug 构建同时写 stderr：`dev.sh` 的日志里能直接看到。
        if write_console {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

/// 初始化文件日志；返回日志文件路径。
///
/// 已经初始化过（例如测试里多次调用）或无法创建文件时返回 `None`。
pub fn init(data_dir: &Path) -> Option<PathBuf> {
    init_in(&log_dir(data_dir))
}

fn init_in(dir: &Path) -> Option<PathBuf> {
    static INSTALLED: Mutex<bool> = Mutex::new(false);
    // 先判再动文件：第二次调用（测试里多次初始化）不该再建一份空日志。
    if *INSTALLED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) {
        return None;
    }

    let _ = std::fs::create_dir_all(dir);
    cleanup_old_logs(dir, LOG_KEEP_DAYS);
    let path = log_path(dir);

    let file = OpenOptions::new().create(true).append(true).open(&path).ok();

    let inner = Inner {
        dir: dir.to_path_buf(),
        date: chrono::Local::now().date_naive(),
        written: std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0),
        file,
        max_bytes: MAX_FILE_BYTES,
    };
    if log::set_boxed_logger(Box::new(Logger {
        inner: Mutex::new(inner),
        file_level: FILE_LEVEL,
        console_level: console_level(),
    }))
    .is_err()
    {
        return None;
    }

    log::set_max_level(FILE_LEVEL.max(console_level()));
    *INSTALLED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
    Some(path)
}

/// `<log_dir>/app-YYYY-MM-DD.log`
pub fn log_path(dir: &Path) -> PathBuf {
    log_path_for(dir, chrono::Local::now().date_naive())
}

pub fn log_path_for(dir: &Path, date: chrono::NaiveDate) -> PathBuf {
    dir.join(format!("app-{}.log", date.format("%Y-%m-%d")))
}

pub fn rotated_path_for(dir: &Path, date: chrono::NaiveDate, index: u32) -> PathBuf {
    dir.join(format!("app-{}.{index}.log", date.format("%Y-%m-%d")))
}

/// 删除 `app-YYYY-MM-DD.log` 里早于 `keep_days` 的文件；返回删除数量。
/// 解析不出日期的文件名一律不动。
pub fn cleanup_old_logs(dir: &Path, keep_days: i64) -> usize {
    let keep_days = keep_days.max(1);
    let cutoff = chrono::Local::now().date_naive() - chrono::Duration::days(keep_days - 1);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };

    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(date) = parse_log_date(&name) else {
            continue;
        };
        if date < cutoff && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn parse_log_date(name: &str) -> Option<chrono::NaiveDate> {
    let stem = name.strip_prefix("app-")?.strip_suffix(".log")?;
    // 轮转文件形如 `app-2026-11-04.1`：日期取最后一个点之前的部分。
    let date = stem.split('.').next().unwrap_or(stem);
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
}

/// 终端那一路的级别。release 构建没有终端日志。
fn console_level() -> LevelFilter {
    #[cfg(not(debug_assertions))]
    {
        LevelFilter::Off
    }
    #[cfg(debug_assertions)]
    {
        match std::env::var("RUST_LOG") {
            Ok(raw) => level_from_env(&raw),
            Err(_) => CONSOLE_LEVEL,
        }
    }
}

/// 支持 `debug`、`veyl=debug`、`veyl=debug,tauri=info`；默认 `info`。
pub fn level_from_env(raw: &str) -> LevelFilter {
    let mut global: Option<LevelFilter> = None;
    let mut ours: Option<LevelFilter> = None;
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (target, name) = match part.split_once('=') {
            Some((target, name)) => (Some(target.trim()), name.trim()),
            None => (None, part),
        };
        let Some(level) = level_from_name(name) else {
            continue;
        };
        let slot = match target {
            None => &mut global,
            Some(target) if target.starts_with("veyl") => &mut ours,
            Some(_) => continue,
        };
        let current = *slot;
        *slot = Some(current.map_or(level, |current| current.max(level)));
    }
    ours.or(global).unwrap_or(FILE_LEVEL)
}

fn level_from_name(name: &str) -> Option<LevelFilter> {
    match name.to_ascii_lowercase().as_str() {
        "off" => Some(LevelFilter::Off),
        "error" => Some(LevelFilter::Error),
        "warn" => Some(LevelFilter::Warn),
        "info" => Some(LevelFilter::Info),
        "debug" => Some(LevelFilter::Debug),
        "trace" => Some(LevelFilter::Trace),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_names_carry_the_date_and_index() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let dir = Path::new("/tmp/logs");
        assert_eq!(log_path_for(dir, date), PathBuf::from("/tmp/logs/app-2026-11-30.log"));
        assert_eq!(
            rotated_path_for(dir, date, 2),
            PathBuf::from("/tmp/logs/app-2026-11-30.2.log")
        );
    }

    #[test]
    fn cleanup_drops_old_dated_files_and_keeps_others() {
        let dir = tempfile::tempdir().unwrap();
        let today = chrono::Local::now().date_naive();
        let old = today - chrono::Duration::days(LOG_KEEP_DAYS + 1);

        std::fs::write(log_path_for(dir.path(), today), b"x").unwrap();
        std::fs::write(log_path_for(dir.path(), old), b"x").unwrap();
        std::fs::write(dir.path().join("runtime-events.log"), b"x").unwrap();

        let removed = cleanup_old_logs(dir.path(), LOG_KEEP_DAYS);
        assert_eq!(removed, 1);
        assert!(log_path_for(dir.path(), today).exists());
        assert!(!log_path_for(dir.path(), old).exists());
        // 不认识的日志文件不能动。
        assert!(dir.path().join("runtime-events.log").exists());
    }

    #[test]
    fn dates_parse_from_current_and_rotated_names() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 11, 5).unwrap();
        assert_eq!(parse_log_date("app-2026-11-05.log"), Some(date));
        assert_eq!(parse_log_date("app-2026-11-05.2.log"), Some(date));
        assert_eq!(parse_log_date("helper-2026-11-05.log"), None);
        assert_eq!(parse_log_date("app-garbage.log"), None);
    }

    #[test]
    fn env_level_accepts_global_and_target_forms() {
        assert_eq!(level_from_env("debug"), LevelFilter::Debug);
        assert_eq!(level_from_env("veyl=debug"), LevelFilter::Debug);
        assert_eq!(
            level_from_env("veyl=debug,tauri=info"),
            LevelFilter::Debug
        );
        assert_eq!(level_from_env("tauri=debug"), FILE_LEVEL);
        assert_eq!(level_from_env("nonsense"), FILE_LEVEL);
    }
}
