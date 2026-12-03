//! 开机自启（FR-13）：平台原生登录项，默认关。
//!
//! 不复用主客户端 `proxy-guard` 的 LaunchAgent——那个是端口守卫，语义不同
//! （技术设计 §3.4）。这里只负责「登录时把本 APP 拉起来」：
//!
//! - macOS：包内 LaunchAgent `com.veyl.cli.autostart`，用
//!   `SMAppService.agent` 注册，归属随 App；系统设置里显示「veyl-cli」，
//!   不再回退到开发者证书名。登录拉起时注入 `VEYL_CLI_AUTOSTART=1`，
//!   应用据此保持窗口隐藏。
//! - Windows：写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。
//!
//! 自启拉起的是同一个可执行文件；已经在运行时由单实例插件唤回窗口。

#[cfg(target_os = "macos")]
use std::path::{Path, PathBuf};

use tauri::AppHandle;
#[cfg(target_os = "macos")]
use veyl_tun::privilege::HelperStatus;

/// 新 agent 的包内 plist 名。
#[cfg(target_os = "macos")]
const PLIST_NAME: &str = "com.veyl.cli.autostart.plist";

/// 登录拉起时注入的环境变量：应用据此判断「这次不用弹窗口」。
pub const AUTOSTART_ENV: &str = "VEYL_CLI_AUTOSTART";
/// 旧版 plist 的参数。迁移期继续认，避免升级后第一次登录弹窗。
pub const AUTOSTART_FLAG: &str = "--autostart";

/// 旧版 plist 的位置：`~/Library/LaunchAgents/<bundle-id>.plist`。
#[cfg(target_os = "macos")]
fn legacy_plist_path(app: &AppHandle) -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(legacy_plist_path_in(
        Path::new(&home),
        app.config().identifier.as_str(),
    ))
}

#[cfg(target_os = "macos")]
fn legacy_plist_path_in(home: &Path, identifier: &str) -> PathBuf {
    home.join("Library/LaunchAgents")
        .join(format!("{identifier}.plist"))
}

/// 本次启动是不是登录项拉起来的。
pub fn launched_at_login() -> bool {
    login_launch_from(
        std::env::var_os(AUTOSTART_ENV).as_deref(),
        std::env::args().skip(1),
    )
}

/// 环境变量或旧参数任一命中都算登录拉起。抽成纯函数便于测试，
/// 也保留旧 plist 的兼容窗口。
fn login_launch_from(
    env: Option<&std::ffi::OsStr>,
    args: impl Iterator<Item = String>,
) -> bool {
    env.is_some_and(|value| value == std::ffi::OsStr::new("1"))
        || args.into_iter().any(|arg| arg == AUTOSTART_FLAG)
}

