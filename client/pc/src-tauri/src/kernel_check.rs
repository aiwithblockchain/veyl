//! 内核校验：`sing-box check -c <file>`（§3.2 的第二道门）。
//!
//! 校验必须拿「真正会跑的那一份内核」：生产里是随包的那一份（特权 helper 只执行
//! 它，见 `lib.rs` 的 `resource_dir/runtime/`），拿别的内核校验会放过它认不下的
//! 配置。随包那份不存在时才退回 `VEYL_CLI_SING_BOX` 与 `data_dir/bin`。
//! 三处都没有是明确的第三种结果 `Unavailable`，界面写「未做内核校验」——
//! **不能当作通过**，也不能因此拒绝导入。

use std::path::{Path, PathBuf};
use std::time::Duration;

const BINARY_NAME: &str = crate::platform::RUNTIME_BINARY_NAME;
const TIMEOUT: Duration = Duration::from_secs(10);
/// 内核错误只保留开头这些字符，够定位即可。
const MAX_ERROR_CHARS: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KernelCheck {
    Passed,
    Failed(String),
    Unavailable,
}

/// 内核路径：随包的那一份优先，再看 `VEYL_CLI_SING_BOX`，最后回退到应用目录下的 `bin/`。
///
/// `data_dir/bin` 只是历史路径，仓库里没有代码往那里写；保留是为了不改变调试期的
/// 老用法，不能再作为唯一来源。
pub fn find_binary(bundled: &Path, data_dir: &Path) -> Option<PathBuf> {
    if bundled.is_file() {
        return Some(bundled.to_path_buf());
    }
    if let Some(path) = std::env::var_os("VEYL_CLI_SING_BOX") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let fallback = data_dir.join("bin").join(BINARY_NAME);
    fallback.is_file().then_some(fallback)
}

pub async fn check(bundled: &Path, data_dir: &Path, config: &Path) -> KernelCheck {
    match find_binary(bundled, data_dir) {
        Some(binary) => run(&binary, config).await,
        None => KernelCheck::Unavailable,
    }
}

pub async fn run(binary: &Path, config: &Path) -> KernelCheck {
    let mut command = tokio::process::Command::new(binary);
    command.arg("check").arg("-c").arg(config);
    command.kill_on_drop(true);
    // 预检在用户会话里跑：不设 CREATE_NO_WINDOW 每次都会闪一个控制台窗口。
    #[cfg(windows)]
    command.creation_flags(veyl_tun::windows::CREATE_NO_WINDOW);

    match tokio::time::timeout(TIMEOUT, command.output()).await {
        Err(_) => KernelCheck::Failed("内核校验超时（10 秒）".to_string()),
        Ok(Err(error)) => KernelCheck::Failed(format!("无法运行内核：{error}")),
        Ok(Ok(output)) if output.status.success() => KernelCheck::Passed,
        Ok(Ok(output)) => {
            let mut text = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if text.is_empty() {
                text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            }
            if text.is_empty() {
                text = format!("内核退出码 {}", output.status);
            }
            KernelCheck::Failed(text.chars().take(MAX_ERROR_CHARS).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // 只有 unix 的假内核脚本要写文件；Windows 上没有这条路径。
    #[cfg(unix)]
    use std::io::Write;

    /// 随包内核的假位置：生产里 `lib.rs` 把它指向 `resource_dir/runtime/`。
    fn bundled_path(dir: &Path) -> PathBuf {
        dir.join("runtime").join(BINARY_NAME)
    }

    fn write_config(dir: &Path) -> PathBuf {
        let config = dir.join("runtime.json");
        std::fs::write(&config, "{}").unwrap();
        config
    }

    #[cfg(unix)]
    fn fake_kernel_at(path: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = std::fs::File::create(path).unwrap();
        file.write_all(format!("#!/bin/sh\n{script}\n").as_bytes())
            .unwrap();
        drop(file);
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_path_buf()
    }

    #[test]
    fn missing_binary_is_unavailable_not_passed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_binary(&bundled_path(dir.path()), dir.path()), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_bundled_kernel_wins_over_the_data_dir_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let bundled = fake_kernel_at(&bundled_path(dir.path()), "exit 0");
        // 应用目录里另有一份：它是退路，不该被选中。
        fake_kernel_at(&dir.path().join("bin").join(BINARY_NAME), "exit 1");
        assert_eq!(find_binary(&bundled, dir.path()), Some(bundled));
    }

    #[cfg(unix)]
    #[test]
    fn the_data_dir_fallback_still_resolves_when_nothing_is_bundled() {
        let dir = tempfile::tempdir().unwrap();
        let fallback = fake_kernel_at(&dir.path().join("bin").join(BINARY_NAME), "exit 0");
        assert_eq!(
            find_binary(&bundled_path(dir.path()), dir.path()),
            Some(fallback)
        );
    }

    #[tokio::test]
    async fn unavailable_when_there_is_no_kernel_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let config = write_config(dir.path());
        assert_eq!(
            check(&bundled_path(dir.path()), dir.path(), &config).await,
            KernelCheck::Unavailable
        );
    }

    /// P1-5：随包内核存在就必须真的跑它，不能因为 `data_dir/bin` 空着就报「未校验」。
    #[cfg(unix)]
    #[tokio::test]
    async fn the_bundled_kernel_is_checked_without_any_data_dir_copy() {
        let dir = tempfile::tempdir().unwrap();
        let bundled = fake_kernel_at(&bundled_path(dir.path()), "exit 0");
        let config = write_config(dir.path());
        assert!(!dir.path().join("bin").exists(), "这条用例不该有退路内核");
        assert_eq!(
            check(&bundled, dir.path(), &config).await,
            KernelCheck::Passed
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_kernel_error_is_reported_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let bundled = fake_kernel_at(
            &bundled_path(dir.path()),
            "echo 'FATAL bad tun address' >&2; exit 1",
        );
        let config = write_config(dir.path());
        match check(&bundled, dir.path(), &config).await {
            KernelCheck::Failed(message) => assert!(message.contains("bad tun address")),
            other => panic!("期望失败，拿到 {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_binary_gets_check_and_the_config_path() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("args.txt");
        let bundled = fake_kernel_at(
            &bundled_path(dir.path()),
            &format!("printf '%s' \"$*\" > '{}'", marker.display()),
        );
        let config = write_config(dir.path());
        check(&bundled, dir.path(), &config).await;
        let args = std::fs::read_to_string(&marker).unwrap();
        assert!(args.contains("check"), "{args}");
        assert!(args.contains("-c"), "{args}");
        assert!(args.contains("runtime.json"), "{args}");
    }
}
