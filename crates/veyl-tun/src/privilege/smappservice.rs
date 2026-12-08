//! `SMAppService` 实现（macOS 13+）。
//!
//! 需要**签名并打包**的 .app：daemon plist 放在
//! `Veyl.app/Contents/Library/LaunchDaemons/`，helper 与 App 同一个 Team ID 签名。
//!
//! `status()` 的 `.notFound` 表示「系统注册库里还没有这个服务」，**不是**
//! 「bundle 里没有 plist」。注册前、以及 `tauri dev` 出来的未签名二进制上，
//! 这个值都是正常的；只有 `register()` 真的失败才说明装不上。

use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2_foundation::{NSBundle, NSString};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use super::{
    HelperStatus, PrivilegeError, Registration, ERR_HELPER_INSTALL_FAILED, ERR_HELPER_MISSING,
    ERR_TUN_DENIED,
};

pub struct SmAppService;

impl Registration for SmAppService {
    fn kind(&self) -> &'static str {
        "smappservice"
    }

    fn status(&self) -> HelperStatus {
        match service() {
            Some(service) => map_status(unsafe { service.status() }),
            None => HelperStatus::Unsupported,
        }
    }

    fn ensure_registered(&self) -> Result<(), PrivilegeError> {
        let Some(service) = service() else {
            return Err(PrivilegeError::new(
                ERR_HELPER_MISSING,
                "这台机器上的系统版本不支持后台助手，无法接管全部流量",
            )
            .with_detail("SMAppService 需要 macOS 13 或更高"));
        };

        ensure_registered_with(
            map_status(unsafe { service.status() }),
            || {
                unsafe { service.registerAndReturnError() }
                    .map_err(|error| error.localizedDescription().to_string())
            },
            || map_status(unsafe { service.status() }),
        )
    }

    fn unregister(&self) -> Result<(), PrivilegeError> {
        let Some(service) = service() else {
            return Ok(());
        };
        // 先看状态：压根没注册、或 bundle 里没有 plist，卸载就是幂等成功。
        // 不能只靠错误文案——系统语言一变，`not found` 还认不认得出来全靠运气。
        if matches!(
            map_status(unsafe { service.status() }),
            HelperStatus::NotFound | HelperStatus::NotRegistered
        ) {
            return Ok(());
        }

        match unsafe { service.unregisterAndReturnError() } {
            Ok(()) => Ok(()),
            Err(error) => {
                // 失败后状态已经不在了：并发卸载或状态滞后，对调用方同样是成功。
                // Apple 没有为 SMAppServiceErrorDomain 公开错误码，状态才是主判据。
                if matches!(
                    map_status(unsafe { service.status() }),
                    HelperStatus::NotFound | HelperStatus::NotRegistered
                ) {
                    return Ok(());
                }
                let domain = error.domain().to_string();
                let text = error.localizedDescription().to_string();
                // 最后兜底：同域、且文案明确表示「没找到」。
                // 前两步都没有结论时才用，避免把真正的失败当成成功。
                if domain == "SMAppServiceErrorDomain"
                    && (text.contains("not found") || text.contains("JobNotFound"))
                {
                    return Ok(());
                }
                Err(PrivilegeError::new(
                    ERR_HELPER_INSTALL_FAILED,
                    "移除后台助手失败",
                )
                .with_detail(format!(
                    "{domain}:{}: {text}",
                    error.code()
                )))
            }
        }
    }

    fn repair_registration(&self) -> Result<(), PrivilegeError> {
        // 两个连接同时自愈时，并发 unregister/register 会互相踩（把一个刚
        // 注册好的服务又注销掉）。进程内串行化即可：注册是全局系统状态。
        let _guard = REPAIR_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(service) = service() else {
            return Err(PrivilegeError::new(
                ERR_HELPER_MISSING,
                "这台机器上的系统版本不支持后台助手，无法接管全部流量",
            )
            .with_detail("SMAppService 需要 macOS 13 或更高"));
        };

        let register = || {
            unsafe { service.registerAndReturnError() }
                .map_err(|error| error.localizedDescription().to_string())
        };
        let unregister = || {
            unsafe { service.unregisterAndReturnError() }
                .map_err(|error| error.localizedDescription().to_string())
        };
        repair_registration_with(
            map_status(unsafe { service.status() }),
            register,
            unregister,
            || map_status(unsafe { service.status() }),
        )
    }
}

fn denied(message: impl Into<String>) -> PrivilegeError {
    PrivilegeError::new(ERR_TUN_DENIED, message)
}

