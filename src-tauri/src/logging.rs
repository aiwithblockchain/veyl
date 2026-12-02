//! 最小文件日志。
//!
//! ## 脱敏边界（这是刻意的，不是遗漏）
//!
//! 能保证的：
//! - **敏感字段**（`password` / `key` / `secret` / `token` / `credential`…）整值变 `***`；
//! - **自由文本**（`text` / `prompt` / `content` / `message`）**一个字符都不留**，只记长度；
//! - **普通字符串**里形态明显的凭据会被掩掉：`sk-` 前缀令牌、≥16 位的 base64/hex 长串、
//!   URL 里的 `user:pass@`。
//!
//! 做不到的：
//! - 一段**短**的、没有形态特征的密码（比如 12 位的 `hunter2abc12`）如果被塞进
//!   `name` / `url` / `error` 这类普通字符串字段里，**不会被识别**，会原样进日志。
//!
//! 不打算解决：不知道哪一段是密码时，「识别」只能靠猜，猜错就会把正常内容也吃掉。
//! 真正的防线是**调用方把密码放进敏感字段**。写日志时如果需要带用户输入或凭据，
//! 用 `redact_text` 或 `truncate_for_log`，不要直接 `{}` 展开。
//!
//! 只做三件事：把 `log` 宏写进应用数据目录、遵守 `RUST_LOG`、**任何情况下都不 panic**。
//! 参考实现（TweetPilot）在 stderr 写入失败时会 panic，曾导致 SIGABRT；
//! 这里所有 IO 错误一律吞掉——日志失败不能拖垮应用。

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use log::{Level, LevelFilter, Log, Metadata, Record};

/// 文件里只放 INFO 及以上：磁盘要省，留给真正需要事后追溯的事件。
const FILE_LEVEL: LevelFilter = LevelFilter::Info;

/// 测试用：这条级别会不会落进文件。
///
/// 与 `Logger::log` 里的 `level <= self.file_level` 是同一判据——UI 日志命令
/// 要保证自己的 debug 真的能被看见，不能靠另写一份等级表去猜。
#[cfg(test)]
pub(crate) fn file_accepts(level: log::Level) -> bool {
    level <= FILE_LEVEL
}

/// 终端（仅 debug 构建）默认也只放 INFO：不设 `RUST_LOG` 时不刷屏。
/// 需要链路细节时用 `RUST_LOG=debug` 显式打开，文件与终端会一起变详细。
#[cfg(debug_assertions)]
const CONSOLE_LEVEL: LevelFilter = LevelFilter::Info;

/// 单个日志文件的写满阈值。
///
/// 最坏磁盘占用 = `LOG_KEEP_DAYS` × (1 + `MAX_ROTATED_PER_DAY`) × 本值
/// = 7 × 3 × 2 MiB = **42 MiB**。
///
/// 这个上限对**长期不重启**的进程也成立：跨天时会先清理一次过期日志，
/// 所以不会出现「开着几周、每天的轮转文件都堆着」的情况。
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// 每天除当前文件外最多保留的轮转文件数。
pub const MAX_ROTATED_PER_DAY: u32 = 2;

/// debug 专用文件只收我们自己 target 的 DEBUG/TRACE；仅 debug 构建创建。
#[cfg(debug_assertions)]
const DEBUG_FILE_LEVEL: LevelFilter = LevelFilter::Debug;

/// debug 专用文件的单文件上限。与主日志独立轮转。
#[cfg(debug_assertions)]
pub const DEBUG_MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// debug 专用文件每天除当前文件外保留的轮转文件数。
#[cfg(debug_assertions)]
pub const DEBUG_MAX_ROTATED_PER_DAY: u32 = 2;

struct Logger {
    inner: Mutex<Inner>,
    file_level: LevelFilter,
    console_level: LevelFilter,
    /// 第三方 target 的封顶；生产从环境变量读一次，测试直接注入。
    third_party_cap: LevelFilter,
    /// release 构建没有这个字段：零文件、零写入开销。
    #[cfg(debug_assertions)]
    debug: Mutex<Inner>,
}

struct Inner {
    dir: PathBuf,
    prefix: &'static str,
    date: chrono::NaiveDate,
    file: Option<File>,
    written: u64,
    /// 测试里会调小；生产用 `MAX_FILE_BYTES` / `DEBUG_MAX_FILE_BYTES`。
    max_bytes: u64,
    /// 每天保留的轮转文件数。
    keep_rotated: u32,
}

impl Logger {
    /// 测试注入封顶级别，别去读真实环境变量。
    #[cfg(test)]
    fn with_third_party_cap(mut self, cap: LevelFilter) -> Self {
        self.third_party_cap = cap;
        self
    }

    fn write_file(&self, line: &str) {
        // 锁中毒、写入失败、文件被删——全部忽略，绝不 panic。
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        inner.write_line(line);
    }

    #[cfg(debug_assertions)]
    fn write_debug(&self, line: &str) {
        let Ok(mut inner) = self.debug.lock() else {
            return;
        };
        inner.write_line(line);
    }
}

