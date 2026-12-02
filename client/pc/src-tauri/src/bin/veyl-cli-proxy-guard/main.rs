//! 代理看门狗：veyl-cli 异常退出后自动还原系统代理。
//!
//! macOS 由用户级 LaunchAgent（`com.veyl.cli.proxyguard`）在登录时 / 租约变化时
//! 拉起；Windows 没有 launchd，由 App 打开系统代理时拉起一个 detached 进程。
//! 存活判据两边一样：`proxy-lease.lock` 的独占锁——App 活着就独占，进程一死
//! 内核立刻释放（macOS `flock` / Windows `LockFileEx`）。
//!
//! 判定与还原复用 App 的同一份源码（`proxy/{lease,recovery,guard}` 与各平台的
//! wire 模块用 `#[path]` 引入），**不链 Tauri**。
//!
//! 其它平台编译成空壳：代理模式只有 macOS 与 Windows。

#[cfg(any(target_os = "macos", windows))]
#[path = "../../proxy/lease.rs"]
#[allow(dead_code)]
mod lease;
#[cfg(any(target_os = "macos", windows))]
#[path = "../../proxy/recovery.rs"]
#[allow(dead_code)]
mod recovery;
#[cfg(any(target_os = "macos", windows))]
#[path = "../../proxy/guard.rs"]
#[allow(dead_code)]
mod guard;
#[cfg(target_os = "macos")]
#[path = "../../proxy/macos_wire.rs"]
#[allow(dead_code)]
mod macos_wire;
#[cfg(windows)]
#[path = "../../proxy/windows_wire.rs"]
#[allow(dead_code)]
mod windows_wire;
// windows_wire 按端口段判定残留，那份常量与 App 共用。
#[cfg(windows)]
#[path = "../../proxy_ports.rs"]
#[allow(dead_code)]
mod proxy_ports;
#[cfg(any(target_os = "macos", windows))]
#[path = "../../data_paths.rs"]
#[allow(dead_code)]
mod data_paths;
#[cfg(target_os = "macos")]
mod run;
#[cfg(windows)]
mod run_windows;

fn main() {
    #[cfg(target_os = "macos")]
    {
        run::run();
    }

    #[cfg(windows)]
    {
        run_windows::run();
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    {
        eprintln!("veyl-cli-proxy-guard: 这个平台还没有代理看门狗");
        std::process::exit(2);
    }
}