/// 待批准时的人话。App 显示名由 identity 注入，主 App 与 veyl-cli 各自取自己的名字。
fn approval_message() -> String {
    format!(
        "需要在「系统设置 › 登录项与扩展」里允许 {} 的后台助手",
        crate::identity::app_display_name()
    )
}

/// 进程内串行化注册修复：两个并发自愈同时 unregister/register 会互相踩。
static REPAIR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 注册分支的判定逻辑，与 Objective-C 运行时隔开，便于直接用伪造状态覆盖。
///
/// `NotFound` 与 `NotRegistered` **必须走同一条分支**。`.notFound` 的语义是
/// 「系统注册库里还没有这个服务」，不是「bundle 里没有 plist」：注册前即使
/// plist 放对了，`status()` 也常常返回 `.notFound`。把它当成「安装包里没有」
/// 会直接短路，`register()` 永远调不到，用户也永远看不到授权提示。
///
/// `register` 的 `Err` 是系统给的 `localizedDescription`；`recheck` 在注册之后
/// 重新读一次状态——注册前的结论不能复用。
fn ensure_registered_with(
    initial: HelperStatus,
    register: impl FnOnce() -> Result<(), String>,
    recheck: impl FnOnce() -> HelperStatus,
) -> Result<(), PrivilegeError> {
    match initial {
        HelperStatus::Enabled => Ok(()),
        HelperStatus::RequiresApproval => Err(denied(approval_message())),
        HelperStatus::NotRegistered | HelperStatus::NotFound => {
            // 注册本身可能直接抛出，也可能注册成功但停在 RequiresApproval。
            if let Err(detail) = register() {
                return registration_failed(detail, "安装后台助手失败", recheck);
            }
            after_registration(recheck())
        }
        HelperStatus::Unsupported => Err(PrivilegeError::new(
            ERR_HELPER_MISSING,
            "这台机器上的系统版本不支持后台助手",
        )),
    }
}

/// 注册动作返回成功后，按重读到的状态决定下一步。
fn after_registration(status: HelperStatus) -> Result<(), PrivilegeError> {
    match status {
        HelperStatus::Enabled => Ok(()),
        HelperStatus::RequiresApproval => Err(denied(approval_message())),
        // 注册返回成功但状态还是没变：系统拒绝了这份 plist（位置、
        // BundleProgram、签名），这仍然是安装问题，要带上当时的状态。
        other => Err(PrivilegeError::new(
            ERR_HELPER_INSTALL_FAILED,
            "后台助手安装后仍然不可用",
        )
        .with_detail(format!("注册后状态：{}", other.as_str()))),
    }
}

/// 注册抛错后按重读到的状态决定下一步。
///
/// 抛错不等于没登记：真机 2026-12-08 上 `register()` 报 "Operation not
/// permitted"，同一秒 backgroundtaskmanagementd 记 `should post approval=true`
/// ——系统其实已经登记、在等用户允许。直接报「安装失败」会把用户送去重装，
/// 所以先重读状态：停在待批准就按权限处理，已启用就按成功，状态没变才算装不上。
fn registration_failed(
    detail: String,
    message: &'static str,
    recheck: impl FnOnce() -> HelperStatus,
) -> Result<(), PrivilegeError> {
    match recheck() {
        HelperStatus::RequiresApproval => Err(denied(approval_message()).with_detail(detail)),
        HelperStatus::Enabled => Ok(()),
        _ => Err(PrivilegeError::new(ERR_HELPER_INSTALL_FAILED, message).with_detail(detail)),
    }
}

/// 「注册表说 Enabled，实际通道却连不上」时的修复。
///
/// 真机证据（2026-12-03）：`sudo launchctl bootout system/<label>` 之后，
/// launchd 里已经没有 job（`launchctl print` 查不到），但 `sfltool dumpbtm`
/// 与 `SMAppService.status()` 仍报 enabled。此时 `ensure_registered()` 直接
/// 放过，XPC 连接被拒（Connection invalid）。
///
/// 所以 `Enabled` 分支不能只依赖 `ensure_registered`：
/// 1. 先试一次 `register()`——某些不一致状态下它会重建 job；
/// 2. 失败则 `unregister()` → `register()`。注销报错**不拦**后续注册：
///    job 本来就不存在，注销失败很可能是同一个不一致造成的。
///
/// 非 `Enabled` 的状态与 `ensure_registered_with` 完全一致：只注册并返回状态/错误，
/// 不打开系统设置。
fn repair_registration_with(
    initial: HelperStatus,
    register: impl Fn() -> Result<(), String>,
    unregister: impl Fn() -> Result<(), String>,
    recheck: impl Fn() -> HelperStatus,
) -> Result<(), PrivilegeError> {
    if initial != HelperStatus::Enabled {
        return ensure_registered_with(initial, register, recheck);
    }

    if register().is_ok() {
        return after_registration(recheck());
    }
    if let Err(detail) = unregister() {
        log::debug!("修复注册时注销报错（继续尝试注册）：{detail}");
    }
    match register() {
        Ok(()) => after_registration(recheck()),
        Err(detail) => registration_failed(detail, "修复后台助手注册失败", recheck),
    }
}

