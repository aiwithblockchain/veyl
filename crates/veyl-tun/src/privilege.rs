//! TUN 的提权层：只负责「helper 有没有被系统注册并批准」。
//!
//! 通道本身在 `tun::xpc`（XPC + 对端验签），这里不再有控制文件，
//! 也不再有「用管理员弹窗直接拉进程」的调试通道——那会是一个绕过验签的入口。

use std::sync::Arc;

/// 错误码，与 `docs/design/platform-runtime/design.md`「失败路径」对齐。
pub const ERR_HELPER_MISSING: &str = "helper_missing";
pub const ERR_HELPER_INSTALL_FAILED: &str = "helper_install_failed";
pub const ERR_TUN_DENIED: &str = "tun_denied";
pub const ERR_TUN_START_FAILED: &str = "tun_start_failed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperStatus {
    NotRegistered,
    RequiresApproval,
    Enabled,
    NotFound,
    Unsupported,
}

impl HelperStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            HelperStatus::NotRegistered => "not_registered",
            HelperStatus::RequiresApproval => "requires_approval",
            HelperStatus::Enabled => "enabled",
            HelperStatus::NotFound => "not_found",
            HelperStatus::Unsupported => "unsupported",
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, HelperStatus::Enabled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivilegeError {
    pub code: &'static str,
    pub message: String,
    pub detail: Option<String>,
}

impl PrivilegeError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// 权限类失败**不是**网络故障（`docs/design/platform-runtime/design.md`「失败路径」）。
    pub fn is_permission_problem(&self) -> bool {
        matches!(
            self.code,
            ERR_HELPER_MISSING | ERR_HELPER_INSTALL_FAILED | ERR_TUN_DENIED
        )
    }
}

impl std::fmt::Display for PrivilegeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for PrivilegeError {}

pub trait Registration: Send + Sync {
    fn kind(&self) -> &'static str;
    fn status(&self) -> HelperStatus;
    /// 注册并等待用户批准。用户拒绝时是 `tun_denied`，只给重试。
    fn ensure_registered(&self) -> Result<(), PrivilegeError>;
    /// 卸载路径专用。
    fn unregister(&self) -> Result<(), PrivilegeError>;
    /// 修复注册：用于「注册表说 Enabled，但实际通道连不上」的不一致。
    ///
    /// 默认实现是「注销 → 确保注册」，适用于注册状态可信的平台；macOS 会覆盖，
    /// 因为 `.enabled` 与 launchd 是否有 job 并不总是一致。
    fn repair_registration(&self) -> Result<(), PrivilegeError> {
        self.unregister().and_then(|()| self.ensure_registered())
    }
}

pub fn select() -> Arc<dyn Registration> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(smappservice::SmAppService)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(Unsupported)
    }
}

/// 把用户送到能点「允许」的那一页。
///
/// 首次连接返回 `tun_denied` / `requires_approval` 时，界面调用这个入口，
/// 用户批准后**原地重试连接**即可——重新调用连接命令会再走一次
/// `ensure_registered()`，没有任何状态会挡住第二次。
pub fn open_login_items() {
    #[cfg(target_os = "macos")]
    smappservice::open_login_items();
}

/// 注销后台助手。App 内的「卸载助手」入口调用这里。
///
/// 没注册过也算成功（幂等）；真正的失败返回 `helper_install_failed`。
pub fn unregister_helper() -> Result<(), PrivilegeError> {
    select().unregister()
}

/// 切到 Tun 模式前提前注册后台助手（`tun_helper_prepare`）：只补「注册」这一件事。
///
/// 不复用 `ensure_registered_with`：它会按注册态分支并判失败，提前准备只要能注册
/// 就先注册。这里同样不弹任何东西（打开系统设置只由界面按钮命令负责），也不重复
/// 注册已注册的服务；注册失败只记日志，返回重读后的状态，由界面自己决定下一步。
pub fn prepare() -> HelperStatus {
    #[cfg(target_os = "macos")]
    {
        let registration = select();
        prepare_with(
            registration.status(),
            smappservice::register_once,
            || registration.status(),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        HelperStatus::Unsupported
    }
}

/// 提前注册的判定接缝（与 `ensure_registered_with` 平行，便于用伪造状态单测）。
///
/// 只有「没注册」才会调一次 `register`；`RequiresApproval` / `Enabled` /
/// `Unsupported` 都是直接返回，既不注册也不打开系统设置。
/// 注册前读到的状态不能复用，所以无论注册成功与否都重读一次。
#[cfg(any(target_os = "macos", test))]
fn prepare_with(
    initial: HelperStatus,
    register: impl FnOnce() -> Result<(), String>,
    recheck: impl FnOnce() -> HelperStatus,
) -> HelperStatus {
    match initial {
        HelperStatus::NotRegistered | HelperStatus::NotFound => {
            if let Err(detail) = register() {
                log::warn!("提前注册后台助手失败：{detail}");
            }
            recheck()
        }
        other => other,
    }
}

#[cfg(not(target_os = "macos"))]
pub struct Unsupported;

#[cfg(not(target_os = "macos"))]
impl Registration for Unsupported {
    fn kind(&self) -> &'static str {
        "unsupported"
    }
    fn status(&self) -> HelperStatus {
        HelperStatus::Unsupported
    }
    fn ensure_registered(&self) -> Result<(), PrivilegeError> {
        Err(PrivilegeError::new(
            ERR_HELPER_MISSING,
            "这个平台上还不支持接管全部流量",
        ))
    }
    fn unregister(&self) -> Result<(), PrivilegeError> {
        Ok(())
    }
}

