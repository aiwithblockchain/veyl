//! 用户级 LaunchAgent 的 SMAppService 注册（代理看门狗用）。
//!
//! 与 daemon 版的区别：plist 放在 App 包内 `Contents/Library/LaunchAgents/`，
//! 归属随 App，不再以开发者证书名出现在登录项里。
//!
//! `plist_name` 必须带 `.plist` 后缀：SMAppService 按完整文件名解析，
//! 少了后缀会报 `Unable to read plist`（2026-12-02 实测）。

use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2_foundation::NSString;
use objc2_service_management::SMAppService;

use super::smappservice::map_status;
use super::HelperStatus;

/// 只读查询，不触发注册。
pub fn status(plist_name: &str) -> HelperStatus {
    match service(plist_name) {
        Some(service) => map_status(unsafe { service.status() }),
        None => HelperStatus::Unsupported,
    }
}

/// 没注册就注册，返回注册后的状态。
///
/// 失败只回报给调用方记日志——注册失败不能阻断代理连接。
pub fn ensure_registered(plist_name: &str) -> Result<HelperStatus, String> {
    let Some(service) = service(plist_name) else {
        return Err("这台 macOS 不支持 SMAppService".into());
    };
    match map_status(unsafe { service.status() }) {
        HelperStatus::Enabled | HelperStatus::RequiresApproval => {
            Ok(map_status(unsafe { service.status() }))
        }
        HelperStatus::NotFound | HelperStatus::NotRegistered => {
            unsafe { service.registerAndReturnError() }
                .map_err(|error| error.localizedDescription().to_string())?;
            Ok(map_status(unsafe { service.status() }))
        }
        HelperStatus::Unsupported => Err("SMAppService 注册状态不可用".into()),
    }
}

/// 注册，并确认 launchd 里真的加载了这个 agent 的 job。
///
/// `status()` 只看 BTM 的记录，可能报 `Enabled` 而 launchd 里没有对应 job：
/// 旧版裸 plist 用了同一个 label，覆盖安装后 BTM 的旧记录还在（真机
/// 2026-12-03 实测）。这时注销再注册一次；仍没有就明确报错，不循环。
/// `RequiresApproval` 与其他状态原样返回，由调用方决定怎么提示。
pub fn ensure_registered_loaded(plist_name: &str) -> Result<HelperStatus, String> {
    let label = job_label(plist_name);
    ensure_registered_loaded_with(
        || ensure_registered(plist_name),
        || wait_for_job(&label),
        || unregister(plist_name),
    )
}

/// 决策部分抽成纯函数便于测试；`job_loaded` 在真实路径上带 1 秒轮询窗口。
fn ensure_registered_loaded_with(
    register: impl Fn() -> Result<HelperStatus, String>,
    job_loaded: impl Fn() -> bool,
    unregister: impl Fn() -> Result<(), String>,
) -> Result<HelperStatus, String> {
    match register()? {
        HelperStatus::Enabled if job_loaded() => Ok(HelperStatus::Enabled),
        HelperStatus::Enabled => {
            // BTM 说已启用、launchd 里却没有 job：旧记录残留，注销后重新登记。
            if let Err(error) = unregister() {
                log::warn!("修复 LaunchAgent 注册时注销失败（继续注册）：{error}");
            }
            match register()? {
                HelperStatus::Enabled if job_loaded() => Ok(HelperStatus::Enabled),
                HelperStatus::Enabled => {
                    Err("重新注册后 launchd 里仍然没有这个任务".into())
                }
                other => Ok(other),
            }
        }
        other => Ok(other),
    }
}

/// 当前登录会话里 launchd 有没有加载这个 agent 的 job。
pub fn is_loaded(plist_name: &str) -> bool {
    job_loaded(&job_label(plist_name))
}

/// launchd 的 label 就是 plist 文件名去掉 `.plist` 后缀。
fn job_label(plist_name: &str) -> String {
    plist_name
        .strip_suffix(".plist")
        .unwrap_or(plist_name)
        .to_owned()
}