/// 类不存在＝系统版本低于 13。直接在 nil 上发消息是 UB，所以必须先查。
fn service() -> Option<Retained<SMAppService>> {
    AnyClass::get(c"SMAppService")?;
    let name = NSString::from_str(crate::identity::daemon_plist());
    Some(unsafe { SMAppService::daemonServiceWithPlistName(&name) })
}

/// 只调一次系统的 `register()`：不做状态判定、不打开系统设置。
///
/// 给提前注册用（`privilege::prepare`）；连接路径仍走 `ensure_registered_with`。
/// 两条都**不打开系统设置**：打开只由界面的按钮命令负责。
pub(super) fn register_once() -> Result<(), String> {
    let Some(service) = service() else {
        return Err("SMAppService 需要 macOS 13 或更高".into());
    };
    unsafe { service.registerAndReturnError() }
        .map_err(|error| error.localizedDescription().to_string())
}

pub(super) fn map_status(status: SMAppServiceStatus) -> HelperStatus {
    match status {
        SMAppServiceStatus::Enabled => HelperStatus::Enabled,
        SMAppServiceStatus::RequiresApproval => HelperStatus::RequiresApproval,
        SMAppServiceStatus::NotFound => HelperStatus::NotFound,
        SMAppServiceStatus::NotRegistered => HelperStatus::NotRegistered,
        _ => HelperStatus::Unsupported,
    }
}

/// 把用户送到能点「允许」的那一页。
pub(crate) fn open_login_items() {
    if AnyClass::get(c"SMAppService").is_none() {
        return;
    }
    unsafe { SMAppService::openSystemSettingsLoginItems() }
}

/// 当前进程的 main bundle 是不是一个 `.app`。
///
/// `daemonServiceWithPlistName` 按 main bundle 解析 daemon plist：裸二进制
/// （`npm run tauri dev` 出的 `target/debug/veyl`）没有 `.app` 外壳，系统找到的
/// 是另一个 bundle，`status()` 永远不会是 `Enabled`，`register()` 也装不上。
/// 这种情况下去系统设置点「允许」不会有用，必须先告诉用户换打包后的 App。
pub fn runs_in_app_bundle() -> bool {
    let bundle = NSBundle::mainBundle();
    let path = bundle.bundlePath();
    bundle_path_is_app(&path.to_string())
}

