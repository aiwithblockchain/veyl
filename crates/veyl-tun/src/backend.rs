//! 平台无关的 TUN 特权后端契约（`docs/contracts/tun-backend.md` v1.0.6）。
//!
//! 这里只有 `TunBackend` 与数据结构，**不含任何平台 API**。
//! 会话状态（`session.rs`）只依赖这一层；macOS 的实现是
//! `xpc::MacXpcBackend`，Windows 的实现由 `tun/windows/` 提供。
//!
//! 两条不能丢的语义：
//! - `start` 是**替换语义**（先停旧实例再起新的），绝不返回「已在运行」；
//! - `stop` 是**幂等**的，没在运行也返回成功。

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::privilege::{
    HelperStatus, PrivilegeError, ERR_HELPER_INSTALL_FAILED, ERR_HELPER_MISSING, ERR_TUN_DENIED,
    ERR_TUN_START_FAILED,
};

/// 客户端等 `status` / `stop` 回复的上限（契约 §1.3）。
pub const TUN_REPLY_DEADLINE_CONTROL: Duration = Duration::from_secs(10);

/// 客户端等 `start` 回复的上限。
///
/// 必须覆盖 helper 的**最慢一次冷启动**：2026-11-11 真机 `runtime=33018ms`
/// （随包运行时验签 + 读取 + 哈希 + 写盘）+ `check=3626ms`，helper 侧另有两段
/// 自有上限——等规则 ≤15s（`RULES_WAIT_DEADLINE`）、准备阶段含 check ≤25s
/// （`START_PREPARE_DEADLINE`）。33 + 15 + 25 = 73 秒，再留 IPC 与慢盘余量，
/// 取 90 秒。**旧值 30 秒会让冷启动必然误报失败**，而隧道其实几秒后就起来了。
pub const TUN_REPLY_DEADLINE_START: Duration = Duration::from_secs(90);

/// 客户端等 `proxy_exec` 回复的上限。
///
/// helper 侧单条命令上限 12 秒、整批预算 45 秒（批次 1.5 的常量），
/// 60 秒覆盖整批预算 + IPC 余量，保证 helper 先于客户端失败并回包。
/// **超时后命令可能仍在执行**：调用方不得改用直连路径重写，
/// 否则两批 networksetup 会交错（见契约 §1.3）。
pub const TUN_REPLY_DEADLINE_PROXY_EXEC: Duration = Duration::from_secs(60);

/// 会话租约句柄：TUN 运行期间 App 保持的一条空闲连接。
///
/// macOS 上是真实 XPC 连接；其它平台暂时没有租约机制，留空类型占位。
#[cfg(target_os = "macos")]
pub type TunLease = crate::xpc::Lease;
#[cfg(not(target_os = "macos"))]
pub struct TunLease;

pub trait TunBackend: Send + Sync {
    /// 查特权组件的注册状态。纯查询，不触发任何系统弹窗。
    fn availability(&self) -> Result<HelperStatus, TunError>;

    /// 确保可用：必要时触发一次系统授权流程。**幂等**。
    fn ensure_available(&self) -> Result<HelperStatus, TunError>;

    /// 起 TUN。替换语义：已有实例先停再起。
    fn start(&self, config: &str) -> Result<StartReply, TunError>;

    /// 停 TUN。幂等：没在运行也返回成功。
    fn stop(&self) -> Result<(), TunError>;

    /// 同 `stop`，但允许调用方指定更长的等待上限。
    ///
    /// 强制重置用：`start` 可能还在准备规则，`stop` 要排到它后面。
    /// 默认实现忽略上限，由具体后端决定。
    fn stop_with_deadline(&self, _deadline: Duration) -> Result<(), TunError> {
        self.stop()
    }

    /// 刷新系统 DNS 缓存。
    ///
    /// 默认执行本机命令；macOS 上 mDNSResponder 只有 root 才 HUP 得动，
    /// 由 `MacXpcBackend` 走特权助手覆盖。
    fn flush_dns(&self) -> Result<(), TunError> {
        crate::netcfg::flush_dns().map_err(|error| {
            TunError::new(
                TunErrorCode::Internal,
                format!("刷新 DNS 缓存失败：{error}"),
            )
        })
    }

    /// 还原连接期间被改写的系统 DNS（指向公网地址、让查询进隧道的那一步）。
    ///
    /// 幂等：没改过就是空操作。默认实现什么都不做——只有会改系统 DNS 的平台需要覆盖。
    fn restore_dns(&self) -> Result<(), TunError> {
        Ok(())
    }

    /// 读快照。随时可调，不改变状态；必须便宜（一次 IPC，不读大文件、不 spawn）。
    fn status(&self) -> Result<TunSnapshot, TunError>;

    /// 让特权组件换新映像：helper 回 ok 后自行退出，由 launchd 拉起新进程。
    /// 旧 helper 不认识这个方法，会返回 `bad_request`——这就是版本协商。
    fn restart(&self) -> Result<(), TunError>;

    /// 拿一条会话租约。默认平台没有租约机制。
    ///
    /// 旧 helper 不认识 `lease`，返回 `bad_request`；调用方只记日志、不因此
    /// 让连接失败——租约是崩溃兜底，不是连接的前提。
    fn acquire_lease(&self) -> Result<Option<TunLease>, TunError> {
        Ok(None)
    }

    /// 把一批 `networksetup` 代理命令交给常驻 helper 执行（macOS）。
    ///
    /// **不是跨平台必需能力**：默认实现明确不支持，Windows 与其它平台
    /// 不需要实现、也不新增任何 handler；只有 `MacXpcBackend` 覆盖。
    /// 成功返回 helper 实际执行的条数（首败即停时是失败前条数）。
    fn proxy_exec(&self, _commands: &[u8]) -> Result<u32, TunError> {
        Err(unsupported_platform_error())
    }

    /// 探测 helper 是否支持 `proxy_exec`（空命令批：新 helper 回 ok，
    /// 旧 helper 回 `bad_request`）。默认不支持，只有 macOS 覆盖。
    fn probe_proxy_exec(&self) -> Result<ProxyExecCapability, TunError> {
        Ok(ProxyExecCapability::Unsupported)
    }
}