/// App 不在 `/Applications` 时，LaunchDaemon 的开机自举不保证。
/// 这不是错误，但必须在失败时告诉用户，而不是让他对着 `helper_missing` 猜。
pub fn app_location_hint() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    if exe.starts_with("/Applications/") {
        None
    } else {
        Some("把 Veyl 拖到「应用程序」文件夹后，接管全部流量才能用".into())
    }
}

#[cfg(target_os = "macos")]
pub mod agent;
#[cfg(target_os = "macos")]
pub mod smappservice;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_enabled_counts_as_ready() {
        assert!(HelperStatus::Enabled.is_ready());
        assert!(!HelperStatus::RequiresApproval.is_ready());
        assert!(!HelperStatus::NotRegistered.is_ready());
        assert!(!HelperStatus::NotFound.is_ready());
        assert!(!HelperStatus::Unsupported.is_ready());
    }

    #[test]
    fn permission_errors_are_not_reported_as_network_problems() {
        for code in [ERR_HELPER_MISSING, ERR_HELPER_INSTALL_FAILED, ERR_TUN_DENIED] {
            assert!(PrivilegeError::new(code, "x").is_permission_problem());
        }
        assert!(!PrivilegeError::new(ERR_TUN_START_FAILED, "x").is_permission_problem());
    }

    #[test]
    fn the_location_hint_fires_outside_applications() {
        // 测试二进制在 target/ 下，必然不是 /Applications。
        let hint = app_location_hint().expect("测试运行时不在 /Applications");
        assert!(hint.contains("应用程序"));
    }

    /// 待批准时提前准备只回状态：不重复注册，也不打开系统设置。
    #[test]
    fn prepare_never_registers_or_opens_settings_while_waiting_for_approval() {
        // 两个闭包会同时被传入，不能用 `&mut` 共享计数；`Cell` 只借不可变引用。
        let calls = std::cell::Cell::new(0u32);
        let status = prepare_with(
            HelperStatus::RequiresApproval,
            || {
                calls.set(calls.get() + 1);
                Ok(())
            },
            || {
                calls.set(calls.get() + 1);
                HelperStatus::Enabled
            },
        );
        assert_eq!(status, HelperStatus::RequiresApproval);
        assert_eq!(calls.get(), 0);
    }

    /// 没注册时调一次 register，并返回重读后的状态（可能停在待批准）。
    #[test]
    fn prepare_registers_once_and_returns_the_reread_status() {
        let mut registered = 0;
        let status = prepare_with(
            HelperStatus::NotRegistered,
            || {
                registered += 1;
                Ok(())
            },
            || HelperStatus::RequiresApproval,
        );
        assert_eq!(status, HelperStatus::RequiresApproval);
        assert_eq!(registered, 1);
    }

    /// 注册抛错不 panic：仍返回重读状态，让界面按真实状态引导。
    #[test]
    fn prepare_survives_a_failed_registration() {
        let status = prepare_with(
            HelperStatus::NotFound,
            || Err("bundle 不在 /Applications".into()),
            || HelperStatus::NotFound,
        );
        assert_eq!(status, HelperStatus::NotFound);
    }

    /// 已经可用时零调用：不注册、不重读。
    #[test]
    fn prepare_does_nothing_when_already_enabled() {
        let calls = std::cell::Cell::new(0u32);
        let status = prepare_with(
            HelperStatus::Enabled,
            || {
                calls.set(calls.get() + 1);
                Ok(())
            },
            || {
                calls.set(calls.get() + 1);
                HelperStatus::Enabled
            },
        );
        assert_eq!(status, HelperStatus::Enabled);
        assert_eq!(calls.get(), 0);
    }
}
