//! 放行 IPv6 回环（`::1`）的 WFP 过滤器。
//!
//! sing-tun（sing-box 1.14.4 的 TUN 实现，`tun_windows.go`）在 `strict_route`
//! 且 TUN 没有 IPv6 地址（我们的 `ipv4_only`）时，会在自己的 WFP 子层
//! （DisplayData 名称 `sing-tun`、描述 `auto-route rules`，权重 65535）里加
//! 一条 `ALE_AUTH_CONNECT_V6` 的 block 过滤器（权重 12），只放行 sing-box
//! 自身（权重 13）、TUN 接口（权重 11）与 NDP，**没有放行 `::1`**。
//! 结果：连接期间其它进程的 IPv6 connect（包括 IPv6 回环）被 WSAEACCES
//! 拒绝——`ping -6 ::1` 全丢，`localhost` 解析到 `::1` 的工具（如 wrangler
//! login 的本地回调）无法访问。IPv4 回环不受影响；macOS 的 strict_route
//! 不走 WFP，也没有这个问题（2026-12-03 真机复现）。
//!
//! 这里在同一个子层里追加一条权重 14 的 permit，只匹配远端地址 `::1`：
//! 权重高于 block（12）与 sing-box 自身放行（13），先于 block 命中；只放行
//! 回环，真实 IPv6 出网仍由 strict_route 拦截，防泄漏语义不变。
//!
//! 过滤器挂在**我们自己的**动态 WFP 会话里：守卫 drop 时删除过滤器并关闭
//! 引擎；sing-box 退出时子层随它的动态会话一起删除，过滤器一并消失，删除
//! 失败可以直接忽略。
//!
//! 安装是尽力而为：`start` 成功后由后台线程等子层出现（sing-box 建 TUN
//! 需要时间），失败与超时只记 warn，不影响 TUN 启动。
//!
//! 已知风险（待真机确认）：WFP 文档规定动态对象不能引用其它会话的动态对象。
//! sing-tun 的子层在 sing-box 的**动态**会话里，这里在自己的动态会话里引用它，
//! 真机可能返回 `FWP_E_LIFETIME_MISMATCH`（0x80320016）。失败只记 warn、不影响
//! TUN 启动；排障时服务日志出现 `0x80320016` 即表示 WFP 拒绝了跨会话动态引用。

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::{
    FwpmEngineClose0, FwpmEngineOpen0, FwpmFilterAdd0, FwpmFilterDeleteById0, FwpmFreeMemory0,
    FwpmSubLayerCreateEnumHandle0, FwpmSubLayerDestroyEnumHandle0, FwpmSubLayerEnum0, FWPM_ACTION0,
    FWPM_ACTION0_0, FWPM_CONDITION_IP_REMOTE_ADDRESS, FWPM_DISPLAY_DATA0, FWPM_FILTER0,
    FWPM_FILTER0_0, FWPM_FILTER_CONDITION0, FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT,
    FWPM_LAYER_ALE_AUTH_CONNECT_V6, FWPM_SESSION0, FWPM_SESSION_FLAG_DYNAMIC, FWPM_SUBLAYER0,
    FWP_ACTION_PERMIT, FWP_BYTE_ARRAY16, FWP_BYTE_ARRAY16_TYPE, FWP_BYTE_BLOB,
    FWP_CONDITION_VALUE0, FWP_CONDITION_VALUE0_0, FWP_EMPTY, FWP_MATCH_EQUAL, FWP_UINT8,
    FWP_VALUE0, FWP_VALUE0_0,
};

/// sing-tun 创建的子层 DisplayData。sing-tun 把子层权重写死为 65535，这里只认
/// 名称与描述，不依赖权重（不同版本的权重可能变，名字不会）。
const SING_TUN_SUBLAYER_NAME: &str = "sing-tun";
const SING_TUN_SUBLAYER_DESCRIPTION: &str = "auto-route rules";

/// 我们过滤器自己的 DisplayData 描述，方便 `netsh wfp show filters` 排障。
const LOOPBACK_FILTER_DESCRIPTION: &str = "veyl allow ipv6 loopback";

/// IPv6 回环 `::1` 的 16 字节（网络序）表示。
const IPV6_LOOPBACK: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];