/// `proxy_exec` 能力探测结论（跨平台语义；非 macOS 恒为 `Unsupported`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyExecCapability {
    /// 新 helper：认识 `proxy_exec`，空批回 ok + written=0。
    Ready,
    /// 旧 helper：不认识该方法（对未知 method 固定回 `bad_request`）。
    HelperTooOld,
    /// helper 认识方法但拒绝了探测：原样带回 code/message。
    Rejected { code: String, message: String },
    /// 当前平台没有这条路径。
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClashApi {
    /// `127.0.0.1:<port>`，端口只在 49152–65535。
    pub addr: String,
    /// 本次进程生命周期内有效的随机串。不得进日志。
    pub secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DnsHijack {
    /// 连接期系统 DNS 是否已指向隧道。
    pub applied: bool,
    /// 未接管的原因；`applied = true` 时为 null。
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartReply {
    pub pid: u32,
    pub clash_api: ClashApi,
    /// ISO 8601 UTC，由特权侧生成。
    pub since: String,
    /// DNS 接管结果。**失败不影响连接**：DNS 是优化项，隧道才是产品。
    #[serde(default)]
    pub dns_hijack: DnsHijack,
}

/// 字段恒存在，无值写 `null`——省略键会让 TS 消费方拿到 `undefined`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunSnapshot {
    pub running: bool,
    pub pid: Option<u32>,
    pub clash_api: Option<ClashApi>,
    pub since: Option<String>,
    pub last_error: Option<TunErrorRecord>,
    /// 连接期系统 DNS 接管结果；未连接时为默认值（applied=false, reason=null）。
    #[serde(default)]
    pub dns_hijack: DnsHijack,
    /// 特权组件构建标识，仅诊断用。旧 helper 不返回时为 null。
    #[serde(default)]
    pub helper_build: Option<String>,
    /// 特权组件版本，仅诊断用。旧 helper 不返回时为 null。
    #[serde(default)]
    pub helper_version: Option<String>,
    /// 回复 status 的 helper 进程 pid。只用于 App 侧取运行中 cdhash，
    /// 不跨进程序列化（Windows 服务的快照里没有这个键）。
    #[serde(skip)]
    pub helper_pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunErrorRecord {
    pub code: TunErrorCode,
    pub message: String,
    pub at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunErrorCode {
    // ---- wire 码：特权侧 → 界面进程（§4.2） ----
    BadRequest,
    ConfigTooLarge,
    ConfigInvalid,
    ConfigForbidden,
    RuleSetMissing,
    RuntimeMissing,
    TunStartFailed,
    Internal,
    // ---- 权限层：由 `ensure_available` 产生，不跨线（§2、§4.3） ----
    TunDenied,
    HelperMissing,
    HelperInstallFailed,
    // ---- 本地错误：界面进程自己产生（§4.4） ----
    /// 注册还在（`status` = Enabled）但 launchd 起不来助手：自愈（注销 →
    /// 重新注册 → 重试一次）之后仍然连不上。不是网络故障。
    HelperUnavailable,
    Timeout,
    PeerUnverified,
    TransportError,
    UnsupportedPlatform,
    /// 本次连接已被切配置 / 断开取代：请求作废，不是故障，也不跨线。
    Cancelled,
}

impl TunErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            TunErrorCode::BadRequest => "bad_request",
            TunErrorCode::ConfigTooLarge => "config_too_large",
            TunErrorCode::ConfigInvalid => "config_invalid",
            TunErrorCode::ConfigForbidden => "config_forbidden",
            TunErrorCode::RuleSetMissing => "rule_set_missing",
            TunErrorCode::RuntimeMissing => "runtime_missing",
            TunErrorCode::TunStartFailed => "tun_start_failed",
            TunErrorCode::Internal => "internal",
            TunErrorCode::TunDenied => "tun_denied",
            TunErrorCode::HelperMissing => "helper_missing",
            TunErrorCode::HelperInstallFailed => "helper_install_failed",
            TunErrorCode::HelperUnavailable => "helper_unavailable",
            TunErrorCode::Timeout => "timeout",
            TunErrorCode::PeerUnverified => "peer_unverified",
            TunErrorCode::TransportError => "transport_error",
            TunErrorCode::UnsupportedPlatform => "unsupported_platform",
            TunErrorCode::Cancelled => "cancelled",
        }
    }

    /// 只有这八个是跨线传输的 wire 码；本地错误不得混进去（§4.4）。
    pub fn is_wire(self) -> bool {
        matches!(
            self,
            TunErrorCode::BadRequest
                | TunErrorCode::ConfigTooLarge
                | TunErrorCode::ConfigInvalid
                | TunErrorCode::ConfigForbidden
                | TunErrorCode::RuleSetMissing
                | TunErrorCode::RuntimeMissing
                | TunErrorCode::TunStartFailed
                | TunErrorCode::Internal
        )
    }

    /// 特权侧回的字符串码翻回枚举；不认识的按 `tun_start_failed` 处理，
    /// 但原串仍会写进 `details.wire_code`，不丢诊断信息。
    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "bad_request" => TunErrorCode::BadRequest,
            "config_too_large" => TunErrorCode::ConfigTooLarge,
            "config_invalid" => TunErrorCode::ConfigInvalid,
            "config_forbidden" => TunErrorCode::ConfigForbidden,
            "rule_set_missing" => TunErrorCode::RuleSetMissing,
            "runtime_missing" => TunErrorCode::RuntimeMissing,
            "tun_start_failed" => TunErrorCode::TunStartFailed,
            "internal" => TunErrorCode::Internal,
            _ => return None,
        })
    }

    /// 翻译成前端认的 `details.reason`（§4.3）。界面进程负责翻译，不能把 wire 码直接甩给 UI。
    pub fn ui_reason(self) -> &'static str {
        match self {
            TunErrorCode::TunDenied => "tun_denied",
            TunErrorCode::HelperMissing
            | TunErrorCode::HelperInstallFailed
            | TunErrorCode::HelperUnavailable
            | TunErrorCode::PeerUnverified => "helper_missing",
            TunErrorCode::UnsupportedPlatform => "unsupported_platform",
            TunErrorCode::Cancelled => "cancelled",
            _ => "tun_start_failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunError {
    pub code: TunErrorCode,
    /// 给用户看的中文，不含路径、凭据与内部错误栈。
    pub message: String,
    /// 结构化诊断，不含路径与凭据。
    pub detail: Option<serde_json::Value>,
}

impl TunError {
    pub fn new(code: TunErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<serde_json::Value>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// 权限层的 `PrivilegeError` 只是在本地流转，这里翻成统一错误。
    pub fn from_privilege(error: PrivilegeError) -> Self {
        let code = match error.code {
            ERR_TUN_DENIED => TunErrorCode::TunDenied,
            ERR_HELPER_MISSING => TunErrorCode::HelperMissing,
            ERR_HELPER_INSTALL_FAILED => TunErrorCode::HelperInstallFailed,
            ERR_TUN_START_FAILED => TunErrorCode::TunStartFailed,
            _ => TunErrorCode::Internal,
        };
        Self {
            code,
            message: error.message,
            detail: error.detail.map(serde_json::Value::String),
        }
    }
}

impl std::fmt::Display for TunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for TunError {}

/// 非 macOS / 非 Windows 的占位实现：任何操作都明确说「这个平台还不支持」。
pub struct UnsupportedBackend;

impl TunBackend for UnsupportedBackend {
    fn availability(&self) -> Result<HelperStatus, TunError> {
        Ok(HelperStatus::Unsupported)
    }

    fn ensure_available(&self) -> Result<HelperStatus, TunError> {
        Err(unsupported_platform_error())
    }

    fn start(&self, _config: &str) -> Result<StartReply, TunError> {
        Err(unsupported_platform_error())
    }

    fn stop(&self) -> Result<(), TunError> {
        Err(unsupported_platform_error())
    }

    fn status(&self) -> Result<TunSnapshot, TunError> {
        Err(unsupported_platform_error())
    }

    fn restart(&self) -> Result<(), TunError> {
        Err(unsupported_platform_error())
    }
}

pub fn unsupported_platform_error() -> TunError {
    TunError::new(
        TunErrorCode::UnsupportedPlatform,
        "这个平台还不支持接管全部流量，请改用代理模式",
    )
}

// ---------------------------------------------------------------------------
// macOS 实现
//
// 放在这里而不是 `xpc.rs`：`xpc.rs` 被 helper 用 `#[path]` 引入，模块树里没有
// `backend`，在里面 `use super::backend` 会把 helper 编挂。这里只在主程序编译。
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::privilege::{app_location_hint, Registration, ERR_TUN_DENIED};
    use crate::protocol::mach_service;
    use crate::xpc::{self, Reply, XpcError};

