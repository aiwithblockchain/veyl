//! veyl-cli 的身份参数。
//!
//! 共享 crate 不认识任何具体 APP：管道名、服务名、launchd 标签、信任根、网段、
//! 随包 runtime 的哈希全部由这里注入。两个 APP 的这些值必须**互不相同**，
//! 否则在 Windows 上会抢同一个服务名、在 macOS 上会共用一个信任根。

use veyl_tun::identity::Identity;

/// 家目录下的数据目录名。单一出处：`data_paths`（helper 与看门狗也用它）。
pub const DATA_DIR_NAME: &str = crate::data_paths::DATA_DIR_NAME;

pub fn build() -> Identity {
    Identity {
        bundle_identifier: env!("VEYL_BUNDLE_IDENTIFIER"),
        team_id: env!("VEYL_TEAM_ID"),
        helper_binary_name: "veyl-cli-helper",
        helper_version: env!("CARGO_PKG_VERSION"),
        app_display_name: "veyl-cli",
        data_dir_name: DATA_DIR_NAME,
        // 与主客户端的 127.0.0.1:53 错开，两套 APP 同时接管时不抢端口。
        dns_forwarder_ip: "127.0.0.2",
        pipe_name: r"\\.\pipe\veyl-cli-helper",
        service_name: "VeylCliService",
        service_display_name: "veyl-cli Privileged Service",
        install_dir_name: "veyl-cli",
        mach_service: "com.veyl.cli.helper",
        daemon_plist: "com.veyl.cli.helper.plist",
        trust_root: "/Library/Application Support/veyl-cli",
        tun_address_macos: crate::platform::TUN_ADDRESS_MACOS,
        tun_address_windows: crate::platform::TUN_ADDRESS_WINDOWS,
        // 与主客户端的 `veyl-tun` 不同：两边同时连 TUN 时不抢同一个 Wintun 适配器。
        tun_interface_name_windows: "veyl-cli-tun",
        runtime_sha256: env!("VEYL_RUNTIME_SHA256"),
        rules_archive_sha256: env!("VEYL_RULES_ARCHIVE_SHA256"),
        wintun_sha256: env!("VEYL_WINTUN_SHA256"),
        // 对端签名策略：由发布脚本注入。**不设就是失败关闭**——release 构建里
        // 服务会拒绝包括本客户端在内的所有连接（见 veyl-tun 的 windows/peer.rs）。
        win_cert_thumbprints: option_env!("VEYL_WIN_CERT_THUMBPRINTS"),
        win_publisher: option_env!("VEYL_WIN_PUBLISHER"),
        win_allow_unsigned_dev: option_env!("VEYL_WIN_ALLOW_UNSIGNED_DEV"),
    }
}

/// 注入本进程的身份。重复调用无害。
pub fn install() {
    static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        veyl_tun::identity::install(build())
            .expect("veyl-tun: 身份只能注入一次");
    });
}

/// 测试进程不经过 `run()`，没有入口点能调 `install()`；这里补上。
/// 与主客户端同一做法：漏注入会以 panic 暴露，不会静默回退到别人的身份。
#[cfg(test)]
#[ctor::ctor]
fn install_for_tests() {
    install();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows 跨产品冲突检测把本产品的适配器名 / 服务镜像名硬编码在
    /// `veyl_tun::windows::conflict`：这里钉住它与自身身份、服务二进制的对应
    /// 关系。任何一侧单独改名（identity、[[bin]] 或共享 crate）而其余不同步，
    /// 冲突检测会静默失效、重新变成双隧道。
    #[cfg(target_os = "windows")]
    #[test]
    fn the_windows_conflict_names_follow_this_apps_identity() {
        use veyl_tun::windows::conflict;

        let id = build();
        assert_eq!(conflict::CLI_ADAPTER_NAME, id.tun_interface_name_windows);

        let bin_name = "veyl-cli-service";
        let manifest = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
        )
        .expect("读取 Cargo.toml");
        assert!(
            manifest.contains(&format!("name = \"{bin_name}\"")),
            "服务二进制名变了：共享 crate 的冲突接管常量必须同步 windows/conflict.rs"
        );
        assert_eq!(conflict::CLI_SERVICE_IMAGE, format!("{bin_name}.exe"));
    }

    /// 两套 APP 的身份不能撞：撞了就是抢服务名 / 共用信任根。
    #[test]
    fn identity_is_distinct_from_the_main_client() {
        let id = build();
        assert_eq!(id.helper_binary_name, "veyl-cli-helper");
        assert_eq!(id.mach_service, "com.veyl.cli.helper");
        assert_eq!(id.daemon_plist, "com.veyl.cli.helper.plist");
        assert_eq!(id.trust_root, "/Library/Application Support/veyl-cli");
        assert_eq!(id.pipe_name, r"\\.\pipe\veyl-cli-helper");
        // 这三个同时写死在 scripts/windows/dev-install-service.ps1 里——PowerShell
        // 读不到 Rust 侧的身份，只能各写一份。改一边就必须改另一边，所以在这里锁死，
        // 漂移会在测试里炸，而不是等到真机上「服务起不来 / App 找不到服务」。
        assert_eq!(id.service_name, "VeylCliService");
        assert_eq!(id.service_display_name, "veyl-cli Privileged Service");
        assert_eq!(id.install_dir_name, "veyl-cli");
        assert_eq!(id.data_dir_name, ".veyl-cli");
        assert_eq!(id.dns_forwarder_ip, "127.0.0.2");
        #[cfg(target_os = "macos")]
        let expected_bundle_identifier = "org.dessage.veyl-cli.macos";
        #[cfg(target_os = "windows")]
        let expected_bundle_identifier = "org.dessage.veyl-cli.windows";
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let expected_bundle_identifier = "org.dessage.veyl-cli";
        assert_eq!(id.bundle_identifier, expected_bundle_identifier);
        // 与主客户端的 `veyl-tun` 错开：两边同时连 TUN 时不撞同一个适配器。
        assert_eq!(id.tun_interface_name_windows, "veyl-cli-tun");
    }
}
