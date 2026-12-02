//! 开机自启（FR-13）：平台原生登录项，默认关。
//!
//! 不复用主客户端 `proxy-guard` 的 LaunchAgent——那个是端口守卫，语义不同
//! （技术设计 §3.4）。这里只负责「登录时把本 APP 拉起来」：
//!
//! - macOS：写 `~/Library/LaunchAgents/<bundle-id>.plist`（`RunAtLoad` + Aqua 会话）；
//! - Windows：写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。
//!
//! 自启拉起的是同一个可执行文件；已经在运行时由单实例插件唤回窗口。

#[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
use std::path::{Path, PathBuf};

use tauri::AppHandle;

/// mac 的登录项文件名（也是 launchd Label）。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn launch_agent_label(app: &AppHandle) -> String {
    app.config().identifier.clone()
}

#[cfg(target_os = "macos")]
fn launch_agent_path(app: &AppHandle) -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join("Library/LaunchAgents")
            .join(format!("{}.plist", launch_agent_label(app))),
    )
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn current_executable() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("定位应用可执行文件失败：{error}"))
}

/// 登录项拉起时带的参数：应用据此判断「这次不用弹窗口」。
///
/// plist 里直接拉起可执行文件，和用户手动点开没有区别；不靠这个参数区分，
/// 每次登录都会当面弹一个窗口。
pub const AUTOSTART_FLAG: &str = "--autostart";

/// 本次启动是不是登录项拉起来的。
pub fn launched_at_login() -> bool {
    std::env::args().skip(1).any(|arg| arg == AUTOSTART_FLAG)
}

/// 开机自启是否开着。以「登录项文件在且指向当前可执行文件」为准：
/// APP 被移动后旧路径失效，这里要如实报未开启。
pub fn is_enabled(app: &AppHandle) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Some(path) = launch_agent_path(app) else {
            return false;
        };
        let Ok(contents) = std::fs::read_to_string(&path) else {
            return false;
        };
        match current_executable() {
            Ok(exe) => contents.contains(xml_escape(&exe.to_string_lossy()).as_str()),
            Err(_) => true,
        }
    }
    #[cfg(target_os = "windows")]
    {
        crate::autostart::windows_impl::is_enabled(app)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = app;
        false
    }
}

pub fn set_enabled(app: &AppHandle, enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        macos_set_enabled(app, enabled)
    }
    #[cfg(target_os = "windows")]
    {
        crate::autostart::windows_impl::set_enabled(app, enabled)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (app, enabled);
        Err("这个平台还不支持开机自启".into())
    }
}

/// 启动时修一次：上次开着、但 APP 被移动过，把登录项里的路径改到当前位置。
pub fn repair(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let Some(path) = launch_agent_path(app) else {
            return;
        };
        if !path.exists() {
            return;
        }
        let Ok(contents) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(exe) = current_executable() else {
            return;
        };
        if !contents.contains(xml_escape(&exe.to_string_lossy()).as_str()) {
            let _ = write_launch_agent(&path, &launch_agent_label(app), &exe);
            log::info!("开机自启的登录项已指向新的应用位置");
        }
    }
    #[cfg(target_os = "windows")]
    {
        crate::autostart::windows_impl::repair(app);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = app;
    }
}

#[cfg(target_os = "macos")]
fn macos_set_enabled(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let Some(path) = launch_agent_path(app) else {
        return Err("找不到用户主目录，没法写登录项".into());
    };
    if !enabled {
        match std::fs::remove_file(&path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("删不掉登录项：{error}")),
        }
    }
    let exe = current_executable()?;
    write_launch_agent(&path, &launch_agent_label(app), &exe)
}

#[cfg(target_os = "macos")]
fn write_launch_agent(path: &Path, label: &str, exe: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("建不了 LaunchAgents 目录：{error}"))?;
    }
    let plist = render_plist(label, &exe.to_string_lossy());
    let temp = path.with_extension("plist.tmp");
    std::fs::write(&temp, plist).map_err(|error| format!("写不了登录项：{error}"))?;
    std::fs::rename(&temp, path).map_err(|error| format!("装不上登录项：{error}"))?;
    Ok(())
}

