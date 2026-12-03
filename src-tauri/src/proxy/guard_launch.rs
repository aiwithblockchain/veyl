//! 代理看门狗的注册与唤醒（`com.veyl.proxyguard`）。
//!
//! plist 静态打进 App 包（`Contents/Library/LaunchAgents/`），用
//! `SMAppService.agent` 注册，归属随 App；系统设置里显示「Veyl」，
//! 不再回退到开发者证书名。
//!
//! 每次 `enable()` 调一次：先迁移旧版写在 `~/Library/LaunchAgents` 的任务，
//! 再注册并确认 launchd 里真有这个 job（BTM 旧记录可能残留成假 `Enabled`），
//! 最后 `kickstart -k` 重启看门狗。`-k` 是必须的：切渠道时
//! 旧看门狗可能还活着并持有另一份 `proxy-lease.lock`，不重启会继续按旧目录
//! 判活、把新渠道刚设好的系统代理还原掉。任何失败都只回报给调用方记日志，
//! 不阻断代理连接。

use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
use veyl_tun::privilege::HelperStatus;

const LABEL: &str = "com.veyl.proxyguard";
/// SMAppService 按完整文件名解析；少了 `.plist` 会报 `Unable to read plist`。
#[cfg(target_os = "macos")]
const PLIST_NAME: &str = "com.veyl.proxyguard.plist";
#[cfg(target_os = "macos")]
const GUARD_BINARY: &str = "veyl-proxy-guard";

/// 旧版运行时写进用户目录的 plist；新版第一次启用代理时清理掉。
fn legacy_plist_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join(format!("{LABEL}.plist"))
}

/// App 包内的 LaunchAgent plist：`<App>.app/Contents/Library/LaunchAgents/…`。
#[cfg(target_os = "macos")]
fn bundle_plist(exe: &Path) -> PathBuf {
    exe.parent()
        .and_then(Path::parent)
        .map(|contents| {
            contents
                .join("Library")
                .join("LaunchAgents")
                .join(PLIST_NAME)
        })
        .unwrap_or_else(|| PathBuf::from(PLIST_NAME))
}

/// 只读注册态，供设置页显示「代理崩溃恢复待批准」。
#[cfg(target_os = "macos")]
pub fn registration_status() -> &'static str {
    veyl_tun::privilege::agent::status(PLIST_NAME).as_str()
}

#[cfg(not(target_os = "macos"))]
pub fn registration_status() -> &'static str {
    "unsupported"
}

