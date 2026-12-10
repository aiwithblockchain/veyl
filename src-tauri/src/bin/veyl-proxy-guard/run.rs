use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::guard::{check_once, GuardBackend, GuardStep};
use crate::lease::{FileLock, LeasePaths};
use crate::macos_wire;

/// 连续多少次「没有租约」后退出。登录时被 `RunAtLoad` 拉起、
/// 而用户根本没连代理的情况下，别白白常驻。
const IDLE_CHECKS: u32 = 3;

const RECHECK_INTERVAL: Duration = Duration::from_secs(1);

/// 看门狗日志超过这个大小就只保留末尾。
const LOG_MAX_BYTES: u64 = 1024 * 1024;
/// 收缩时保留的末尾字节数。看门狗每次运行只写几行，256 KiB 够回溯很多次。
const LOG_KEEP_BYTES: u64 = 256 * 1024;
/// 单行写入上限。超过就截断并加标记，保证任何一行都顶不破文件上限。
const LOG_LINE_MAX_BYTES: usize = 8 * 1024;
/// 给截断标记预留的字节数。
const LOG_TRUNC_MARKER_RESERVE: usize = 64;

struct MacBackend;

impl GuardBackend for MacBackend {
    fn current(&self) -> Result<Option<String>, String> {
        macos_wire::current()
    }

    fn endpoint_in_use(&self, endpoint: &str) -> Result<bool, String> {
        Ok(macos_wire::active_endpoints()?
            .iter()
            .any(|value| value == endpoint))
    }

    fn restore(&self, payload: &serde_json::Value) -> Result<(), String> {
        // 看门狗是 launchd 拉起的无 GUI 后台进程：绝不能弹管理员授权框。
        // 标准账户下这里只可能失败，留给下次打开 Veyl 的启动恢复去弹窗。
        macos_wire::restore(payload, macos_wire::Prompt::Never).inspect_err(|error| {
            log::warn!("看门狗还原系统代理失败（后台进程不会弹管理员授权）：{error}");
        })
    }

    fn original_endpoint(&self, payload: &serde_json::Value) -> Option<String> {
        macos_wire::original_endpoint(payload)
    }
}

/// 看门狗自己的日志。
///
/// launchd 不再为重定向 stdout/stderr 收日志（包内 plist 不能写死用户家目录），
/// 所以由进程自己 append 到 `<data_dir>/logs/proxy-guard.log`。
///
/// 文件有 1 MiB 上限：超过就只保留末尾 256 KiB（从中间切进来的半行丢掉）。
/// 选「截断保留末尾」而不是改名为 `.1`：
/// - 看门狗一次只写几行，256 KiB 已经能回溯很多次运行，没必要再留一份完整旧文件；
/// - 单文件上限就是磁盘上限，不用同时考虑 `.1` 的旧文件已经异常巨大的情况；
/// - 进程内收缩时可以直接丢掉旧句柄、重开同一个路径，没有 rename 后旧句柄
///   继续写向 `.1` 的时序问题。
struct FileLogger {
    path: PathBuf,
    state: Mutex<Option<LogFile>>,
}

struct LogFile {
    file: File,
    written: u64,
}

impl FileLogger {
    fn open(data_dir: &Path) -> Self {
        let path = log_file_path(data_dir);
        Self {
            state: Mutex::new(open_log_file(&path)),
            path,
        }
    }

    fn write_line(&self, line: &str) {
        let line = clamp_line(line);
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let over_limit = guard
            .as_ref()
            .map(|entry| entry.written.saturating_add(line.len() as u64) > LOG_MAX_BYTES)
            .unwrap_or(false);
        if over_limit {
            // 跨阈值时**无条件**收缩：当前文件可能还没到上限（例如 900 KiB），
            // 但加上这一行就会超；只按「文件是否已经超限」判断会放过这种瞬态。
            *guard = None;
            let _ = shrink_to_tail(&self.path);
            // 收缩后重开时把本行也算进去：收缩若失败（磁盘满/权限），文件可能
            // 没超过上限但已经没空间放下这一行。宁可丢这一次日志（降级 stderr），
            // 也不让成功写入后的文件越过上限。
            *guard = open_log_file(&self.path)
                .filter(|entry| entry.written.saturating_add(line.len() as u64) <= LOG_MAX_BYTES);
        }
        if let Some(entry) = guard.as_mut() {
            if entry.file.write_all(line.as_bytes()).is_ok() {
                entry.written = entry.written.saturating_add(line.len() as u64);
                let _ = entry.file.flush();
                return;
            }
        }
        // 写不进去（磁盘满、权限）：降级为 stderr。launchd 下 stderr 没有去处，
        // 等于不记录——但写日志失败不能让看门狗退出。
        eprint!("{line}");
    }
}