/// plist 里只放最小字段：登录时拉起、只在图形会话里生效。
///
/// 参数里带 `--autostart`，应用据此保持窗口隐藏（见 `launched_at_login`）。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn render_plist(label: &str, executable: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{executable}</string>
		<string>{flag}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
</dict>
</plist>
"#,
        label = xml_escape(label),
        executable = xml_escape(executable),
        flag = AUTOSTART_FLAG,
    )
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use tauri::AppHandle;

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    fn value_name(app: &AppHandle) -> String {
        app.config().identifier.clone()
    }

    /// 启动项里登记的完整命令行：路径带引号，空格目录不会被拆开。
    fn command_line(exe: &std::path::Path) -> String {
        format!("\"{}\"", exe.display())
    }

    fn registered(app: &AppHandle) -> Option<String> {
        let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey(RUN_KEY)
            .ok()?;
        key.get_value::<String, _>(&value_name(app)).ok()
    }

    pub fn is_enabled(app: &AppHandle) -> bool {
        let Some(value) = registered(app) else {
            return false;
        };
        match std::env::current_exe() {
            // 应用被移动后旧路径失效，如实报未开启（与 macOS 分支口径一致）。
            Ok(exe) => value == command_line(&exe),
            Err(_) => true,
        }
    }

    /// 启动时修一次：上次开着、但 APP 被移动过，把启动项里的路径改到当前位置。
    pub fn repair(app: &AppHandle) {
        let Some(value) = registered(app) else {
            return;
        };
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let expected = command_line(&exe);
        if value == expected {
            return;
        }
        let Ok(key) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey_with_flags(RUN_KEY, winreg::enums::KEY_SET_VALUE)
        else {
            return;
        };
        if key.set_value(&value_name(app), &expected).is_ok() {
            log::info!("开机自启的启动项已指向新的应用位置");
        }
    }

    pub fn set_enabled(app: &AppHandle, enabled: bool) -> Result<(), String> {
        let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey_with_flags(RUN_KEY, winreg::enums::KEY_SET_VALUE)
            .map_err(|error| format!("打不开启动项注册表：{error}"))?;
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|error| format!("定位应用可执行文件失败：{error}"))?;
            key.set_value(&value_name(app), &command_line(&exe))
                .map_err(|error| format!("写不了启动项：{error}"))
        } else {
            match key.delete_value(&value_name(app)) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(format!("删不掉启动项：{error}")),
            }
        }
    }
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod tests {
    use super::*;

    #[test]
    fn plist_carries_the_label_and_escaped_path() {
        let plist = render_plist("io.example.app", "/Applications/A & B.app/Contents/MacOS/a");
        assert!(plist.contains("<string>io.example.app</string>"));
        assert!(plist.contains("/Applications/A &amp; B.app/Contents/MacOS/a"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
        assert!(plist.contains("LimitLoadToSessionType"));
        // 没有这个参数，登录拉起和用户手动点开就没法区分，窗口会在登录时弹出来。
        assert!(plist.contains("<string>--autostart</string>"));
    }

    #[test]
    fn launch_agent_is_written_atomically_and_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("io.example.plist");
        let exe = std::path::Path::new("/Applications/veyl-cli.app/Contents/MacOS/veyl-cli");

        write_launch_agent(&path, "io.example", exe).unwrap();
        let first = std::fs::read_to_string(&path).unwrap();
        assert!(first.contains("/Applications/veyl-cli.app/Contents/MacOS/veyl-cli"));

        // 重写一遍结果一致，且不留临时文件。
        write_launch_agent(&path, "io.example", exe).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
        assert!(!path.with_extension("plist.tmp").exists());
    }
}
