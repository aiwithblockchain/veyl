//! Windows 的看门狗主循环：判定逻辑与 macOS 完全同一份（`guard::check_once`），
//! 只把后端换成注册表。
//!
//! 没有 launchd：日志自己写文件（detached 进程没有控制台，stderr 没人收）。
//! 进程由 App 打开系统代理时拉起，App 退出后仍活着——它靠租约锁判活，
//! 处理完一轮或连着几次看不到租约就退出。

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use crate::guard::{check_once, GuardBackend, GuardStep};
use crate::lease::{FileLock, LeasePaths};
use crate::windows_wire;

/// 连续多少次「没有租约」后退出：被拉起时若已经没在连着，别白常驻。
const IDLE_CHECKS: u32 = 3;
const RECHECK_INTERVAL: Duration = Duration::from_secs(1);

struct WindowsBackend;

impl GuardBackend for WindowsBackend {
    fn current(&self) -> Result<Option<String>, String> {
        windows_wire::current()
    }

    fn endpoint_in_use(&self, endpoint: &str) -> Result<bool, String> {
        Ok(windows_wire::active_endpoints()?
            .iter()
            .any(|value| value == endpoint))
    }

    fn restore(&self, payload: &serde_json::Value) -> Result<(), String> {
        windows_wire::restore(payload)
    }

    fn original_endpoint(&self, payload: &serde_json::Value) -> Option<String> {
        windows_wire::original_endpoint(payload)
    }
}

struct FileLogger {
    path: PathBuf,
}

impl log::Log for FileLogger {
    fn enabled(&self, _metadata: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = writeln!(file, "[{}] {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

/// 看门狗与 App 共用同一个数据目录（`%USERPROFILE%\.veyl-cli`）。
fn data_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")?;
    Some(PathBuf::from(home).join(crate::data_paths::DATA_DIR_NAME))
}

pub fn run() {
    let Some(data_dir) = data_dir() else {
        // 还没有日志目录可写，只能退回 stderr（虽然通常没人收）。
        eprintln!("veyl-cli-proxy-guard: USERPROFILE 未设置，无法定位数据目录");
        return;
    };
    let log_dir = data_dir.join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    let logger = FileLogger {
        path: log_dir.join("proxy-guard.log"),
    };
    let _ = log::set_boxed_logger(Box::new(logger));
    log::set_max_level(log::LevelFilter::Info);

    let paths = LeasePaths::in_dir(&data_dir);

    // 单实例：App 可能重复拉起，同时被手动起过也只留一个。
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

    let backend = WindowsBackend;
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
