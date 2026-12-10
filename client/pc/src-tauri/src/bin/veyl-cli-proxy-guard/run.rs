use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::guard::{check_once, GuardBackend, GuardStep};
use crate::lease::{FileLock, LeasePaths};
use crate::macos_wire;

/// 连续多少次「没有租约」后退出：登录时被 RunAtLoad 拉起、又没连代理时别白常驻。
const IDLE_CHECKS: u32 = 3;
const RECHECK_INTERVAL: Duration = Duration::from_secs(1);

/// 另一个看门狗还握着单实例锁时的退出码。
///
/// `KeepAlive.SuccessfulExit=false` 只重启非 0 退出；这里若退 0，包内 plist
/// 又没有 WatchPaths，新看门狗就会静默缺席（崩溃后没人还原系统代理）。
/// 退 75（EX_TEMPFAIL）让 launchd 按 ThrottleInterval 重试，等旧进程退出后接上。
const EXIT_LOCK_BUSY: i32 = 75;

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
        // 看门狗是 LaunchAgent，没有可见窗口：绝不弹授权框，失败只留日志。
        macos_wire::restore(payload, macos_wire::Prompt::Never)
    }

    fn original_endpoint(&self, payload: &serde_json::Value) -> Option<String> {
        macos_wire::original_endpoint(payload)
    }
}

/// 看门狗自己的日志。
///
/// SMAppService 的包内 plist 不能写死用户家目录，也就没有 launchd 的
/// stdout/stderr 重定向；所以由进程自己 append 到
/// `<data_dir>/logs/proxy-guard.log`。
///
/// 文件有 1 MiB 上限：超过就只保留末尾 256 KiB（从中间切进来的半行丢掉）。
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
            // 跨阈值时无条件收缩：加上这一行就会超，哪怕当前文件还没到上限。
            *guard = None;
            let _ = shrink_to_tail(&self.path);
            // 收缩后重开时把本行也算进去：收缩失败时宁可丢这次日志，也别越过上限。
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
        // 写不进去（磁盘满、权限）：降级为 stderr，写日志失败不能让看门狗退出。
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
    data_dir.join("logs").join("proxy-guard.log")
}

/// 无条件收缩：只保留末尾 `LOG_KEEP_BYTES`，并丢掉从中间切进来的半行。
/// 末尾这一段里完全没有换行时整段丢弃（写空文件），不留下半行。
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
            Some(newline) => {
                tail.drain(..=newline);
            }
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
            eprintln!("veyl-cli-proxy-guard: HOME 未设置，无法定位数据目录（.veyl-cli）");
            return;
        }
    };
    let data_dir = Path::new(&home).join(crate::data_paths::DATA_DIR_NAME);

    // 日志在单实例锁之前打开：锁竞争失败的实例还要把「另一个看门狗已在运行」
    // 记进文件，挪到锁之后打开就只剩 stderr。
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

    // 单实例：kickstart 与登录自举同时触发时只留一个。旧实例还活着就退非 0，
    // 交给 KeepAlive 重试；退 0 会让看门狗静默缺席。
    let _guard_lock = match FileLock::try_exclusive(&paths.guard_lock()) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            log::info!("另一个看门狗已在运行，稍后重试");
            std::process::exit(EXIT_LOCK_BUSY);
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