/// 与 sing-tun `tun_windows.go` 的权重对应：TUN 接口放行 11、block ipv6 12、
/// sing-box 自身放行 13。这些数字是 WFP 的「权重区间索引」（FWP_UINT8 写入
/// 64 位权重的高 4 位，越大越先仲裁），取 14 才能先于 block 命中。
const LOOPBACK_PERMIT_WEIGHT: u8 = 14;

/// `FWP_E_LIFETIME_MISMATCH`：WFP 拒绝引用另一个（动态）会话里的动态对象。
/// 这是本修复在真机上最可能失败的形态（sing-tun 的子层属于 sing-box 的会话）。
const FWP_E_LIFETIME_MISMATCH: u32 = 0x8032_0016;

/// 等 sing-tun 建好子层的上限与轮询间隔。sing-box spawn 后建 TUN 需要时间。
const SUBLAYER_WAIT: Duration = Duration::from_secs(10);
const SUBLAYER_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// 每次枚举请求的条数与扫描上限：正常机器的子层只有几十个，上限只是防御。
const SUBLAYER_ENUM_BATCH: u32 = 32;
const SUBLAYER_SCAN_LIMIT: u32 = 4096;

/// `RPC_C_AUTHN_DEFAULT`：本地 WFP 引擎（sing-tun 打开引擎时也用同一个值）。
const RPC_C_AUTHN_DEFAULT: u32 = 0xFFFF_FFFF;

/// 一代安装的取消与提交。
///
/// `start` 成功拉起 sing-box 后 [`begin`](Self::begin) 一代，后台线程拿着
/// 代次去装过滤器；`stop_child` 调 [`cancel`](Self::cancel) 推进代次并取走
/// 已装好的守卫，仍在等子层的线程会在下一次轮询时发现代次作废而退出——停止
/// 之后不会再被装上。[`commit`](Self::commit) 收下守卫前重新核对代次，把
/// 「取消与安装同时发生」的窗口也关掉。
///
/// `G` 只用来让状态机可以脱开 WFP 单测；生产里只有 [`LoopbackGuard`]。
pub(crate) struct LoopbackGate<G = LoopbackGuard> {
    generation: AtomicU64,
    stored: Mutex<Option<G>>,
}

impl<G> Default for LoopbackGate<G> {
    fn default() -> Self {
        Self {
            generation: AtomicU64::new(0),
            stored: Mutex::new(None),
        }
    }
}

impl<G> LoopbackGate<G> {
    /// 开始一代新的安装，之前还在等待的安装线程随之作废。
    pub(crate) fn begin(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// 这一代是否仍然有效（没有 stop、没有新的 start）。
    pub(crate) fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    /// 推进代次并取走已经装好的守卫；由调用方 drop（删除过滤器、关闭引擎）。
    pub(crate) fn cancel(&self) -> Option<G> {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.stored.lock().unwrap().take()
    }

    /// 安装完成：代次仍是新的就收下，否则守卫随参数一起在这里 drop。
    pub(crate) fn commit(&self, generation: u64, guard: G) {
        let mut stored = self.stored.lock().unwrap();
        if self.generation.load(Ordering::SeqCst) == generation {
            *stored = Some(guard);
        }
        // 代次已变：`guard` 在锁释放后才 drop，WFP 调用不会握着这把锁。
    }
}

/// 等待 sing-tun 的子层出现，并向每一个同名子层追加放行 `::1` 的 permit。
///
/// `wanted` 在每次轮询前调用；`false` 表示 stop / 新一次 start 已经发生，
/// 立即放弃（`Ok(None)`），调用方不需要告警。枚举的瞬态错误（RPC/FWP 抖动）
/// 在期限内按「还没好」重试；只有超时才交出最后一次错误。
pub(crate) fn install_ipv6_loopback_permit(
    wanted: impl Fn() -> bool,
) -> Result<Option<LoopbackGuard>, String> {
    if !wanted() {
        return Ok(None);
    }
    let engine = open_engine()?;
    let mut guard = LoopbackGuard {
        engine,
        filter_ids: Vec::new(),
    };
    let deadline = Instant::now() + SUBLAYER_WAIT;
    // 枚举错误的最后一个原因：期限内重试，超时再交出去。
    let mut last_error: Option<String> = None;
    loop {
        if !wanted() {
            return Ok(None);
        }
        match find_sing_tun_sublayers(guard.engine.0) {
            // 同名子层可能不止一个（陈旧会话残留等）：每一个都加，避免挂到
            // 不是当前 sing-box 的那个上而静默失效。
            Ok(sublayers) if !sublayers.is_empty() => {
                for sublayer in sublayers {
                    match add_loopback_filter(guard.engine.0, sublayer) {
                        Ok(filter_id) => guard.filter_ids.push(filter_id),
                        Err(error) => last_error = Some(error),
                    }
                }
                if !guard.filter_ids.is_empty() {
                    return Ok(Some(guard));
                }
                // 一个都没挂上：错误是具体的（例如 0x80320016），立即交给上层告警。
                return Err(last_error
                    .take()
                    .unwrap_or_else(|| "没有可用的 sing-tun 子层".to_string()));
            }
            Ok(_) => {}
            // 枚举瞬态错误：10 秒内按「还没好」继续重试。
            Err(error) => last_error = Some(error),
        }
        if Instant::now() >= deadline {
            return Err(last_error.take().unwrap_or_else(|| {
                format!(
                    "等了 {} 秒没等到 sing-tun 的 WFP 子层（sing-box 可能没建起 TUN）",
                    SUBLAYER_WAIT.as_secs()
                )
            }));
        }
        std::thread::sleep(SUBLAYER_POLL_INTERVAL);
    }
}

/// WFP 引擎句柄。动态会话：关闭引擎时本会话添加的过滤器一并删除。
struct Engine(HANDLE);

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { FwpmEngineClose0(self.0) };
    }
}

