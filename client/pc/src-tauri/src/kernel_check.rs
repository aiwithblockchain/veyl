//! 内核校验：`sing-box check -c <file>`（§3.2 的第二道门）。
//!
//! 正常安装带随包内核；「找不到内核」只是兜底结果——界面要写「未做内核
//! 校验」，**不能当作通过**，也不能因此拒绝导入。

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

/// 内核路径：先用 `VEYL_CLI_SING_BOX` 指定，再看随包内核（`.app` 的
/// `Resources/runtime/`），最后回退旧版的 `<data_dir>/bin/`。
///
/// 随包内核必须排在这条链的前面：生产安装只有它存在，旧路径是历史遗留。
pub fn find_binary(data_dir: &Path, bundled: &Path) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("VEYL_CLI_SING_BOX") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    if bundled.is_file() {
        return Some(bundled.to_path_buf());
    }
    let legacy = data_dir.join("bin").join(BINARY_NAME);
    legacy.is_file().then_some(legacy)
}

pub async fn check(data_dir: &Path, bundled: &Path, config: &Path) -> KernelCheck {
    match find_binary(data_dir, bundled) {
        Some(binary) => run(&binary, config).await,
        None => KernelCheck::Unavailable,
    }
}

pub async fn run(binary: &Path, config: &Path) -> KernelCheck {
    let mut command = tokio::process::Command::new(binary);
    command.arg("check").arg("-c").arg(config);
    command.kill_on_drop(true);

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

    #[test]
    fn missing_binary_is_unavailable_not_passed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_binary(dir.path(), &dir.path().join("no-such-kernel")), None);
    }

    #[tokio::test]
    async fn unavailable_when_the_directory_has_no_kernel() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("runtime.json");
        std::fs::write(&config, "{}").unwrap();
        let missing = dir.path().join("no-such-kernel");
        assert_eq!(check(dir.path(), &missing, &config).await, KernelCheck::Unavailable);
    }

    #[cfg(unix)]
    fn fake_kernel(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let path = bin.join(BINARY_NAME);
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(format!("#!/bin/sh\n{script}\n").as_bytes())
            .unwrap();
        drop(file);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_successful_check_passes() {
        let dir = tempfile::tempdir().unwrap();
        fake_kernel(dir.path(), "exit 0");
        let config = dir.path().join("runtime.json");
        std::fs::write(&config, "{}").unwrap();
        let missing = dir.path().join("no-such-kernel");
        assert_eq!(check(dir.path(), &missing, &config).await, KernelCheck::Passed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_kernel_error_is_reported_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        fake_kernel(dir.path(), "echo 'FATAL bad tun address' >&2; exit 1");
        let config = dir.path().join("runtime.json");
        std::fs::write(&config, "{}").unwrap();
        let missing = dir.path().join("no-such-kernel");
        match check(dir.path(), &missing, &config).await {
            KernelCheck::Failed(message) => assert!(message.contains("bad tun address")),
            other => panic!("期望失败，拿到 {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_binary_gets_check_and_the_config_path() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("args.txt");
        fake_kernel(
            dir.path(),
            &format!("printf '%s' \"$*\" > '{}'", marker.display()),
        );
        let config = dir.path().join("runtime.json");
        std::fs::write(&config, "{}").unwrap();
        check(dir.path(), &dir.path().join("no-such-kernel"), &config).await;
        let args = std::fs::read_to_string(&marker).unwrap();
        assert!(args.contains("check"), "{args}");
        assert!(args.contains("-c"), "{args}");
        assert!(args.contains("runtime.json"), "{args}");
    }

    /// 生产安装只有随包内核：`data_dir/bin` 不存在也要能找到并执行；
    /// 两者都在时随包内核算数，旧路径只是回退。
    #[cfg(unix)]
    #[tokio::test]
    async fn the_bundled_kernel_wins_without_the_legacy_directory() {
        use std::os::unix::fs::PermissionsExt;

        let data = tempfile::tempdir().unwrap();
        let bundle = tempfile::tempdir().unwrap();
        let bundled = bundle.path().join("runtime").join(BINARY_NAME);
        std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
        std::fs::write(&bundled, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&bundled, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(find_binary(data.path(), &bundled), Some(bundled.clone()));

        let config = data.path().join("runtime.json");
        std::fs::write(&config, "{}").unwrap();
        assert_eq!(
            check(data.path(), &bundled, &config).await,
            KernelCheck::Passed
        );

        // 旧目录也有一份时，仍然用随包内核。
        fake_kernel(data.path(), "exit 1");
        assert_eq!(find_binary(data.path(), &bundled), Some(bundled));
    }
}
