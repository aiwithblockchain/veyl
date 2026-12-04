//! 对端认证（`docs/contracts/tun-backend.md` §5.4）。
//!
//! 顺序固定：`GetNamedPipeClientProcessId` → `OpenProcess` 并**持有句柄到会话结束**
//! → `QueryFullProcessImageNameW` → 与安装时钉住的客户端 SHA-256 比对。
//!
//! 哈希钉住（`docs/design/platform-runtime/design.md`「Windows TUN」）：`--install` 把 sidecar 同目录
//! `veyl.exe` 的 SHA-256 写进 `%ProgramData%\Veyl\state\client.sha256`；服务端
//! 对客户端镜像流式算 SHA-256，结果按进程身份缓存（同一进程只算一次），不符
//! 即断开。Authenticode 验签（`check_signature` / `verify_authenticode`）
//! **当前不参与**通道鉴权，连同证书指纹/发布者相关代码保留给 W6，标注 `dead_code`。
//!
//! **客户端路径只写日志，不参与准入**。应用是 per-user 安装，路径限制会拒掉
//! 我们自己的 App；信任根是「字节与安装时一致」。路径白名单只约束服务自己
//! 执行或加载的文件（`sing-box.exe` / `wintun.dll` / 规则 / staging），见 `harden_process`。
//!
//! 任何一步失败都断开，**不读请求体**，也不回错误明细。

use std::ffi::c_void;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND};
use windows_sys::Win32::Security::Cryptography::{
    CertGetCertificateContextProperty, CertGetNameStringW, CERT_CONTEXT,
    CERT_NAME_SIMPLE_DISPLAY_TYPE, CERT_SHA1_HASH_PROP_ID,
};
use windows_sys::Win32::Security::WinTrust::{
    WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData,
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows_sys::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSGetActiveConsoleSessionId,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// 对端身份信息。Windows 通道当前用哈希钉住：`subject` 固定为
/// `<hash-pin>`，`thumbprint` 为空，`debug_relaxation` 恒为 `None`。
/// 证书字段保留给 W6 的 Authenticode 备用实现（`check_signature`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureInfo {
    pub subject: String,
    pub thumbprint: String,
    /// 仅 debug 构建可能非空；服务日志必须 warn。发布构建恒为 None。
    pub debug_relaxation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub pid: u32,
    /// 只用于日志与诊断；不参与准入。
    pub image: String,
    pub signature: SignatureInfo,
}

/// 校验结果里持有客户端进程句柄：会话期间不能关，否则 pid 可能被复用。
pub struct PeerSession {
    pub info: PeerInfo,
    _process: ProcessHandle,
}

impl std::ops::Deref for PeerSession {
    type Target = PeerInfo;

    fn deref(&self) -> &Self::Target {
        &self.info
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerError {
    ClientPid(u32),
    Session { pid: u32, code: u32 },
    SessionMismatch { pid: u32, session: u32, active: u32 },
    OpenProcess { pid: u32, code: u32 },
    ImagePath { pid: u32, code: u32 },
    Signature { image: String, reason: String },
    Policy { image: String, reason: String },
}

impl std::fmt::Display for PeerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PeerError::ClientPid(code) => write!(f, "取客户端 pid 失败（Win32 {code}）"),
            PeerError::Session { pid, code } => {
                write!(f, "取客户端进程 {pid} 的会话 id 失败（Win32 {code}）")
            }
            PeerError::SessionMismatch {
                pid,
                session,
                active,
            } => write!(
                f,
                "客户端进程 {pid} 在会话 {session}，不是当前控制台会话 {active}"
            ),
            PeerError::OpenProcess { pid, code } => {
                write!(f, "打开客户端进程 {pid} 失败（Win32 {code}）")
            }
            PeerError::ImagePath { pid, code } => {
                write!(f, "读取客户端进程 {pid} 镜像路径失败（Win32 {code}）")
            }
            PeerError::Signature { image, reason } => {
                write!(f, "客户端签名校验失败：{image}：{reason}")
            }
            PeerError::Policy { image, reason } => {
                write!(f, "客户端不被允许：{image}：{reason}")
            }
        }
    }
}