/// 已安装的回环放行过滤器（匹配到几个子层就有几条）。drop 时删除全部过滤器、
/// 关闭引擎。
pub(crate) struct LoopbackGuard {
    engine: Engine,
    filter_ids: Vec<u64>,
}

impl Drop for LoopbackGuard {
    fn drop(&mut self) {
        for filter_id in &self.filter_ids {
            // 子层可能已随 sing-box 退出消失、过滤器被系统一起删除：失败是正常路径。
            unsafe { FwpmFilterDeleteById0(self.engine.0, *filter_id) };
        }
        // 字段在 Drop::drop 之后按声明顺序释放：engine 随后关闭。
    }
}

// SAFETY: WFP 引擎句柄是内核对象句柄，没有线程亲和；FwpmFilterDeleteById0 /
// FwpmEngineClose0 可以在任意线程调用。守卫由 Mutex 保护，安装线程与
// stop 线程可能在不同线程上提交 / 取走。
unsafe impl Send for LoopbackGuard {}

fn open_engine() -> Result<Engine, String> {
    let mut session: FWPM_SESSION0 = unsafe { std::mem::zeroed() };
    session.flags = FWPM_SESSION_FLAG_DYNAMIC;
    let mut engine: HANDLE = std::ptr::null_mut();
    // 本地引擎、无认证身份，authnService 用 RPC_C_AUTHN_DEFAULT（sing-tun 同款）。
    let status = unsafe {
        FwpmEngineOpen0(
            std::ptr::null(),
            RPC_C_AUTHN_DEFAULT,
            std::ptr::null(),
            &session,
            &mut engine,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!("打开 WFP 引擎失败（WFP 状态码 0x{status:08X}）"));
    }
    if engine.is_null() {
        return Err("打开 WFP 引擎失败（返回空句柄）".to_string());
    }
    Ok(Engine(engine))
}