impl Inner {
    fn write_line(&mut self, line: &str) {
        let today = chrono::Local::now().date_naive();
        if self.date != today {
            // 只在跨天时清一次：这样「连续开几周不重启」也不会无限涨，
            // 7 天上限才是真的上限，而不是「每次重启后的上限」。
            cleanup_prefixed(&self.dir, self.prefix, LOG_KEEP_DAYS);
        }
        if self.date != today || self.file.is_none() {
            self.open(today);
        }

        // **写之前判断**：先轮转，别写完再截断。
        if self.written + line.len() as u64 > self.max_bytes {
            self.rotate();
        }

        if let Some(file) = self.file.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() {
                let _ = file.flush();
                self.written += line.len() as u64;
            }
        }
    }

    fn open(&mut self, date: chrono::NaiveDate) {
        self.date = date;
        let path = crate::log_paths::dated_log_path(&self.dir, self.prefix, date);
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok();
        self.written = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    }

    fn rotate(&mut self) {
        // 关掉当前文件，否则 rename 之后还会往旧 inode 里写。
        self.file = None;

        // 丢掉最老的一份，其余依次后移。
        let keep = self.keep_rotated.max(1);
        let _ = std::fs::remove_file(crate::log_paths::rotated_log_path(
            &self.dir,
            self.prefix,
            self.date,
            keep,
        ));
        for index in (1..keep).rev() {
            let from = crate::log_paths::rotated_log_path(&self.dir, self.prefix, self.date, index);
            let to =
                crate::log_paths::rotated_log_path(&self.dir, self.prefix, self.date, index + 1);
            let _ = std::fs::rename(from, to);
        }
        let _ = std::fs::rename(
            crate::log_paths::dated_log_path(&self.dir, self.prefix, self.date),
            crate::log_paths::rotated_log_path(&self.dir, self.prefix, self.date, 1),
        );

        self.open(self.date);
        self.written = 0;
    }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        if metadata.level() <= self.file_level || metadata.level() <= self.console_level {
            return true;
        }
        #[cfg(debug_assertions)]
        {
            debug_file_wants(metadata.level(), metadata.target())
        }
        #[cfg(not(debug_assertions))]
        {
            false
        }
    }

    fn log(&self, record: &Record<'_>) {
        let level = record.level();
        // 第三方依赖的调试默认封顶 INFO；文件和终端同一判据。
        if third_party_suppressed(level, record.target(), self.third_party_cap) {
            return;
        }
        let write_file = level <= self.file_level;
        let write_console = level <= self.console_level;
        #[cfg(debug_assertions)]
        let write_debug = debug_file_wants(level, record.target());
        #[cfg(not(debug_assertions))]
        let write_debug = false;
        if !write_file && !write_console && !write_debug {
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

        #[cfg(debug_assertions)]
        if write_debug {
            self.write_debug(&line);
        }

        // 同一行也写 stderr：`npm run app:dev 2>&1 | tee` 就能直接抓到应用日志。
        // 不用 stdout——它会被程序自己的输出和缓冲干扰。
        // 这条路不写盘，所以 DEBUG 全打也不占空间。
        if write_console {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

/// debug 专用文件只收我们自己 target 的 DEBUG/TRACE。
#[cfg(debug_assertions)]
fn debug_file_wants(level: Level, target: &str) -> bool {
    // LevelFilter 的序：Off < Error < Warn < Info < Debug < Trace；
    // `>= Debug` 才是「Debug 及更详细」，不是 `<=`。
    level.to_level_filter() >= DEBUG_FILE_LEVEL && is_our_target(target)
}

/// 初始化文件日志；返回日志文件路径。
///
/// 已经初始化过（例如测试）或无法创建文件时返回 `None`，调用方无需处理。
pub fn init(data_dir: &Path) -> Option<PathBuf> {
    init_in(&resolve_log_dir(data_dir))
}

/// 直接指定日志目录。测试走这里，避免 `resolve_log_dir` 把测试进程也指到
/// 仓库的 `logs/`——那样跑一次 `cargo test` 就会往应用日志里掺东西，
/// 排查时会把「测试跑出来的日志」当成应用真的做了什么。
fn init_in(log_dir: &Path) -> Option<PathBuf> {
    let level = level_from_env();
    let path = log_path(log_dir);
    let today = chrono::Local::now().date_naive();

    let _ = std::fs::create_dir_all(&log_dir);
    // 按天轮转：只清 `app-*.log`，不碰 runtime-<版本>.log / runtime-events.log。
    cleanup_old_logs(&log_dir, LOG_KEEP_DAYS);

    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();

    static INSTALLED: Mutex<bool> = Mutex::new(false);
    let mut installed = INSTALLED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if *installed {
        return None;
    }

    let inner = Inner {
        dir: log_dir.to_path_buf(),
        prefix: "app",
        date: today,
        written: std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0),
        file,
        max_bytes: MAX_FILE_BYTES,
        keep_rotated: MAX_ROTATED_PER_DAY,
    };

    #[cfg(debug_assertions)]
    let debug = {
        // 只清 debug 自己的文件，主日志与 runtime 日志都不碰。
        cleanup_prefixed(log_dir, "debug", LOG_KEEP_DAYS);
        let debug_path = debug_log_path(log_dir);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&debug_path)
            .ok();
        Mutex::new(Inner {
            dir: log_dir.to_path_buf(),
            prefix: "debug",
            date: today,
            written: std::fs::metadata(&debug_path)
                .map(|meta| meta.len())
                .unwrap_or(0),
            file,
            max_bytes: DEBUG_MAX_FILE_BYTES,
            keep_rotated: DEBUG_MAX_ROTATED_PER_DAY,
        })
    };

    let logger = Logger {
        inner: Mutex::new(inner),
        file_level: level,
        console_level: console_level(),
        third_party_cap: third_party_cap(),
        #[cfg(debug_assertions)]
        debug,
    };
    if log::set_boxed_logger(Box::new(logger)).is_err() {
        return None;
    }

    // debug 构建把上限放到 TRACE：主日志仍按等级过滤，debug 文件只收我们自己
    // target 的 DEBUG/TRACE。否则默认 INFO 下 `log::debug!` 到不了 logger。
    #[cfg(debug_assertions)]
    log::set_max_level(LevelFilter::Trace);
    // 取两路里更宽松的那个，否则 debug 级记录根本到不了 logger。
    #[cfg(not(debug_assertions))]
    log::set_max_level(if level > console_level() {
        level
    } else {
        console_level()
    });
    *installed = true;
    Some(path)
}

/// 需求 `phase-1-requirements.md` §6：按天轮转，最多保留 7 天。
pub const LOG_KEEP_DAYS: i64 = 7;

/// 日志目录。
///
/// **debug 构建写到仓库根的 `logs/`**：开发时它就在编辑器文件树里，
/// 和 `build/logs/dev-*.log` 也在一起。release 才写数据目录——
/// 装好的应用不该往工作目录里拉文件。
pub fn resolve_log_dir(data_dir: &Path) -> PathBuf {
    crate::log_paths::resolve_log_dir(data_dir)
}

/// `<log_dir>/app-YYYY-MM-DD.log`
pub fn log_path(log_dir: &Path) -> PathBuf {
    log_path_for(log_dir, chrono::Local::now().date_naive())
}

pub fn log_path_for(log_dir: &Path, date: chrono::NaiveDate) -> PathBuf {
    crate::log_paths::dated_log_path(log_dir, "app", date)
}

/// 轮转文件路径：`<log_dir>/app-YYYY-MM-DD.<n>.log`
pub fn rotated_path_for(log_dir: &Path, date: chrono::NaiveDate, index: u32) -> PathBuf {
    crate::log_paths::rotated_log_path(log_dir, "app", date, index)
}

/// `<log_dir>/debug-YYYY-MM-DD.log`（仅 debug 构建）
#[cfg(debug_assertions)]
pub fn debug_log_path(log_dir: &Path) -> PathBuf {
    debug_log_path_for(log_dir, chrono::Local::now().date_naive())
}

#[cfg(debug_assertions)]
fn debug_log_path_for(log_dir: &Path, date: chrono::NaiveDate) -> PathBuf {
    crate::log_paths::dated_log_path(log_dir, "debug", date)
}

/// 删除 `app-YYYY-MM-DD.log` 里早于 `keep_days` 的文件；返回删除数量。
/// 文件名解析不出来的一律不动（例如 `runtime-1.14.4.log`）。
pub fn cleanup_old_logs(dir: &Path, keep_days: i64) -> usize {
    cleanup_prefixed(dir, "app", keep_days)
}

fn cleanup_prefixed(dir: &Path, prefix: &str, keep_days: i64) -> usize {
    let keep_days = keep_days.max(1);
    let cutoff = chrono::Local::now().date_naive() - chrono::Duration::days(keep_days - 1);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };

    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(date) = parse_prefixed(&name, prefix) else {
            continue;
        };
        if date < cutoff && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 仅测试使用：cleanup 走通用的 parse_prefixed。
#[cfg(test)]
fn parse_log_date(name: &str) -> Option<chrono::NaiveDate> {
    parse_prefixed(name, "app")
}

fn parse_prefixed(name: &str, prefix: &str) -> Option<chrono::NaiveDate> {
    let stem = name
        .strip_prefix(prefix)?
        .strip_prefix('-')?
        .strip_suffix(".log")?;
    // 轮转文件形如 `app-2026-11-04.1`：日期取最后一个点之前的部分。
    let date = stem.split('.').next().unwrap_or(stem);
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
}

/// 第三方依赖日志的封顶级别环境变量。
///
/// `RUST_LOG=debug` 的本意是看 veyl 自己的链路，不该被 `reqwest::connect`、
/// `rustls::client::hs` 这类依赖的调试刷屏；排查 TLS / 连接问题时可设
/// `VEYL_LOG_THIRD_PARTY=debug` 放开。
const THIRD_PARTY_DEBUG_ENV: &str = "VEYL_LOG_THIRD_PARTY";

/// 属于「我们自己」的 target 前缀：应用是 `veyl_lib::…`，AI 会话库是 `claurst_*`；
/// 排查 AI 链路时这两个前缀的 DEBUG 必须和全局级别一样放出来。
const OUR_TARGET_PREFIXES: [&str; 2] = ["veyl", "claurst"];

fn is_our_target(target: &str) -> bool {
    OUR_TARGET_PREFIXES
        .iter()
        .any(|prefix| target.starts_with(prefix))
}

/// 第三方 target 的封顶级别：默认 INFO；环境变量给了可解析的级别就按它。
fn third_party_cap_from(raw: Option<&str>) -> LevelFilter {
    raw.and_then(parse_level).unwrap_or(LevelFilter::Info)
}

fn third_party_cap() -> LevelFilter {
    // 高频记录每行都读环境变量会加锁并分配；进程起来后再改它本来也不会生效，
    // 所以首次读到的值缓存下来。
    static CAP: std::sync::OnceLock<LevelFilter> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| third_party_cap_from(std::env::var(THIRD_PARTY_DEBUG_ENV).ok().as_deref()))
}