fn job_loaded(label: &str) -> bool {
    use std::process::Command;

    Command::new("/bin/launchctl")
        .args([
            "print",
            &format!("gui/{}/{label}", unsafe { libc::getuid() }),
        ])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// 注册成功到 job 出现在 `launchctl print` 之间有一小段异步窗口：轮询最多
/// 1 秒再判「缺失」，避免把正常注册误判成残留、白注销一次。
fn wait_for_job(label: &str) -> bool {
    const ATTEMPTS: u32 = 10;
    for attempt in 0..ATTEMPTS {
        if job_loaded(label) {
            return true;
        }
        if attempt + 1 < ATTEMPTS {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    false
}

pub fn unregister(plist_name: &str) -> Result<(), String> {
    let Some(service) = service(plist_name) else {
        return Ok(());
    };
    if matches!(
        map_status(unsafe { service.status() }),
        HelperStatus::NotFound | HelperStatus::NotRegistered
    ) {
        return Ok(());
    }
    unsafe { service.unregisterAndReturnError() }
        .map_err(|error| error.localizedDescription().to_string())
}

fn service(plist_name: &str) -> Option<Retained<SMAppService>> {
    AnyClass::get(c"SMAppService")?;
    let name = NSString::from_str(plist_name);
    Some(unsafe { SMAppService::agentServiceWithPlistName(&name) })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn the_job_label_is_the_plist_name_without_the_suffix() {
        assert_eq!(job_label("com.veyl.cli.proxyguard.plist"), "com.veyl.cli.proxyguard");
        assert_eq!(job_label("com.veyl.cli.autostart.plist"), "com.veyl.cli.autostart");
    }

    /// 真机：status=Enabled 但 launchd 没有 job（旧 label 的 BTM 记录残留）。
    /// 必须注销再注册一次；修复后 job 出现即通过。
    #[test]
    fn an_enabled_status_without_a_job_is_repaired_once() {
        let registers = Cell::new(0);
        let unregisters = Cell::new(0);
        let job_checks = Cell::new(0);
        let result = ensure_registered_loaded_with(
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
        assert_eq!(result, Ok(HelperStatus::Enabled));
        assert_eq!(registers.get(), 2, "只修复一次");
        assert_eq!(unregisters.get(), 1);
    }

    /// job 已加载时不要多此一举注销：正常的第二次启用不该打断看门狗/自启任务。
    #[test]
    fn an_enabled_status_with_a_loaded_job_does_not_reregister() {
        let registers = Cell::new(0);
        let result = ensure_registered_loaded_with(
            || {
                registers.set(registers.get() + 1);
                Ok(HelperStatus::Enabled)
            },
            || true,
            || panic!("job 已加载时不该注销"),
        );
        assert_eq!(result, Ok(HelperStatus::Enabled));
        assert_eq!(registers.get(), 1);
    }

    /// 修复后仍然没有 job：明确报错，不再循环。
    #[test]
    fn a_repair_that_still_has_no_job_is_reported() {
        let registers = Cell::new(0);
        let result = ensure_registered_loaded_with(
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
        let registers = Cell::new(0);
        let job_checks = Cell::new(0);
        let result = ensure_registered_loaded_with(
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
        assert_eq!(result, Ok(HelperStatus::Enabled));
        assert_eq!(registers.get(), 2);
    }

    /// 待批准原样返回，不查 job、不注销：由调用方决定怎么提示。
    #[test]
    fn requires_approval_is_returned_as_is() {
        let result = ensure_registered_loaded_with(
            || Ok(HelperStatus::RequiresApproval),
            || panic!("待批准时不该查 job"),
            || panic!("待批准时不该注销"),
        );
        assert_eq!(result, Ok(HelperStatus::RequiresApproval));
    }

    /// 未注册等其它状态同样原样返回，交给调用方映射提示。
    #[test]
    fn other_statuses_are_returned_as_is() {
        let result = ensure_registered_loaded_with(
            || Ok(HelperStatus::NotFound),
            || panic!("未注册时不该查 job"),
            || panic!("未注册时不该注销"),
        );
        assert_eq!(result, Ok(HelperStatus::NotFound));
    }
}