/// 枚举所有匹配 sing-tun DisplayData 的子层；一个都没有返回空列表。
fn find_sing_tun_sublayers(engine: HANDLE) -> Result<Vec<GUID>, String> {
    let mut handle: HANDLE = std::ptr::null_mut();
    let status = unsafe { FwpmSubLayerCreateEnumHandle0(engine, std::ptr::null(), &mut handle) };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "创建 WFP 子层枚举失败（WFP 状态码 0x{status:08X}）"
        ));
    }
    let _handle = SubLayerEnum { engine, handle };

    let mut found = Vec::new();
    let mut scanned = 0u32;
    while scanned < SUBLAYER_SCAN_LIMIT {
        let mut entries: *mut *mut FWPM_SUBLAYER0 = std::ptr::null_mut();
        let mut returned = 0u32;
        let status = unsafe {
            FwpmSubLayerEnum0(
                engine,
                handle,
                SUBLAYER_ENUM_BATCH,
                &mut entries,
                &mut returned,
            )
        };
        if status != ERROR_SUCCESS {
            // 失败时 entries 不保证被设置过，不能拿它去释放。
            return Err(format!("读取 WFP 子层失败（WFP 状态码 0x{status:08X}）"));
        }
        // WFP 返回的是一块连续内存，`entries` 指向其中的指针数组。
        // FwpmFreeMemory0 释放的是返回的数组指针（整块），不逐条目释放。
        let entries = EnumEntries(entries);
        if returned == 0 {
            break;
        }
        if entries.0.is_null() {
            return Err("读取 WFP 子层失败（返回空数组）".to_string());
        }
        scanned += returned;
        for index in 0..returned as usize {
            // SAFETY: entries 是 WFP 填充的、至少 returned 项的指针数组。
            let entry = unsafe { *entries.0.add(index) };
            if entry.is_null() {
                continue;
            }
            // SAFETY: entry 指向 WFP 拥有的 FWPM_SUBLAYER0，DisplayData 字符串在
            // 枚举结果释放前有效。
            let (name, description) = unsafe {
                (
                    display_string((*entry).displayData.name),
                    display_string((*entry).displayData.description),
                )
            };
            if let (Some(name), Some(description)) = (name, description) {
                if is_sing_tun_sublayer(&name, &description) {
                    // SAFETY: 同上，entry 在本次迭代内有效。
                    found.push(unsafe { (*entry).subLayerKey });
                }
            }
        }
        // 本批没有就继续用同一个枚举句柄取下一批，直到 WFP 返回 0 条。
    }
    Ok(found)
}

/// 子层枚举句柄；离开作用域时销毁。
struct SubLayerEnum {
    engine: HANDLE,
    handle: HANDLE,
}

impl Drop for SubLayerEnum {
    fn drop(&mut self) {
        unsafe { FwpmSubLayerDestroyEnumHandle0(self.engine, self.handle) };
    }
}

/// `FwpmSubLayerEnum0` 返回的数组指针；离开作用域时整块释放。
struct EnumEntries(*mut *mut FWPM_SUBLAYER0);

impl Drop for EnumEntries {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // FwpmFreeMemory0 接收返回数组指针的地址，释放整块分配并把它置空；
            // 不是逐条目释放。
            let mut raw = self.0 as *mut c_void;
            unsafe { FwpmFreeMemory0(&mut raw) };
        }
    }
}

/// WFP DisplayData 的 NUL 结尾字符串。空指针、超长（没有终止符）按「不匹配」。
fn display_string(ptr: *const u16) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    while len < 512 {
        // SAFETY: WFP 的 DisplayData 字符串以 NUL 结尾；最多读到 512 个单元。
        if unsafe { *ptr.add(len) } == 0 {
            // SAFETY: 前 len 个单元在上面逐个读过，均在同一个 NUL 结尾字符串内。
            return Some(String::from_utf16_lossy(unsafe {
                std::slice::from_raw_parts(ptr, len)
            }));
        }
        len += 1;
    }
    None
}

/// 子层必须名称与描述同时匹配：不能把过滤器挂到别的客户端同名的子层上。
fn is_sing_tun_sublayer(name: &str, description: &str) -> bool {
    name == SING_TUN_SUBLAYER_NAME && description == SING_TUN_SUBLAYER_DESCRIPTION
}

/// 添加过滤器失败的文案。`0x80320016` 有专门解释：它是评审预判的真机风险，
/// 说明 WFP 拒绝了跨会话动态引用，而不是参数写错。
fn add_filter_error(status: u32) -> String {
    if status == FWP_E_LIFETIME_MISMATCH {
        return format!(
            "WFP 拒绝跨会话动态引用：sing-tun 的子层属于 sing-box 的动态会话\
             （FWP_E_LIFETIME_MISMATCH 0x{status:08X}）"
        );
    }
    format!("添加 IPv6 回环放行过滤器失败（WFP 状态码 0x{status:08X}）")
}

