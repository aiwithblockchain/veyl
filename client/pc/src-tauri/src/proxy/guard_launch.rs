//! 代理看门狗的注册与唤醒（`com.veyl.cli.proxyguard`）。
//!
//! plist 静态打进 App 包（`Contents/Library/LaunchAgents/`），用
//! `SMAppService.agent` 注册，归属随 App；系统设置里显示「veyl-cli」，
//! 不再回退到开发者证书名。
//!
//! 每次 `enable()` 调一次：先迁移旧版写在 `~/Library/LaunchAgents` 的任务，
//! 再注册（幂等），最后 `kickstart -k` 重启看门狗。任何失败都只回报给调用方
//! 记日志，不阻断代理连接。

use std::path::{Path, PathBuf};

use veyl_tun::privilege::HelperStatus;

const LABEL: &str = "com.veyl.cli.proxyguard";
/// SMAppService 按完整文件名解析；少了 `.plist` 会报 `Unable to read plist`。
const PLIST_NAME: &str = "com.veyl.cli.proxyguard.plist";
const GUARD_BINARY: &str = "veyl-cli-proxy-guard";

/// 旧版运行时写进用户目录的 plist；新版第一次启用代理时清理掉。
fn legacy_plist_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join(format!("{LABEL}.plist"))
}

/// App 包内的 LaunchAgent plist：`<App>.app/Contents/Library/LaunchAgents/…`。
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