struct ProcessHandle(HANDLE);

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// 校验管道对端。失败即断开；调用方不得在失败后继续读管道。
pub fn verify(pipe: HANDLE) -> Result<PeerSession, PeerError> {
    let mut pid = 0u32;
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) } == 0 {
        return Err(PeerError::ClientPid(super::last_error()));
    }

    // 与管道 ACL 的「当前控制台用户」约束一致：RDP 或其它登录会话一律拒绝。
    // 服务早于登录启动时 active 是 `u32::MAX`，此时没有任何客户端能通过。
    let active = unsafe { WTSGetActiveConsoleSessionId() };
    let mut session = 0u32;
    if unsafe { ProcessIdToSessionId(pid, &mut session) } == 0 {
        return Err(PeerError::Session {
            pid,
            code: super::last_error(),
        });
    }
    if session != active {
        return Err(PeerError::SessionMismatch {
            pid,
            session,
            active,
        });
    }

    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(PeerError::OpenProcess {
            pid,
            code: super::last_error(),
        });
    }
    let process = ProcessHandle(process);

    let image = query_image(process.0, pid)?;
    let signature = check_client_hash(process.0, pid, &image)?;

    Ok(PeerSession {
        info: PeerInfo {
            pid,
            image,
            signature,
        },
        _process: process,
    })
}

fn query_image(process: HANDLE, pid: u32) -> Result<String, PeerError> {
    let mut buffer = vec![0u16; 32 * 1024];
    let mut length = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length) } == 0 {
        return Err(PeerError::ImagePath {
            pid,
            code: super::last_error(),
        });
    }
    Ok(super::from_wide(&buffer[..length as usize]))
}

/// 客户端镜像必须与安装时钉住的 SHA-256 一致
/// （`docs/design/platform-runtime/design.md`「Windows TUN」）。
///
/// 哈希结果按进程身份缓存：进程运行期间 Windows 锁定镜像文件，同一进程的
/// 字节不会变，算过一次即可。缓存键带 pid、创建时间、镜像路径与钉住值：
/// PID 复用会带来不同的创建时间，重装/升级改变钉住值，都会让旧条目不再命中。
///
/// 失败原因不含完整哈希与路径，对外只给通用文案（契约 §1.1）；
/// 路径本身只出现在 `PeerError` 现有的 `image` 字段里。
fn check_client_hash(process: HANDLE, pid: u32, image: &str) -> Result<SignatureInfo, PeerError> {
    let policy = |reason: &str| PeerError::Policy {
        image: image.to_string(),
        reason: reason.to_string(),
    };

    let pinned = std::fs::read_to_string(client_pin_path())
        .ok()
        .and_then(|text| parse_client_pin(&text))
        .ok_or_else(|| policy("客户端哈希未钉住（请重新安装服务）"))?;

    // 取不到创建时间时键为 None：跳过缓存，照常哈希。
    let key = cache_key(pid, process_creation_time(process), image, &pinned);
    if key.as_ref().is_some_and(cache_lookup) {
        return Ok(hash_pin_signature());
    }

    let actual = file_sha256_hex(Path::new(image))
        .map_err(|_| policy("读取客户端镜像失败，无法校验哈希"))?;

    if actual != pinned {
        return Err(policy("客户端哈希与安装时钉住的值不符"));
    }

    // 只在成功后写缓存；被拒绝的镜像不得进入。
    if let Some(key) = key {
        cache_store(key);
    }

    Ok(hash_pin_signature())
}

fn hash_pin_signature() -> SignatureInfo {
    SignatureInfo {
        subject: "<hash-pin>".into(),
        thumbprint: String::new(),
        debug_relaxation: None,
    }
}

/// 进程级哈希缓存键。同一进程运行期间镜像字节不变，`(pid, 创建时间)` 即可
/// 代表「算过的那个进程」；镜像路径与钉住值一并参与，消除 pid 复用与
/// 重装/升级后的旧条目。
#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    pid: u32,
    created: u64,
    image: String,
    pinned: String,
}

/// App 通常只有一个客户端进程；超过容量就整体清空，不做逐条淘汰。
const CACHE_CAPACITY: usize = 16;

/// 全局缓存。锁中毒一律按 miss 处理：只失去加速，校验照常执行。
static CACHE: OnceLock<Mutex<Vec<CacheKey>>> = OnceLock::new();

fn cache_lookup(key: &CacheKey) -> bool {
    cache_lookup_in(cache(), key)
}

