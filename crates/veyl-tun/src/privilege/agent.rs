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