pub fn ensure_running(_data_dir: &Path) -> Result<(), String> {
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

    ensure_agent_registered(
        || agent::ensure_registered(PLIST_NAME),
        job_loaded,
        || agent::unregister(PLIST_NAME),
    )?;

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

fn approval_pending() -> String {
    "代理崩溃恢复还在等系统批准；在「系统设置 › 登录项与扩展」里允许 veyl-cli".to_string()
}

/// 确保 BTM 注册与实际 launchd job 一致。
///
/// `SMAppService.status()` 会报 `Enabled`，但 launchd 里可能根本没有这个 job：
/// 旧版 raw LaunchAgent 用同一个 label，BTM 的旧记录还在，覆盖安装后又没有
/// 真正登记包内 plist。真机 2026-12-03：迁移后 `launchctl print` / `kickstart`
/// 都报 `Could not find service "com.veyl.cli.proxyguard"`。
///
/// 所以 `Enabled` 之后还要确认 job 真的加载；没加载就注销再注册**一次**，不循环。
fn ensure_agent_registered(
    register: impl Fn() -> Result<HelperStatus, String>,
    job_loaded: impl Fn() -> bool,
    unregister: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    match register()? {
        HelperStatus::Enabled if job_loaded() => Ok(()),
        HelperStatus::Enabled => {
            // BTM 说启用、launchd 里没有 job：旧记录残留，注销后重新登记。
            if let Err(error) = unregister() {
                log::warn!("修复代理看门狗注册时注销失败（继续注册）：{error}");
            }
            match register()? {
                HelperStatus::Enabled if job_loaded() => Ok(()),
                HelperStatus::Enabled => {
                    Err("重新注册后 launchd 里仍然没有代理看门狗任务".into())
                }
                HelperStatus::RequiresApproval => Err(approval_pending()),
                other => Err(format!("代理看门狗注册后仍不可用（{}）", other.as_str())),
            }
        }
        HelperStatus::RequiresApproval => Err(approval_pending()),
        other => Err(format!("代理看门狗注册后仍不可用（{}）", other.as_str())),
    }
}

/// 旧版任务（用户级 LaunchAgent，运行时写入）会和新 agent 并存，
/// 产生两条后台项。文件不存在、`bootout` 报没有这个任务都算成功。
fn remove_legacy_launch_agent() {
    use std::fs;
    use std::process::Command;

    use veyl_tun::privilege::agent;

    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let plist = legacy_plist_path(Path::new(&home));
    let file_exists = plist.is_file();
    // 新旧 agent 共用同一个 label。没有旧 plist 时 launchd 里加载的 job
    // 很可能是新 agent 自己：只要 BTM 里已注册（Enabled / RequiresApproval /
    // 不支持的平台保守算已注册），就不能 bootout，否则每次 enable 都会把
    // 看门狗自己卸掉，后面的 kickstart 打在空 job 上。
    // 只有 BTM 明确说没注册，才说明这是残留的旧 job，需要清掉。
    let registered = !matches!(
        agent::status(PLIST_NAME),
        HelperStatus::NotRegistered | HelperStatus::NotFound
    );
    if !should_bootout(file_exists, job_loaded(), registered) {
        return;
    }

    let _ = Command::new("/bin/launchctl")
        .args([
            "bootout",
            &format!("gui/{}/{LABEL}", unsafe { libc::getuid() }),
        ])
        .output();
    // 旧看门狗还握着单实例锁时，新看门狗会重试（见 run.rs 的
    // EXIT_LOCK_BUSY），但先等它自然退出一秒，少一轮无谓重启。
    // job 消失不代表进程已退出：还要看进程本身是否还在。
    for _ in 0..20 {
        if !job_loaded() && !guard_process_alive() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if !file_exists {
        log::info!("旧版看门狗任务仍在 launchd 中，已卸载");
        return;
    }
    if let Err(error) = fs::remove_file(&plist) {
        log::warn!("删除旧版看门狗 plist 失败（{}）：{error}", plist.display());
    } else {
        log::info!("已迁移旧版代理看门狗任务（{}）", plist.display());
    }
}

/// 旧 plist 在，必须卸载；没有旧 plist 时，只有 job 还在且 BTM 未注册
/// （说明它是残留的旧 job）才卸载。已注册的新 agent 用同一个 label，不能动。
fn should_bootout(
    legacy_plist_exists: bool,
    job_loaded: bool,
    registration_registered: bool,
) -> bool {
    legacy_plist_exists || (job_loaded && !registration_registered)
}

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
        let text = include_str!("../../resources/launchd/com.veyl.cli.proxyguard.plist");
        assert!(text.contains("<string>com.veyl.cli.proxyguard</string>"));
        assert!(text.contains("<string>Contents/MacOS/veyl-cli-proxy-guard</string>"));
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
            PathBuf::from("/Users/example/Library/LaunchAgents/com.veyl.cli.proxyguard.plist")
        );
    }

    #[test]
    fn the_bundled_plist_is_resolved_inside_the_app_bundle() {
        let exe = Path::new("/Applications/veyl-cli.app/Contents/MacOS/veyl-cli");
        assert_eq!(
            bundle_plist(exe),
            PathBuf::from(
                "/Applications/veyl-cli.app/Contents/Library/LaunchAgents/com.veyl.cli.proxyguard.plist"
            )
        );
    }

    /// 新旧 agent 共用同一个 label：没有旧 plist 时，已注册的 job 是新 agent
    /// 自己，不能 bootout；只有 BTM 未注册的残留旧 job 才清掉。
    #[test]
    fn a_loaded_job_is_booted_out_only_when_it_is_not_the_registered_agent() {
        // 旧 plist 在：总是先卸载再迁移。
        assert!(should_bootout(true, true, true));
        assert!(should_bootout(true, false, false));
        // 没有旧 plist：只有未注册（孤儿旧 job）才卸载。
        assert!(should_bootout(false, true, false));
        assert!(!should_bootout(false, true, true));
        assert!(!should_bootout(false, false, false));
    }

    // -----------------------------------------------------------------------
    // BTM 注册与 launchd job 不一致
    // -----------------------------------------------------------------------

    /// 真机：status=Enabled 但 launchd 没有 job（旧 label 的 BTM 记录残留）。
    /// 必须注销再注册一次；修复后 job 出现即通过。
    #[test]
    fn an_enabled_status_without_a_job_is_repaired_once() {
        use std::cell::Cell;

        let registers = Cell::new(0);
        let unregisters = Cell::new(0);
        let job_checks = Cell::new(0);
        let result = ensure_agent_registered(
            || {
                registers.set(registers.get() + 1);
                Ok(HelperStatus::Enabled)
            },
            || {
                job_checks.set(job_checks.get() + 1);
                job_checks.get() > 1
            },
            || {
                unregisters.set(unregisters.get() + 1);
                Ok(())
            },
        );
        assert!(result.is_ok());
        assert_eq!(registers.get(), 2, "只修复一次");
        assert_eq!(unregisters.get(), 1);
    }

    /// job 已加载时不要多此一举注销：正常的第二次 enable 不该打断看门狗。
    #[test]
    fn an_enabled_status_with_a_loaded_job_does_not_reregister() {
        use std::cell::Cell;

        let registers = Cell::new(0);
        let result = ensure_agent_registered(
            || {
                registers.set(registers.get() + 1);
                Ok(HelperStatus::Enabled)
            },
            || true,
            || panic!("job 已加载时不该注销"),
        );
        assert!(result.is_ok());
        assert_eq!(registers.get(), 1);
    }

    /// 修复后仍然没有 job：明确报错，不再循环。
    #[test]
    fn a_repair_that_still_has_no_job_is_reported() {
        use std::cell::Cell;

        let registers = Cell::new(0);
        let result = ensure_agent_registered(
            || {
                registers.set(registers.get() + 1);
                Ok(HelperStatus::Enabled)
            },
            || false,
            || Ok(()),
        );
        let error = result.unwrap_err();
        assert!(error.contains("仍然没有"), "{error}");
        assert_eq!(registers.get(), 2, "最多注册两次");
    }

    /// 注销报错不拦第二次注册：BTM 的旧记录本来就不完整。
    #[test]
    fn a_failed_unregister_does_not_block_the_repair() {
        use std::cell::Cell;

        let registers = Cell::new(0);
        let job_checks = Cell::new(0);
        let result = ensure_agent_registered(
            || {
                registers.set(registers.get() + 1);
                Ok(HelperStatus::Enabled)
            },
            || {
                job_checks.set(job_checks.get() + 1);
                job_checks.get() > 1
            },
            || Err("Job not found".into()),
        );
        assert!(result.is_ok());
        assert_eq!(registers.get(), 2);
    }

    /// 待批准直接给出登录项提示，不尝试注销或 kickstart。
    #[test]
    fn an_unapproved_registration_is_reported() {
        let result = ensure_agent_registered(
            || Ok(HelperStatus::RequiresApproval),
            || panic!("待批准时不该查 job"),
            || panic!("待批准时不该注销"),
        );
        assert!(result.unwrap_err().contains("系统设置"));
    }
}