/// 构造过滤器（不碰引擎）。
///
/// DisplayData、条件值与条件数组的指针都指向调用方提供的缓冲：`FWPM_FILTER0`
/// 不拥有这些内存，它们必须活到 `FwpmFilterAdd0` 返回之后。
fn loopback_filter(
    sub_layer_key: GUID,
    name: &mut [u16],
    description: &mut [u16],
    address: &mut FWP_BYTE_ARRAY16,
    condition: &mut FWPM_FILTER_CONDITION0,
) -> FWPM_FILTER0 {
    *address = FWP_BYTE_ARRAY16 {
        byteArray16: IPV6_LOOPBACK,
    };
    *condition = FWPM_FILTER_CONDITION0 {
        fieldKey: FWPM_CONDITION_IP_REMOTE_ADDRESS,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_BYTE_ARRAY16_TYPE,
            Anonymous: FWP_CONDITION_VALUE0_0 {
                byteArray16: address,
            },
        },
    };
    FWPM_FILTER0 {
        // 不指定 key，由 WFP 分配；删除用返回的 filterId。
        filterKey: GUID::from_u128(0),
        displayData: FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: description.as_mut_ptr(),
        },
        // 与 sing-tun 自己的 permit 一致：不把放行记为 action right。
        flags: FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT,
        providerKey: std::ptr::null_mut(),
        providerData: FWP_BYTE_BLOB {
            size: 0,
            data: std::ptr::null_mut(),
        },
        layerKey: FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        subLayerKey: sub_layer_key,
        weight: FWP_VALUE0 {
            r#type: FWP_UINT8,
            Anonymous: FWP_VALUE0_0 {
                uint8: LOOPBACK_PERMIT_WEIGHT,
            },
        },
        numFilterConditions: 1,
        filterCondition: condition,
        action: FWPM_ACTION0 {
            r#type: FWP_ACTION_PERMIT,
            Anonymous: FWPM_ACTION0_0 {
                filterType: GUID::from_u128(0),
            },
        },
        Anonymous: FWPM_FILTER0_0 { rawContext: 0 },
        reserved: std::ptr::null_mut(),
        filterId: 0,
        effectiveWeight: FWP_VALUE0 {
            r#type: FWP_EMPTY,
            Anonymous: FWP_VALUE0_0 { uint8: 0 },
        },
    }
}