#[cfg(target_os = "macos")]
pub fn ensure_running() -> Result<(), String> {
    use std::process::Command;

    use veyl_tun::privilege::agent;

    let exe = std::env::current_exe().map_err(|e| format!("读取当前可执行文件失败：{e}"))?;
    let guard = exe
        .parent()
        .ok_or_else(|| "当前可执行文件没有父目录".to_string())?
        .join(GUARD_BINARY);
    if !guard.is_file() {
        return Err(format!(
            "包里没有看门狗二进制（{}）；崩溃后的代理只能等下次启动恢复",
            guard.display()
        ));
    }
    // 先确认包内 plist 在，再去删旧任务：否则「旧的已删、新的注册不上」。
    let plist = bundle_plist(&exe);
    if !plist.is_file() {
        return Err(format!(
            "包里没有看门狗 plist（{}）；不迁移旧任务，崩溃后的代理只能等下次启动恢复",
            plist.display()
        ));
    }

    remove_legacy_launch_agent();

    registration_outcome(agent::ensure_registered_loaded(PLIST_NAME))?;

    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let output = Command::new("/bin/launchctl")
        .args(["kickstart", "-k", &format!("{domain}/{LABEL}")])
        .output()
        .map_err(|e| format!("执行 launchctl kickstart -k 失败：{e}"))?;
    if !output.status.success() {
        return Err(format!(
            "launchctl kickstart -k 未成功：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/// 注册结果映射：只有 `Enabled`（且 job 已确认加载）才继续 kickstart。
#[cfg(target_os = "macos")]
fn registration_outcome(result: Result<HelperStatus, String>) -> Result<(), String> {
    match result.map_err(|error| format!("代理看门狗注册失败：{error}"))? {
        HelperStatus::Enabled => Ok(()),
        HelperStatus::RequiresApproval => Err(
            "代理崩溃恢复还在等系统批准；在「系统设置 › 登录项与扩展」里允许 Veyl".into(),
        ),
        other => Err(format!("代理看门狗注册后仍不可用（{}）", other.as_str())),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn ensure_running() -> Result<(), String> {
    Err("代理看门狗只在 macOS 上可用".into())
}

/// 旧版任务（用户级 LaunchAgent，运行时写入）会和新 agent 并存，
/// 产生两条后台项。文件不存在、`bootout` 报没有这个任务都算成功。
#[cfg(target_os = "macos")]
fn remove_legacy_launch_agent() {
    use std::fs;
    use std::process::Command;

    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let plist = legacy_plist_path(Path::new(&home));
    if !plist.is_file() {
        return;
    }

    let _ = Command::new("/bin/launchctl")
        .args([
            "bootout",
            &format!("gui/{}/{LABEL}", unsafe { libc::getuid() }),
        ])
        .output();
    // 旧看门狗还握着单实例锁时，新看门狗会直接退出（退出码 0，KeepAlive
    // 不重启）。job 消失不代表进程已退出：还要看进程本身是否还在。
    // 最多等 1 秒，超时按文档的「并存只是噪音」处理。
    for _ in 0..20 {
        if !job_loaded() && !guard_process_alive() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if let Err(error) = fs::remove_file(&plist) {
        log::warn!("删除旧版看门狗 plist 失败（{}）：{error}", plist.display());
    } else {
        log::info!("已迁移旧版代理看门狗任务（{}）", plist.display());
    }
}

#[cfg(target_os = "macos")]
fn job_loaded() -> bool {
    use std::process::Command;

    Command::new("/bin/launchctl")
        .args([
            "print",
            &format!("gui/{}/{LABEL}", unsafe { libc::getuid() }),
        ])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// 旧看门狗可能作为孤儿进程活着：job 被 bootout 后进程还在，仍握着单实例锁。
#[cfg(target_os = "macos")]
fn guard_process_alive() -> bool {
    use std::process::Command;

    Command::new("/usr/bin/pgrep")
        .args(["-f", GUARD_BINARY])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_plist_uses_a_relative_program_and_no_absolute_paths() {
        let text = include_str!("../../resources/launchd/com.veyl.proxyguard.plist");
        assert!(text.contains("<string>com.veyl.proxyguard</string>"));
        assert!(text.contains("<string>Contents/MacOS/veyl-proxy-guard</string>"));
        assert!(text.contains("<key>SuccessfulExit</key>"));
        for forbidden in [
            "<key>WatchPaths</key>",
            "<key>StandardOutPath</key>",
            "<key>StandardErrorPath</key>",
            "/Users/",
        ] {
            assert!(
                !text.contains(forbidden),
                "包内 plist 不能出现 {forbidden}：它必须对所有用户生效"
            );
        }
    }

    #[test]
    fn the_legacy_plist_is_under_the_user_library() {
        assert_eq!(
            legacy_plist_path(Path::new("/Users/example")),
            PathBuf::from("/Users/example/Library/LaunchAgents/com.veyl.proxyguard.plist")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_bundled_plist_is_resolved_inside_the_app_bundle() {
        let exe = Path::new("/Applications/Veyl.app/Contents/MacOS/veyl");
        assert_eq!(
            bundle_plist(exe),
            PathBuf::from(
                "/Applications/Veyl.app/Contents/Library/LaunchAgents/com.veyl.proxyguard.plist"
            )
        );
    }

    /// 查询本身不能崩；裸测试进程不是 `.app`，状态一定不是 enabled。
    #[cfg(target_os = "macos")]
    #[test]
    fn querying_the_agent_status_outside_a_bundle_is_safe() {
        let status = registration_status();
        assert!(
            [
                "enabled",
                "requires_approval",
                "not_registered",
                "not_found",
                "unsupported"
            ]
            .contains(&status),
            "未知状态：{status}"
        );
        assert_ne!(status, "enabled");
    }

    /// 只有 Enabled（共享 crate 已确认 launchd 里真有 job）才继续 kickstart。
    #[cfg(target_os = "macos")]
    #[test]
    fn an_enabled_registration_returns_ok() {
        assert_eq!(registration_outcome(Ok(HelperStatus::Enabled)), Ok(()));
    }

    /// 待批准必须把用户引到系统设置，否则只会看到「注册失败」。
    #[cfg(target_os = "macos")]
    #[test]
    fn a_pending_registration_points_at_system_settings() {
        let error = registration_outcome(Ok(HelperStatus::RequiresApproval)).unwrap_err();
        assert!(error.contains("系统设置"), "{error}");
    }

    /// 其它状态明确报「不可用」，不再 kickstart。
    #[cfg(target_os = "macos")]
    #[test]
    fn other_registration_statuses_are_reported() {
        for status in [
            HelperStatus::NotRegistered,
            HelperStatus::NotFound,
            HelperStatus::Unsupported,
        ] {
            let error = registration_outcome(Ok(status)).unwrap_err();
            assert!(error.contains("不可用"), "{error}");
            assert!(error.contains(status.as_str()), "{error}");
        }
    }

    /// 共享 crate 的修复失败（如重新注册后仍没有 job）要带着原因冒出来。
    #[cfg(target_os = "macos")]
    #[test]
    fn a_registration_error_keeps_its_reason() {
        let error =
            registration_outcome(Err("重新注册后 launchd 里仍然没有这个任务".into())).unwrap_err();
        assert!(error.contains("代理看门狗注册失败"), "{error}");
        assert!(error.contains("仍然没有"), "{error}");
    }
}
