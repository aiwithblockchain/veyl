//! 用户数据目录约定。app 与特权 helper 共用同一个名字。
//!
//! 名字来自共享 crate 的 [`veyl_tun::defaults::data_dir_name`]：debug 与
//! `dev-channel` 构建用 `~/.veyl-dev`，正式 release 用 `~/.veyl`。helper 侧
//! 通过注入的身份取同一个名字（`crates/veyl-tun/src/helper/paths.rs`）。

use std::path::{Path, PathBuf};

/// 用户数据目录名（家目录下）。
pub fn data_dir_name() -> &'static str {
    veyl_tun::defaults::data_dir_name()
}

/// `~/.veyl` 或 `~/.veyl-dev`。
pub fn data_dir_under(home: &Path) -> PathBuf {
    home.join(data_dir_name())
}

/// `<data_dir>/helper-logs`：helper 与 sing-box 的日志。
pub fn helper_logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("helper-logs")
}

/// `<data_dir>/logs`：用户级后台组件（代理看门狗）的日志目录。
pub fn proxy_logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_dir_lives_under_the_home_directory() {
        let home = Path::new("/Users/example");
        let name = data_dir_name();
        assert!(
            name == ".veyl" || name == ".veyl-dev",
            "dev 与 release 必须落在两个目录，实际 {name}"
        );
        assert_eq!(data_dir_under(home), home.join(name));
        assert_eq!(
            helper_logs_dir(&data_dir_under(home)),
            home.join(name).join("helper-logs")
        );
    }

    #[test]
    fn the_helper_crate_sees_the_same_channel() {
        // 主 crate 的 feature 没透传给 veyl-tun 时，这条会在
        // `cargo test --release --features dev-channel` 下失败；debug 构建里
        // debug_assertions 会掩盖透传问题，所以这条守卫必须在 release 下跑。
        let app_dev = cfg!(debug_assertions) || cfg!(feature = "dev-channel");
        let expected = if app_dev { ".veyl-dev" } else { ".veyl" };
        assert_eq!(veyl_tun::defaults::data_dir_name(), expected);
    }
}