/// 开机自启是否开着。
///
/// `RequiresApproval` 算开：用户已经开启，系统设置里还有一条待允许的项。
/// `Enabled` 还要 launchd 里真有 job——真机见过 BTM 报 `Enabled` 而 launchd
/// 里没有任务的残留状态，那种状态登录时不会启动。旧版登录项文件还在也算开，
/// 启动时的 `repair` 会把它迁到新 agent。
pub fn is_enabled(app: &AppHandle) -> bool {
    #[cfg(target_os = "macos")]
    {
        use veyl_tun::privilege::agent;

        if registration_counts_as_enabled(agent::status(PLIST_NAME), || {
            agent::is_loaded(PLIST_NAME)
        }) {
            return true;
        }
        legacy_plist_path(app).is_some_and(|path| path.is_file())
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

/// 启动时修一次：旧版把登录项写在用户目录，升级后迁到包内 agent。
///
/// 顺序是「先注册成功再删旧 plist」：注册失败或 job 没被 launchd 加载就保留
/// 旧登录项，下次启动再试；不 bootout 旧 job——如果这次就是它拉起的，
/// bootout 会把当前 App 杀掉。
pub fn repair(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        use veyl_tun::privilege::agent;

        let Some(path) = legacy_plist_path(app) else {
            return;
        };
        if !path.is_file() {
            return;
        }
        match agent::ensure_registered_loaded(PLIST_NAME) {
            Ok(status) if migration_completed(status) => {
                remove_legacy_plist(app);
                log::info!("开机自启已迁移到 SMAppService agent");
            }
            Ok(status) => log::warn!(
                "开机自启迁移暂未完成（{}），保留旧登录项",
                status.as_str()
            ),
            Err(error) => log::warn!("开机自启迁移失败，保留旧登录项：{error}"),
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
    use veyl_tun::privilege::agent;

    if !enabled {
        let result = agent::unregister(PLIST_NAME);
        remove_legacy_plist(app);
        return result;
    }

    let status = agent::ensure_registered_loaded(PLIST_NAME)?;
    if !matches!(
        status,
        HelperStatus::Enabled | HelperStatus::RequiresApproval
    ) {
        return Err(format!("开机自启注册后仍不可用（{}）", status.as_str()));
    }
    if migration_completed(status) {
        remove_legacy_plist(app);
    } else {
        log::info!("开机自启等待系统批准，暂时保留旧登录项");
    }
    Ok(())
}

/// 注册状态是否算「自启开着」：待批准算开着（用户已开启，就差系统允许）；
/// `Enabled` 还要 launchd 里真有 job，否则登录时不会启动。
#[cfg(target_os = "macos")]
fn registration_counts_as_enabled(status: HelperStatus, job_loaded: impl FnOnce() -> bool) -> bool {
    match status {
        HelperStatus::RequiresApproval => true,
        HelperStatus::Enabled => job_loaded(),
        _ => false,
    }
}

/// 只有系统真正放行（`Enabled`，job 已确认加载）才算迁移完成、可以删旧登录项；
/// 待批准时保留旧的，等用户批准后的下一次启动再由 `repair` 收尾，期间旧登录项兜底。
#[cfg(target_os = "macos")]
fn migration_completed(status: HelperStatus) -> bool {
    status == HelperStatus::Enabled
}

/// 删旧版登录项文件，不 bootout：当前进程可能就是这个 job，bootout 会自杀。
#[cfg(target_os = "macos")]
fn remove_legacy_plist(app: &AppHandle) {
    let Some(path) = legacy_plist_path(app) else {
        return;
    };
    match std::fs::remove_file(&path) {
        Ok(()) => log::info!("已删除旧版开机自启登录项（{}）", path.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log::warn!("删除旧版开机自启登录项失败（{}）：{error}", path.display()),
    }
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
    fn bundled_plist_carries_the_agent_contract() {
        let text = include_str!("../resources/launchd/com.veyl.cli.autostart.plist");
        assert!(text.contains("<string>com.veyl.cli.autostart</string>"));
        assert!(text.contains("<string>Contents/MacOS/veyl-cli</string>"));
        assert!(text.contains("<key>VEYL_CLI_AUTOSTART</key>"));
        assert!(text.contains("<string>1</string>"));
        assert!(text.contains("LimitLoadToSessionType"));
        for forbidden in [
            "/Users/",
            "<key>WatchPaths</key>",
            "<key>StandardOutPath</key>",
            "<key>StandardErrorPath</key>",
        ] {
            assert!(
                !text.contains(forbidden),
                "包内 plist 不能出现 {forbidden}：它必须对所有用户生效"
            );
        }
    }

    #[test]
    fn login_launch_detection_accepts_env_and_the_legacy_flag() {
        use std::ffi::OsStr;

        assert!(login_launch_from(
            Some(OsStr::new("1")),
            std::iter::empty()
        ));
        assert!(login_launch_from(
            None,
            vec![AUTOSTART_FLAG.to_string()].into_iter()
        ));
        assert!(!login_launch_from(None, std::iter::empty()));
        assert!(!login_launch_from(
            Some(OsStr::new("0")),
            std::iter::empty()
        ));
    }

    #[test]
    fn the_legacy_plist_is_under_the_user_library() {
        assert_eq!(
            legacy_plist_path_in(Path::new("/Users/example"), "io.example.app"),
            Path::new("/Users/example/Library/LaunchAgents/io.example.app.plist")
        );
    }

    /// 真机见过 BTM 报 `Enabled` 而 launchd 里没有 job：那种残留状态登录时
    /// 不会启动，不能当成「自启开着」。
    #[test]
    fn enabled_only_counts_when_launchd_has_the_job() {
        assert!(registration_counts_as_enabled(HelperStatus::Enabled, || true));
        assert!(!registration_counts_as_enabled(HelperStatus::Enabled, || false));
    }

    /// 待批准算开着，但不该为此去查 job：系统还没放行，job 本来就不在。
    #[test]
    fn pending_approval_counts_as_enabled_without_checking_the_job() {
        assert!(registration_counts_as_enabled(
            HelperStatus::RequiresApproval,
            || panic!("待批准时不该查 job")
        ));
    }

    #[test]
    fn other_statuses_do_not_count_as_enabled() {
        for status in [
            HelperStatus::NotRegistered,
            HelperStatus::NotFound,
            HelperStatus::Unsupported,
        ] {
            assert!(!registration_counts_as_enabled(status, || panic!(
                "未启用时不该查 job"
            )));
        }
    }

    /// 迁移只在系统真正放行后收尾：待批准时旧登录项必须留着兜底。
    #[test]
    fn the_legacy_plist_is_kept_until_the_agent_is_enabled() {
        assert!(migration_completed(HelperStatus::Enabled));
        assert!(!migration_completed(HelperStatus::RequiresApproval));
        assert!(!migration_completed(HelperStatus::NotRegistered));
        assert!(!migration_completed(HelperStatus::NotFound));
    }
}