/// 第三方依赖的 TRACE/DEBUG 封顶；`veyl*` / `claurst*` 仍跟全局级别走。
fn third_party_suppressed(level: Level, target: &str, cap: LevelFilter) -> bool {
    !is_our_target(target) && level.to_level_filter() > cap
}

/// 终端那一路的级别。release 构建里没有终端日志。
fn console_level() -> LevelFilter {
    // release 构建恒为 Off，**没有覆盖开关**。
    // 打包后的 GUI 应用 stderr 往往没有归宿，让它有机会被环境变量重新打开
    // 只会制造「日志写到不知道哪里去了」这一类问题。
    #[cfg(not(debug_assertions))]
    {
        LevelFilter::Off
    }
    #[cfg(debug_assertions)]
    {
        match std::env::var("RUST_LOG") {
            Ok(raw) => parse_level(&raw).unwrap_or(CONSOLE_LEVEL),
            Err(_) => CONSOLE_LEVEL,
        }
    }
}

/// 支持 `debug`、`veyl=debug`、`veyl=debug,tauri=info` 三种写法；默认 `info`。
pub fn level_from_env() -> LevelFilter {
    match std::env::var("RUST_LOG") {
        Ok(raw) => parse_level(&raw).unwrap_or(FILE_LEVEL),
        Err(_) => FILE_LEVEL,
    }
}