/// 单行超过 `LOG_LINE_MAX_BYTES` 就截断并加标记。
///
/// 截断按 UTF-8 字符边界回退；标记写成 `…[truncated N bytes]`，N 是丢掉的字节数。
fn clamp_line(line: &str) -> String {
    if line.len() <= LOG_LINE_MAX_BYTES {
        return line.to_owned();
    }
    let mut end = floor_char_boundary(
        line,
        LOG_LINE_MAX_BYTES
            .saturating_sub(LOG_TRUNC_MARKER_RESERVE)
            .min(line.len()),
    );
    loop {
        let dropped = line.len() - end;
        let marker = format!("…[truncated {dropped} bytes]\n");
        if end + marker.len() <= LOG_LINE_MAX_BYTES {
            let mut out = String::with_capacity(end + marker.len());
            out.push_str(&line[..end]);
            out.push_str(&marker);
            return out;
        }
        let next = end.saturating_sub(marker.len());
        if next == 0 || next == end {
            // 标记本身就把预算吃光了：只留标记，保证结果仍然有界。
            return format!("…[truncated {} bytes]\n", line.len());
        }
        end = floor_char_boundary(line, next);
    }
}

/// 不大于 `index` 的最大 UTF-8 字符边界。
fn floor_char_boundary(value: &str, mut index: usize) -> usize {
    if index >= value.len() {
        return value.len();
    }
    while index > 0 && !value.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn log_file_path(data_dir: &Path) -> PathBuf {
    crate::veyl_paths::proxy_logs_dir(data_dir).join("proxy-guard.log")
}

/// 无条件收缩：只保留末尾 `LOG_KEEP_BYTES`，并丢掉从中间切进来的半行。
/// 末尾这一段里完全没有换行时整段丢弃（写空文件），不留下半行。
/// 返回是否真的改写过文件；任何失败都只是「没收缩」，不向上报错。
fn shrink_to_tail(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let start = meta.len().saturating_sub(LOG_KEEP_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let mut tail = Vec::new();
    if file.read_to_end(&mut tail).is_err() {
        return false;
    }
    if start > 0 {
        match tail.iter().position(|byte| *byte == b'\n') {
            // 丢掉从中间切进来的半行。
            Some(newline) => {
                tail.drain(..=newline);
            }
            // 末尾整段没有换行：宁可清空，也不留下半行。
            None => tail.clear(),
        }
    }
    fs::write(path, &tail).is_ok()
}

/// 启动时用：只有文件已经超过上限才收缩。
fn shrink_if_oversized(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(meta) if meta.len() > LOG_MAX_BYTES => shrink_to_tail(path),
        _ => false,
    }
}

fn open_log_file(path: &Path) -> Option<LogFile> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).ok()?;
    }
    // 启动时先修掉历史遗留的超大文件，再打开。
    let _ = shrink_if_oversized(path);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .ok()?;
    // 旧文件可能带着别的权限，收紧一次；失败不影响记录。
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    let written = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    Some(LogFile { file, written })
}

impl log::Log for FileLogger {
    fn enabled(&self, _metadata: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        let line = format!("[{}] {}\n", record.level(), record.args());
        self.write_line(&line);
    }

    fn flush(&self) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = guard.as_mut() {
            let _ = entry.file.flush();
        }
    }
}

/// `launchctl bootout` 会发 SIGTERM。默认动作的退出码非 0，会被
/// `KeepAlive.SuccessfulExit=false` 当成「异常退出」反复拉起；这里干净地退 0。
extern "C" fn on_terminate(_signal: libc::c_int) {
    unsafe { libc::_exit(0) };
}