fn cache_store(key: CacheKey) {
    cache_store_in(cache(), key);
}

fn cache() -> &'static Mutex<Vec<CacheKey>> {
    CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

/// 缓存操作拆成接收 `&Mutex` 的纯逻辑，便于单测（含锁中毒降级）。
fn cache_lookup_in(cache: &Mutex<Vec<CacheKey>>, key: &CacheKey) -> bool {
    match cache.lock() {
        Ok(entries) => entries.contains(key),
        Err(_) => false,
    }
}

fn cache_store_in(cache: &Mutex<Vec<CacheKey>>, key: CacheKey) {
    let Ok(mut entries) = cache.lock() else {
        return;
    };
    if entries.len() >= CACHE_CAPACITY {
        entries.clear();
    }
    entries.push(key);
}

/// `created` 缺失（`GetProcessTimes` 失败）时返回 None，跳过缓存。
fn cache_key(pid: u32, created: Option<u64>, image: &str, pinned: &str) -> Option<CacheKey> {
    Some(CacheKey {
        pid,
        created: created?,
        image: image.to_string(),
        pinned: pinned.to_string(),
    })
}

/// 取进程创建时间（FILETIME 高低 32 位拼成 u64）。句柄就是 `verify` 里
/// `OpenProcess` 拿到的那个，不再按 pid 二次打开。
fn process_creation_time(process: HANDLE) -> Option<u64> {
    let mut creation: FILETIME = unsafe { std::mem::zeroed() };
    let mut exit: FILETIME = unsafe { std::mem::zeroed() };
    let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
    let mut user: FILETIME = unsafe { std::mem::zeroed() };
    if unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return None;
    }
    Some(((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64)
}

/// 钉住文件：`%ProgramData%\Veyl\state\client.sha256`（安装器写入）。
fn client_pin_path() -> std::path::PathBuf {
    super::program_data_dir()
        .join("state")
        .join("client.sha256")
}

/// 严格解析钉住文件：只接受单行 `v1 <64 位 hex>`（可带一个结尾换行），
/// 大小写均可、返回小写 hex；缺失前缀 / 长度不符 / 非 hex / 多余行 → `None`。
fn parse_client_pin(text: &str) -> Option<String> {
    let line = text.strip_suffix('\n').unwrap_or(text);
    if line.contains('\n') || line.contains('\r') {
        return None;
    }
    let hash = line.strip_prefix("v1 ")?;
    if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(hash.to_ascii_lowercase())
}

/// 流式计算镜像文件的 SHA-256（64 KiB 缓冲），返回小写 hex。
///
/// `veyl.exe` 约 57 MB；只在进程级缓存未命中时计算（设计稿 §3.4）。
fn file_sha256_hex(path: &Path) -> std::io::Result<String> {
    use std::io::Read;

    use sha2::{Digest, Sha256};

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

// ---------------------------------------------------------------------------
// W6 备用：Authenticode 对端验签。Windows 通道鉴权已改用哈希钉住
// （`docs/design/platform-runtime/design.md`「Windows TUN」），以下整组函数当前不参与判定，
// 与 `VEYL_WIN_CERT_THUMBPRINTS` / `VEYL_WIN_PUBLISHER` 一起保留，供 W6
// （提权安装器执行用户可写目录文件）复用；不要删除。
// ---------------------------------------------------------------------------

/// Authenticode 验签 + 可选证书指纹/发布者钉住。**当前 dead_code（W6 备用）。**
///
/// 开发开关（`veyl_tun::identity` 的 `win_allow_unsigned_dev`）：允许未签名
/// 客户端连接，默认关闭、只在 debug 构建生效；发布构建即使设置也无效。
#[allow(dead_code)]
fn check_signature(image: &str, path: &Path) -> Result<SignatureInfo, PeerError> {
    let pins = crate::identity::win_cert_thumbprints().unwrap_or_default();
    // 证书的 simple display name 通常只有 CN 的值（不含 "CN="），两种写法都接受。
    let publisher = crate::identity::win_publisher()
        .map(normalize_publisher)
        .filter(|value| !value.is_empty());
    let pinned = !pins.trim().is_empty() || publisher.is_some();

    let mut info = match verify_authenticode(path) {
        Ok(info) => info,
        Err(reason) => {
            // 只有 debug + 显式开关 + 完全没配置策略时才允许未签名；
            // 一旦配置了指纹或发布者，任何放宽都不成立（失败关闭）。
            if cfg!(debug_assertions) && !pinned && dev_unsigned_enabled() {
                SignatureInfo {
                    subject: "<unsigned-dev>".into(),
                    thumbprint: String::new(),
                    debug_relaxation: Some(
                        "未签名客户端按 VEYL_WIN_ALLOW_UNSIGNED_DEV 放行（仅 debug，本次请求）"
                            .into(),
                    ),
                }
            } else {
                return Err(PeerError::Signature {
                    image: image.to_string(),
                    reason,
                });
            }
        }
    };

    if !pins.trim().is_empty() {
        let allowed = pins
            .split(',')
            .map(|pin| pin.trim().replace(':', "").to_lowercase())
            .filter(|pin| !pin.is_empty())
            .any(|pin| pin == info.thumbprint);
        if !allowed {
            return Err(PeerError::Policy {
                image: image.to_string(),
                reason: format!("证书指纹不在允许列表（实际 {}）", info.thumbprint),
            });
        }
    } else if !cfg!(debug_assertions) && publisher.is_none() {
        // 发布构建至少要固定指纹或发布者；两者都没有就失败关闭。
        return Err(PeerError::Policy {
            image: image.to_string(),
            reason: "发布构建未配置 VEYL_WIN_CERT_THUMBPRINTS 或 VEYL_WIN_PUBLISHER".into(),
        });
    } else if info.debug_relaxation.is_none() && publisher.is_none() {
        // debug 构建没有固定任何策略：可以跑，但每次都要留下记录。
        info.debug_relaxation =
            Some("debug 构建未配置 VEYL_WIN_CERT_THUMBPRINTS，接受任意可信签名者".into());
    }

    if let Some(publisher) = publisher {
        if !info.subject.eq_ignore_ascii_case(publisher) {
            return Err(PeerError::Policy {
                image: image.to_string(),
                reason: format!("发布者不是 {publisher}（实际 {}）", info.subject),
            });
        }
    }

    Ok(info)
}

#[allow(dead_code)] // W6 备用（见上方 Authenticode 注释）。
fn normalize_publisher(value: &str) -> &str {
    let trimmed = value.trim();
    let trimmed = trimmed.strip_prefix("CN=").unwrap_or(trimmed);
    trimmed.trim_matches('"').trim()
}

#[allow(dead_code)] // W6 备用（见上方 Authenticode 注释）。
fn dev_unsigned_enabled() -> bool {
    crate::identity::win_allow_unsigned_dev()
        .map(|value| value.trim().to_ascii_lowercase())
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes"))
}

#[allow(dead_code)] // W6 备用（见上方 Authenticode 注释）。
fn verify_authenticode(path: &Path) -> Result<SignatureInfo, String> {
    let path_wide = super::wide(&path.to_string_lossy());

    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path_wide.as_ptr(),
        hFile: std::ptr::null_mut(),
        pgKnownSubject: std::ptr::null_mut(),
    };

    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        pPolicyCallbackData: std::ptr::null_mut(),
        pSIPClientData: std::ptr::null_mut(),
        dwUIChoice: WTD_UI_NONE,
        // 服务经常在离线环境里跑；证书链仍然要有效，吊销检查交给分发侧。
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        hWVTStateData: std::ptr::null_mut(),
        pwszURLReference: std::ptr::null_mut(),
        dwProvFlags: 0,
        dwUIContext: 0,
        pSignatureSettings: std::ptr::null_mut(),
    };

    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let null_window: HWND = std::ptr::null_mut();
    let status = unsafe {
        WinVerifyTrust(
            null_window,
            &mut action,
            &mut data as *mut WINTRUST_DATA as *mut c_void,
        )
    };

    if status != 0 {
        close_state(null_window, &mut action, &mut data);
        return Err(format!("WinVerifyTrust 返回 0x{status:08x}"));
    }

    // SAFETY: 状态句柄由上面成功的 WinVerifyTrust 建立，下面读完就关。
    let extracted = unsafe { extract_signer(data.hWVTStateData) };
    close_state(null_window, &mut action, &mut data);
    extracted
}