/// 只装了一个全局 logger，没有按 target 分流的能力：取「作用于本 crate 的
/// 最详细级别」，而不是最后一段。`veyl=debug,tauri=info` 的意图是 veyl 要
/// DEBUG，不能被后面的 `tauri=info` 覆盖；只写了别的 target 时不打开本 crate。
///
/// target 以 `veyl` 开头即命中：lib 名是 `veyl_lib`，模块 target 形如
/// `veyl_lib::tools::issue_wall`。
pub fn parse_level(raw: &str) -> Option<LevelFilter> {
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
    ours.or(global)
}

fn level_from_name(name: &str) -> Option<LevelFilter> {
    match name.to_ascii_lowercase().as_str() {
        "off" => Some(LevelFilter::Off),
        "error" => Some(LevelFilter::Error),
        "warn" | "warning" => Some(LevelFilter::Warn),
        "info" => Some(LevelFilter::Info),
        "debug" => Some(LevelFilter::Debug),
        "trace" => Some(LevelFilter::Trace),
        _ => None,
    }
}

/// 敏感字段：命中就把整个值换成 `***`，不看内容。
///
/// 靠这个函数，**而不是靠写日志的人记得别写**——记不住的。
fn is_secret_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "key",
        "password",
        "passwd",
        "secret",
        "token",
        "credential",
        "authorization",
    ]
    .iter()
    .any(|needle| key.contains(needle))
}

/// 自由文本（用户输入、提示词）：只记长度和开头一点点。
fn is_free_text_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["text", "prompt", "content", "message", "categories"]
        .iter()
        .any(|needle| key == *needle || key.ends_with(&format!("_{needle}")))
}

/// **自由文本不记内容，只记长度。**
///
/// 用户输入、提示词、模型返回的自由文本里可能夹着密码；截断会把 24 字以内的
/// 短密码原样留下，所以这一类**一个字符都不留**。
pub fn redact_text(value: &str) -> String {
    format!("「共 {} 字」", value.chars().count())
}

/// 标识类字符串（名字、id、url、错误信息）：先掩掉像密钥的片段，再截断。
///
/// 名字叫 `truncate_for_log` 而不是 `redact_str`：它**不是**脱敏函数，
/// 只是把长文本压短并顺手处理明显的密钥形态。真正的保证来自
/// `redact_text`（自由文本）与 `is_secret_key`（敏感字段）。
pub fn truncate_for_log(value: &str) -> String {
    let masked = mask_secret_like(value);
    let count = masked.chars().count();
    if count <= 48 {
        return masked;
    }
    let head: String = masked.chars().take(40).collect();
    format!("{head}…（共 {count} 字）")
}