/// 判据单独拿出来，便于直接对路径单测。
pub fn bundle_path_is_app(path: &str) -> bool {
    path.trim_end_matches('/').ends_with(".app")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// 真机根因：`.notFound` 被当成「包里没有 plist」时，`register()` 永远调不到，
    /// 用户也永远看不到授权提示。
    #[test]
    fn not_found_still_goes_through_registration() {
        let registered = Cell::new(false);
        let result = ensure_registered_with(
            HelperStatus::NotFound,
            || {
                registered.set(true);
                Ok(())
            },
            || HelperStatus::Enabled,
        );
        assert!(result.is_ok());
        assert!(registered.get(), "NotFound 必须走 register()");
    }

    /// 两个「还没注册」的状态走同一条分支，语义上不可分叉。
    #[test]
    fn not_registered_follows_the_same_branch() {
        let registered = Cell::new(false);
        assert!(ensure_registered_with(
            HelperStatus::NotRegistered,
            || {
                registered.set(true);
                Ok(())
            },
            || HelperStatus::Enabled,
        )
        .is_ok());
        assert!(registered.get());
    }

    /// 注册真的失败时，报安装失败并带上系统给的原因，
    /// 不能再退回「安装包里没有找到后台助手」——那句话是错的。
    #[test]
    fn a_failed_registration_reports_the_system_error() {
        let error = ensure_registered_with(
            HelperStatus::NotFound,
            || Err("Operation not permitted".to_string()),
            || HelperStatus::NotFound,
        )
        .unwrap_err();
        assert_eq!(error.code, ERR_HELPER_INSTALL_FAILED);
        assert_eq!(error.detail.as_deref(), Some("Operation not permitted"));
        assert!(!error.message.contains("安装包里没有"));
    }

    /// 真机 2026-12-08：`register()` 报 "Operation not permitted"，但系统其实
    /// 已经登记、正在等用户允许（同一秒 `backgroundtaskmanagementd` 记
    /// `should post approval=true`）。重读状态为待批准 → 走授权引导，
    /// 不能报「安装失败」把用户送去重装。
    #[test]
    fn a_register_error_that_leaves_the_helper_awaiting_approval_is_tun_denied() {
        let error = ensure_registered_with(
            HelperStatus::NotFound,
            || Err("The operation couldn't be completed. Operation not permitted".to_string()),
            || HelperStatus::RequiresApproval,
        )
        .unwrap_err();
        assert_eq!(error.code, ERR_TUN_DENIED);
        assert!(error.message.contains("登录项与扩展"));
        assert_eq!(
            error.detail.as_deref(),
            Some("The operation couldn't be completed. Operation not permitted"),
            "系统原文要保留给排障"
        );
    }

    /// 抛错但重读到已启用：系统侧其实已经装好，按成功处理，不能误报安装失败。
    #[test]
    fn a_register_error_that_finds_the_helper_enabled_is_success() {
        assert!(ensure_registered_with(
            HelperStatus::NotFound,
            || Err("Operation not permitted".to_string()),
            || HelperStatus::Enabled,
        )
        .is_ok());
    }

    /// 注册成功但停在审批态：只返回 `tun_denied`，**不打开系统设置**（由界面按钮负责）。
    #[test]
    fn approval_after_registration_returns_tun_denied_without_opening_settings() {
        let error = ensure_registered_with(
            HelperStatus::NotFound,
            || Ok(()),
            || HelperStatus::RequiresApproval,
        )
        .unwrap_err();
        assert_eq!(error.code, ERR_TUN_DENIED);
        assert!(error.message.contains("登录项与扩展"));
    }

    /// 注册返回成功但状态没变：系统拒绝了这份 plist，算安装失败。
    #[test]
    fn a_registration_that_leaves_the_status_unchanged_is_an_install_failure() {
        let error = ensure_registered_with(
            HelperStatus::NotFound,
            || Ok(()),
            || HelperStatus::NotFound,
        )
        .unwrap_err();
        assert_eq!(error.code, ERR_HELPER_INSTALL_FAILED);
        assert!(
            error.detail.as_deref().unwrap_or("").contains("not_found"),
            "{:?}",
            error.detail
        );
    }

    #[test]
    fn an_enabled_helper_is_never_registered_again() {
        assert!(ensure_registered_with(
            HelperStatus::Enabled,
            || panic!("已启用时不该重复注册"),
            || panic!("已启用时不该再读状态"),
        )
        .is_ok());
    }

    // -----------------------------------------------------------------------
    // 注册与系统状态不一致时的修复
    // -----------------------------------------------------------------------

    /// Enabled 分支先试 register：某些不一致状态下它会直接把 job 建回来。
    #[test]
    fn a_mismatched_enabled_status_is_repaired_by_registering_first() {
        let registered = Cell::new(0);
        let unregistered = Cell::new(0);
        let result = repair_registration_with(
            HelperStatus::Enabled,
            || {
                registered.set(registered.get() + 1);
                Ok(())
            },
            || {
                unregistered.set(unregistered.get() + 1);
                Ok(())
            },
            || HelperStatus::Enabled,
        );
        assert!(result.is_ok());
        assert_eq!(registered.get(), 1);
        assert_eq!(unregistered.get(), 0, "register 成功时不必注销");
    }

    /// register 报「已注册」时退回注销 + 注册（真机 bootout 后的不一致）。
    #[test]
    fn a_register_that_fails_falls_back_to_unregister_then_register() {
        let registered = Cell::new(0);
        let unregistered = Cell::new(0);
        let result = repair_registration_with(
            HelperStatus::Enabled,
            || {
                registered.set(registered.get() + 1);
                if registered.get() == 1 {
                    Err("already registered".into())
                } else {
                    Ok(())
                }
            },
            || {
                unregistered.set(unregistered.get() + 1);
                Ok(())
            },
            || HelperStatus::Enabled,
        );
        assert!(result.is_ok());
        assert_eq!(registered.get(), 2);
        assert_eq!(unregistered.get(), 1);
    }

    /// 注销也报错时不拦第二次注册：job 本来就不存在，注销失败是同一个不一致。
    #[test]
    fn a_failed_unregister_does_not_block_the_second_register() {
        let registered = Cell::new(0);
        let result = repair_registration_with(
            HelperStatus::Enabled,
            || {
                registered.set(registered.get() + 1);
                if registered.get() == 1 {
                    Err("already registered".into())
                } else {
                    Ok(())
                }
            },
            || Err("JobNotFound".into()),
            || HelperStatus::Enabled,
        );
        assert!(result.is_ok());
        assert_eq!(registered.get(), 2);
    }

    /// 两次注册都失败（例如 Apple Development 签名下的 EPERM）：安装失败，
    /// 不能退化成超时，并保留系统给的原因。
    #[test]
    fn a_repair_that_never_registers_is_an_install_failure() {
        let error = repair_registration_with(
            HelperStatus::Enabled,
            || Err("Operation not permitted".into()),
            || Ok(()),
            || HelperStatus::NotFound,
        )
        .unwrap_err();
        assert_eq!(error.code, ERR_HELPER_INSTALL_FAILED);
        assert_eq!(error.detail.as_deref(), Some("Operation not permitted"));
    }

    /// 修复路径同样按重读状态分流：register 抛错但系统已转为待批准 → `tun_denied`。
    #[test]
    fn a_repair_error_that_leaves_the_helper_awaiting_approval_is_tun_denied() {
        let error = repair_registration_with(
            HelperStatus::Enabled,
            || Err("Operation not permitted".into()),
            || Ok(()),
            || HelperStatus::RequiresApproval,
        )
        .unwrap_err();
        assert_eq!(error.code, ERR_TUN_DENIED);
        assert_eq!(error.detail.as_deref(), Some("Operation not permitted"));
    }

    /// 修复后停在待批准：返回 `tun_denied`，同样不打开系统设置。
    #[test]
    fn a_repair_that_needs_approval_returns_tun_denied_without_opening_settings() {
        let error = repair_registration_with(
            HelperStatus::Enabled,
            || Ok(()),
            || Ok(()),
            || HelperStatus::RequiresApproval,
        )
        .unwrap_err();
        assert_eq!(error.code, ERR_TUN_DENIED);
    }

    #[test]
    fn status_mapping_covers_every_constant() {
        assert_eq!(map_status(SMAppServiceStatus::Enabled), HelperStatus::Enabled);
        assert_eq!(
            map_status(SMAppServiceStatus::RequiresApproval),
            HelperStatus::RequiresApproval
        );
        assert_eq!(
            map_status(SMAppServiceStatus::NotFound),
            HelperStatus::NotFound
        );
        assert_eq!(
            map_status(SMAppServiceStatus::NotRegistered),
            HelperStatus::NotRegistered
        );
        assert_eq!(map_status(SMAppServiceStatus(99)), HelperStatus::Unsupported);
    }

    /// 未签名、未打包的构建里拿到的一定不是 `Enabled`。
    /// 这条同时证明「查询本身不会崩」——在 `tauri dev` 的二进制上真跑过。
    #[test]
    fn querying_status_outside_a_signed_bundle_is_safe() {
        let status = SmAppService.status();
        eprintln!("SMAppService status = {}", status.as_str());
        assert!(
            !status.is_ready(),
            "没打包没签名时不该报 ready，实际是 {}",
            status.as_str()
        );
    }

    #[test]
    fn kind_is_stable() {
        assert_eq!(SmAppService.kind(), "smappservice");
    }

    /// 打包后的 App 才注册得上 daemon；裸二进制必须被认出来。
    #[test]
    fn only_an_app_bundle_counts_as_packaged() {
        assert!(bundle_path_is_app("/Applications/Veyl.app"));
        assert!(bundle_path_is_app("/Applications/Veyl.app/"));
        assert!(bundle_path_is_app("/Users/x/build/Veyl.app"));
        assert!(!bundle_path_is_app(
            "/Users/x/ai/veyl/src-tauri/target/debug"
        ));
        assert!(!bundle_path_is_app(
            "/Users/x/ai/veyl/src-tauri/target/debug/veyl"
        ));
    }

    /// 测试进程本身就是裸二进制：真实检测必须返回「未打包」。
    #[test]
    fn the_test_binary_runs_outside_an_app_bundle() {
        assert!(!runs_in_app_bundle());
    }
}
