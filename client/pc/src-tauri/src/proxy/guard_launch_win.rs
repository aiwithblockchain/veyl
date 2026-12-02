//! Windows 上把代理看门狗拉起来。
//!
//! macOS 走 LaunchAgent（登录时也会被拉起，所以 `kill -9` 之后两秒内就还原了）。
//! Windows 没有对应物，改成 App 打开系统代理时起一个 detached 进程：它只认租约锁，
//! App 一死锁就被内核释放，看门狗据此还原。进程由内核接管，App 退出后仍活着；
//! 处理完一轮、或连着几次看不到租约，它自己退出。
//!
//! 这是 Windows 上**唯一**的崩溃兜底：没有它，硬杀之后系统代理会一直指着一个
//! 没人监听的端口，所有走 WinINet 的程序都上不了网，直到用户下次打开 veyl-cli。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
use winreg::RegKey;

use super::lease::{FileLock, LeasePaths};

/// 子进程不与 App 共用一个控制台，也不继承它的标准流。
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const GUARD_EXE: &str = "veyl-cli-proxy-guard.exe";
const RUN_ONCE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
const RUN_ONCE_VALUE: &str = "veyl-cli-proxy-guard";

/// 确保有一个看门狗在跑。已经在跑就什么都不做。
pub fn ensure_running(data_dir: &Path) -> Result<(), String> {
    // 看门狗全程持有 guard_lock；拿不到锁说明已经有一个。拿得到就放开再去起——
    // 这中间有个窄窗口，重复起的那个会在自己的单实例锁上立刻退出，不会有两个。
    let paths = LeasePaths::in_dir(data_dir);
    match FileLock::try_exclusive(&paths.guard_lock()) {
        Ok(Some(lock)) => drop(lock),
        Ok(None) => return Ok(()),
        Err(error) => return Err(format!("检查看门狗单实例锁失败：{error}")),
    }

    let binary = guard_binary()?;
    let mut command = Command::new(&binary);
    // 日志由看门狗自己写文件：这里不接任何流，免得 App 退出后句柄还挂着。
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    {
        use std::os::windows::process::CommandExt;
        // 真正起作用的是 DETACHED_PROCESS（不共用 App 的控制台，也不随它退出）；
        // CREATE_NO_WINDOW 对非控制台程序本就被忽略，一起传只是冗余无害。
        command.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("启动代理看门狗失败（{}）：{error}", binary.display()))
}

/// 登录兜底：机器重启会把看门狗一起带走，而系统代理还指着我们的端口——
/// 那种情况下没人还原，用户重启后直接没网。写一条 RunOnce（登录时跑一次、
/// 跑完系统自己删掉）：下次登录由看门狗收尾。正常断开时用
/// [`clear_logon_recovery`] 删掉，免得白跑。
pub fn register_logon_recovery() -> Result<(), String> {
    let binary = guard_binary()?;
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_ONCE_KEY, KEY_SET_VALUE)
        .map_err(|error| format!("打开 RunOnce 失败：{error}"))?;
    key.set_value(RUN_ONCE_VALUE, &format!("\"{}\"", binary.display()))
        .map_err(|error| format!("写 RunOnce 失败：{error}"))
}

/// 正常断开：把登录兜底撤掉。
pub fn clear_logon_recovery() {
    let Ok(key) =
        RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_ONCE_KEY, KEY_SET_VALUE)
    else {
        return;
    };
    let _ = key.delete_value(RUN_ONCE_VALUE);
}

/// 看门狗与 App 同级安装（macOS 在 `.app/Contents/MacOS/`，Windows 在安装目录）。
///
/// 找不到就报错：拿一个不存在的路径去注册 RunOnce，会让每次登录都报一次
/// 「找不到文件」。
fn guard_binary() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|error| format!("定位应用可执行文件失败：{error}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "应用可执行文件没有所在目录".to_string())?;
    let binary = dir.join(GUARD_EXE);
    if !binary.is_file() {
        return Err(format!("找不到随包的代理看门狗：{}", binary.display()));
    }
    Ok(binary)
}
