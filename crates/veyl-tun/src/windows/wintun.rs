//! Wintun 适配器的检测与兜底清理。
//!
//! sing-box 被 `TerminateProcess` 结束；Wintun 设备的删除是**异步**的，而且
//! 上一条连接跑得越久、流量越多（`strict_route` 的 WFP 过滤器、活跃连接），
//! 释放越慢。紧接着用同名重新创建会报
//! `create adapter: Cannot create a file when that file already exists |
//!  open existing adapter: Element not found`（2026-11-20 真机复现）。
//!
//! 所以 `start` 之前先等它消失；等不到就清理。清理**只动确定是本产品的死
//! 设备**：
//! - phantom（`CM_PROB_PHANTOM`，不在网卡列表里但仍占着名字）按
//!   `sing-tun` / `sing-box` 设备标记移除——无主设备，删掉无害；
//! - 本产品名字的适配器还活着，只可能是本产品上次异常退出留下的存活设备，
//!   按「名字 → GUID」只删这一个。
//!
//! 两个产品的 sing-box 的 PnP 友好名相同（`sing-tun Tunnel`），**不能**按
//! 名字批量删 present 设备：2026-12-05 真机，veyl-cli 的服务启动时把 veyl
//! 正在使用的 `tun0` 删掉，两个内核先后退出、系统断网。适配器名因此按产品
//! 注入（`identity::tun_interface_name_windows`），不再共用默认的 `tun0`。

use std::ffi::CStr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiCallClassInstaller, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW, SetupDiOpenDevRegKey,
    SetupDiRemoveDevice, SetupDiSetClassInstallParamsW, CM_DEVNODE_STATUS_FLAGS, CM_Get_DevNode_Status,
    CM_PROB, CM_PROB_PHANTOM, CR_NO_SUCH_DEVNODE, CR_SUCCESS, DICS_FLAG_GLOBAL, DIF_REMOVE, DIREG_DRV,
    DI_REMOVEDEVICE_GLOBAL, DN_DRIVER_LOADED, DN_STARTED, GUID_DEVCLASS_NET, HDEVINFO,
    SPDRP_DEVICEDESC, SPDRP_FRIENDLYNAME, SP_DEVINFO_DATA, SP_REMOVEDEVICE_PARAMS,
};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_BUFFER_OVERFLOW, ERROR_INVALID_PARAMETER, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;
use windows_sys::Win32::System::Registry::{RegCloseKey, RegQueryValueExW, HKEY, KEY_READ, REG_SZ};

/// 本产品在 Windows 上的 Wintun 连接名（配置里的 `interface_name`；
/// `GetAdaptersAddresses` 返回的连接名就是它）。由各 APP 的身份注入，
/// 两个产品必须不同，否则一方启动会与另一方的存活隧道撞名。
pub fn adapter_name() -> &'static str {
    crate::identity::tun_interface_name_windows()
}

/// 当前是否有叫这个名字的网络连接（本产品的隧道）。读不到网卡列表时按
/// 「没有」处理：调用方还有超时兜底，不能让一次查询失败挡住连接。
pub fn adapter_present(name: &str) -> bool {
    let mut size: u32 = 16 * 1024;
    for _ in 0..4 {
        let words = (size as usize).div_ceil(8) + 8;
        let mut buffer = vec![0u64; words];
        let mut actual = (words * 8) as u32;
        let result = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER,
                std::ptr::null(),
                buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut actual,
            )
        };
        if result == ERROR_BUFFER_OVERFLOW {
            size = actual;
            continue;
        }
        if result != 0 {
            return false;
        }
        let mut current = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !current.is_null() {
            let friendly = unsafe { (*current).FriendlyName };
            if !friendly.is_null() && unsafe { wide_eq(friendly, name) } {
                return true;
            }
            current = unsafe { (*current).Next };
        }
        return false;
    }
    false
}

