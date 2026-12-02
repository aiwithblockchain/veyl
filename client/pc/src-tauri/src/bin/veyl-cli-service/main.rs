//! veyl-cli 的 Windows 特权服务入口 `veyl-cli-service.exe`。
//!
//! 与 macOS 的 `veyl-cli-helper` 对应：界面进程永远普通用户，只有这个
//! LocalSystem 服务做特权操作。实现全在共享 crate `veyl_tun::windows`，
//! 这里只装本 APP 的身份再转交（与主客户端的 `veyl-service` 是同一份实现，
//! 差别只在注入的身份：服务名、管道名、安装目录）。
//! 其它平台编译成空壳，理由与 helper 一致：[[bin]] 声明是跨平台的。

#[cfg(windows)]
#[path = "../../platform.rs"]
#[allow(dead_code)] // 只有网段常量被身份用到，其余属于 App 侧。
mod platform;

#[cfg(windows)]
#[path = "../../data_paths.rs"]
mod data_paths;

#[cfg(windows)]
#[path = "../../tun_identity.rs"]
mod tun_identity;

fn main() {
    #[cfg(windows)]
    {
        tun_identity::install();
        veyl_tun::windows::service::main();
    }

    #[cfg(not(windows))]
    {
        eprintln!("veyl-cli-service: 这个平台没有 Windows 特权服务");
        std::process::exit(3);
    }
}