    /// `start` 超时后核对真实状态的宽限：helper 可能只差几秒就完成。
    /// 超时不能直接判失败——2026-11-11 真机就是「界面报失败、隧道已经起来」。
    const TUN_START_RECONCILE: Duration = Duration::from_secs(10);

    /// 批准授权后首次 `start` 可能撞上 daemon 尚未就绪：`Unavailable` 表示连接
    /// 没建立、请求没发出去，重试是安全的。3 次尝试、间隔 250ms，总耗时 < 1 秒。
    const START_RETRY_ATTEMPTS: u32 = 3;
    const START_RETRY_INTERVAL: Duration = Duration::from_millis(250);

    /// 判定「助手是否活着」的探测上限。
    ///
    /// `status` 按契约 §1.3 必须便宜、且 helper 用并发队列处理请求（`xpc::set_target_queue`
    /// 的注释），正常在毫秒级返回。3 秒还拿不到回复，就不是「在忙」而是通道没通。
    const HELPER_PROBE_DEADLINE: Duration = Duration::from_secs(3);

    /// 自愈失败的统一文案。不说「换节点」——这是注册/安装问题，不是网络问题。
    const HELPER_UNAVAILABLE_MESSAGE: &str =
        "后台助手注册与系统状态不一致，已尝试修复；仍失败请重启系统或重装应用";

    /// 一次连接里 `ensure_available` 会被调用两次（连接前置检查 + `launch_registered`）。
    /// 这个窗口内的第二次直接复用上一次结论，避免坏注册触发多轮 probe/repair、
    /// 或连续弹出授权引导。
    const ENSURE_REUSE_WINDOW: Duration = Duration::from_secs(1);