/// 连接名 → 适配器 GUID（`{...}`，即 IP Helper API 的 `AdapterName`，
/// 也是设备驱动键里的 `NetCfgInstanceId`）。名字不存在或读不到列表时返回 None。
pub fn adapter_guid_by_name(name: &str) -> Option<String> {
    let mut size: u32 = 16 * 1024;
    for _ in 0..4 {
        let words = (size as usize).div_ceil(8) + 8;
        let mut buffer = vec![0u64; words];
        let mut actual = (words * 8) as u32;
        let result = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER,
                std::ptr::null(),
                buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut actual,
            )
        };
        if result == ERROR_BUFFER_OVERFLOW {
            size = actual;
            continue;
        }
        if result != 0 {
            return None;
        }
        let mut current = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !current.is_null() {
            let friendly = unsafe { (*current).FriendlyName };
            if !friendly.is_null() && unsafe { wide_eq(friendly, name) } {
                let guid = unsafe { (*current).AdapterName };
                if guid.is_null() {
                    return None;
                }
                let guid = unsafe { CStr::from_ptr(guid as *const std::os::raw::c_char) };
                return Some(guid.to_string_lossy().into_owned());
            }
            current = unsafe { (*current).Next };
        }
        return None;
    }
    None
}

/// 等到适配器消失。返回是否在期限内消失。
pub fn wait_until_gone(name: &str, timeout: Duration) -> bool {
    let started = Instant::now();
    loop {
        if !adapter_present(name) {
            return true;
        }
        if started.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// 移除 sing-box 留下的 **phantom** Wintun PnP 设备。`Ok(true)` 表示确实移除了设备。
///
/// 真机确认（2026-11-20）：sing-box 1.14.4 的设备友好名是 `sing-tun Tunnel`，
/// 实例 ID 形如 `SWD\WINTUN\{...}`；进程被结束后它变成 **phantom 设备**
/// （`CM_PROB_PHANTOM`，不在网卡列表里），但仍然占着名字。
///
/// 只移除**非 present** 的匹配设备：两个产品的 PnP 友好名相同，没法按名字
/// 区分主人，present 设备可能正是另一个产品在用的存活隧道，一律跳过。
/// phantom 无主，删掉无害。
pub fn remove_adapter() -> Result<bool, String> {
    unsafe {
        // flags = 0：**连同非 present 的 phantom 设备一起枚举**。
        let set = SetupDiGetClassDevsW(
            &GUID_DEVCLASS_NET,
            std::ptr::null(),
            std::ptr::null_mut(),
            0,
        );
        if set == INVALID_HANDLE_VALUE as isize {
            return Err(format!("打开网络设备列表失败（Win32 {}）", GetLastError()));
        }

        // 先收集再移除：移除设备会让后续枚举的索引失效。
        let mut matches: Vec<SP_DEVINFO_DATA> = Vec::new();
        let mut index = 0u32;
        loop {
            let mut info: SP_DEVINFO_DATA = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, index, &mut info) == 0 {
                break;
            }
            index += 1;

            let friendly = device_property(set, &info, SPDRP_FRIENDLYNAME).unwrap_or_default();
            let description = device_property(set, &info, SPDRP_DEVICEDESC).unwrap_or_default();
            let marker = format!("{friendly} {description}").to_ascii_lowercase();
            // present 的设备可能在跑（另一个产品的存活隧道），只清 phantom。
            if (marker.contains("sing-tun") || marker.contains("sing-box"))
                && !device_is_live(&info)
            {
                matches.push(info);
            }
        }

        let found = !matches.is_empty();
        for info in matches {
            if let Err(code) = remove_device(set, info) {
                SetupDiDestroyDeviceInfoList(set);
                return Err(format!("移除 Wintun 设备失败（Win32 {code}）"));
            }
        }
        SetupDiDestroyDeviceInfoList(set);
        Ok(found)
    }
}

/// 按适配器 GUID 移除**指定的**网络 PnP 设备。`Ok(true)` 表示确实移除了设备。
///
/// 用在「本产品名字的适配器还活着、但主人已经退出」的场景（上次异常退出
/// 留下的存活设备）：只删这一个设备，**绝不按名字批量删**——两个产品的
/// PnP 友好名相同，批量删会误杀另一个产品正在使用的隧道。GUID 来自
/// [`adapter_guid_by_name`]。
///
/// 匹配 GUID 之外还要求设备的 friendly/description 命中 `sing-tun` /
/// `sing-box` 标记（与 [`remove_adapter`] 同一判据）：用户把物理网卡或第三方
/// 设备改名成我们的连接名时，不会因为 GUID 恰好对上就被删掉。
pub fn remove_adapter_by_instance_id(guid: &str) -> Result<bool, String> {
    unsafe {
        let set = SetupDiGetClassDevsW(
            &GUID_DEVCLASS_NET,
            std::ptr::null(),
            std::ptr::null_mut(),
            0,
        );
        if set == INVALID_HANDLE_VALUE as isize {
            return Err(format!("打开网络设备列表失败（Win32 {}）", GetLastError()));
        }

        let mut matches: Vec<SP_DEVINFO_DATA> = Vec::new();
        let mut index = 0u32;
        loop {
            let mut info: SP_DEVINFO_DATA = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, index, &mut info) == 0 {
                break;
            }
            index += 1;
            // 与 `remove_adapter` 同一判据：名字撞上还要确实是 sing-box 的
            // PnP 设备才删。用户可能把物理网卡 / 第三方设备重命名成我们的
            // 名字（连接名），只看 GUID 会误杀无关设备。
            let friendly = device_property(set, &info, SPDRP_FRIENDLYNAME).unwrap_or_default();
            let description = device_property(set, &info, SPDRP_DEVICEDESC).unwrap_or_default();
            let marker = format!("{friendly} {description}").to_ascii_lowercase();
            if !(marker.contains("sing-tun") || marker.contains("sing-box")) {
                continue;
            }
            if let Some(id) = netcfg_instance_id(set, &info) {
                if id.eq_ignore_ascii_case(guid) {
                    matches.push(info);
                }
            }
        }

        let found = !matches.is_empty();
        for info in matches {
            if let Err(code) = remove_device(set, info) {
                SetupDiDestroyDeviceInfoList(set);
                return Err(format!("移除 Wintun 设备失败（Win32 {code}）"));
            }
        }
        SetupDiDestroyDeviceInfoList(set);
        Ok(found)
    }
}