#[allow(dead_code)] // W6 备用（见上方 Authenticode 注释）。
fn close_state(window: HWND, action: &mut windows_sys::core::GUID, data: &mut WINTRUST_DATA) {
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe {
        WinVerifyTrust(window, action, data as *mut WINTRUST_DATA as *mut c_void);
    }
}

#[allow(dead_code)] // W6 备用（见上方 Authenticode 注释）。
unsafe fn extract_signer(state: HANDLE) -> Result<SignatureInfo, String> {
    if state.is_null() {
        return Err("WinVerifyTrust 没有返回状态句柄".into());
    }
    // SAFETY: 以下指针都来自 WinVerifyTrust 的状态数据，只在本函数内读取。
    let provider = unsafe { WTHelperProvDataFromStateData(state) };
    if provider.is_null() {
        return Err("取不到签名提供者数据".into());
    }
    let signer = unsafe { WTHelperGetProvSignerFromChain(provider, 0, 0, 0) };
    if signer.is_null() {
        return Err("取不到签名者".into());
    }
    let cert = unsafe { WTHelperGetProvCertFromChain(signer, 0) };
    if cert.is_null() {
        return Err("取不到签名者证书".into());
    }
    let context = unsafe { (*cert).pCert };
    if context.is_null() {
        return Err("签名者证书为空".into());
    }

    Ok(SignatureInfo {
        subject: unsafe { cert_subject(context) },
        thumbprint: unsafe { cert_thumbprint(context) },
        debug_relaxation: None,
    })
}

