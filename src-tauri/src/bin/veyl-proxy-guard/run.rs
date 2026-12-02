use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use crate::guard::{check_once, GuardBackend, GuardStep};
use crate::lease::{FileLock, LeasePaths};
use crate::macos_wire;

/// 连续多少次「没有租约」后退出。登录时被 `RunAtLoad` 拉起、
/// 而用户根本没连代理的情况下，别白白常驻。
const IDLE_CHECKS: u32 = 3;

const RECHECK_INTERVAL: Duration = Duration::from_secs(1);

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
        macos_wire::restore(payload)
    }

    fn original_endpoint(&self, payload: &serde_json::Value) -> Option<String> {
        macos_wire::original_endpoint(payload)
    }
}

/// 看门狗自己的日志。
///
/// launchd 不再为重定向 stdout/stderr 收日志（包内 plist 不能写死用户家目录），
/// 所以由进程自己 append 到 `<data_dir>/logs/proxy-guard.log`。
struct FileLogger {
    file: Mutex<Option<File>>,
}

impl FileLogger {
    fn open(data_dir: &Path) -> Self {
        Self {
            file: Mutex::new(open_log_file(data_dir)),
        }
    }
}

fn open_log_file(data_dir: &Path) -> Option<File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let dir = crate::veyl_paths::proxy_logs_dir(data_dir);
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join("proxy-guard.log");
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&path)
        .ok()?;
    // 旧文件可能带着别的权限，收紧一次；失败不影响记录。
    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    Some(file)
}

impl log::Log for FileLogger {
    fn enabled(&self, _metadata: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        let line = format!("[{}] {}\n", record.level(), record.args());
        if let Ok(mut guard) = self.file.lock() {
            if let Some(file) = guard.as_mut() {
                if file.write_all(line.as_bytes()).is_ok() {
                    let _ = file.flush();
                    return;
                }
            }
        }
        // 写不进去（磁盘满、权限）：降级为 stderr。launchd 下 stderr 没有去处，
        // 等于不记录——但写日志失败不能让看门狗退出。
        eprint!("{line}");
    }

    fn flush(&self) {
        if let Ok(mut guard) = self.file.lock() {
            if let Some(file) = guard.as_mut() {
                let _ = file.flush();
            }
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

    #[test]
    fn the_log_file_is_created_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("veyl-guard-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        drop(open_log_file(&dir).expect("日志文件应当能创建"));

        let path = dir.join("logs").join("proxy-guard.log");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }
}