/// 在指定子层里加一条 permit：`ALE_AUTH_CONNECT_V6` 且远端地址为 `::1`。
fn add_loopback_filter(engine: HANDLE, sublayer: GUID) -> Result<u64, String> {
    let mut name = crate::windows::wide(SING_TUN_SUBLAYER_NAME);
    let mut description = crate::windows::wide(LOOPBACK_FILTER_DESCRIPTION);
    let mut address: FWP_BYTE_ARRAY16 = unsafe { std::mem::zeroed() };
    let mut condition: FWPM_FILTER_CONDITION0 = unsafe { std::mem::zeroed() };
    let filter = loopback_filter(
        sublayer,
        &mut name,
        &mut description,
        &mut address,
        &mut condition,
    );
    let mut filter_id = 0u64;
    let status = unsafe { FwpmFilterAdd0(engine, &filter, std::ptr::null_mut(), &mut filter_id) };
    if status != ERROR_SUCCESS {
        return Err(add_filter_error(status));
    }
    Ok(filter_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guid_eq(left: &GUID, right: &GUID) -> bool {
        left.data1 == right.data1
            && left.data2 == right.data2
            && left.data3 == right.data3
            && left.data4 == right.data4
    }

    /// `::1` 必须是 16 字节、只有最后一字节为 1。写错成全零或 IPv4 回环的
    /// 16 字节形式，过滤器就匹配不到回环。
    #[test]
    fn the_loopback_condition_is_the_sixteen_byte_unspecified_plus_one() {
        assert_eq!(IPV6_LOOPBACK.len(), 16);
        assert_eq!(&IPV6_LOOPBACK[..15], &[0u8; 15]);
        assert_eq!(IPV6_LOOPBACK[15], 1);
        assert_eq!(
            IPV6_LOOPBACK,
            std::net::Ipv6Addr::LOCALHOST.octets(),
            "必须与标准库的 ::1 一致"
        );
    }

    #[test]
    fn only_the_exact_sing_tun_sublayer_matches() {
        assert!(is_sing_tun_sublayer("sing-tun", "auto-route rules"));
        // 名称与描述必须同时对得上：同名前缀或别的用途的子层都不能挂。
        assert!(!is_sing_tun_sublayer("sing-tun", "block ipv6"));
        assert!(!is_sing_tun_sublayer("sing-tun", ""));
        assert!(!is_sing_tun_sublayer("sing-tun ", "auto-route rules"));
        assert!(!is_sing_tun_sublayer("sing-box", "auto-route rules"));
    }

    /// 过滤器必须恰好是：V6 connect 层、远端地址 == ::1、permit、权重 14、
    /// 清 action right，并且 DisplayData 可排障。字段错一个修复就静默失效。
    #[test]
    fn the_loopback_filter_is_a_permit_for_exactly_ipv6_loopback() {
        let mut name = crate::windows::wide(SING_TUN_SUBLAYER_NAME);
        let mut description = crate::windows::wide(LOOPBACK_FILTER_DESCRIPTION);
        let mut address: FWP_BYTE_ARRAY16 = unsafe { std::mem::zeroed() };
        let mut condition: FWPM_FILTER_CONDITION0 = unsafe { std::mem::zeroed() };
        let sub_layer_key = GUID::from_u128(0x1234_5678_9abc);
        let filter = loopback_filter(
            sub_layer_key,
            &mut name,
            &mut description,
            &mut address,
            &mut condition,
        );

        assert!(guid_eq(&filter.layerKey, &FWPM_LAYER_ALE_AUTH_CONNECT_V6));
        assert!(guid_eq(&filter.subLayerKey, &sub_layer_key));
        assert_eq!(filter.flags, FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT);
        assert_eq!(filter.action.r#type, FWP_ACTION_PERMIT);
        assert_eq!(filter.numFilterConditions, 1);
        assert_eq!(
            filter.filterCondition,
            &mut condition as *mut FWPM_FILTER_CONDITION0
        );
        assert_eq!(filter.weight.r#type, FWP_UINT8);
        // SAFETY: 上一行确认了 weight 的类型是 FWP_UINT8，uint8 是有效成员。
        assert_eq!(
            unsafe { filter.weight.Anonymous.uint8 },
            LOOPBACK_PERMIT_WEIGHT
        );
        assert_eq!(LOOPBACK_PERMIT_WEIGHT, 14, "必须高于 block 的 12");

        // 条件：远端地址等于 ::1。
        assert!(guid_eq(
            &condition.fieldKey,
            &FWPM_CONDITION_IP_REMOTE_ADDRESS
        ));
        assert_eq!(condition.matchType, FWP_MATCH_EQUAL);
        assert_eq!(condition.conditionValue.r#type, FWP_BYTE_ARRAY16_TYPE);
        assert_eq!(address.byteArray16, std::net::Ipv6Addr::LOCALHOST.octets());
        // SAFETY: BYTE_ARRAY16_TYPE 时 union 的 byteArray16 是有效成员。
        assert_eq!(
            unsafe { condition.conditionValue.Anonymous.byteArray16 },
            &mut address as *mut FWP_BYTE_ARRAY16
        );

        // DisplayData 指向调用方缓冲，名称/描述可用于排障。
        assert_eq!(filter.displayData.name, name.as_mut_ptr());
        assert_eq!(filter.displayData.description, description.as_mut_ptr());
        assert_eq!(
            String::from_utf16_lossy(&name[..name.len() - 1]),
            SING_TUN_SUBLAYER_NAME
        );
        assert_eq!(
            String::from_utf16_lossy(&description[..description.len() - 1]),
            LOOPBACK_FILTER_DESCRIPTION
        );
    }

    /// 停止（或新一轮 start）之后才装好的过滤器不能被收下；已经收下的
    /// 守卫必须能被 cancel 取走统一释放。
    #[test]
    fn a_stale_install_is_dropped_instead_of_stored() {
        let gate: LoopbackGate<u8> = LoopbackGate::default();
        let first = gate.begin();
        assert!(gate.is_current(first));
        gate.commit(first, 7);
        assert_eq!(gate.cancel(), Some(7), "当前代的守卫要能被取走");
        assert!(!gate.is_current(first), "停止后旧代次必须失效");

        let second = gate.begin();
        gate.commit(first, 8); // 旧线程迟到
        assert_eq!(gate.cancel(), None, "迟到的安装不能再挂上");
        assert!(!gate.is_current(second));
    }
}