#[allow(dead_code)] // W6 备用（见上方 Authenticode 注释）。
unsafe fn cert_subject(context: *const CERT_CONTEXT) -> String {
    let length = unsafe {
        CertGetNameStringW(
            context,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            std::ptr::null_mut(),
            0,
        )
    };
    if length <= 1 {
        return String::new();
    }
    let mut buffer = vec![0u16; length as usize];
    let written = unsafe {
        CertGetNameStringW(
            context,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            buffer.as_mut_ptr(),
            length,
        )
    };
    if written == 0 {
        return String::new();
    }
    super::from_wide(&buffer)
}

#[allow(dead_code)] // W6 备用（见上方 Authenticode 注释）。
unsafe fn cert_thumbprint(context: *const CERT_CONTEXT) -> String {
    let mut length = 0u32;
    unsafe {
        CertGetCertificateContextProperty(
            context,
            CERT_SHA1_HASH_PROP_ID,
            std::ptr::null_mut(),
            &mut length,
        )
    };
    if length == 0 {
        return String::new();
    }
    let mut buffer = vec![0u8; length as usize];
    let ok = unsafe {
        CertGetCertificateContextProperty(
            context,
            CERT_SHA1_HASH_PROP_ID,
            buffer.as_mut_ptr() as *mut c_void,
            &mut length,
        )
    };
    if ok == 0 {
        return String::new();
    }
    buffer
        .iter()
        .take(length as usize)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::{
        cache_key, cache_lookup_in, cache_store_in, parse_client_pin, CacheKey, CACHE_CAPACITY,
    };

    fn hash() -> String {
        "ab".repeat(32)
    }

    /// 合法：`v1 <64 hex>`，大写返回小写；writer 的结尾换行可有可无。
    #[test]
    fn a_well_formed_pin_parses_and_normalizes_to_lowercase() {
        let lower = hash();
        assert_eq!(
            parse_client_pin(&format!("v1 {lower}\n")).as_deref(),
            Some(lower.as_str())
        );
        assert_eq!(
            parse_client_pin(&format!("v1 {}\n", lower.to_uppercase())).as_deref(),
            Some(lower.as_str())
        );
        assert_eq!(
            parse_client_pin(&format!("v1 {lower}")).as_deref(),
            Some(lower.as_str())
        );
    }

    /// 严格解析：前缀、长度、hex、多余行、CRLF、行列空白一律拒绝。
    #[test]
    fn malformed_pins_are_refused() {
        let lower = hash();
        for bad in [
            String::new(),
            lower.clone(),
            format!("v1 {lower}\r\n"),
            format!("v2 {lower}\n"),
            format!("v1{} \n", lower),
            format!("v1  {lower}\n"),
            format!("v1 {}\n", "ab".repeat(31)),
            format!("v1 {}\n", "ab".repeat(33)),
            format!("v1 {}\n", "zz".repeat(32)),
            format!("v1 {lower}\nv1 {lower}\n"),
            format!("v1 {lower}\n\n"),
            format!("v1 {lower} \n"),
            format!(" v1 {lower}\n"),
        ] {
            assert_eq!(parse_client_pin(&bad), None, "{bad:?} 必须被拒绝");
        }
    }

    fn key(pid: u32, created: u64, image: &str, pinned: &str) -> CacheKey {
        CacheKey {
            pid,
            created,
            image: image.into(),
            pinned: pinned.into(),
        }
    }

    /// 同键命中；pid / 创建时间 / 镜像路径 / 钉住值任一不同都必须 miss。
    #[test]
    fn the_cache_hits_only_the_exact_process_identity() {
        let cache = Mutex::new(Vec::new());
        let pinned = hash();
        let base = key(4321, 133_000_000_000_000_000, r"C:\Veyl\veyl.exe", &pinned);

        assert!(!cache_lookup_in(&cache, &base), "空缓存必须 miss");
        cache_store_in(&cache, base.clone());
        assert!(cache_lookup_in(&cache, &base), "同键必须命中");

        for other in [
            // 另一个进程。
            key(4322, base.created, &base.image, &base.pinned),
            // pid 相同、创建时间不同：pid 被复用。
            key(
                base.pid,
                base.created.wrapping_add(1),
                &base.image,
                &base.pinned,
            ),
            // 镜像路径不同。
            key(base.pid, base.created, r"C:\Other\veyl.exe", &base.pinned),
            // 钉住值不同：重装/升级后旧条目不得命中。
            key(base.pid, base.created, &base.image, &"cd".repeat(32)),
        ] {
            assert!(!cache_lookup_in(&cache, &other), "{other:?} 不得命中");
        }
    }

    /// 容量以内逐条保留；再插一条超出容量即整体清空。
    #[test]
    fn the_cache_clears_itself_once_full() {
        let cache = Mutex::new(Vec::new());
        let pinned = hash();
        let keys: Vec<CacheKey> = (0..CACHE_CAPACITY as u32)
            .map(|pid| key(pid, 1, r"C:\Veyl\veyl.exe", &pinned))
            .collect();
        for key in &keys {
            cache_store_in(&cache, key.clone());
        }
        assert!(
            keys.iter().all(|key| cache_lookup_in(&cache, key)),
            "容量以内必须全部保留"
        );

        let overflow = key(9999, 2, r"C:\Veyl\veyl.exe", &pinned);
        cache_store_in(&cache, overflow.clone());
        assert!(cache_lookup_in(&cache, &overflow), "新条目必须写入");
        assert!(
            keys.iter().all(|key| !cache_lookup_in(&cache, key)),
            "超出容量必须整体清空"
        );
    }

    /// 取不到进程创建时间就不构造键：跳过缓存（照常哈希）。
    #[test]
    fn a_missing_creation_time_skips_the_cache() {
        assert_eq!(cache_key(4321, None, r"C:\Veyl\veyl.exe", &hash()), None);
        assert!(cache_key(4321, Some(1), r"C:\Veyl\veyl.exe", &hash()).is_some());
    }

    /// 锁中毒：查询按 miss、写入直接放弃——只降速，不放松校验。
    #[test]
    fn a_poisoned_lock_degrades_to_miss() {
        let cache = Mutex::new(Vec::new());
        let base = key(4321, 1, r"C:\Veyl\veyl.exe", &hash());
        cache_store_in(&cache, base.clone());
        assert!(cache_lookup_in(&cache, &base));

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.lock().expect("首次加锁不会中毒");
            panic!("故意让缓存锁中毒");
        }));
        assert!(panicked.is_err());

        assert!(!cache_lookup_in(&cache, &base), "锁中毒必须按 miss 处理");
        let extra = key(4322, 2, r"C:\Veyl\veyl.exe", &hash());
        cache_store_in(&cache, extra.clone());
        assert!(!cache_lookup_in(&cache, &extra), "中毒后写入必须放弃");

        // 直接检查锁内的 Vec：确认是「放弃写入」，而不是「写进去但查不到」。
        let entries = match cache.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert_eq!(entries.len(), 1, "中毒后不得写入新条目");
        assert!(!entries.contains(&extra), "extra 不得进入缓存");
    }
}