pub fn run() {
    let home = match std::env::var_os("HOME") {
        Some(home) => home,
        None => {
            eprintln!("veyl-proxy-guard: HOME 未设置，无法定位数据目录（.veyl 或 .veyl-dev）");
            return;
        }
    };
    let data_dir = crate::veyl_paths::data_dir_under(std::path::Path::new(&home));

    // 日志在单实例锁之前打开：锁竞争失败的实例还要把「另一个看门狗已在运行」
    // 记进文件，挪到锁之后打开就只剩 stderr（launchd 下没有去处）。
    // 代价是两个实例极短的重叠窗口；写入是 O_APPEND 的小行，且两边都遵守
    // 1 MiB 上限，最坏只是日志内容有轻微交错，不会让文件无界增长。
    let logger: &'static FileLogger = Box::leak(Box::new(FileLogger::open(&data_dir)));
    let _ = log::set_logger(logger);
    log::set_max_level(log::LevelFilter::Info);
    // launchd 不再收集 stderr：默认 panic 信息会丢失。改走文件日志，保持格式一致。
    std::panic::set_hook(Box::new(|info| {
        log::error!("panic: {info}");
    }));

    unsafe {
        let handler = on_terminate as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGHUP, handler);
        libc::signal(libc::SIGINT, handler);
    }

    let paths = LeasePaths::in_dir(data_dir);

    // 单实例：kickstart 与登录自举同时触发时只留一个。
    let _guard_lock = match FileLock::try_exclusive(&paths.guard_lock()) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            log::info!("另一个看门狗已在运行，退出");
            return;
        }
        Err(error) => {
            log::error!("获取看门狗单实例锁失败：{error}");
            return;
        }
    };

    let backend = MacBackend;
    let mut idle_checks = 0u32;
    loop {
        match check_once(&paths, &backend) {
            GuardStep::Finished(report) => {
                log::info!("处理完成：{:?}（当前 {:?}）", report.status, report.current);
                return;
            }
            GuardStep::NoLease => {
                idle_checks += 1;
                if idle_checks >= IDLE_CHECKS {
                    return;
                }
            }
            GuardStep::Waiting => {
                idle_checks = 0;
            }
        }
        std::thread::sleep(RECHECK_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("veyl-guard-log-{tag}-{}", std::process::id()))
    }

    fn line_of(len: usize) -> String {
        let prefix = "[INFO] ";
        let fill = len.saturating_sub(prefix.len() + 1);
        format!("{prefix}{}\n", "x".repeat(fill))
    }

    #[test]
    fn the_log_file_is_created_with_owner_only_permissions() {
        let dir = temp_dir("create");
        let _ = fs::remove_dir_all(&dir);
        let path = log_file_path(&dir);

        drop(open_log_file(&path).expect("日志文件应当能创建"));

        assert!(path.exists());
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_oversized_log_is_shrunk_to_the_tail_on_open() {
        let dir = temp_dir("startup-shrink");
        let _ = fs::remove_dir_all(&dir);
        let path = log_file_path(&dir);
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        // 每行 22 字节，和 256 KiB 不整除：切点必然落在行中间。
        let line = "[INFO] line-0000000\n";
        let mut content = String::new();
        while (content.len() as u64) <= LOG_MAX_BYTES + 64 * 1024 {
            content.push_str(line);
        }
        fs::write(&path, &content).unwrap();

        drop(open_log_file(&path).expect("日志文件应当能打开"));

        let meta = fs::metadata(&path).unwrap();
        assert!(
            meta.len() <= LOG_KEEP_BYTES,
            "收缩后应只剩末尾一段：{}",
            meta.len()
        );
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.ends_with('\n'));
        for row in text.lines() {
            assert_eq!(row, "[INFO] line-0000000", "半行没有被丢弃");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn in_process_writes_shrink_the_file_once_it_crosses_the_limit() {
        let dir = temp_dir("write-shrink");
        let _ = fs::remove_dir_all(&dir);

        let logger = FileLogger::open(&dir);
        let line = line_of(1024);
        let writes = (LOG_MAX_BYTES / line.len() as u64) as usize + 200;
        for _ in 0..writes {
            logger.write_line(&line);
        }

        let path = log_file_path(&dir);
        let meta = fs::metadata(&path).unwrap();
        assert!(
            meta.len() <= LOG_MAX_BYTES,
            "文件不应超过上限：{}",
            meta.len()
        );
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.ends_with('\n'));
        let expected = line.trim_end();
        for row in text.lines() {
            assert_eq!(row, expected, "收缩不应留下半行");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_write_that_crosses_the_limit_shrinks_even_when_the_file_is_below_it() {
        let dir = temp_dir("cross-threshold");
        let _ = fs::remove_dir_all(&dir);
        let path = log_file_path(&dir);
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        let row = "[INFO] line-0000000\n";
        let mut content = String::new();
        while (content.len() as u64) < LOG_MAX_BYTES - 4096 {
            content.push_str(row);
        }
        fs::write(&path, &content).unwrap();
        let before = fs::metadata(&path).unwrap().len();
        assert!(before <= LOG_MAX_BYTES, "构造的文件本身不应超限：{before}");

        let logger = FileLogger::open(&dir);
        let fresh = line_of(8 * 1024);
        logger.write_line(&fresh);

        let after = fs::metadata(&path).unwrap();
        assert!(
            after.len() <= LOG_MAX_BYTES,
            "跨阈值后仍超限：{}",
            after.len()
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.ends_with('\n'));
        let expected = fresh.trim_end();
        for line in text.lines() {
            assert!(
                line == "[INFO] line-0000000" || line == expected,
                "跨阈值收缩不应留下半行：{line}"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_single_line_over_the_file_limit_is_truncated_with_a_marker() {
        let dir = temp_dir("long-line");
        let _ = fs::remove_dir_all(&dir);

        let logger = FileLogger::open(&dir);
        let huge = format!("[INFO] {}\n", "x".repeat(2 * 1024 * 1024));
        logger.write_line(&huge);

        let path = log_file_path(&dir);
        let meta = fs::metadata(&path).unwrap();
        assert!(
            meta.len() <= LOG_MAX_BYTES,
            "超长单行不应顶破文件上限：{}",
            meta.len()
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.ends_with('\n'));
        assert_eq!(text.lines().count(), 1);
        assert!(
            text.contains("truncated") && text.contains("bytes]"),
            "截断处应有标记：{}",
            &text[..text.len().min(80)]
        );
        assert!(
            text.len() <= LOG_LINE_MAX_BYTES,
            "截断后的单行仍应在上限内：{}",
            text.len()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tail_without_a_newline_is_discarded_entirely() {
        let dir = temp_dir("no-newline");
        let _ = fs::remove_dir_all(&dir);
        let path = log_file_path(&dir);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "x".repeat((LOG_MAX_BYTES + 1024) as usize)).unwrap();

        drop(open_log_file(&path).expect("日志文件应当能打开"));

        assert_eq!(
            fs::metadata(&path).unwrap().len(),
            0,
            "末尾没有换行时应整段丢弃"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_shrink_never_writes_past_the_limit() {
        // root 不受权限位约束，构造不出收缩失败。
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = temp_dir("readonly");
        let _ = fs::remove_dir_all(&dir);
        let path = log_file_path(&dir);
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        let row = "[INFO] line-0000000\n";
        let mut content = String::new();
        while (content.len() as u64) < LOG_MAX_BYTES - 4096 {
            content.push_str(row);
        }
        fs::write(&path, &content).unwrap();
        let before = fs::metadata(&path).unwrap().len();

        // 先拿到可写句柄，再把文件改成只读：进程内收缩与重开都会失败。
        let logger = FileLogger::open(&dir);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();

        logger.write_line(&line_of(8 * 1024));

        let after = fs::metadata(&path).unwrap().len();
        assert_eq!(after, before, "收缩失败时不应把文件写大");
        assert!(after <= LOG_MAX_BYTES);

        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        let _ = fs::remove_dir_all(&dir);
    }
}