/// 设备节点是否还活着（present）。
///
/// phantom 的判据有两条：`CM_Get_DevNode_Status` 返回 `CR_NO_SUCH_DEVNODE`
/// （节点已不在设备树里），或查询成功但问题码是 `CM_PROB_PHANTOM`。
/// 其余 present 状态一律按存活处理——`DN_STARTED` / `DN_DRIVER_LOADED`
/// 是「在跑」的明确标志，禁用 / 刚创建 / 状态查询失败也都不是无主设备，
/// 一律不删。
unsafe fn device_is_live(info: &SP_DEVINFO_DATA) -> bool {
    let mut status: CM_DEVNODE_STATUS_FLAGS = 0;
    let mut problem: CM_PROB = 0;
    match CM_Get_DevNode_Status(&mut status, &mut problem, info.DevInst, 0) {
        CR_NO_SUCH_DEVNODE => false,
        CR_SUCCESS if problem == CM_PROB_PHANTOM => false,
        CR_SUCCESS if status & (DN_STARTED | DN_DRIVER_LOADED) != 0 => true,
        _ => true,
    }
}

/// 设备驱动键里的 `NetCfgInstanceId`，与 `GetAdaptersAddresses` 的
/// `AdapterName` 是同一个 GUID 字符串。
///
/// SetupAPI 没有公开的对应属性（SDK 里没有 `SPDRP_NETCFGINSTANCEID`），
/// 只能打开设备驱动键读注册表值。
unsafe fn netcfg_instance_id(set: HDEVINFO, info: &SP_DEVINFO_DATA) -> Option<String> {
    let key = SetupDiOpenDevRegKey(
        set,
        info,
        DICS_FLAG_GLOBAL,
        0,
        DIREG_DRV,
        KEY_READ,
    );
    if key.is_null() || key as isize == -1 {
        return None;
    }
    let value = query_registry_string(key, "NetCfgInstanceId");
    RegCloseKey(key);
    value
}

