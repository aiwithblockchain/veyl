//! Windows 特权服务 `veyl-service.exe`。
//!
//! 形态与 macOS 的 `veyl-helper` 对应：界面进程永远普通用户，只有这个
//! LocalSystem 服务做特权操作。实现全在共享 crate 的 `veyl_tun::windows`：
//! `server.rs` 是请求分发与 sing-box 生命周期，`service.rs` 是 SCM 入口。
//! 这里只装本 APP 的身份再转交——两个 APP（veyl / veyl-cli）共用同一份实现。
//!
//! 开发用法（管理员）：
//!   veyl-service --console        前台跑管道，Ctrl+C 退出
//!   veyl-service --client ping    普通用户即可，验证对端认证与协议
//!
//! 正式用法：由 SCM 以 LocalSystem 启动（不带参数）。

// 身份参数：与主程序、helper 共用同一份组装逻辑（每个二进制各自注入一次）。
#[cfg(windows)]
#[path = "../../tun_identity.rs"]
mod tun_identity;

pub fn main() {
    #[cfg(windows)]
    {
        tun_identity::install();
        veyl_tun::windows::service::main();
    }

    #[cfg(not(windows))]
    {
        eprintln!("veyl-service: 这个平台没有 Windows 特权服务");
        std::process::exit(3);
    }
}