/// 只掩掉「看起来像凭据」的片段，**不截断**。
///
/// 给「要看清内容、又不能让密钥漏出去」的场合用：运行时日志的失败原因
/// 靠它带出来——截断了就看不出为什么起不来了。
pub fn mask_secrets(value: &str) -> String {
    mask_secret_like(value)
}

/// 把「看起来像凭据」的片段换成 `***`：
/// - `scheme://user:pass@host` 里的 userinfo
/// - `sk-` 开头的令牌
/// - 长度 ≥16 且几乎只由 base64/hex 字符组成的一整段（API Key、订阅 token 的典型形态）
fn mask_secret_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut token = String::new();

    let flush = |token: &mut String, out: &mut String| {
        if token.is_empty() {
            return;
        }
        if looks_like_secret(token) {
            out.push_str("***");
        } else {
            out.push_str(token);
        }
        token.clear();
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=' | '-' | '_') {
            token.push(ch);
        } else {
            flush(&mut token, &mut out);
            out.push(ch);
        }
    }
    flush(&mut token, &mut out);

    mask_url_userinfo(&out)
}

fn looks_like_secret(token: &str) -> bool {
    if token.starts_with("sk-") {
        return true;
    }
    if token.len() < 16 {
        return false;
    }
    let has_lower = token.chars().any(|c| c.is_ascii_lowercase());
    let has_upper = token.chars().any(|c| c.is_ascii_uppercase());
    let has_digit = token.chars().any(|c| c.is_ascii_digit());
    // 纯小写单词（比如一句英文）不算凭据；要求混了大小写或数字。
    (has_lower && has_upper) || (has_lower && has_digit) || (has_upper && has_digit)
}

/// `https://user:pass@host/...` → `https://***@host/...`
fn mask_url_userinfo(text: &str) -> String {
    let Some(scheme) = text.find("://") else {
        return text.to_string();
    };
    let after = scheme + 3;
    let rest = &text[after..];
    let end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..end];
    match authority.rfind('@') {
        Some(at) => format!("{}***{}{}", &text[..after], &authority[at..], &rest[end..]),
        None => text.to_string(),
    }
}

/// 递归脱敏。深度上限 6，防止异常结构把日志撑爆。
pub fn redact_json(value: &serde_json::Value) -> serde_json::Value {
    redact_json_at(value, 0)
}