/// 读一个 `REG_SZ` 值（UTF-16，含结尾 0）。
unsafe fn query_registry_string(key: HKEY, name: &str) -> Option<String> {
    let name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut kind = 0u32;
    let mut bytes = 0u32;
    let status = RegQueryValueExW(
        key,
        name.as_ptr(),
        std::ptr::null(),
        &mut kind,
        std::ptr::null_mut(),
        &mut bytes,
    );
    // 4 KiB 足够放下一个 GUID 字符串；异常长度按读不到处理。
    if status != 0 || kind != REG_SZ || bytes < 2 || bytes > 4096 {
        return None;
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
    let mut actual = (buffer.len() * 2) as u32;
    let status = RegQueryValueExW(
        key,
        name.as_ptr(),
        std::ptr::null(),
        &mut kind,
        buffer.as_mut_ptr() as *mut u8,
        &mut actual,
    );
    if status != 0 {
        return None;
    }
    let len = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// 按连接名定向移除**指定的**网络 PnP 设备，名字 → GUID → 设备。
///
/// 跨产品冲突接管专用：后连者先停掉先连者的 sing-box 内核，再调用这里删除它的
/// 存活适配器。与 [`remove_adapter`] 只清 phantom 不同，这里允许删除 present
/// 设备——两个产品的 PnP 友好名相同（`sing-tun Tunnel`），只能按连接名 →
/// GUID 定向删除，绝不能按名字批量删。
///
/// 名字取不到 GUID 时返回 `Ok(false)`（设备可能正在异步消失）；调用方仍需等
/// 它从网卡列表消失后才可继续启动自己的内核。
pub fn remove_adapter_by_name(name: &str) -> Result<bool, String> {
    match adapter_guid_by_name(name) {
        Some(guid) => remove_adapter_by_instance_id(&guid),
        None => Ok(false),
    }
}

/// 移除一个设备：先走类安装器（`DIF_REMOVE`），走不通再直接
/// `SetupDiRemoveDevice`（非 present / 半删除的设备走不通常规路径）。
/// 失败返回 Win32 错误码。
unsafe fn remove_device(set: HDEVINFO, mut info: SP_DEVINFO_DATA) -> Result<(), u32> {
    let mut params: SP_REMOVEDEVICE_PARAMS = std::mem::zeroed();
    params.ClassInstallHeader.cbSize = std::mem::size_of::<SP_REMOVEDEVICE_PARAMS>() as u32;
    params.ClassInstallHeader.InstallFunction = DIF_REMOVE;
    params.Scope = DI_REMOVEDEVICE_GLOBAL;
    let set_params = SetupDiSetClassInstallParamsW(
        set,
        &info,
        &params.ClassInstallHeader,
        std::mem::size_of::<SP_REMOVEDEVICE_PARAMS>() as u32,
    );
    if set_params != 0 && SetupDiCallClassInstaller(DIF_REMOVE, set, &info) != 0 {
        return Ok(());
    }
    if SetupDiRemoveDevice(set, &mut info) == 0 {
        let code = GetLastError();
        // 设备已经不在（PnP 异步移除、另一个产品同时清理都可能在两步之间把它
        // 删掉）：按已消失处理，不把竞态报成清理失败。
        if already_gone(code) {
            return Ok(());
        }
        return Err(code);
    }
    Ok(())
}

/// `ERROR_NO_SUCH_DEV_NODE`（winerror.h，1168）：设备节点已经不存在。
/// windows-sys 0.59 的 `Win32_Foundation` 没有这个常量，按契约记录数值。
const ERROR_NO_SUCH_DEV_NODE: u32 = 1168;

/// Win32 错误码是否表示「设备已经不存在」——清理路径把它当已消失。
///
/// 1168 与 `ERROR_INVALID_PARAMETER`(87) 是评审确认过的两种真机返回值：
/// 设备在我们枚举与删除之间被异步移除时，SetupAPI 会用这两个码报「找不到」。
fn already_gone(code: u32) -> bool {
    code == ERROR_NO_SUCH_DEV_NODE || code == ERROR_INVALID_PARAMETER
}

unsafe fn device_property(set: HDEVINFO, info: &SP_DEVINFO_DATA, property: u32) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut kind = 0u32;
    let mut required = 0u32;
    let ok = SetupDiGetDeviceRegistryPropertyW(
        set,
        info,
        property,
        &mut kind,
        buffer.as_mut_ptr() as *mut u8,
        (buffer.len() * 2) as u32,
        &mut required,
    );
    if ok == 0 {
        return None;
    }
    let len = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

unsafe fn wide_eq(ptr: *const u16, expected: &str) -> bool {
    let mut index = 0usize;
    for unit in expected.encode_utf16() {
        if *ptr.add(index) != unit {
            return false;
        }
        index += 1;
    }
    *ptr.add(index) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 设备在枚举与删除之间被异步移除：1168 / 87 必须按「已消失」处理，
    /// 其它错误码仍要如实上报（不能把真失败吞成成功）。
    #[test]
    fn only_the_documented_errors_mean_the_device_is_already_gone() {
        assert!(already_gone(1168), "ERROR_NO_SUCH_DEV_NODE");
        assert!(already_gone(ERROR_INVALID_PARAMETER));
        assert!(!already_gone(0));
        assert!(!already_gone(5), "ERROR_ACCESS_DENIED 是真失败");
    }
}
