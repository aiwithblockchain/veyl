//! veyl-cli 的 Windows 特权服务入口 `veyl-cli-service.exe`。
//!
//! 与 macOS 的 `veyl-cli-helper` 对应：界面进程永远普通用户，只有这个
//! LocalSystem 服务做特权操作。运行态实现全在共享 crate `veyl_tun::windows`，
//! 这里只装本 APP 的身份再转交（与主客户端的 `veyl-service` 是同一份实现，
//! 差别只在注入的身份：服务名、管道名、安装目录）；安装/卸载这条改本机 SCM 与
//! 数据目录的路径在 `install.rs`。
//! 其它平台编译成空壳，理由与 helper 一致：[[bin]] 声明是跨平台的。
//!
//! 开发用法（普通窗口即可；安装/卸载会自己请求一次 UAC）：
//!   veyl-cli-service --install        安装并启动服务（--no-start 只注册）
//!   veyl-cli-service --uninstall      停止并删除服务，清理数据目录
//!   veyl-cli-service --console        前台跑管道，Ctrl+C 退出
//!   veyl-cli-service --client ping    普通用户即可，验证对端认证与协议
//!
//! 正式用法：由 SCM 以 LocalSystem 启动（不带参数）。`--help` 与上面未列出的
//! 参数都交给共享 crate。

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

// 安装 / 卸载：改的是本机 SCM 与数据目录，与 APP 身份绑定，不进共享 crate。
#[cfg(windows)]
mod install;

// 共享的 Windows 实现（管道、服务、ACL、运行时、Wintun）。
#[cfg(windows)]
#[allow(unused_imports)]
pub(crate) use veyl_tun::windows as win;

// 安装 / 卸载的参数、路径与回滚决策：纯逻辑，不碰 Windows API，
// 所以在所有平台都编译，macOS 上就能跑单测。
#[cfg_attr(not(windows), allow(dead_code))]
mod plan;

fn main() {
    #[cfg(windows)]
    {
        tun_identity::install();
        let args: Vec<String> = std::env::args().skip(1).collect();
        match args.first().map(String::as_str) {
            // 安装 / 卸载改的是本机 SCM，不进服务运行态。
            Some("--install") | Some("--uninstall") => {
                std::process::exit(install::run(&args));
            }
            // 其余（--console / --client / --service / 无参）交给共享 crate。
            _ => veyl_tun::windows::service::main(),
        }
    }

    #[cfg(not(windows))]
    {
        eprintln!("veyl-cli-service: 这个平台没有 Windows 特权服务");
        std::process::exit(3);
    }
}