fn redact_json_at(value: &serde_json::Value, depth: usize) -> serde_json::Value {
    use serde_json::Value;
    if depth > 6 {
        return Value::String("…".into());
    }
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                let redacted = if is_secret_key(key) {
                    Value::String("***".into())
                } else if is_free_text_key(key) {
                    match item {
                        // 自由文本：只留长度，一个字符都不留。
                        Value::String(text) => Value::String(redact_text(text)),
                        other => redact_json_at(other, depth + 1),
                    }
                } else {
                    redact_json_at(item, depth + 1)
                };
                out.insert(key.clone(), redacted);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_json_at(item, depth + 1))
                .collect(),
        ),
        Value::String(text) => Value::String(truncate_for_log(text)),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::{Level, LevelFilter, Record};

    fn record(level: Level) -> Record<'static> {
        record_for(level, "veyl::test")
    }

    fn record_for(level: Level, target: &'static str) -> Record<'static> {
        Record::builder()
            .args(format_args!("probe"))
            .level(level)
            .target(target)
            .build()
    }

    fn dated(name: &str) -> chrono::NaiveDate {
        chrono::NaiveDate::parse_from_str(name, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn parses_the_common_rust_log_forms() {
        assert_eq!(parse_level("debug"), Some(LevelFilter::Debug));
        assert_eq!(parse_level("veyl=warn"), Some(LevelFilter::Warn));
        // dev 启动脚本的默认值：veyl 要 DEBUG，不能被后面的 `tauri=info` 覆盖。
        assert_eq!(
            parse_level("veyl=debug,tauri=info"),
            Some(LevelFilter::Debug)
        );
        // lib 名是 veyl_lib，模块 target 以它开头。
        assert_eq!(
            parse_level("veyl_lib=debug,tauri=info"),
            Some(LevelFilter::Debug)
        );
        // 只写别的 target 时不打开本 crate 的日志。
        assert_eq!(parse_level("tauri=debug"), None);
        assert_eq!(parse_level("nonsense"), None);
    }

    #[test]
    fn the_most_verbose_directive_for_our_crate_wins() {
        assert_eq!(
            parse_level("veyl=info,veyl=debug"),
            Some(LevelFilter::Debug)
        );
        // 没有 target 的全局级别是兜底，但仍优先作用于本 crate 的指令。
        assert_eq!(parse_level("trace,veyl=warn"), Some(LevelFilter::Warn));
        assert_eq!(parse_level("trace"), Some(LevelFilter::Trace));
    }

    #[test]
    fn the_log_path_is_daily() {
        let logs = std::env::temp_dir().join("veyl-logs");
        let date = dated("2026-11-02");
        assert_eq!(log_path_for(&logs, date), logs.join("app-2026-11-02.log"));
    }

    #[test]
    fn only_dated_app_logs_are_parsed() {
        assert_eq!(
            parse_log_date("app-2026-11-02.log"),
            Some(dated("2026-11-02"))
        );
        assert_eq!(parse_log_date("runtime-1.14.4.log"), None);
        assert_eq!(parse_log_date("runtime-events.log"), None);
        assert_eq!(parse_log_date("app-nonsense.log"), None);
        assert_eq!(
            parse_log_date("app-2026-11-02.1.log"),
            Some(dated("2026-11-02"))
        );
    }

    #[test]
    fn cleanup_keeps_seven_days_and_leaves_runtime_logs_alone() {
        let dir = std::env::temp_dir().join(format!("veyl-log-{:016x}", rand::random::<u64>()));
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();

        let today = chrono::Local::now().date_naive();
        let mut kept = Vec::new();
        for offset in 0..7 {
            let date = today - chrono::Duration::days(offset);
            let path = log_path_for(&logs, date);
            std::fs::write(&path, "x").unwrap();
            kept.push(path);
        }
        for offset in [7, 30] {
            let date = today - chrono::Duration::days(offset);
            std::fs::write(log_path_for(&logs, date), "x").unwrap();
        }
        std::fs::write(logs.join("runtime-1.14.4.log"), "x").unwrap();
        std::fs::write(logs.join("runtime-events.log"), "x").unwrap();

        assert_eq!(cleanup_old_logs(&logs, LOG_KEEP_DAYS), 2);
        for path in kept {
            assert!(path.exists(), "{} 应保留", path.display());
        }
        assert!(!log_path_for(&logs, today - chrono::Duration::days(7)).exists());
        assert!(logs.join("runtime-1.14.4.log").exists());
        assert!(logs.join("runtime-events.log").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn inner_for(dir: &Path, prefix: &'static str, max_bytes: u64, keep_rotated: u32) -> Inner {
        Inner {
            dir: dir.to_path_buf(),
            prefix,
            date: chrono::Local::now().date_naive(),
            file: None,
            written: 0,
            max_bytes,
            keep_rotated,
        }
    }

    fn test_logger(dir: &Path, file_level: LevelFilter, console: LevelFilter) -> Logger {
        let logs = dir.join("logs");
        Logger {
            inner: Mutex::new(inner_for(&logs, "app", MAX_FILE_BYTES, MAX_ROTATED_PER_DAY)),
            file_level,
            console_level: console,
            third_party_cap: LevelFilter::Info,
            #[cfg(debug_assertions)]
            debug: Mutex::new(inner_for(
                &logs,
                "debug",
                DEBUG_MAX_FILE_BYTES,
                DEBUG_MAX_ROTATED_PER_DAY,
            )),
        }
    }

    #[test]
    fn level_filtering_is_honoured() {
        let dir = std::env::temp_dir();
        let logger = test_logger(&dir, LevelFilter::Warn, LevelFilter::Off);
        assert!(!logger.enabled(record(Level::Info).metadata()));
        assert!(logger.enabled(record(Level::Warn).metadata()));
        assert!(logger.enabled(record(Level::Error).metadata()));
    }

    /// 核心要求：**文件 sparse、终端 verbose**。
    #[test]
    fn debug_goes_to_the_console_but_not_the_file() {
        let dir = std::env::temp_dir().join(format!("veyl-split-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let logger = test_logger(&dir, FILE_LEVEL, LevelFilter::Debug);

        logger.log(&record(Level::Debug));
        let path = log_path(&dir.join("logs"));
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(!content.contains("probe"), "DEBUG 不该进文件：{content:?}");

        logger.log(&record(Level::Info));
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(content.contains("probe"), "INFO 应该进文件");
        assert!(content.contains("INFO"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 第三方依赖的 DEBUG 默认被丢：`RUST_LOG=debug` 不该被 reqwest / rustls 刷屏。
    #[test]
    fn third_party_debug_is_dropped() {
        let dir =
            std::env::temp_dir().join(format!("veyl-third-party-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let logger = test_logger(&dir, LevelFilter::Debug, LevelFilter::Debug)
            .with_third_party_cap(LevelFilter::Info);

        logger.log(&record_for(Level::Debug, "reqwest::connect"));
        logger.log(&record_for(Level::Trace, "rustls::client::hs"));
        let content = std::fs::read_to_string(log_path(&dir.join("logs"))).unwrap_or_default();
        assert!(
            !content.contains("probe"),
            "第三方 DEBUG 不该进文件：{content:?}"
        );

        // 第三方 INFO 仍要保留，不能把整条链路都吞掉。
        logger.log(&record_for(Level::Info, "reqwest::connect"));
        let content = std::fs::read_to_string(log_path(&dir.join("logs"))).unwrap_or_default();
        assert!(content.contains("reqwest::connect"), "{content}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 我们自己的 target（`veyl*`）不受这条封顶限制，DEBUG 照旧按全局级别走。
    #[test]
    fn our_debug_records_are_kept() {
        let dir = std::env::temp_dir().join(format!("veyl-own-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let logger = test_logger(&dir, LevelFilter::Debug, LevelFilter::Off);

        logger.log(&record_for(Level::Debug, "veyl_lib::runtime::manager"));
        logger.log(&record_for(Level::Debug, "claurst_tools::mcp"));
        let content = std::fs::read_to_string(log_path(&dir.join("logs"))).unwrap_or_default();
        assert!(content.contains("veyl_lib::runtime::manager"), "{content}");
        assert!(content.contains("claurst_tools::mcp"), "{content}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// debug 构建：我们自己的 DEBUG 进 debug 文件，第三方 DEBUG 与主日志都不写。
    #[cfg(debug_assertions)]
    #[test]
    fn our_debug_records_go_to_the_debug_file_only() {
        let dir =
            std::env::temp_dir().join(format!("veyl-debug-file-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let logger = test_logger(&dir, FILE_LEVEL, LevelFilter::Off);

        logger.log(&record_for(Level::Debug, "veyl_lib::w5::install"));
        logger.log(&record_for(Level::Debug, "reqwest::connect"));

        let debug_path = debug_log_path(&dir.join("logs"));
        let debug = std::fs::read_to_string(&debug_path).unwrap_or_default();
        assert!(debug.contains("veyl_lib::w5::install"), "{debug}");
        assert!(debug.contains("DEBUG"), "{debug}");
        assert!(
            !debug.contains("reqwest::connect"),
            "第三方 DEBUG 不该进 debug 文件：{debug}"
        );

        let app = std::fs::read_to_string(log_path(&dir.join("logs"))).unwrap_or_default();
        assert!(
            !app.contains("veyl_lib::w5::install"),
            "DEBUG 不该进主日志：{app}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// debug 文件的轮转参数独立于主日志：8 MiB、每天 2 个轮转文件。
    #[cfg(debug_assertions)]
    #[test]
    fn the_debug_file_has_independent_rotation_limits() {
        assert_eq!(DEBUG_MAX_FILE_BYTES, 8 * 1024 * 1024);
        assert_eq!(DEBUG_MAX_ROTATED_PER_DAY, 2);
        assert_ne!(DEBUG_MAX_FILE_BYTES, MAX_FILE_BYTES);
    }

    /// `VEYL_LOG_THIRD_PARTY=debug` 时放行第三方 DEBUG；非法值回落 INFO。
    #[test]
    fn third_party_cap_follows_the_env_override() {
        assert_eq!(third_party_cap_from(None), LevelFilter::Info);
        assert!(third_party_suppressed(
            Level::Debug,
            "reqwest::connect",
            LevelFilter::Info
        ));
        assert!(!third_party_suppressed(
            Level::Info,
            "reqwest::connect",
            LevelFilter::Info
        ));
        assert_eq!(third_party_cap_from(Some("debug")), LevelFilter::Debug);
        assert!(!third_party_suppressed(
            Level::Debug,
            "reqwest::connect",
            LevelFilter::Debug
        ));
        assert_eq!(third_party_cap_from(Some("nonsense")), LevelFilter::Info);
        // 我们自己的 target 不受这条限制。
        assert!(!third_party_suppressed(
            Level::Debug,
            "veyl_lib::runtime",
            LevelFilter::Info
        ));
        assert!(!third_party_suppressed(
            Level::Debug,
            "claurst_tools::mcp",
            LevelFilter::Info
        ));
    }

    /// dev 启动脚本的默认值：`veyl=debug,tauri=info` 时 DEBUG 必须进文件。
    /// 这条把 `parse_level` → `file_level` → `write_file` 串起来验证。
    #[test]
    fn the_dev_default_writes_debug_records_to_the_file() {
        let dir = std::env::temp_dir().join(format!("veyl-dev-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let file_level = parse_level("veyl=debug,tauri=info").expect("dev 默认值应解析出级别");
        let logger = test_logger(&dir, file_level, LevelFilter::Off);

        logger.log(&record(Level::Debug));
        let path = log_path(&dir.join("logs"));
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(content.contains("probe"), "DEBUG 应该进文件：{content:?}");
        assert!(content.contains("DEBUG"));

        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn the_file_rotates_before_it_exceeds_the_cap() {
        let dir = std::env::temp_dir().join(format!("veyl-rot-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(dir.join("logs")).unwrap();

        let logger = test_logger(&dir, FILE_LEVEL, LevelFilter::Off);
        {
            let mut inner = logger.inner.lock().unwrap();
            inner.max_bytes = 200;
        }

        for _ in 0..20 {
            logger.log(&record(Level::Warn));
        }

        let base = log_path(&dir.join("logs"));
        assert!(base.exists(), "当前文件应存在");
        assert!(
            std::fs::metadata(&base).unwrap().len() <= 200,
            "当前文件超过阈值：{}",
            std::fs::metadata(&base).unwrap().len()
        );
        assert!(
            rotated_path_for(&dir.join("logs"), chrono::Local::now().date_naive(), 1).exists(),
            "应该产生 .1 轮转文件"
        );
        assert!(
            !rotated_path_for(
                &dir.join("logs"),
                chrono::Local::now().date_naive(),
                MAX_ROTATED_PER_DAY + 1
            )
            .exists(),
            "轮转文件数不能超过上限"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_file_never_panics() {
        let dir = std::env::temp_dir().join(format!("veyl-fail-{:016x}", rand::random::<u64>()));
        let logger = test_logger(&dir, LevelFilter::Trace, LevelFilter::Off);
        logger.log(&record(Level::Error));
        logger.flush();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_record_reaches_the_file() {
        let dir = std::env::temp_dir().join(format!("veyl-log-{:016x}", rand::random::<u64>()));
        let Some(path) = init_in(&dir.join("logs")) else {
            // 本进程已经装过 logger（并行测试），跳过。
            return;
        };

        log::warn!("日志自测：写入一条记录");
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(content.contains("日志自测"), "日志文件内容：{content:?}");
        assert!(content.contains("WARN"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 日志里绝不能出现密钥、密码、完整用户输入。
    #[test]
    fn secrets_never_reach_the_log() {
        let value = serde_json::json!({
            "api_key": "sk-abcdefghijklmnop",
            "password": "hunter2",
            "nested": { "secret": "topsecret", "name": "东京" },
            "text": "x".repeat(200),
            "port": 8388
        });
        let redacted = redact_json(&value).to_string();
        assert!(!redacted.contains("sk-abcdef"), "API Key 泄漏：{redacted}");
        assert!(!redacted.contains("hunter2"), "密码泄漏：{redacted}");
        assert!(!redacted.contains("topsecret"), "secret 泄漏：{redacted}");
        assert!(
            !redacted.contains(&"x".repeat(50)),
            "长文本没有截断：{redacted}"
        );
        assert!(redacted.contains("8388"), "非敏感字段不该被吃掉");
        assert!(redacted.contains("东京"));
    }

    /// 交叉检查抓到的真问题：12 个字符的密码短于旧的 24 字阈值，会原样进日志。
    /// 现在自由文本**一个字符都不留**，只有长度。
    #[test]
    fn a_short_password_in_free_text_is_never_written() {
        let value = serde_json::json!({ "text": "我的密码是 abc12345xyz" });
        let redacted = redact_json(&value).to_string();
        assert!(
            !redacted.contains("abc12345xyz"),
            "密码进日志了：{redacted}"
        );
        assert!(redacted.contains("共"), "自由文本应只留长度：{redacted}");
    }

    /// 敏感字段无论长短都掩掉。
    #[test]
    fn short_secrets_behind_a_secret_key_are_masked() {
        let value = serde_json::json!({ "password": "abc12345xyz" });
        let redacted = redact_json(&value).to_string();
        assert!(!redacted.contains("abc12345xyz"), "{redacted}");
        assert!(redacted.contains("***"));
    }

    /// 普通字段里夹带的凭据形态也要认出来：URL userinfo、sk- 令牌、长 base64。
    #[test]
    fn secret_shaped_fragments_are_masked_anywhere() {
        for (text, leaked) in [
            ("https://user:hunter2@example.com/sub", "hunter2"),
            ("token sk-abcdefghijklmnopqrst", "sk-abcdefghijklmnopqrst"), // check-secrets:allow 测试假值
            (
                "key AKIAIOSFODNN7EXAMPLE0123456789",
                "AKIAIOSFODNN7EXAMPLE0123456789",
            ),
        ] {
            let out = truncate_for_log(text);
            assert!(!out.contains(leaked), "{text} 泄漏了 {leaked}：{out}");
        }
    }

    /// `Inner.dir` 是**数据目录**，不是 logs 目录——否则 `log_path_for`
    /// 会拼成 `<data>/logs/logs/app-….log`。
    #[test]
    fn the_file_lands_directly_under_logs() {
        let data = std::env::temp_dir().join(format!("veyl-dir-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(data.join("logs")).unwrap();

        let mut inner = Inner {
            dir: data.join("logs"),
            prefix: "app",
            date: chrono::Local::now().date_naive(),
            file: None,
            written: 0,
            max_bytes: MAX_FILE_BYTES,
            keep_rotated: MAX_ROTATED_PER_DAY,
        };
        inner.open(chrono::Local::now().date_naive());

        assert!(log_path(&data.join("logs")).exists(), "应写在日志目录里");
        assert!(!data.join("logs").join("logs").exists(), "不能重复拼 logs");

        let _ = std::fs::remove_dir_all(&data);
    }

    /// 开发构建的日志必须落在**仓库根**的 `logs/`，不是 `src-tauri/logs/`。
    #[cfg(debug_assertions)]
    #[test]
    fn debug_builds_log_into_the_repository_root() {
        let data = std::env::temp_dir().join("veyl-ignored-data");
        let resolved = resolve_log_dir(&data);
        let expected = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("src-tauri 的父目录就是仓库根")
            .join("logs");
        assert_eq!(resolved, expected);
        assert!(
            !resolved.to_string_lossy().contains("src-tauri"),
            "落到了 src-tauri 下：{}",
            resolved.display()
        );
    }
}
