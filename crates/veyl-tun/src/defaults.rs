//! 主客户端（veyl）的现值。
//!
//! 共享 crate 不认识任何一个具体的 APP，所以这里只放**主客户端目前写死的值**，
//! 由 `src-tauri/src/tun_identity.rs` 组装进 [`crate::identity::Identity`]。
//! veyl-cli 不读这个模块，它注入自己的名字。
//!
//! 改名会被黄金测试挡住（`src-tauri/src/tun_identity.rs` 的 tests）。

/// Windows 命名管道名。
pub const PIPE_NAME: &str = r"\\.\pipe\veyl-helper";

/// Windows 服务名（SCM 里的键）。
pub const SERVICE_NAME: &str = "VeylService";

/// Windows 服务显示名，只有安装器读。
pub const SERVICE_DISPLAY_NAME: &str = "Veyl Privileged Service";

/// Windows 安装目录名（`C:\Program Files\<name>` 与 `%ProgramData%\<name>`）。
pub const INSTALL_DIR_NAME: &str = "Veyl";

/// macOS XPC Mach service 标签，同时是 launchd 的 `Label`。
pub const MACH_SERVICE: &str = "com.veyl.helper";

/// launchd plist 文件名。
pub const DAEMON_PLIST: &str = "com.veyl.helper.plist";

/// macOS 信任根目录。
pub const TRUST_ROOT: &str = "/Library/Application Support/Veyl";

/// macOS TUN 网段。
pub const TUN_ADDRESS_MACOS: &str = "172.19.0.1/30";

/// Windows fakeip 段。与 macOS 的网段**不能互换**。
pub const TUN_ADDRESS_WINDOWS: &str = "198.18.0.1/15";

/// helper 可执行文件名。
pub const HELPER_BINARY_NAME: &str = "veyl-helper";

/// 家目录下的数据目录名。
///
/// debug 构建与 `dev-channel` 发布构建都连 dev，用独立目录：dev 的登录令牌、
/// 设备身份、节点与配置不能带进正式包，正式包的本机状态也不能被测试包复用。
pub const fn data_dir_name() -> &'static str {
    data_dir_name_for(cfg!(debug_assertions) || cfg!(feature = "dev-channel"))
}

/// 纯函数，便于两个分支都被测试覆盖。
pub const fn data_dir_name_for(dev: bool) -> &'static str {
    if dev {
        ".veyl-dev"
    } else {
        ".veyl"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_and_release_use_different_data_dirs() {
        assert_eq!(data_dir_name_for(true), ".veyl-dev");
        assert_eq!(data_dir_name_for(false), ".veyl");
        assert_ne!(data_dir_name_for(true), data_dir_name_for(false));
    }

    #[test]
    fn the_build_picks_the_matching_default() {
        let dev = cfg!(debug_assertions) || cfg!(feature = "dev-channel");
        assert_eq!(data_dir_name(), data_dir_name_for(dev));
    }
}