    /// `start` 的短重试接缝：只重试 `Unavailable`。
    /// `Server` / `Interrupted` / `Protocol` 一律不重试——
    /// 它们表示请求可能已经送达，重发会撞上 helper 的「正在启动」而不是补一条新连接。
    fn call_start_with_retry<T, F>(mut call: F) -> Result<T, XpcError>
    where
        F: FnMut() -> Result<T, XpcError>,
    {
        let mut attempt = 1;
        loop {
            match call() {
                Err(XpcError::Unavailable(detail)) if attempt < START_RETRY_ATTEMPTS => {
                    log::debug!(
                        "XPC start 连接未建立（第 {attempt}/{START_RETRY_ATTEMPTS} 次），{}ms 后重试：{detail}",
                        START_RETRY_INTERVAL.as_millis()
                    );
                    std::thread::sleep(START_RETRY_INTERVAL);
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    /// 把现有 XPC 通道与 SMAppService 注册包成契约后端。
    pub struct MacXpcBackend {
        registration: Arc<dyn Registration>,
        /// 最近一次 `ensure_available` 的结论与时刻；短窗口内复用，见
        /// `ENSURE_REUSE_WINDOW`。
        last_ensure: std::sync::Mutex<Option<(Instant, Result<HelperStatus, TunError>)>>,
    }

    impl MacXpcBackend {
        pub fn new(registration: Arc<dyn Registration>) -> Self {
            Self {
                registration,
                last_ensure: std::sync::Mutex::new(None),
            }
        }

        /// 真正的授权检查；缓存与复用在外层 `ensure_available`。
        fn ensure_available_fresh(&self) -> Result<HelperStatus, TunError> {
            self.registration
                .ensure_registered()
                .map_err(TunError::from_privilege)?;
            // 注册表说 Enabled，不代表 launchd 真的有 job：覆盖安装或手动
            // `launchctl bootout` 之后，BTM 记录还在、job 已经没了。连接前先探
            // 一次 XPC；确认损坏就修一次注册，别等 start 干等到超时。
            if self.registration.status() == HelperStatus::Enabled {
                let probe = self.probe_helper();
                // 只有「探测超时」才需要读 launchd 状态；探到助手活着时不要
                // 为了判断去 spawn 一次 launchctl。
                let damaged = match probe {
                    HelperProbe::Reachable => false,
                    HelperProbe::NoReply(ProbeMiss::TimedOut) => {
                        probe_says_registration_damaged(probe, &daemon_job_state())
                    }
                    HelperProbe::NoReply(_) => true,
                };
                if damaged {
                    log::warn!("后台助手注册为 Enabled 但 XPC 不可达，尝试修复注册");
                    self.registration
                        .repair_registration()
                        .map_err(repair_failed_error)?;
                }
            }
            Ok(self.registration.status())
        }
    }

    impl TunBackend for MacXpcBackend {
        fn availability(&self) -> Result<HelperStatus, TunError> {
            Ok(self.registration.status())
        }

        fn ensure_available(&self) -> Result<HelperStatus, TunError> {
            // 同一次连接里通常紧跟着 `launch_registered` 的第二次调用：复用刚
            // 得到的结论，别在坏注册上跑两轮 probe/repair。
            reuse_recent(&self.last_ensure, ENSURE_REUSE_WINDOW, || {
                self.ensure_available_fresh()
            })
        }

        fn start(&self, config: &str) -> Result<StartReply, TunError> {
            // 自愈只可能在「助手根本没在回话」时发生；编排逻辑抽在
            // `start_with_self_heal` 里，用伪造闭包单测（见本模块 tests）。
            start_with_self_heal(
                || self.start_once(config),
                || self.probe_helper(),
                || self.registration.repair_registration(),
                || self.registration.status(),
                daemon_job_state,
            )
        }

        fn stop(&self) -> Result<(), TunError> {
            self.stop_with_deadline(TUN_REPLY_DEADLINE_CONTROL)
        }

        fn stop_with_deadline(&self, deadline: Duration) -> Result<(), TunError> {
            match xpc::call_with_timeout(mach_service(), "stop", None, deadline) {
                Ok(_) => Ok(()),
                Err(error) => Err(map_xpc_error(error)),
            }
        }

        fn flush_dns(&self) -> Result<(), TunError> {
            match xpc::call_with_timeout(
                mach_service(),
                "flush_dns",
                None,
                TUN_REPLY_DEADLINE_CONTROL,
            ) {
                Ok(Reply::Flushed) => Ok(()),
                Ok(_) => Err(TunError::new(
                    TunErrorCode::Internal,
                    "特权助手回了意料之外的结果",
                )),
                Err(error) => Err(map_xpc_error(error)),
            }
        }

        fn restore_dns(&self) -> Result<(), TunError> {
            match xpc::call_with_timeout(
                mach_service(),
                "restore_dns",
                None,
                TUN_REPLY_DEADLINE_CONTROL,
            ) {
                Ok(Reply::Flushed) => Ok(()),
                Ok(_) => Err(TunError::new(
                    TunErrorCode::Internal,
                    "特权助手回了意料之外的结果",
                )),
                Err(error) => Err(map_xpc_error(error)),
            }
        }

        fn status(&self) -> Result<TunSnapshot, TunError> {
            match xpc::call_with_timeout_peer(
                mach_service(),
                "status",
                None,
                TUN_REPLY_DEADLINE_CONTROL,
            ) {
                Ok((
                    Reply::Status {
                        running,
                        pid,
                        clash_addr,
                        clash_secret,
                        since,
                        dns_applied,
                        dns_reason,
                        helper_build,
                        helper_version,
                    },
                    helper_pid,
                )) => Ok(TunSnapshot {
                    running,
                    pid: if running { pid } else { None },
                    clash_api: match (clash_addr, clash_secret) {
                        (Some(addr), Some(secret)) => Some(ClashApi { addr, secret }),
                        // 未运行时 helper 不写这两项；缺一项也当作未知，不拼半份。
                        _ => None,
                    },
                    since: if running { since } else { None },
                    last_error: None,
                    dns_hijack: DnsHijack {
                        applied: dns_applied,
                        reason: dns_reason,
                    },
                    helper_build,
                    helper_version,
                    helper_pid: Some(helper_pid).filter(|pid| *pid > 0),
                }),
                Ok(_) => Err(TunError::new(
                    TunErrorCode::Internal,
                    "特权助手回了意料之外的结果",
                )),
                Err(error) => Err(map_xpc_error(error)),
            }
        }

        fn restart(&self) -> Result<(), TunError> {
            match xpc::call_with_timeout(mach_service(), "restart", None, TUN_REPLY_DEADLINE_CONTROL)
            {
                Ok(Reply::Restarted) => Ok(()),
                Ok(_) => Err(TunError::new(
                    TunErrorCode::Internal,
                    "特权助手回了意料之外的结果",
                )),
                // 旧 helper 不认识 restart：这是版本协商的正常结果，
                // 原样带出 wire_code，由调用方翻译成「需要管理员重启」。
                Err(error) => Err(map_xpc_error(error)),
            }
        }

        fn acquire_lease(&self) -> Result<Option<TunLease>, TunError> {
            xpc::open_lease(mach_service(), TUN_REPLY_DEADLINE_CONTROL)
                .map(Some)
                .map_err(map_xpc_error)
        }

        fn proxy_exec(&self, commands: &[u8]) -> Result<u32, TunError> {
            xpc::call_proxy_exec(mach_service(), commands, TUN_REPLY_DEADLINE_PROXY_EXEC)
                .map_err(map_xpc_error)
        }

        fn probe_proxy_exec(&self) -> Result<ProxyExecCapability, TunError> {
            match xpc::probe_proxy_exec(mach_service(), TUN_REPLY_DEADLINE_CONTROL) {
                Ok(xpc::ProxyExecProbe::Ready) => Ok(ProxyExecCapability::Ready),
                Ok(xpc::ProxyExecProbe::HelperTooOld) => Ok(ProxyExecCapability::HelperTooOld),
                Ok(xpc::ProxyExecProbe::Rejected { code, message }) => {
                    Ok(ProxyExecCapability::Rejected { code, message })
                }
                Err(error) => Err(map_xpc_error(error)),
            }
        }
    }

    impl MacXpcBackend {
        /// 一次 `start`：发请求、翻译失败，超时后核对迟到的成功。
        ///
        /// 自愈编排在 `start_with_self_heal` 里，这里保持「只做一次」的语义。
        fn start_once(&self, config: &str) -> Result<StartReply, TunError> {
            let reply = call_start_with_retry(|| {
                xpc::call_with_timeout(
                    mach_service(),
                    "start",
                    Some(config.as_bytes()),
                    TUN_REPLY_DEADLINE_START,
                )
            });
            match reply {
                Ok(Reply::Started {
                    pid,
                    clash_addr,
                    clash_secret,
                    since,
                    dns_applied,
                    dns_reason,
                }) => Ok(StartReply {
                    pid,
                    clash_api: ClashApi {
                        addr: clash_addr,
                        secret: clash_secret,
                    },
                    // `since` 由 helper 生成（契约 §3.1），不是调用方时刻。
                    since,
                    dns_hijack: DnsHijack {
                        applied: dns_applied,
                        reason: dns_reason,
                    },
                }),
                Ok(_) => Err(TunError::new(
                    TunErrorCode::Internal,
                    "特权助手回了意料之外的结果",
                )),
                Err(error) => {
                    let mapped = map_xpc_error(error);
                    // 超时 ≠ 失败：冷启动时 helper 可能只差几秒就完成。先核对一次
                    // 真实状态（见 `reconcile_late_start`），接上已经在跑的隧道。
                    if mapped.code == TunErrorCode::Timeout {
                        if let Some(reply) = self.reconcile_late_start() {
                            return Ok(reply);
                        }
                    }
                    Err(mapped)
                }
            }
        }

        /// 问一次 `status`：只用来判断助手是否还活着，不看重它的业务内容。
        fn probe_helper(&self) -> HelperProbe {
            probe_of(xpc::call_with_timeout(
                mach_service(),
                "status",
                None,
                HELPER_PROBE_DEADLINE,
            ))
        }

        /// `start` 超时后的核对：隧道可能已经在跑，只是回复晚于客户端期限。
        ///
        /// 只认 `running` 的 status；没在跑就继续等到宽限结束，仍没有才返回 None
        /// （调用方报超时）。轮询而不是只查一次：2026-11-11 真机里 helper 用了 38 秒，
        /// 客户端 30 秒就超时了，只查一次会落在它完成前的空窗里。
        fn reconcile_late_start(&self) -> Option<StartReply> {
            let deadline = Instant::now() + TUN_START_RECONCILE;
            loop {
                if let Ok(snapshot) = self.status() {
                    if let (true, Some(pid), Some(clash_api)) =
                        (snapshot.running, snapshot.pid, snapshot.clash_api)
                    {
                        return Some(StartReply {
                            pid,
                            clash_api,
                            since: snapshot.since.unwrap_or_else(|| {
                                chrono::Utc::now()
                                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                            }),
                            dns_hijack: snapshot.dns_hijack,
                        });
                    }
                }
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }

    /// 探测结果：助手回了东西（哪怕是拒绝）或完全没回。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum HelperProbe {
        Reachable,
        NoReply(ProbeMiss),
    }

    /// 没拿到回复的原因。`TimedOut` 可能只是助手在忙，需要结合 launchd 状态；
    /// `Unreachable` 是通道根本建立不起来/被断开（判定口径来自
    /// `XpcError::is_no_reply`，只有一套标准）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ProbeMiss {
        TimedOut,
        Unreachable,
    }

    fn probe_of(reply: Result<Reply, XpcError>) -> HelperProbe {
        match reply {
            Ok(_) => HelperProbe::Reachable,
            Err(XpcError::Timeout) => HelperProbe::NoReply(ProbeMiss::TimedOut),
            // 明确回了拒绝也算活着；「没拿到回复」统一用 is_no_reply 判定。
            Err(error) if error.is_no_reply() => HelperProbe::NoReply(ProbeMiss::Unreachable),
            Err(_) => HelperProbe::Reachable,
        }
    }

    /// launchd 对这个 daemon 的已知状态。
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum LaunchdJob {
        /// `launchctl print` 读到的 `state = ...`。
        State(String),
        /// `launchctl print` 正常退出但没有 job：注册残留、job 已不存在。
        Missing,
        /// 读不到：launchctl 起不来、超时、或无权限——**不据此判损坏**。
        Unknown,
    }

    /// 探测结论是否足以判定注册损坏。
    ///
    /// - `status` 超时可能只是助手在忙（例如正在准备规则）：launchd 说
    ///   `running` 就不修；`spawn failed` / job 不存在才修。
    /// - launchctl 自己超时或不可用（`Unknown`）时保守处理，不据此修复。
    /// - 连不上/被断开（`Unreachable`）本身就是通道问题，直接修。
    fn probe_says_registration_damaged(probe: HelperProbe, launchd: &LaunchdJob) -> bool {
        match probe {
            HelperProbe::Reachable => false,
            HelperProbe::NoReply(ProbeMiss::Unreachable) => true,
            HelperProbe::NoReply(ProbeMiss::TimedOut) => match launchd {
                LaunchdJob::Unknown => false,
                LaunchdJob::State(state) if state == "running" => false,
                LaunchdJob::State(_) | LaunchdJob::Missing => true,
            },
        }
    }

    /// 短窗口内复用上一次结论。两次 `ensure_available` 落在同一次连接里时，
    /// 第二次不再 probe/repair（否则坏注册会跑 2–3 轮、反复弹授权）。
    fn reuse_recent<T: Clone>(
        slot: &std::sync::Mutex<Option<(Instant, T)>>,
        window: Duration,
        fresh: impl FnOnce() -> T,
    ) -> T {
        if let Ok(cache) = slot.lock() {
            if let Some((at, cached)) = cache.as_ref() {
                if at.elapsed() <= window {
                    return cached.clone();
                }
            }
        }
        let value = fresh();
        if let Ok(mut cache) = slot.lock() {
            *cache = Some((Instant::now(), value.clone()));
        }
        value
    }

    /// 这类失败**可能**是注册损坏：超时、连接没建立、传输中断。
    ///
    /// wire 码（helper 明确拒绝了请求）不在此列——助手既然能回话，就不能因为
    /// 一次业务失败去注销它的注册。
    fn start_failure_may_be_registration_damage(error: &TunError) -> bool {
        matches!(
            error.code,
            TunErrorCode::Timeout | TunErrorCode::HelperMissing | TunErrorCode::TransportError
        )
    }

    /// `start` 失败 → 探测 → 最多一次「修复注册 → 重试」。
    ///
    /// 真机故障（2026-12-03）：应用 bundle 被覆盖安装后，SMAppService 的注册
    /// 仍指向旧 bundle，`status()` 照样返回 `Enabled`，而 launchd 的 job 每次
    /// spawn 都失败（`state = spawn failed`，EX_CONFIG 78）。更极端的情况是
    /// 手动 `launchctl bootout` 后 job 直接不存在（XPC 回 `Connection invalid`），
    /// 而 BTM 与 `status()` 仍说 enabled——两者都表现为 start 拿不到回复。
    /// 旧逻辑只报超时/`helper_missing`，永远不会重新注册。
    ///
    /// 判据刻意分成两步，避免把「助手在忙」误判成注册损坏：
    /// 1. `start` 的失败是「没拿到回复」这一类；
    /// 2. 紧接着的 `status` 探测也拿不到回复。
    ///
    /// 只要 `status` 能回（包括回「没在跑」或拒绝），就说明助手活着，原样返回
    /// `start` 的失败，不碰注册。
    fn start_with_self_heal<T>(
        mut start: impl FnMut() -> Result<T, TunError>,
        mut probe: impl FnMut() -> HelperProbe,
        mut repair: impl FnMut() -> Result<(), PrivilegeError>,
        registration_status: impl Fn() -> HelperStatus,
        launchd_state: impl Fn() -> LaunchdJob,
    ) -> Result<T, TunError> {
        let first = match start() {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        if !start_failure_may_be_registration_damage(&first) {
            return Err(first);
        }
        let probe = probe();
        if probe == HelperProbe::Reachable {
            return Err(first);
        }
        // 只有「超时 + launchd 说 job 还在跑」允许放过；其余无回复都按损坏处理。
        let launchd_state = launchd_state();
        if !probe_says_registration_damaged(probe, &launchd_state) {
            log::warn!("助手 status 探测超时但 launchd job 仍在运行，按忙处理，不修复注册");
            return Err(first);
        }

        // 只自愈一次：修复注册 → 重试原请求，不递归、不循环。
        if let Err(recovery) = repair() {
            return Err(recovery_failed_error(
                &first,
                &recovery,
                registration_status().as_str(),
                launchd_state_label(&launchd_state),
            ));
        }

        match start() {
            Ok(value) => Ok(value),
            Err(retry) => Err(helper_unavailable_error(
                &first,
                &retry,
                registration_status().as_str(),
                launchd_state_label(&launchd_state),
            )),
        }
    }

    /// 只把可判定的 launchd 状态写进 detail，不倾倒命令输出；
    /// `Unknown`（launchctl 超时/不可用）不写，避免把读不到当成结论。
    fn launchd_state_label(state: &LaunchdJob) -> Option<String> {
        match state {
            LaunchdJob::State(state) => Some(state.clone()),
            LaunchdJob::Missing => Some("not found".to_string()),
            LaunchdJob::Unknown => None,
        }
    }

    fn helper_unavailable_error(
        first: &TunError,
        retry: &TunError,
        registration: &'static str,
        launchd_state: Option<String>,
    ) -> TunError {
        TunError::new(TunErrorCode::HelperUnavailable, HELPER_UNAVAILABLE_MESSAGE).with_detail(
            serde_json::json!({
                "local_code": "helper_unavailable",
                "start_failure": first.code.as_str(),
                "retry_failure": retry.code.as_str(),
                "registration": registration,
                // launchd 的 job state（如 `spawn failed`）：只取这一段，不倒命令输出。
                "launchd_state": launchd_state,
            }),
        )
    }

    /// 自愈本身失败。`tun_denied` 例外：重新注册后系统要求重新授权时，正确的
    /// 下一步是去登录项点「允许」，不是重装。
    fn recovery_failed_error(
        first: &TunError,
        recovery: &PrivilegeError,
        registration: &'static str,
        launchd_state: Option<String>,
    ) -> TunError {
        if recovery.code == ERR_TUN_DENIED {
            return TunError::from_privilege(recovery.clone()).with_detail(serde_json::json!({
                "local_code": "helper_unavailable",
                "start_failure": first.code.as_str(),
                "recovery_error": recovery.code,
                "registration": registration,
                "launchd_state": launchd_state,
            }));
        }
        TunError::new(TunErrorCode::HelperUnavailable, HELPER_UNAVAILABLE_MESSAGE).with_detail(
            serde_json::json!({
                "local_code": "helper_unavailable",
                "start_failure": first.code.as_str(),
                "recovery_error": recovery.code,
                "recovery_detail": recovery.detail,
                "registration": registration,
                "launchd_state": launchd_state,
            }),
        )
    }

    /// 连接前修复注册失败。`tun_denied` 保留原意（需要用户去批准），其余统一
    /// 报「注册与系统状态不一致」，不让调用方以为这是网络或节点问题。
    fn repair_failed_error(recovery: PrivilegeError) -> TunError {
        if recovery.code == ERR_TUN_DENIED {
            return TunError::from_privilege(recovery);
        }
        TunError::new(TunErrorCode::HelperUnavailable, HELPER_UNAVAILABLE_MESSAGE).with_detail(
            serde_json::json!({
                "local_code": "helper_unavailable",
                "stage": "preflight_repair",
                "recovery_error": recovery.code,
                "recovery_detail": recovery.detail,
            }),
        )
    }

    /// launchd 里这个 daemon 的 job state（`running` / `spawn failed` / ...）。
    ///
    /// 仅用于错误 detail 与自愈判定：读不到就返回 None，绝不影响主流程。
    /// label 取 identity 注入的 `mach_service`，不写死服务名。
    fn daemon_job_state() -> LaunchdJob {
        use std::io::Read;
        use std::process::{Command, Stdio};

        let label = crate::identity::mach_service();
        let Ok(mut child) = Command::new("/bin/launchctl")
            .args(["print", &format!("system/{label}")])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return LaunchdJob::Unknown;
        };

        // launchctl 正常是毫秒级；卡住时不能拖住连接路径，也不能据此判损坏。
        let deadline = Instant::now() + Duration::from_millis(500);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return LaunchdJob::Unknown;
                }
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return LaunchdJob::Unknown;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        if !status.success() {
            return LaunchdJob::Unknown;
        }
        let mut output = String::new();
        if child
            .stdout
            .take()
            .and_then(|mut out| out.read_to_string(&mut output).ok())
            .is_none()
        {
            return LaunchdJob::Unknown;
        }
        match output.lines().find_map(|line| {
            line.trim()
                .strip_prefix("state = ")
                .map(|state| state.trim().to_string())
        }) {
            Some(state) => LaunchdJob::State(state),
            // 正常退出却没有 job：注册残留（`sfltool dumpbtm` 仍 enabled）。
            None => LaunchdJob::Missing,
        }
    }

    /// XPC 的失败翻译成用户能懂的两类：**助手不在**（权限/安装），
    /// 和**助手在但拒绝了**（启动失败）。两者都不该被当成网络故障。
    ///
    /// 本地错误（超时、传输失败）按契约 §4.4 放在 `details.local_code`，
    /// 不混进 wire 码；helper 返回的 wire 码原样放进 `details.wire_code`。
    pub fn map_xpc_error(error: XpcError) -> TunError {
        match error {
            XpcError::Unavailable(detail) => {
                let mut message = String::from("连不上特权助手，接管全部流量需要它");
                if let Some(hint) = app_location_hint() {
                    message.push_str(&format!("。{hint}"));
                }
                // 契约 §4.4：这是**调用竞态**（服务没起来/连接被拒），不是
                // `ensure_available` 的可用性结论，所以带上 local_code。
                // 权限层失败由 `TunError::from_privilege` 产生，那条不应带 local_code。
                TunError::new(TunErrorCode::HelperMissing, message).with_detail(
                    serde_json::json!({ "local_code": "helper_missing", "detail": detail }),
                )
            }
            XpcError::Server { code, message } => {
                let parsed = TunErrorCode::from_wire(&code).unwrap_or(TunErrorCode::TunStartFailed);
                TunError::new(parsed, message).with_detail(serde_json::json!({ "wire_code": code }))
            }
            XpcError::Protocol(detail) => {
                TunError::new(TunErrorCode::TransportError, "特权助手返回了无法识别的回复")
                    .with_detail(
                        serde_json::json!({ "local_code": "transport_error", "detail": detail }),
                    )
            }
            // 连接被中断是传输层问题，不是「没装/没批准」。
            XpcError::Interrupted(detail) => {
                TunError::new(TunErrorCode::TransportError, "与特权助手的连接中断").with_detail(
                    serde_json::json!({ "local_code": "transport_error", "detail": detail }),
                )
            }
            XpcError::Timeout => {
                TunError::new(TunErrorCode::Timeout, "特权助手没有在限定时间内回复")
                    .with_detail(serde_json::json!({ "local_code": "timeout" }))
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// proxy_exec 的期限必须晚于 helper 的整批预算（45 秒），
        /// 否则客户端先超时，而命令可能还在 helper 里跑。
        #[test]
        fn the_proxy_exec_deadline_covers_the_helper_batch_budget() {
            assert_eq!(TUN_REPLY_DEADLINE_PROXY_EXEC, Duration::from_secs(60));
            assert!(TUN_REPLY_DEADLINE_PROXY_EXEC > Duration::from_secs(45));
        }

        /// 不是跨平台必需能力：默认实现明确不支持，Windows 无需实现、
        /// 也不会因此新增 handler。
        #[test]
        fn proxy_exec_is_not_a_required_backend_method() {
            let backend = UnsupportedBackend;
            assert_eq!(
                backend.probe_proxy_exec().unwrap(),
                ProxyExecCapability::Unsupported
            );
            let error = backend.proxy_exec(br#"{"commands":[]}"#).unwrap_err();
            assert_eq!(error.code, TunErrorCode::UnsupportedPlatform);
        }

        #[test]
        fn unavailable_helper_is_reported_as_a_permission_problem() {
            let error = map_xpc_error(XpcError::Unavailable("connection invalid".into()));
            assert_eq!(error.code, TunErrorCode::HelperMissing);
            assert_eq!(error.code.ui_reason(), "helper_missing");
            // 测试环境不在 /Applications，提示必须带上。
            assert!(error.message.contains("应用程序"), "{}", error.message);
        }

        #[test]
        fn a_server_rejection_is_a_start_failure_not_a_permission_problem() {
            let error = map_xpc_error(XpcError::Server {
                code: "config_forbidden".into(),
                message: "不允许远程引用".into(),
            });
            // wire 码原样保留，界面理由仍是 tun_start_failed（§4.3）。
            assert_eq!(error.code, TunErrorCode::ConfigForbidden);
            assert!(error.code.is_wire());
            assert_eq!(error.code.ui_reason(), "tun_start_failed");
            assert_eq!(error.message, "不允许远程引用");
            assert_eq!(error.detail.unwrap()["wire_code"], "config_forbidden");
        }

        /// 契约 §1.3 / §4.4：超时是本地错误，不能混成 wire 码。
        #[test]
        fn a_timeout_is_a_local_error() {
            let error = map_xpc_error(XpcError::Timeout);
            assert_eq!(error.code, TunErrorCode::Timeout);
            assert!(!error.code.is_wire());
            assert_eq!(error.code.ui_reason(), "tun_start_failed");
            assert_eq!(error.detail.unwrap()["local_code"], "timeout");
        }

        /// 解析失败的回复按 transport_error 处理，同样不是 wire 码。
        #[test]
        fn a_malformed_reply_is_a_transport_error() {
            let error = map_xpc_error(XpcError::Protocol("garbage".into()));
            assert_eq!(error.code, TunErrorCode::TransportError);
            assert!(!error.code.is_wire());
            assert_eq!(error.detail.unwrap()["local_code"], "transport_error");
        }

        /// 连接中断不能伪装成「没装」：它是传输层问题。
        #[test]
        fn an_interrupted_connection_is_a_transport_error() {
            let error = map_xpc_error(XpcError::Interrupted("connection interrupted".into()));
            assert_eq!(error.code, TunErrorCode::TransportError);
            assert_eq!(error.code.ui_reason(), "tun_start_failed");
            assert_eq!(error.detail.unwrap()["local_code"], "transport_error");
        }

        /// 批准后首次 start：连接没建立（Unavailable）要短重试，第二次成功就用它。
        #[test]
        fn start_retries_once_when_the_connection_is_not_established() {
            let mut calls = 0;
            let result = call_start_with_retry(|| {
                calls += 1;
                if calls == 1 {
                    Err(XpcError::Unavailable("connection invalid".into()))
                } else {
                    Ok("started")
                }
            });
            assert_eq!(result.unwrap(), "started");
            assert_eq!(calls, 2);
        }

        /// 三次都 Unavailable 才放弃，最终仍走 helper_missing 的映射。
        #[test]
        fn start_gives_up_after_three_unavailable_attempts() {
            let mut calls = 0;
            let result: Result<(), _> = call_start_with_retry(|| {
                calls += 1;
                Err(XpcError::Unavailable("no daemon".into()))
            });
            assert!(matches!(result, Err(XpcError::Unavailable(_))));
            assert_eq!(calls, START_RETRY_ATTEMPTS);
            let error = map_xpc_error(result.unwrap_err());
            assert_eq!(error.code, TunErrorCode::HelperMissing);
        }

        /// 请求可能已送达的错误不重试：重发会撞上 helper 的「正在启动」。
        #[test]
        fn start_does_not_retry_server_or_transport_errors() {
            for reply in [
                XpcError::Server {
                    code: "config_forbidden".into(),
                    message: "不允许远程引用".into(),
                },
                XpcError::Interrupted("connection interrupted".into()),
                XpcError::Protocol("garbage".into()),
            ] {
                let mut calls = 0;
                let result: Result<(), _> = call_start_with_retry(|| {
                    calls += 1;
                    Err(reply.clone())
                });
                assert!(result.is_err());
                assert_eq!(calls, 1, "非 Unavailable 错误不能重试");
            }
        }

        // -------------------------------------------------------------------
        // 注册损坏的自愈
        // -------------------------------------------------------------------

        /// 探测只认「完全没回」：助手回了拒绝也说明它活着；没回的判定与
        /// `XpcError::is_no_reply` 同一套标准。
        #[test]
        fn probe_classification_separates_no_reply_from_live_rejections() {
            assert_eq!(
                probe_of(Err(XpcError::Timeout)),
                HelperProbe::NoReply(ProbeMiss::TimedOut)
            );
            for error in [
                XpcError::Unavailable("connection invalid".into()),
                XpcError::Interrupted("interrupted".into()),
            ] {
                assert_eq!(
                    probe_of(Err(error)),
                    HelperProbe::NoReply(ProbeMiss::Unreachable)
                );
            }
            assert_eq!(
                probe_of(Err(XpcError::Server {
                    code: "precondition_failed".into(),
                    message: "正在停止".into(),
                })),
                HelperProbe::Reachable
            );
            assert_eq!(
                probe_of(Err(XpcError::Protocol("garbage".into()))),
                HelperProbe::Reachable
            );
        }

        /// 探测超时但 launchd 说 job 还在跑：按忙处理，不修复注册；
        /// launchctl 自己读不到（Unknown）也保守地不修。
        #[test]
        fn a_status_timeout_with_a_running_job_is_treated_as_busy() {
            let timeout = HelperProbe::NoReply(ProbeMiss::TimedOut);
            assert!(!probe_says_registration_damaged(
                timeout,
                &LaunchdJob::State("running".into())
            ));
            assert!(!probe_says_registration_damaged(
                timeout,
                &LaunchdJob::Unknown
            ));
            assert!(probe_says_registration_damaged(
                timeout,
                &LaunchdJob::State("spawn failed".into())
            ));
            assert!(probe_says_registration_damaged(
                timeout,
                &LaunchdJob::Missing
            ));
            // 连不上 / 被断开不受「running」豁免：通道根本没通。
            assert!(probe_says_registration_damaged(
                HelperProbe::NoReply(ProbeMiss::Unreachable),
                &LaunchdJob::State("running".into())
            ));
        }

        /// 短时间内的第二次 ensure 直接复用结论：坏注册只修复一次，
        /// 不会在一次连接里跑 2–3 轮 probe/repair。
        #[test]
        fn two_ensures_in_one_connection_only_repair_once() {
            let slot = std::sync::Mutex::new(None);
            let repairs = std::cell::Cell::new(0u32);
            let fresh = || {
                // 一次完整的 ensure：探测不通 → 修复一次。
                repairs.set(repairs.get() + 1);
                Ok::<HelperStatus, TunError>(HelperStatus::Enabled)
            };
            let first = reuse_recent(&slot, ENSURE_REUSE_WINDOW, fresh);
            let second = reuse_recent(&slot, ENSURE_REUSE_WINDOW, fresh);
            assert!(first.is_ok() && second.is_ok());
            assert_eq!(repairs.get(), 1);
        }

        /// 真机证据：status 仍 Enabled，但 XPC 回 Connection invalid（映射成
        /// `helper_missing`）。修复注册一次后重试成功。
        #[test]
        fn enabled_status_with_a_dead_channel_self_heals_once() {
            let starts = std::cell::Cell::new(0u32);
            let repaired = std::cell::Cell::new(0u32);
            let result = start_with_self_heal(
                || {
                    starts.set(starts.get() + 1);
                    if starts.get() == 1 {
                        Err(TunError::new(TunErrorCode::HelperMissing, "连不上特权助手"))
                    } else {
                        Ok("started")
                    }
                },
                || HelperProbe::NoReply(ProbeMiss::Unreachable),
                || {
                    repaired.set(repaired.get() + 1);
                    Ok(())
                },
                || HelperStatus::Enabled,
                || LaunchdJob::Unknown,
            );
            assert_eq!(result.unwrap(), "started");
            assert_eq!(starts.get(), 2, "自愈后只重试一次");
            assert_eq!(repaired.get(), 1);
        }

        /// 修复后仍然失败：HELPER_UNAVAILABLE，文案指向注册不一致与重启/重装，
        /// 不许让人去换节点。
        #[test]
        fn a_retry_that_still_fails_reports_helper_unavailable() {
            let starts = std::cell::Cell::new(0u32);
            let result: Result<(), _> = start_with_self_heal(
                || {
                    starts.set(starts.get() + 1);
                    Err(TunError::new(TunErrorCode::HelperMissing, "连不上特权助手"))
                },
                || HelperProbe::NoReply(ProbeMiss::Unreachable),
                || Ok(()),
                || HelperStatus::Enabled,
                || LaunchdJob::State("spawn failed".into()),
            );
            let error = result.unwrap_err();
            assert_eq!(error.code, TunErrorCode::HelperUnavailable);
            assert!(!error.code.is_wire());
            assert_eq!(error.code.ui_reason(), "helper_missing");
            assert!(
                error.message.contains("系统状态不一致"),
                "{}",
                error.message
            );
            assert!(error.message.contains("重启系统"), "{}", error.message);
            assert!(!error.message.contains("节点"), "{}", error.message);
            let detail = error.detail.unwrap();
            assert_eq!(detail["local_code"], "helper_unavailable");
            assert_eq!(detail["start_failure"], "helper_missing");
            assert_eq!(detail["retry_failure"], "helper_missing");
            assert_eq!(detail["launchd_state"], "spawn failed");
            assert_eq!(starts.get(), 2, "不能反复自愈");
        }

        /// 助手在忙（status 还能回）不是注册损坏：绝不修复注册。
        #[test]
        fn a_business_timeout_never_touches_the_registration() {
            let starts = std::cell::Cell::new(0u32);
            let result: Result<(), _> = start_with_self_heal(
                || {
                    starts.set(starts.get() + 1);
                    Err(TunError::new(TunErrorCode::Timeout, "超时"))
                },
                || HelperProbe::Reachable,
                || panic!("业务超时不该修复注册"),
                || HelperStatus::Enabled,
                || LaunchdJob::State("running".into()),
            );
            assert_eq!(result.unwrap_err().code, TunErrorCode::Timeout);
            assert_eq!(starts.get(), 1);
        }

        /// wire 码说明 helper 正常回话：连探测都不做，原样返回。
        #[test]
        fn a_wire_rejection_is_returned_without_any_probe() {
            let result: Result<(), _> = start_with_self_heal(
                || {
                    Err(TunError::new(
                        TunErrorCode::ConfigForbidden,
                        "不允许远程引用",
                    ))
                },
                || panic!("wire 码不该探测"),
                || panic!("wire 码不该修复注册"),
                || HelperStatus::Enabled,
                || LaunchdJob::Unknown,
            );
            let error = result.unwrap_err();
            assert_eq!(error.code, TunErrorCode::ConfigForbidden);
        }

        /// 修复注册本身失败（例如 Apple Development 签名下的 EPERM）：报
        /// HELPER_UNAVAILABLE 并带上恢复失败的码，不能退化成超时。
        #[test]
        fn a_failed_recovery_reports_helper_unavailable_with_the_cause() {
            let result: Result<(), _> = start_with_self_heal(
                || Err(TunError::new(TunErrorCode::HelperMissing, "连不上")),
                || HelperProbe::NoReply(ProbeMiss::Unreachable),
                || Err(PrivilegeError::new(ERR_HELPER_INSTALL_FAILED, "EPERM")),
                || HelperStatus::Enabled,
                || LaunchdJob::Unknown,
            );
            let error = result.unwrap_err();
            assert_eq!(error.code, TunErrorCode::HelperUnavailable);
            assert!(!error.code.is_wire());
            let detail = error.detail.unwrap();
            assert_eq!(detail["recovery_error"], ERR_HELPER_INSTALL_FAILED);
        }

        /// 修复过程中系统要求重新授权：保留 tun_denied，让界面带去登录项。
        #[test]
        fn a_recovery_that_needs_approval_keeps_tun_denied() {
            let result: Result<(), _> = start_with_self_heal(
                || Err(TunError::new(TunErrorCode::HelperMissing, "连不上")),
                || HelperProbe::NoReply(ProbeMiss::Unreachable),
                || Err(PrivilegeError::new(ERR_TUN_DENIED, "请允许后台助手")),
                || HelperStatus::RequiresApproval,
                || LaunchdJob::Unknown,
            );
            let error = result.unwrap_err();
            assert_eq!(error.code, TunErrorCode::TunDenied);
            assert!(error.message.contains("允许"), "{}", error.message);
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::MacXpcBackend;

// ---------------------------------------------------------------------------
// Windows 实现
//
// 源码在 `tun/windows/backend.rs`，但用 `#[path]` 挂在**这里**：
// `tun/windows/mod.rs` 会被服务二进制整份引入，在那边声明会把 `TunBackend`
// 与服务端用不到的依赖一起编进一个 LocalSystem 进程。
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
#[path = "windows/backend.rs"]
mod win_pipe;

#[cfg(target_os = "windows")]
pub use win_pipe::WinPipeBackend;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_codes_and_local_codes_do_not_mix() {
        for code in [
            TunErrorCode::BadRequest,
            TunErrorCode::ConfigTooLarge,
            TunErrorCode::ConfigInvalid,
            TunErrorCode::ConfigForbidden,
            TunErrorCode::RuleSetMissing,
            TunErrorCode::RuntimeMissing,
            TunErrorCode::TunStartFailed,
            TunErrorCode::Internal,
        ] {
            assert!(code.is_wire(), "{} 应当是 wire 码", code.as_str());
        }
        for code in [
            TunErrorCode::TunDenied,
            TunErrorCode::HelperMissing,
            TunErrorCode::HelperInstallFailed,
            TunErrorCode::HelperUnavailable,
            TunErrorCode::Timeout,
            TunErrorCode::PeerUnverified,
            TunErrorCode::TransportError,
            TunErrorCode::UnsupportedPlatform,
        ] {
            assert!(!code.is_wire(), "{} 不是 wire 码", code.as_str());
        }
    }

    #[test]
    fn known_wire_codes_round_trip_and_unknown_falls_back() {
        let wire = [
            TunErrorCode::BadRequest,
            TunErrorCode::ConfigTooLarge,
            TunErrorCode::ConfigInvalid,
            TunErrorCode::ConfigForbidden,
            TunErrorCode::RuleSetMissing,
            TunErrorCode::RuntimeMissing,
            TunErrorCode::TunStartFailed,
            TunErrorCode::Internal,
        ];
        for code in wire {
            assert_eq!(TunErrorCode::from_wire(code.as_str()), Some(code));
        }
        assert_eq!(TunErrorCode::from_wire("already_running"), None);
        assert_eq!(TunErrorCode::from_wire(""), None);
    }

    #[test]
    fn ui_reasons_follow_the_contract_table() {
        assert_eq!(TunErrorCode::TunDenied.ui_reason(), "tun_denied");
        assert_eq!(TunErrorCode::HelperMissing.ui_reason(), "helper_missing");
        assert_eq!(
            TunErrorCode::HelperUnavailable.ui_reason(),
            "helper_missing"
        );
        assert_eq!(TunErrorCode::PeerUnverified.ui_reason(), "helper_missing");
        assert_eq!(
            TunErrorCode::UnsupportedPlatform.ui_reason(),
            "unsupported_platform"
        );
        for code in [
            TunErrorCode::ConfigForbidden,
            TunErrorCode::RuntimeMissing,
            TunErrorCode::Timeout,
            TunErrorCode::TransportError,
            TunErrorCode::Internal,
        ] {
            assert_eq!(code.ui_reason(), "tun_start_failed");
        }
    }

    #[test]
    fn privilege_errors_keep_their_meaning() {
        let denied = TunError::from_privilege(PrivilegeError::new(ERR_TUN_DENIED, "用户拒绝了"));
        assert_eq!(denied.code, TunErrorCode::TunDenied);
        let missing = TunError::from_privilege(PrivilegeError::new(ERR_HELPER_MISSING, "助手不在"));
        assert_eq!(missing.code, TunErrorCode::HelperMissing);
    }

    /// 契约 §3.2：字段恒存在，无值时是 null，不是省略键。
    #[test]
    fn an_idle_snapshot_serializes_every_key_as_null() {
        let snapshot = TunSnapshot {
            running: false,
            pid: None,
            clash_api: None,
            since: None,
            last_error: None,
            dns_hijack: DnsHijack::default(),
            helper_build: None,
            helper_version: None,
            helper_pid: None,
        };
        let value = serde_json::to_value(&snapshot).unwrap();
        for key in [
            "running",
            "pid",
            "clash_api",
            "since",
            "last_error",
            "dns_hijack",
            "helper_build",
            "helper_version",
        ] {
            assert!(value.get(key).is_some(), "缺少键 {key}");
        }
        assert_eq!(value["pid"], serde_json::Value::Null);
    }
}
