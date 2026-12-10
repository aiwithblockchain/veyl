//! 连接期间把系统解析器指向一个公网 DNS 地址，断开时还原。
//!
//! 为什么必须改系统 DNS：sing-box 的 `hijack-dns` 只能截住**进入 TUN** 的查询。
//! macOS 默认用当前服务的 DNS（家里就是路由器），查询从 en0 直接出去，永远不经过
//! TUN——`plan.rs` 里「境外域名走 DoH over proxy」那套规则在运行时是死代码，
//! 境外域名被运营商 DNS 解析成污染/劣质 IP，代理再拿这些 IP 去连，就是「能连但很慢」。
//!
//! 为什么指向公网 `223.5.5.5` 而不是 TUN 对端 `172.19.0.2`：
//! 2026-11-11 真机验证——`172.16.0.0/12` 在 `FIXED_EXCLUDES` 里（见 `tun/mod.rs`），
//! 对端正好落在其中，发往它的查询被排除路由送到物理网卡后黑洞：`scutil --dns`
//! 显示 `nameserver[0] = 172.19.0.2`，但 sing-box 侧 `inbound DNS packet` 0 条，
//! 整台机器 `Resolving timed out`（国内外全挂）。公网地址不在排除表里，`auto_route`
//! 会把它收进隧道，由 `dns_mode: "hijack"` 回答。附带两个好处：用户路由器 DNS 是
//! 私网地址、本来就被排除表放过的情形一并解决；隧道挂了查询直接走公网解析，不断网。
//!
//! 也不能用 `172.19.0.1`（utun 自己的地址）：内核当成本机地址走 lo0，包不进 TUN。
//!
//! 用 per-service 的 `State:/Network/Service/<uuid>/DNS` 而不是 `networksetup`：
//! 服务名会随系统语言变，UUID 不会。

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SCUTIL: &str = "/usr/sbin/scutil";
const VERIFY_ATTEMPTS: usize = 15;
const VERIFY_INTERVAL: Duration = Duration::from_millis(100);

/// 连接期写进系统解析器的地址。
///
/// 必须同时满足两点：**不在排除表里**（否则查询出物理网卡，见模块注释）、
/// **本身是一个可用的公网 DNS**（隧道消失时它自己还能解析，机器不会断网）。
/// 选 223.5.5.5（阿里）而不是 1.1.1.1 / 8.8.8.8：用户主体在中国大陆，后两者
/// 常被阻断或污染，而这条路径恰恰不能在用户最需要的时候失效。
pub(super) const SYSTEM_DNS_TARGET: &str = "223.5.5.5";

/// 旧设计写进系统的 TUN 对端地址，**只用于清扫旧版本崩溃留下的残留**。
///
/// 2026-11-11 真机：它落在 `172.16.0.0/12` 排除段里，查询出物理网卡后黑洞。
/// helper 刻意不链 `veyl_lib`，所以这里留一份常量：它是「快照丢失」时唯一的线索。
fn legacy_peer_address() -> &'static str {
    static PEER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PEER.get_or_init(|| {
        let address = crate::identity::tun_address_macos();
        let ip = address.split('/').next().unwrap_or(address);
        match ip.rsplit_once('.') {
            Some((head, _)) => format!("{head}.2"),
            None => "172.19.0.2".to_string(),
        }
    })
}

/// 最后一道兜底：连全局 DNS 都读不到时，宁可写一组可用的 DNS 也不能让机器没有解析。
///
/// 选阿里 / 腾讯而不用 1.1.1.1 / 8.8.8.8：理由同上。**兜底值的标准是「目标用户
/// 所在网络能解析」，不是「国际公认」。**
/// 2026-11-11 真机验证：删掉服务级 DNS 键**不会**回落到 DHCP，机器会直接
/// 「没有 nameserver、Not Reachable」，只能关开 Wi-Fi 才恢复。
const PUBLIC_DNS: [&str; 2] = ["223.5.5.5", "119.29.29.29"];

/// 我们改写前的系统 DNS 原样快照。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SavedDns {
    /// `State:/Network/Service/<uuid>/DNS` 里的 uuid。
    service: String,
    /// 我们写进去的地址。恢复前用它判断「现在的值还是不是我们的」。
    /// 转发器模式下是两条（本 APP 的回环地址首选 + 公网次选），回退路径下只有一条。
    written: Vec<String>,
    /// 原本有没有这条状态键。没有 = 系统自动（DHCP）。
    had_state: bool,
    servers: Vec<String>,
    search: Vec<String>,
    /// 激活时读到的全局 DNS（`State:/Network/Global/DNS`），服务级没有原始值时用它兜底。
    global_servers: Vec<String>,
}

/// 恢复时该做什么。
///
/// **当前值里没有我们的地址就什么都别做**：连接期间换了网络或用户手动改过 DNS，
/// 把上个网络的原始值写进新网络，会让断连后完全解析不了。
#[derive(Debug, Clone, PartialEq, Eq)]
enum RestoreAction {
    Nothing,
    Write {
        servers: Vec<String>,
        search: Vec<String>,
    },
    /// 当前含我们写入的地址但还夹着别的条目（用户连接期间手动加过 DNS）：摘掉它、保留其余。
    RemovePeer {
        remaining: Vec<String>,
    },
    /// 服务级没有可用值（空键，或原本就是自动）：写一组可用地址。
    ///
    /// `use_snapshot = false` 表示当前是**空键**——机器现在没有解析，救援只能用
    /// 现读的全局 DNS，**不许**用快照（快照是旧网络的地址，会串网）。
    Rescue {
        use_snapshot: bool,
    },
}

fn is_ours(saved: &SavedDns, value: &str) -> bool {
    saved.written.iter().any(|written| written == value)
}

fn restore_action(current: &[String], saved: &SavedDns) -> RestoreAction {
    if current.is_empty() {
        return RestoreAction::Rescue {
            use_snapshot: false,
        };
    }
    // 「整组都还是我们写的」：顺序可能被系统重排，按集合比。
    let all_ours = current.len() == saved.written.len()
        && current.iter().all(|value| is_ours(saved, value));
    if all_ours {
        return if saved.had_state {
            RestoreAction::Write {
                servers: saved.servers.clone(),
                search: saved.search.clone(),
            }
        } else {
            RestoreAction::Rescue {
                use_snapshot: true,
            }
        };
    }
    if current.iter().any(|value| is_ours(saved, value)) {
        // 摘掉我们写入的地址，也摘掉旧设计留下的隧道对端（升级后可能残留）。
        let remaining: Vec<String> = current
            .iter()
            .filter(|value| !is_ours(saved, value) && value.as_str() != legacy_peer_address())
            .cloned()
            .collect();
        if remaining.is_empty() {
            // 只剩我们的地址：改写出一组可用 DNS，不能写空。
            return RestoreAction::Rescue {
                use_snapshot: false,
            };
        }
        return RestoreAction::RemovePeer { remaining };
    }
    RestoreAction::Nothing
}

/// `RemovePeer` 的写回内容：只摘掉我们写入的地址，**搜索域沿用快照**——那是用户的，
/// 清空等于断连后永久丢掉。
fn remove_peer_plan(saved: &SavedDns, remaining: &[String]) -> (Vec<String>, Vec<String>) {
    (remaining.to_vec(), saved.search.clone())
}

/// 捕获原始值前摘掉旧版本遗留的隧道对端。
///
/// 只要它出现在列表里就摘（不必整组相等）：激活时我们还没接管，此刻出现的它
/// 一定是旧版本崩溃留下的。返回清理后的列表是否还能当「用户原本有自定义 DNS」；
/// 只剩它一个时按「本来就没有」处理，搜索域也一并清掉。
fn strip_legacy_peer(servers: &mut Vec<String>, search: &mut Vec<String>) -> bool {
    servers.retain(|value| value != legacy_peer_address());
    if servers.is_empty() {
        search.clear();
        return false;
    }
    true
}

/// 摘掉上一次连接（上一代进程或上一个网络）写进去的地址。
///
/// **只在本次要写回环时调用**（转发器模式）：回退到 system 模式时，用户自己
/// 占着 `127.0.0.1:53`（dnsmasq 之类）往往正是转发器绑不上的原因——把他的
/// 回环当残留摘掉，断开后会永久丢失。判定依据是**回环在列表里**，那是我们
/// 写的铁证；一旦成立，整套目标地址（回环 + 公网次选）都当残留摘掉，否则
/// 崩溃重启后会把 `223.5.5.5` 当成用户的原始值写回去。列表里其它地址
/// （用户自己的）保持不动。
///
/// 返回 `(had_state, adopt_public)`；摘完只剩我们时改成公网目标并置
/// `adopt_public = true`，调用方要先把这个值写进服务，快照也记它——停止时至少
/// 能还原到可用 DNS，不会再留下指向已停转发器的死回环。
fn strip_stale_targets(
    servers: &mut Vec<String>,
    search: &mut Vec<String>,
    had_state: bool,
    targets: &[String],
    log: &dyn Fn(&str),
) -> (bool, bool) {
    let loopback = super::dns_forwarder::listen_ip();
    if !servers.iter().any(|value| value == loopback) {
        return (had_state, false);
    }
    servers.retain(|value| value != loopback && !targets.iter().any(|target| target == value));
    log(&format!("忽略上次残留的 DNS（{targets:?}）作为原始值"));
    if servers.is_empty() {
        // 只剩我们的残留：原值不可用，搜索域一并清掉，收养为公网目标。
        search.clear();
        servers.push(SYSTEM_DNS_TARGET.to_string());
        return (true, true);
    }
    (had_state, false)
}

/// 一次系统 DNS 还原的执行记录，给停止路径写人类可读日志用。
///
/// 一行一个事实，地址不是敏感信息、照实打；回读不一致与任何失败都带实际值。
/// 抽成结构是为了能在测试里断言「记了哪个分支、最终写了什么」，不必真改系统 DNS。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct RestoreReport {
    pub service: Option<String>,
    /// 停止前读到的当前服务 DNS；读失败为 None。
    pub before: Option<Vec<String>>,
    /// 停止前系统实际使用的 `resolver #1` 的 nameserver（scutil --dns）。
    pub resolver1: Option<String>,
    /// 连接期我们写进去的地址（用来回答「当前里是不是还有我们的」）。
    pub target: Option<Vec<String>>,
    /// 处理分支：write / remove_peer / rescue / nothing / no_snapshot / read_failed。
    pub branch: &'static str,
    /// 实际写进去的地址；没写为 None。
    pub written: Option<Vec<String>>,
    /// 最后一次回读到的地址。
    pub readback: Option<Vec<String>>,
    /// 回读是否确认成功。
    pub confirmed: bool,
    /// 还原后系统解析验证的结论（可用 / 本机离线 / 超时 / 兜底后…）。
    pub verify: Option<String>,
    /// 本机是否存在可用出口；没判过为 None。
    pub online: Option<bool>,
    /// 还原值不可用时写入的公网兜底地址。
    pub fallback: Option<Vec<String>>,
    /// 公网兜底后回读到的地址。
    pub fallback_readback: Option<Vec<String>>,
    /// 公网兜底的回读是否确认成功。
    pub fallback_confirmed: bool,
    /// 公网兜底后的二次验证结论。
    pub fallback_verify: Option<String>,
    /// 失败原因（第一个）。
    pub error: Option<String>,
}

impl RestoreReport {
    fn new(branch: &'static str) -> Self {
        Self {
            branch,
            ..Self::default()
        }
    }

    /// 逐条日志。需要人留意的是 `[warn]` 前缀，与 helper 其它日志一致。
    pub(super) fn lines(&self) -> Vec<String> {
        if self.branch == "no_snapshot" {
            return vec![
                "DNS 停止前 无快照（本次连接没有接管过系统 DNS）".to_string(),
                format!("DNS 处理分支={}（无须处理）", self.branch),
            ];
        }
        let before = match &self.before {
            Some(values) => {
                let ours = self.target.as_ref().is_some_and(|targets| {
                    values.iter().any(|value| targets.iter().any(|target| target == value))
                });
                format!("当前={values:?} 条数={} 含我们的={ours}", values.len())
            }
            None => "当前=读不到".to_string(),
        };
        let mut lines = vec![
            format!(
                "DNS 停止前 服务={} resolver#1={} {before}",
                self.service.as_deref().unwrap_or("未知"),
                self.resolver1.as_deref().unwrap_or("读不到"),
            ),
            format!(
                "DNS 处理分支={}（{}）",
                self.branch,
                branch_label(self.branch)
            ),
        ];
        // 判不出是否在线时按在线继续验证：这条必须能写进用户日志，排障时最关键。
        if self.online.is_none() && self.verify.is_some() {
            lines.push("[warn] DNS 还原后验证：无法判定本机是否在线，按在线处理".to_string());
        }
        if let Some(written) = &self.written {
            lines.push(format!("DNS 还原写入 地址={written:?}"));
        }
        if self.written.is_some() || self.readback.is_some() {
            let found = self.readback.clone().unwrap_or_default();
            if self.confirmed {
                lines.push(format!("DNS 回读校验=一致 实际={found:?}"));
            } else {
                lines.push(format!("[warn] DNS 回读校验=不一致 实际={found:?}"));
            }
        }
        if let Some(verify) = &self.verify {
            lines.push(format!("DNS 还原后验证={verify}"));
        }
        if let Some(public) = &self.fallback {
            let restored = self
                .written
                .as_ref()
                .map(|values| format!("{values:?}"))
                .unwrap_or_else(|| "未知".to_string());
            let offline = match self.online {
                Some(true) => "false",
                Some(false) => "true",
                None => "未知",
            };
            lines.push(format!(
                "[warn] 还原值不可用 → 已退公网 还原值={restored} 本机离线={offline} 公网={public:?}"
            ));
            let found = self.fallback_readback.clone().unwrap_or_default();
            if self.fallback_confirmed {
                lines.push(format!("DNS 兜底回读=一致 实际={found:?}"));
            } else {
                lines.push(format!("[warn] DNS 兜底回读=不一致 实际={found:?}"));
            }
            if let Some(verify) = &self.fallback_verify {
                lines.push(format!("DNS 兜底后验证={verify}"));
            }
        }
        if let Some(error) = &self.error {
            lines.push(format!(
                "[warn] DNS 还原失败 分支={} 原因={error}",
                self.branch
            ));
        }
        lines
    }
}

fn branch_label(branch: &str) -> &'static str {
    match branch {
        "write" => "还原原始值",
        "remove_peer" => "摘掉我们的地址",
        "rescue" => "救援",
        "nothing" => "无须处理",
        "read_failed" => "读取失败",
        "deadline" => "超时放弃",
        "sweep" => "清扫残留",
        "fallback_public" => "还原值不可用，已退公网",
        _ => "未分类",
    }
}

static SAVED: Mutex<Option<SavedDns>> = Mutex::new(None);

/// 连接期系统 DNS 是否被接管。`applied = false` 时 `reason` 说明原因。
///
/// **失败不阻断连接**：DNS 是优化项，隧道才是产品。降级必须可见（回给 App 的
/// `dns_hijack` 字段），不能静默。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DnsHijack {
    pub applied: bool,
    pub reason: Option<String>,
    /// 本次接管实际写入的服务（`State:/Network/Service/<uuid>`）。
    /// 复核用它判断主服务有没有换过：换了就必须迁移，不能只看「目标还在不在」。
    pub service: Option<String>,
}

impl DnsHijack {
    pub(super) fn applied() -> Self {
        Self {
            applied: true,
            reason: None,
            service: None,
        }
    }

    pub(super) fn failed(reason: impl Into<String>) -> Self {
        Self {
            applied: false,
            reason: Some(reason.into()),
            service: None,
        }
    }

    fn with_service(mut self, service: String) -> Self {
        self.service = Some(service);
        self
    }
}

/// 把「接管失败」与「回滚结果」拼成一条可上报的原因。
///
/// 回滚本身失败时绝不能只报写失败：机器可能正停在我们的地址上，调用方
/// （和用户日志）必须看到这一点。
fn join_restore_error(error: String, report: &RestoreReport) -> String {
    match (&report.error, report.branch) {
        (Some(restore), branch) => format!("{error}；回滚失败（分支 {branch}）：{restore}"),
        (None, branch) => format!("{error}；已回滚（分支 {branch}）"),
    }
}

/// 第一次失败后等一会儿再试：服务刚起来时读不到 PrimaryService 是瞬时的。
const RETRY_DELAY: Duration = Duration::from_millis(400);

/// 把系统解析器指向给定地址；失败重试一次，仍失败就返回未接管的原因。
///
/// 调用方**不要**因此让连接失败——照常连，把 `applied=false` 报给界面。
///
/// 转发器模式写两条地址（本 APP 的回环地址首选 + 公网次选）：次选是兜底，转发器
/// 线程挂了或 helper 被强杀时，mDNSResponder 会自动退到它，机器不会失去解析。
/// 回退路径（转发器起不来）只写一条公网地址。还原逻辑按「整组是否都还是我们写的」判定。
/// `log` 是链路诊断的出口：start / 复核都传 `Supervisor::note_for` / `note`，
/// 写进 `~/.veyl/helper-logs/helper.log`。launchd 的 plist 没有
/// `StandardErrorPath`，只写 stderr 的日志在真机上永远看不到——2026-12-10
/// 排查「复核到底跑没跑」时 helper.log 里一条都没有。
pub(super) fn activate_with_targets(targets: &[String], log: &dyn Fn(&str)) -> DnsHijack {
    if targets.is_empty() {
        return DnsHijack::failed("没有可写入的 DNS 地址");
    }
    let owners = targets.to_vec();
    activate_with(move || activate_once(&owners, log), log)
}

/// 重试逻辑单独抽出来，测试可以注入「第一次失败、第二次成功」的时序。
fn activate_with(
    mut attempt: impl FnMut() -> Result<String, String>,
    log: &dyn Fn(&str),
) -> DnsHijack {
    match attempt() {
        Ok(service) => return DnsHijack::applied().with_service(service),
        Err(first) => {
            std::thread::sleep(RETRY_DELAY);
            match attempt() {
                Ok(service) => DnsHijack::applied().with_service(service),
                Err(second) => {
                    log(&format!("系统 DNS 未接管（第一次：{first}；重试：{second}）"));
                    DnsHijack::failed(second)
                }
            }
        }
    }
}

/// 一次尝试。失败时保持「什么都没改」——回滚在函数内部完成。
///
/// **幂等**：已经改过（`SAVED` 有值）就不再读一遍当前值。否则第二次 start 会把
/// 我们自己设的地址记成「原始值」，之后再也恢复不回去。
///
/// 成功时返回实际写入的服务 id（复核靠它判断主服务是否换过）。
fn activate_once(targets: &[String], log: &dyn Fn(&str)) -> Result<String, String> {
    let targets_owned = targets.to_vec();

    let mut guard = SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // 快照可能属于旧服务（连接期间换过网络）：复用前先确认它还是当前主服务，
    // 否则会把 DNS 写进一个已经不存在的服务。发现不一致就丢掉重采，宁可丢原始值。
    let current_primary = primary_service().ok();
    // 只有**确实读到了另一个服务**才算换网。读失败（scutil 瞬时故障）不能当成
    // stale：那会把原始 DNS 快照白白丢掉，和「读不到不改写」的承诺相反。
    let stale = match (guard.as_ref(), current_primary.as_deref()) {
        (Some(saved), Some(current)) => saved.service != current,
        _ => false,
    };
    if stale {
        // 旧服务上还留着我们写的地址：丢弃快照前先把它还回去。停止时的
        // `restore_locked` 只认新服务；不清旧服务，断开后那个接口的解析会一直
        // 打到已经停掉的转发器（换 Wi-Fi → 有线时最常见）。
        if let Some(previous) = guard.as_ref() {
            let previous = previous.clone();
            restore_stale_service(&previous, log);
        }
        *guard = None;
    }
    let recorded = guard.as_ref().map(|saved| saved.service.clone());
    let service = match recorded {
        Some(service) => service,
        None => {
            let service = primary_service()?;
            let (had_state, mut servers, mut search) = read_service_dns(&service)?;
            // 旧版本崩溃留下的隧道对端不能当「原始值」记下来——那是死地址，
            // 恢复时又写回去等于断网；排在 nameserver[0] 时还会让每次查询先等它超时。
            // 只要它出现在列表里就摘掉（不必整组相等：激活时我们确认过还没接管）。
            // 注意**不能**把本次要写的公网地址也当残留：那可能是用户自己设的。
            let had_state = had_state && strip_legacy_peer(&mut servers, &mut search);
            // 上一次连接（可能是上一代进程，也可能是换网后留下的）写下的回环还在
            // 这个服务里：本次还没有它的快照，先收养——整套目标地址当残留摘掉，
            // 只剩我们时改成公网目标并把它记成原始值。这样停止/回滚时有可还原的
            // 可用 DNS，不会留下指向已停转发器的死回环。
            // **只在转发器模式调用**：system 模式不写回环，服务里的 127.0.0.1
            // 只能是用户自己的本地解析器，不能动。
            let writes_loopback = targets
                .iter()
                .any(|value| value == super::dns_forwarder::listen_ip());
            let (had_state, adopt_public) = if writes_loopback {
                strip_stale_targets(&mut servers, &mut search, had_state, targets, log)
            } else {
                (had_state, false)
            };
            if adopt_public {
                // 先真的落一次公网目标：后面写完整目标即使失败，回滚也只会写回可用值。
                write_service_dns(&service, &[SYSTEM_DNS_TARGET], &[])?;
            }
            // 服务级没有原始值时靠它兜底，绝不能让机器落进「没有 DNS」。
            let mut global_servers = global_dns_servers().unwrap_or_default();
            global_servers.retain(|value| value != legacy_peer_address());
            remember_once(
                &mut guard,
                SavedDns {
                    service: service.clone(),
                    written: targets_owned.clone(),
                    had_state,
                    servers,
                    search,
                    global_servers,
                },
            );
            service
        }
    };

    let refs: Vec<&str> = targets.iter().map(String::as_str).collect();
    if let Err(error) = write_service_dns(&service, &refs, &[]) {
        // 回滚失败不能静默：错误里要同时带上「写失败」和「回滚结果」。
        let report = restore_locked(&mut guard, None);
        return Err(join_restore_error(error, &report));
    }
    if let Err(error) = verify_written(&service, targets, None, log) {
        let report = restore_locked(&mut guard, None);
        return Err(join_restore_error(error, &report));
    }
    if let Some(saved) = guard.as_mut() {
        // 快照必须与本次真正写进去的目标一致：`ensure_no_dangling_loopback`
        // 会把回环从 `saved.written` 里摘掉，但 Supervisor 的目标列表不会变；
        // 复核再接管写回整组后若不同步，停止时 `restore_action` 会判「不全是
        // 我们的」→ RemovePeer，把死回环留在系统里。
        saved.written = targets_owned.clone();
    }
    log(&format!(
        "系统 DNS 已指向 {refs:?}（查询走隧道，由 hijack-dns 回答；服务 {service}）"
    ));
    Ok(service)
}

/// 主服务换了之后，先用**旧快照**把旧服务的 DNS 还回去，再按新服务重采。
///
/// 停止时的 `restore_locked` 只认 `saved.service`（新服务）；旧服务键里还留着
/// 我们写的地址，不在这里清，断开后那个接口的解析会一直打到已经停掉的转发器。
/// **不跑 `verify_after_restore`**：这是连接期路径，不能为旧服务再付 1.5 秒的
/// 解析验证；写不进去只记 warn，不阻断新服务的接管。
fn restore_stale_service(saved: &SavedDns, log: &dyn Fn(&str)) {
    let mut local = Some(saved.clone());
    let mut report = RestoreReport {
        service: Some(saved.service.clone()),
        target: Some(saved.written.clone()),
        ..RestoreReport::new("none")
    };
    let read = read_service_dns(&saved.service);
    // 旧服务整个消失了（换网络后原服务被移除）：没有键可还原，别用 rescue
    // 往一条已经不在的服务上重新写 DNS。
    if matches!(&read, Ok((false, _, _))) {
        log(&format!(
            "主服务已切换，旧服务 {} 已没有 DNS 键，跳过还原",
            saved.service
        ));
        return;
    }
    match apply_restore(&mut local, saved, read, None, &mut report) {
        Ok(()) => log(&format!(
            "主服务已切换，旧服务 {} 的 DNS 已处理（分支 {}）",
            saved.service,
            report.branch
        )),
        Err(error) => log(&format!(
            "[warn] 主服务已切换，旧服务 {} 的 DNS 还原失败（分支 {}）：{error}",
            saved.service,
            report.branch
        )),
    }
}

/// 只在还没有快照时记录原始值，并返回真正生效的那份。
///
/// 这是幂等的关键：第二次 start 拿到的「当前值」已经是我们自己设的地址，
/// 覆盖上去就再也恢复不回用户原来的 DNS。
fn remember_once(slot: &mut Option<SavedDns>, candidate: SavedDns) -> SavedDns {
    if let Some(saved) = slot.as_ref() {
        return saved.clone();
    }
    *slot = Some(candidate.clone());
    candidate
}

/// 还原系统 DNS。没改过就什么都不做（幂等）。
///
/// 返回执行记录而不是 `Result`：停止路径要把「停止前是什么、走了哪个分支、
/// 最终写了什么、回读是否一致」逐条写进日志，失败原因也在记录里。
pub(super) fn restore() -> RestoreReport {
    let mut guard = SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    restore_locked(&mut guard, None)
}

/// 停止 RPC 用：整条还原（含验证与兜底）不超过这个时刻。
///
/// App 等 stop 回复的上限是 10 秒，停子进程最多再花 5 秒——这里留 1 秒余量，
/// 验证预算取 `min(3 秒, 剩余)`、兜底再留 1.5 秒，两边都不会把停止流程拖过回复时限。
pub(super) fn restore_within(deadline: Instant) -> RestoreReport {
    let mut guard = SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    restore_locked(&mut guard, Some(deadline))
}

/// 退出路径专用：最后一道还原，尽量别放弃。
///
/// 两道时限：拿锁自旋最多 200ms（另一条线程可能正在改 DNS）；拿到锁之后整条
/// 还原**总共只有 2 秒**（`EXIT_RESTORE_BUDGET`）——launchd 等着旧进程退出，
/// 退出路径宁可少还原一点，也不能卡死。
pub(super) fn restore_at_exit() {
    let lock_deadline = Instant::now() + Duration::from_millis(200);
    let mut guard = loop {
        match SAVED.try_lock() {
            Ok(guard) => break guard,
            Err(std::sync::TryLockError::WouldBlock) if Instant::now() < lock_deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return,
        }
    };
    let deadline = Some(Instant::now() + EXIT_RESTORE_BUDGET);
    // 这里没有 Supervisor，写不了用户日志；保留 stderr 兜底。
    let report = restore_locked(&mut guard, deadline);
    for line in report.lines() {
        crate::helper_note!("[diag] {line}");
    }
}

/// 不变量兜底：**转发器不在运行、系统 DNS 却仍含本 APP 的回环地址** 时，立刻把
/// 服务级 DNS 改写成剩下的公网地址并 flush。
///
/// 不能把「不断网」押在 mDNSResponder 会回落到次选上：监听假死、回滚失败、
/// SIGKILL 之后都可能只剩一个死回环。这条幂等，复核失败、启动失败、stop 前
/// 都调一次。
pub(super) fn ensure_no_dangling_loopback(log: &dyn Fn(&str)) -> Result<bool, String> {
    ensure_no_dangling_loopback_within(None, log)
}

/// 退出路径专用：拿锁最多自旋到 deadline，整条改写也压在 deadline 内；超时就
/// 放弃，残留交给下次启动的 sweep。launchd 等着旧进程退出——拉起越快，
/// SIGKILL 留下的死回环窗口越短，所以这里绝不能阻塞。
pub(super) fn ensure_no_dangling_loopback_at_exit() -> Result<bool, String> {
    ensure_no_dangling_loopback_within(
        Some(Instant::now() + Duration::from_millis(500)),
        &|line| crate::helper_note!("{line}"),
    )
}

fn ensure_no_dangling_loopback_within(
    deadline: Option<Instant>,
    log: &dyn Fn(&str),
) -> Result<bool, String> {
    // 不变量只在「没有监听者」时成立：转发器还活着就什么都不做，避免把
    // 正在工作的主路径改掉。
    if super::dns_forwarder::is_running() {
        return Ok(false);
    }
    let loopback = super::dns_forwarder::listen_ip();
    let service = primary_service_within(deadline)?;
    let (_, servers, search) = read_service_dns_within(&service, deadline)?;

    let mut guard = match deadline {
        None => SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()),
        Some(at) => loop {
            match SAVED.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock) if Instant::now() < at => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    return Err("等待 DNS 快照锁超时，已放弃兜底（下次启动清扫会处理）".into())
                }
            }
        },
    };
    if deadline_passed(deadline) {
        return Err("回环兜底超过时限，已放弃（下次启动清扫会处理）".to_string());
    }
    // 先只读快照：改写成功后才把回环从 `written` 摘掉（失败时快照必须原样，
    // 否则之后的 restore 会判不出「当前还是我们写的」）。
    let remaining: Option<Vec<String>> = guard.as_ref().and_then(|saved| {
        saved
            .written
            .iter()
            .any(|value| value == loopback)
            .then(|| {
                saved
                    .written
                    .iter()
                    .filter(|value| *value != &loopback)
                    .cloned()
                    .collect()
            })
    });
    if !servers.iter().any(|value| value == loopback) {
        return Ok(false);
    }
    let mut targets = remaining.unwrap_or_else(|| vec![SYSTEM_DNS_TARGET.to_string()]);
    if targets.is_empty() {
        targets.push(SYSTEM_DNS_TARGET.to_string());
    }
    let refs: Vec<&str> = targets.iter().map(String::as_str).collect();
    let search_refs: Vec<&str> = search.iter().map(String::as_str).collect();
    write_service_dns_within(&service, &refs, &search_refs, deadline)?;
    let (_, after, _) = read_service_dns_within(&service, deadline)?;
    if !refs.iter().all(|target| after.iter().any(|value| value == target)) {
        return Err(format!(
            "兜底改写后回读不一致：期望 {refs:?}，实际 {after:?}"
        ));
    }
    if let Some(saved) = guard.as_mut() {
        saved.written.retain(|value| value != loopback);
    }
    drop(guard);
    if !external_commands_are_simulated() && !deadline_passed(deadline) {
        let _ = super::flush_system_dns_within(deadline);
    }
    log(&format!("转发器不在，已把系统 DNS 从回环改回 {refs:?}"));
    Ok(true)
}


/// 连接期复核用的主服务状态：服务 id + 它当前的 DNS 地址。
///
/// 只问「目标在不在」不够：上一代连接可能在**另一个**服务键上留下同样的地址，
/// 换网后新主服务里目标仍然「在」，但快照属于旧服务。必须同时看服务 id。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PrimaryDns {
    pub service: String,
    pub servers: Vec<String>,
}

/// 一次读主服务、再一次读它的 DNS 键；复核每 5 秒跑一次，不能一个地址起一次。
pub(super) fn primary_dns_state() -> Result<PrimaryDns, String> {
    let service = primary_service()?;
    let (_, servers, _) = read_service_dns(&service)?;
    Ok(PrimaryDns { service, servers })
}

/// 整组判定：每一个目标都还在列表里。顺序无关，重复也无关。
pub(super) fn servers_contain_all(servers: &[String], targets: &[String]) -> bool {
    targets
        .iter()
        .all(|target| readback_confirms(servers, target))
}

/// 退出路径的总时限：超过就放弃（launchd 等着旧进程退出，不能卡死）。
const EXIT_RESTORE_BUDGET: Duration = Duration::from_secs(2);

fn deadline_passed(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|at| Instant::now() >= at)
}

/// 恢复或**兜底清理**：没有原始快照（helper 崩溃后重启）时，扫描**所有**服务的
/// DNS 键——残留可能留在连接中换下来的旧服务上。
///
/// 只清**旧设计**留下的隧道对端地址（配置推得的对端与 `legacy_peer_address()`），整组恰好
/// 等于才动。**不清 `SYSTEM_DNS_TARGET`**：`223.5.5.5` 是真实可用的公网 DNS，也是
/// 用户可能自己设的值，我们没有可靠标记能证明它是我们写的。宁可留一组能用的 DNS，
/// 也不误伤用户配置——崩溃后机器仍能正常解析，只是用户的原始自定义 DNS 丢了。
pub(super) fn restore_or_clear(
    legacy_peer: Option<&str>,
    log: &dyn Fn(&str),
) -> Result<(), String> {
    let mut guard = SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_some() {
        let report = restore_locked(&mut guard, None);
        for line in report.lines() {
            log(&line);
        }
        return match report.error {
            Some(error) => Err(error),
            None => Ok(()),
        };
    }
    let candidates = sweep_candidates(legacy_peer);
    let candidate_refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
    // 救援写入时同样不能把我们自己写的公网地址当候选（全局 DNS 可能是它的派生值）。
    let mut exclude_refs = candidate_refs.clone();
    exclude_refs.push(SYSTEM_DNS_TARGET);

    let mut cleaned = 0usize;
    let mut first_error: Option<String> = None;
    for key in service_dns_keys()? {
        let Some(service) = service_from_key(&key) else {
            continue;
        };
        let Ok((_, servers, _)) = read_service_dns(&service) else {
            continue;
        };
        let Some(peer) = leftover_peer(&servers, &candidate_refs) else {
            continue;
        };
        // **不能删键**：2026-11-11 真机验证，删掉服务级 DNS 键不会回到 DHCP，
        // 机器会直接「没有 nameserver、Not Reachable」，只能关开 Wi-Fi 才恢复。
        // 一个服务失败不中断其余服务。
        let mut report = RestoreReport {
            service: Some(service.clone()),
            before: Some(servers.clone()),
            target: Some(vec![peer.to_string()]),
            branch: "sweep",
            ..RestoreReport::default()
        };
        match rescue_service_dns(&service, &[], &exclude_refs, None, &mut report) {
            Ok(()) => cleaned += 1,
            Err(error) => {
                report.error = Some(error.clone());
                first_error.get_or_insert(error);
            }
        }
        for line in report.lines() {
            log(&line);
        }
    }
    if cleaned > 0 {
        log(&format!("共清理 {cleaned} 个服务的 DNS 残留（没有原始快照可还原）"));
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// 无快照清扫的候选：配置里的对端 + 旧常量，**去掉本次写入的公网地址**。
///
/// 配置里推得的对端在旧版本就是 `172.19.0.2`；单独抽出来是为了能测「用户把 DNS
/// 设成同值的公网地址时不被误清」。
fn sweep_candidates(legacy_peer: Option<&str>) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(peer) = legacy_peer {
        candidates.push(peer.to_string());
    }
    if !candidates.iter().any(|peer| peer == legacy_peer_address()) {
        candidates.push(legacy_peer_address().to_string());
    }
    candidates.retain(|peer| peer != SYSTEM_DNS_TARGET);
    candidates
}

/// `list State:/Network/Service/.*/DNS` 的全部键。
///
/// scutil 的输出形如 `  subKey [0] = State:/Network/Service/<uuid>/DNS`。
fn service_dns_keys() -> Result<Vec<String>, String> {
    let text = scutil_script("open\nlist State:/Network/Service/.*/DNS\n")?;
    Ok(text
        .lines()
        .filter_map(|line| line.split_once('=').map(|(_, value)| value.trim()))
        .filter(|key| key.starts_with("State:/Network/Service/") && key.ends_with("/DNS"))
        .map(str::to_string)
        .collect())
}

/// 从 `State:/Network/Service/<uuid>/DNS` 里取出 uuid。
fn service_from_key(key: &str) -> Option<String> {
    key.strip_prefix("State:/Network/Service/")?
        .strip_suffix("/DNS")
        .map(str::to_string)
        .filter(|service| !service.is_empty() && !service.chars().any(char::is_whitespace))
}

/// 当前 DNS 值命中的候选地址（配置文件里的 + 兜底常量）。
fn leftover_peer<'a>(servers: &[String], candidates: &[&'a str]) -> Option<&'a str> {
    candidates
        .iter()
        .copied()
        .find(|peer| is_leftover(servers, *peer))
}

fn restore_locked(guard: &mut Option<SavedDns>, deadline: Option<Instant>) -> RestoreReport {
    let Some(saved) = guard.clone() else {
        return RestoreReport::new("no_snapshot");
    };
    let mut report = RestoreReport {
        service: Some(saved.service.clone()),
        target: Some(saved.written.clone()),
        ..RestoreReport::new("none")
    };
    // 系统实际使用的解析器，不是我们记录的配置值——事后判断「还原前机器在用什么」。
    // 只剩不到 2 秒预算时不读：多一次 scutil 会吃掉退出/停止的剩余时间。
    let has_room = deadline.map_or(true, |at| {
        at.saturating_duration_since(Instant::now()) > Duration::from_secs(2)
    });
    if has_room {
        report.resolver1 = primary_nameserver();
    }
    if deadline_passed(deadline) {
        report.branch = "deadline";
        report.error = Some("还原超过退出时限，已放弃".to_string());
        return report;
    }
    let read = read_service_dns_within(&saved.service, deadline);
    if let Err(error) = apply_restore(guard, &saved, read, deadline, &mut report) {
        report.error = Some(error);
    } else if matches!(report.branch, "write" | "remove_peer" | "rescue") {
        // 还原代码写对了，不代表这台 DNS 在没有隧道时能用（2026-11-12 真机）。
        // 只有真的写过 DNS 的分支才验证；`nothing` 不是我们写的，不该覆盖。
        verify_after_restore(&saved, deadline, &mut report);
    }
    report
}

/// 还原后验证系统解析，坏了就退公网。
///
/// 判据必须走**系统解析**（`dscacheutil -q host`）：事故里 mDNSResponder 与路由
/// 都正常，只有这条路径解析不了；直连 DNS 查询会看到另一个结论。
///
/// **超时就是不可用**：这台机器上的坏 DNS 会让 `dscacheutil` 挂到超时，
/// 而「挂到超时」和「不答」是同一件事——不能当成「跳过兜底」。
const RESOLVE_PROBE_NAME: &str = "cp.cloudflare.com";
const RESOLVE_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const RESOLVE_PROBE_ATTEMPTS: usize = 2;
/// 验证（在线判定 + 系统解析）预算 ≤3 秒；兜底另留 1.5 秒，合计 4.5 秒。
/// App 等 stop 回复的上限是 10 秒，helper 整条停止仍压在 9 秒内。
const RESTORE_VERIFY_BUDGET: Duration = Duration::from_secs(3);
const RESTORE_FALLBACK_BUDGET: Duration = Duration::from_millis(1500);
const ONLINE_PROBE_TIMEOUT: Duration = Duration::from_millis(1000);
/// 探测前清一次解析缓存：缓存里的旧答案会让「已经不可用」的 DNS 看起来正常。
const FLUSH_BEFORE_PROBE_TIMEOUT: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolveProbe {
    Ok,
    /// 不可用，附带是哪一种：超时 / 无输出 / 命令失败。三者同义，只是给日志看。
    Unavailable(ProbeFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeFailure {
    Timeout,
    Empty,
    Failed,
}

impl ProbeFailure {
    fn label(self) -> &'static str {
        match self {
            ProbeFailure::Timeout => "超时",
            ProbeFailure::Empty => "无输出",
            ProbeFailure::Failed => "命令失败",
        }
    }
}

fn verify_after_restore(saved: &SavedDns, deadline: Option<Instant>, report: &mut RestoreReport) {
    let end = verification_end(deadline);
    let online = system_online(end);
    report.online = online;
    if let Some(false) = online {
        report.verify = Some("本机离线，跳过".to_string());
        return;
    }
    if online.is_none() {
        // 判不出来时不当作离线：那会把用户留在坏 DNS 上。按在线继续验证。
        // helper 没装 logger，这行由 `RestoreReport::lines()` 记进用户日志。
    }
    match system_resolves(end) {
        ResolveProbe::Ok => report.verify = Some("可用".to_string()),
        ResolveProbe::Unavailable(failure) => {
            let fallback_end = fallback_end(end, deadline);
            apply_public_fallback(saved, failure, fallback_end, report);
        }
    }
}

fn verification_end(deadline: Option<Instant>) -> Instant {
    let budget_end = Instant::now() + RESTORE_VERIFY_BUDGET;
    match deadline {
        Some(at) => at.min(budget_end),
        None => budget_end,
    }
}

/// 兜底用的截止时刻：验证预算之外再给 1.5 秒，且不越过整条停止的截止。
fn fallback_end(verify_end: Instant, deadline: Option<Instant>) -> Instant {
    let want = Instant::now() + RESTORE_FALLBACK_BUDGET;
    match deadline {
        Some(at) => want.min(at),
        None => want.min(verify_end + RESTORE_FALLBACK_BUDGET),
    }
}

/// 有没有可用出口：默认路由存在，且不在回环上。
///
/// - `Some(true)` / `Some(false)`：明确判出来了；
/// - `None`：判定不了（命令不存在、权限、超时）。调用方按「在线」继续——
///   宁可多写一次公网，也不能把用户留在不答的 DNS 上。
///
/// **macOS 没有默认路由时 `route` 是非零退出 + `not in table`**，这是明确的
/// 离线，不能和「命令失败」混为一谈：Wi-Fi 关掉时走到这里若按在线处理，
/// 探测必然失败，进而把用户的 DNS 覆盖成公网——那是这条规则存在的理由。
fn system_online(end: Instant) -> Option<bool> {
    let remaining = end.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return None;
    }
    match run_capture(
        "/sbin/route",
        &["-n", "get", "default"],
        remaining.min(ONLINE_PROBE_TIMEOUT),
    ) {
        Ok(text) => {
            let interface = text
                .lines()
                .find_map(|line| line.trim().strip_prefix("interface:").map(str::trim));
            Some(text.contains("gateway:") && interface.is_some_and(|name| name != "lo0"))
        }
        Err(error) if error.contains("not in table") => Some(false),
        Err(_) => None,
    }
}

fn system_resolves(end: Instant) -> ResolveProbe {
    // 先清缓存再查：否则刚连过时留下的缓存会让坏 DNS 看起来「可用」。
    let flush_timeout = end
        .saturating_duration_since(Instant::now())
        .min(FLUSH_BEFORE_PROBE_TIMEOUT);
    if !flush_timeout.is_zero() {
        let _ = run_capture("/usr/bin/dscacheutil", &["-flushcache"], flush_timeout);
    }

    let mut last = ProbeFailure::Timeout;
    for _ in 0..RESOLVE_PROBE_ATTEMPTS {
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return ResolveProbe::Unavailable(ProbeFailure::Timeout);
        }
        let timeout = remaining.min(RESOLVE_PROBE_TIMEOUT);
        match run_capture(
            "/usr/bin/dscacheutil",
            &["-q", "host", "-a", "name", RESOLVE_PROBE_NAME],
            timeout,
        ) {
            Ok(text) if text.contains("ip_address:") => return ResolveProbe::Ok,
            Ok(_) => last = ProbeFailure::Empty,
            Err(failure) => {
                // 超时与命令失败都算不可用；保留第一次的原因给日志。
                last = if failure.contains("超时") {
                    ProbeFailure::Timeout
                } else {
                    ProbeFailure::Failed
                };
            }
        }
    }
    ResolveProbe::Unavailable(last)
}

/// 还原值不可用（超时/无输出/命令失败同义）：改写成公网兜底并 flush，再验证一次。
///
/// 搜索域沿用快照：那是用户的，不能因为退公网就丢掉。
fn apply_public_fallback(
    saved: &SavedDns,
    failure: ProbeFailure,
    end: Instant,
    report: &mut RestoreReport,
) {
    if Instant::now() >= end {
        report.error = Some("兜底预算不足，未写入公网".to_string());
        report.verify = Some(format!("不可用（{}）→ 退公网失败", failure.label()));
        return;
    }
    let public: Vec<String> = PUBLIC_DNS.iter().map(|value| (*value).to_string()).collect();
    let refs: Vec<&str> = public.iter().map(String::as_str).collect();
    let search_refs: Vec<&str> = saved.search.iter().map(String::as_str).collect();
    if let Err(error) = write_service_dns_within(&saved.service, &refs, &search_refs, Some(end)) {
        report.error = Some(format!("退公网写入失败：{error}"));
        report.verify = Some(format!("不可用（{}）→ 退公网失败", failure.label()));
        return;
    }
    report.fallback = Some(public.clone());
    report.branch = "fallback_public";
    // 回读给 600ms：剩下的时间要留给 flush 和二次验证。
    let confirm_end = end.min(Instant::now() + Duration::from_millis(600));
    report.fallback_confirmed = confirm_public(&saved.service, &public, confirm_end, report);
    if Instant::now() < end && !external_commands_are_simulated() {
        let _ = super::flush_system_dns_within(Some(end));
    }
    report.verify = Some(format!("不可用（{}）→ 已退公网", failure.label()));
    report.fallback_verify = Some(match system_resolves(end) {
        ResolveProbe::Ok => "可用的".to_string(),
        ResolveProbe::Unavailable(failure) => format!("仍不可用（{}）", failure.label()),
    });
}

fn confirm_public(
    service: &str,
    expected: &[String],
    end: Instant,
    report: &mut RestoreReport,
) -> bool {
    for _ in 0..VERIFY_ATTEMPTS {
        if Instant::now() >= end {
            return false;
        }
        let Ok((_, written, _)) = read_service_dns_within(service, Some(end)) else {
            return false;
        };
        report.fallback_readback = Some(written.clone());
        if written == expected {
            return true;
        }
        let sleep_for = VERIFY_INTERVAL.min(end.saturating_duration_since(Instant::now()));
        if sleep_for.is_zero() {
            return false;
        }
        std::thread::sleep(sleep_for);
    }
    false
}

/// 把「快照 + 回读结果」变成实际动作。
///
/// **回读失败也要丢快照**：读不回来通常意味着服务已经没了；留着它，下一次
/// `activate_once` 会拿旧 `service` 直接写，把 DNS 写进一个不存在的服务。
/// 宁可丢原始值，也不要写错地方。
fn apply_restore(
    guard: &mut Option<SavedDns>,
    saved: &SavedDns,
    read: Result<(bool, Vec<String>, Vec<String>), String>,
    deadline: Option<Instant>,
    report: &mut RestoreReport,
) -> Result<(), String> {
    let current = match read {
        Ok((_, servers, _)) => servers,
        Err(error) => {
            report.branch = "read_failed";
            // 直接调用 `apply_restore` 的调用方（含测试）拿不到外层 `restore_locked`
            // 的 error 填充，所以这里必须自己写：读失败永远是失败，调用方要能判断。
            report.error = Some(error.clone());
            *guard = None;
            return Err(error);
        }
    };
    report.before = Some(current.clone());
    // 救援时**不能**把我们自己写进去的地址当结果：全局 DNS 键此刻就是从我们的键
    // 派生的，读回来只有 223.5.5.5 时若照抄，等于「还原」成自己，用户的 DHCP /
    // 自定义 DNS 永远回不来。旧设计的对端同理。
    let mut exclude_owned: Vec<String> = saved.written.clone();
    exclude_owned.push(legacy_peer_address().to_string());
    let exclude: Vec<&str> = exclude_owned.iter().map(String::as_str).collect();
    match restore_action(&current, saved) {
        RestoreAction::Nothing => {
            report.branch = "nothing";
            crate::helper_note!(
                "系统 DNS 已被别处改写（当前 {current:?}），不写回旧网络的原始值"
            );
        }
        RestoreAction::Write { servers, search } => {
            if servers.is_empty() {
                // 只有 SearchDomains 的原始状态写不出去（写入会拒绝空服务器），
                // 退回兜底，总比把机器留在我们的地址上好。
                report.branch = "rescue";
                rescue_service_dns(
                    &saved.service,
                    &saved.global_servers,
                    &exclude,
                    deadline,
                    report,
                )?;
            } else {
                report.branch = "write";
                let refs: Vec<&str> = servers.iter().map(String::as_str).collect();
                let search_refs: Vec<&str> = search.iter().map(String::as_str).collect();
                write_and_confirm(&saved.service, &refs, &search_refs, deadline, report)?;
            }
        }
        RestoreAction::RemovePeer { remaining } => {
            // 用户连接期间手动加过 DNS：只摘掉我们的地址，其余保持；搜索域沿用快照。
            report.branch = "remove_peer";
            let (servers, search) = remove_peer_plan(saved, &remaining);
            let refs: Vec<&str> = servers.iter().map(String::as_str).collect();
            let search_refs: Vec<&str> = search.iter().map(String::as_str).collect();
            write_and_confirm(&saved.service, &refs, &search_refs, deadline, report)?;
        }
        RestoreAction::Rescue { use_snapshot } => {
            // 空键只能用现读的全局 DNS：快照是旧网络的，用了就串网。
            report.branch = "rescue";
            let snapshot: &[String] = if use_snapshot {
                &saved.global_servers
            } else {
                &[]
            };
            rescue_service_dns(&saved.service, snapshot, &exclude, deadline, report)?;
        }
    }
    *guard = None;
    if !deadline_passed(deadline) && !external_commands_are_simulated() {
        let _ = super::flush_system_dns_within(deadline);
    }
    crate::helper_note!("系统 DNS 已还原");
    Ok(())
}

/// 写入并回读确认：实际值必须与我们写的一致，否则报错让调用方保留快照。
///
/// `scutil set` 可能退出 0 却没生效；不回读就把快照清掉，机器会留在我们的地址上。
fn write_and_confirm(
    service: &str,
    servers: &[&str],
    search: &[&str],
    deadline: Option<Instant>,
    report: &mut RestoreReport,
) -> Result<(), String> {
    if deadline_passed(deadline) {
        report.branch = "deadline";
        return Err("写入超过退出时限，已跳过".to_string());
    }
    write_service_dns_within(service, servers, search, deadline)?;
    let expected: Vec<String> = servers.iter().map(|value| (*value).to_string()).collect();
    report.written = Some(expected.clone());
    for _ in 0..VERIFY_ATTEMPTS {
        if deadline_passed(deadline) {
            break;
        }
        let (_, written, _) = read_service_dns_within(service, deadline)?;
        report.readback = Some(written.clone());
        if written == expected {
            report.confirmed = true;
            return Ok(());
        }
        std::thread::sleep(VERIFY_INTERVAL);
    }
    report.confirmed = false;
    Err(format!("写入后回读不一致：期望 {expected:?}"))
}

/// 从配置里取第一个 TUN 入站的地址，算出对端（地址 + 1）。
/// **只用于识别旧版本留下的死地址**，不再作为接管目标。
fn configured_legacy_peer(config: &serde_json::Value) -> Option<String> {
    let address = config["inbounds"]
        .as_array()?
        .first()?
        .get("address")?;
    let first = match address {
        serde_json::Value::Array(list) => list.first()?,
        other => other,
    };
    peer_address(first.as_str()?)
}

/// `172.19.0.1/30` → `172.19.0.2`。
fn peer_address(cidr: &str) -> Option<String> {
    let address = cidr.split('/').next()?;
    let ip: std::net::Ipv4Addr = address.parse().ok()?;
    let next = u32::from(ip).checked_add(1)?;
    Some(std::net::Ipv4Addr::from(next).to_string())
}

/// 当前解析器是否**整组恰好**等于这个地址。
///
/// 清扫路径用严格相等：`172.19.0.2` 是常用私有网段地址，用户真把内网 DNS 设成
/// 它也合法，不能因为「包含」就在每次启动时把整组换掉。部分命中留给有快照的
/// `RemovePeer` 处理——那时我们确认过是自己写的。
fn is_leftover(servers: &[String], peer: &str) -> bool {
    servers == [peer.to_string()]
}

/// 从落盘的配置文件里取 TUN 对端（仅用于清扫旧版本残留；读不到就是 `None`）。
pub(super) fn legacy_peer_from_config(path: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let config: serde_json::Value = serde_json::from_str(&text).ok()?;
    configured_legacy_peer(&config)
}

fn primary_service() -> Result<String, String> {
    primary_service_within(None)
}

fn primary_service_within(deadline: Option<Instant>) -> Result<String, String> {
    // 必须用 `show`：`get` 只把值读进会话里的 `d` 字典，**不打印任何东西**，
    // 用 `get` 时解析永远是空，表现就是「读不到当前网络服务」。
    let text = scutil_script_within("open\nshow State:/Network/Global/IPv4\n", deadline)?;
    let dict = parse_show(&text);
    let service = dict.scalar("PrimaryService").ok_or_else(|| {
        "读不到当前网络服务（State:/Network/Global/IPv4 没有 PrimaryService）".to_string()
    })?;
    // 服务 UUID 会拼进 scutil 脚本，畸形值不能放行。
    if service.is_empty() || service.chars().any(|c| c.is_whitespace()) {
        return Err(format!("当前网络服务标识不合法：{service:?}"));
    }
    Ok(service)
}

/// 读某个服务当前的 DNS 状态。返回 `had_state=false` 表示「系统自动」，恢复时删键。
fn read_service_dns(service: &str) -> Result<(bool, Vec<String>, Vec<String>), String> {
    read_service_dns_within(service, None)
}

fn read_service_dns_within(
    service: &str,
    deadline: Option<Instant>,
) -> Result<(bool, Vec<String>, Vec<String>), String> {
    // 同上：`show` 才输出；键不存在时它打印 `No such key`，按「系统自动」处理。
    let text = scutil_script_within(
        &format!("open\nshow State:/Network/Service/{service}/DNS\n"),
        deadline,
    )?;
    if !text.contains("<dictionary>") {
        return Ok((false, Vec::new(), Vec::new()));
    }
    let dict = parse_show(&text);
    Ok((
        true,
        dict.array("ServerAddresses"),
        dict.array("SearchDomains"),
    ))
}

fn write_service_dns(service: &str, servers: &[&str], search: &[&str]) -> Result<(), String> {
    write_service_dns_within(service, servers, search, None)
}

fn write_service_dns_within(
    service: &str,
    servers: &[&str],
    search: &[&str],
    deadline: Option<Instant>,
) -> Result<(), String> {
    if servers.is_empty() {
        // 2026-11-11 真机验证：没有 DNS 服务器的服务就是「Not Reachable」。
        // 任何路径都不许把机器写成这个状态——宁可报错让上层保留快照重试。
        return Err("拒绝写入空 DNS：机器会完全无法解析".to_string());
    }
    let mut script = String::from("open\nd.init\n");
    if !servers.is_empty() {
        let values = join_tokens(servers)?;
        script.push_str(&format!("d.add ServerAddresses * {values}\n"));
    }
    if !search.is_empty() {
        let values = join_tokens(search)?;
        script.push_str(&format!("d.add SearchDomains * {values}\n"));
    }
    script.push_str(&format!("set State:/Network/Service/{service}/DNS\n"));
    scutil_script_within(&script, deadline).map(|_| ())
}

/// scutil 的脚本是一条命令一行，值里出现空白或换行就能注入别的命令。
fn join_tokens(values: &[&str]) -> Result<String, String> {
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        if value.is_empty() || value.chars().any(|c| c.is_whitespace() || c == '\n') {
            return Err(format!("DNS 值不合法，拒绝写入：{value:?}"));
        }
        out.push(*value);
    }
    Ok(out.join(" "))
}

/// 读全局 DNS（`State:/Network/Global/DNS`），服务级没有原始值时用它兜底。
fn global_dns_servers() -> Result<Vec<String>, String> {
    global_dns_servers_within(None)
}

fn global_dns_servers_within(deadline: Option<Instant>) -> Result<Vec<String>, String> {
    let text = scutil_script_within("open\nshow State:/Network/Global/DNS\n", deadline)?;
    if !text.contains("<dictionary>") {
        return Ok(Vec::new());
    }
    Ok(parse_show(&text).array("ServerAddresses"))
}

/// 兜底该写哪组地址：快照里的全局 DNS 优先，其次现读的全局 DNS，最后兜底 DNS 223.5.5.5 / 119.29.29.29。
///
/// **永远不返回空**——空等于让机器没有解析。`exclude` 用来滤掉我们自己的地址
/// （崩溃残留时全局 DNS 也可能已经被污染成它）。
fn rescue_candidates(snapshot: &[String], live: &[String], exclude: &[&str]) -> Vec<String> {
    for source in [snapshot, live] {
        let values: Vec<String> = source
            .iter()
            .filter(|value| !value.is_empty() && !exclude.contains(&value.as_str()))
            .cloned()
            .collect();
        if !values.is_empty() {
            return values;
        }
    }
    PUBLIC_DNS.iter().map(|value| (*value).to_string()).collect()
}

/// 把服务级 DNS 改写成一组可用地址，并回读确认**不为空**。
///
/// 这是「绝不留下没有 DNS 的状态」的最后防线：删键不会回落到 DHCP，
/// 只能显式写一组地址进去。
fn rescue_service_dns(
    service: &str,
    snapshot_global: &[String],
    exclude: &[&str],
    deadline: Option<Instant>,
    report: &mut RestoreReport,
) -> Result<(), String> {
    if deadline_passed(deadline) {
        return Err("救援超过退出时限，已跳过".to_string());
    }
    let live = global_dns_servers_within(deadline).unwrap_or_default();
    let servers = rescue_candidates(snapshot_global, &live, exclude);
    report.written = Some(servers.clone());
    let used_public = servers
        .iter()
        .all(|value| PUBLIC_DNS.contains(&value.as_str()));
    if used_public {
        crate::helper_note!(
            "[warn] 读不到任何全局 DNS，已写入兜底 DNS {servers:?}（阿里/腾讯）：用户可在系统设置里改回"
        );
    }
    let refs: Vec<&str> = servers.iter().map(String::as_str).collect();
    write_service_dns_within(service, &refs, &[], deadline)?;
    // 回读必须**命中我们写的候选之一**：写失败时键里可能还是旧的 peer，
    // 只判「非空」会把死地址当成功，然后清掉快照。
    for _ in 0..VERIFY_ATTEMPTS {
        if deadline_passed(deadline) {
            break;
        }
        let (_, written, _) = read_service_dns_within(service, deadline)?;
        report.readback = Some(written.clone());
        if rescue_confirmed(&written, &servers) {
            report.confirmed = true;
            if !deadline_passed(deadline) && !external_commands_are_simulated() {
                let _ = super::flush_system_dns_within(deadline);
            }
            return Ok(());
        }
        std::thread::sleep(VERIFY_INTERVAL);
    }
    report.confirmed = false;
    Err("写入兜底 DNS 后回读没有命中任何候选地址".to_string())
}

/// 救援回读的判定：键里必须出现**我们写的候选之一**，只判「非空」会把旧的 peer 当成功。
fn rescue_confirmed(written: &[String], candidates: &[String]) -> bool {
    written
        .iter()
        .any(|value| candidates.iter().any(|expected| expected == value))
}

/// 写入是否成功的判定：只看服务级键里有没有我们写入的地址。
///
/// 不把 `scutil --dns` 的 `resolver #1` 当判定条件——解析器编号与顺序会被系统重排。
fn readback_confirms(servers: &[String], target: &str) -> bool {
    servers.iter().any(|value| value == target)
}

fn verify_written(
    service: &str,
    targets: &[String],
    deadline: Option<Instant>,
    log: &dyn Fn(&str),
) -> Result<(), String> {
    for _ in 0..VERIFY_ATTEMPTS {
        if deadline_passed(deadline) {
            break;
        }
        let (_, servers, _) = read_service_dns_within(service, deadline)?;
        if targets.iter().all(|target| readback_confirms(&servers, target)) {
            let primary = targets.first().map(String::as_str).unwrap_or_default();
            let hint = primary_nameserver();
            if hint.as_deref() != Some(primary) {
                log(&format!(
                    "服务级 DNS 已含 {targets:?}，但 resolver #1 是 {hint:?}；按写入成功处理"
                ));
                log_resolver_head(log);
            }
            return Ok(());
        }
        std::thread::sleep(VERIFY_INTERVAL);
    }
    Err(format!(
        "写入后回读服务级 DNS 不含 {targets:?}，按失败处理"
    ))
}

/// 把 `scutil --dns` 的头几行打进日志，下次真机失败能直接看出是哪种情形。
fn log_resolver_head(log: &dyn Fn(&str)) {
    let Some(text) = run_scutil(&["--dns"]) else {
        return;
    };
    let head: Vec<&str> = text.lines().take(8).collect();
    log(&format!("scutil --dns 头部：{}", head.join(" | ")));
}

fn primary_nameserver() -> Option<String> {
    let text = run_scutil(&["--dns"])?;
    let mut in_first = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("resolver #") {
            if in_first && rest.trim() != "1" {
                break;
            }
            in_first = rest.trim() == "1";
            continue;
        }
        if in_first {
            if let Some(rest) = line.strip_prefix("nameserver[0]") {
                return rest
                    .trim_start_matches(':')
                    .trim()
                    .split_whitespace()
                    .next()
                    .map(str::to_string);
            }
        }
    }
    None
}

/// 单次 scutil 调用的上限：卡住的 scutil 不能把退出路径或连接流程拖死。
const SCUTIL_TIMEOUT: Duration = Duration::from_millis(1500);

/// 单次调用的实际上限：不超过 `cap`，也不超过剩余预算（退出路径用）。
fn timeout_within(deadline: Option<Instant>, cap: Duration) -> Duration {
    match deadline {
        Some(at) => at.saturating_duration_since(Instant::now()).min(cap),
        None => cap,
    }
}

fn scutil_script(script: &str) -> Result<String, String> {
    scutil_script_within(script, None)
}

// 测试用：替换 scutil 的脚本执行，免得单测真的改系统 DNS。
// 用 `//` 而不是 `///`：文档注释不能挂在宏调用上，rustdoc 会一直 warning。
#[cfg(test)]
thread_local! {
    static SCRIPT_FAKE: std::cell::RefCell<
        Option<Box<dyn FnMut(&str) -> Result<String, String>>>,
    > = std::cell::RefCell::new(None);
}

#[cfg(test)]
fn install_script_fake(fake: Option<Box<dyn FnMut(&str) -> Result<String, String>>>) {
    SCRIPT_FAKE.with(|slot| *slot.borrow_mut() = fake);
}

#[cfg(test)]
thread_local! {
    /// 外部命令的假实现：`Some` = 由假实现给结果，`None` = 不关心的命令。
    static COMMAND_FAKE: std::cell::RefCell<
        Option<Box<dyn FnMut(&str, &[&str]) -> Option<Result<String, String>>>>,
    > = std::cell::RefCell::new(None);
}

#[cfg(test)]
fn install_command_fake(
    fake: Option<Box<dyn FnMut(&str, &[&str]) -> Option<Result<String, String>>>>,
) {
    COMMAND_FAKE.with(|slot| *slot.borrow_mut() = fake);
}

/// 测试里一律不执行真实的外部副作用（flush 会 HUP mDNSResponder）。
fn external_commands_are_simulated() -> bool {
    #[cfg(test)]
    {
        return true;
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// 跑一次外部命令并拿 stdout。测试里只走假实现，绝不真的执行。
fn run_capture(program: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    #[cfg(test)]
    {
        let _ = timeout;
        let faked = COMMAND_FAKE.with(|slot| {
            slot.borrow_mut()
                .as_mut()
                .and_then(|fake| fake(program, args))
        });
        return faked.unwrap_or_else(|| Err("测试环境未注入命令".to_string()));
    }
    #[cfg(not(test))]
    {
        let child = Command::new(program)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("无法执行 {program}：{error}"))?;
        let output = wait_with_timeout(child, timeout)?;
        if !output.status.success() {
            // stdout 也带上：`route` 把 "not in table" 打在 stderr，但别的命令
            // 可能打在 stdout，离线判定要能看到两种。
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("{program} 退出失败：{} {}", stdout.trim(), stderr.trim()));
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }
}

fn scutil_script_within(script: &str, deadline: Option<Instant>) -> Result<String, String> {
    #[cfg(test)]
    {
        let faked =
            SCRIPT_FAKE.with(|slot| slot.borrow_mut().as_mut().map(|fake| fake(script)));
        if let Some(result) = faked {
            return result;
        }
    }
    let mut child = Command::new(SCUTIL)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("无法执行 scutil：{error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .map_err(|error| format!("写入 scutil 脚本失败：{error}"))?;
    }
    let output = wait_with_timeout(child, timeout_within(deadline, SCUTIL_TIMEOUT))?;
    if !output.status.success() {
        return Err(format!(
            "scutil 执行失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// 等子进程退出，超时就杀掉。退出路径上不能有无限等待。
fn wait_with_timeout(
    mut child: std::process::Child,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            // `try_wait` 已经把退出状态收进 `Child`，`wait_with_output` 会直接用它。
            Ok(Some(_)) => {
                return child
                    .wait_with_output()
                    .map_err(|error| format!("读取 scutil 输出失败：{error}"))
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("scutil 超时，已终止".to_string());
            }
            Err(error) => return Err(format!("等待 scutil 失败：{error}")),
        }
    }
}

fn run_scutil(args: &[&str]) -> Option<String> {
    #[cfg(test)]
    {
        // 测试里不真的执行 scutil；没注入假实现就当读不到（离线语义）。
        let faked = COMMAND_FAKE.with(|slot| {
            slot.borrow_mut()
                .as_mut()
                .and_then(|fake| fake(SCUTIL, args))
        });
        return faked.and_then(|result| result.ok());
    }
    #[cfg(not(test))]
    {
        let child = Command::new(SCUTIL)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        let output = wait_with_timeout(child, SCUTIL_TIMEOUT).ok()?;
        if !output.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&output.stdout).to_string())
    }
}

/// `scutil` 的 `<dictionary>` 输出。只解析我们用到的两种形态：标量与数组。
#[derive(Debug, Default, PartialEq, Eq)]
struct ScutilDict {
    scalars: Vec<(String, String)>,
    arrays: Vec<(String, Vec<String>)>,
}

impl ScutilDict {
    fn scalar(&self, key: &str) -> Option<String> {
        self.scalars
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    }

    fn array(&self, key: &str) -> Vec<String> {
        self.arrays
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, values)| values.clone())
            .unwrap_or_default()
    }
}

fn parse_show(text: &str) -> ScutilDict {
    let mut dict = ScutilDict::default();
    let mut current: Option<(String, Vec<String>)> = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((name, values)) = current.as_mut() {
            if line == "}" {
                dict.arrays
                    .push((std::mem::take(name), std::mem::take(values)));
                current = None;
            } else if let Some((_, value)) = line.split_once(" : ") {
                values.push(value.trim().to_string());
            }
            continue;
        }
        if let Some(name) = line.strip_suffix(" : <array> {") {
            current = Some((name.trim().to_string(), Vec::new()));
            continue;
        }
        if let Some((key, value)) = line.split_once(" : ") {
            let value = value.trim();
            if !value.is_empty() && !value.starts_with('<') {
                dict.scalars.push((key.trim().to_string(), value.to_string()));
            }
        }
    }
    dict
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_address_is_the_next_ip_in_the_subnet() {
        assert_eq!(peer_address("172.19.0.1/30").as_deref(), Some("172.19.0.2"));
        assert_eq!(peer_address("172.19.0.2/30").as_deref(), Some("172.19.0.3"));
        assert_eq!(peer_address("198.18.0.1/15").as_deref(), Some("198.18.0.2"));
        assert_eq!(peer_address("not-an-ip/30"), None);
    }

    #[test]
    fn the_configured_legacy_peer_comes_from_the_generated_config() {
        let config = serde_json::json!({
            "inbounds": [{ "type": "tun", "address": ["172.19.0.1/30"] }]
        });
        assert_eq!(configured_legacy_peer(&config).as_deref(), Some("172.19.0.2"));

        // 老形状（字符串）也认。
        let single = serde_json::json!({
            "inbounds": [{ "type": "tun", "address": "172.19.0.1/30" }]
        });
        assert_eq!(configured_legacy_peer(&single).as_deref(), Some("172.19.0.2"));

        assert_eq!(configured_legacy_peer(&serde_json::json!({})), None);
    }

    #[test]
    fn parsing_reads_scalars_and_arrays() {
        let text = "<dictionary> {\n  PrimaryService : ABC-123\n  Router : 192.168.43.1\n}";
        let dict = parse_show(text);
        assert_eq!(dict.scalar("PrimaryService").as_deref(), Some("ABC-123"));
        assert_eq!(dict.scalar("Router").as_deref(), Some("192.168.43.1"));

        let dns = "<dictionary> {\n  ServerAddresses : <array> {\n    0 : 10.0.0.53\n    1 : 1.1.1.1\n  }\n  SearchDomains : <array> {\n    0 : lan\n  }\n}";
        let dict = parse_show(dns);
        assert_eq!(dict.array("ServerAddresses"), vec!["10.0.0.53", "1.1.1.1"]);
        assert_eq!(dict.array("SearchDomains"), vec!["lan"]);
    }

    /// 写入目标必须是**排除表之外**的公网 DNS。这是 2026-11-11 真机换来的结论：
    /// TUN 对端落在 `172.16.0.0/12` 里，查询出物理网卡后黑洞。
    #[test]
    fn the_takeover_address_is_a_public_resolver_not_the_tunnel_peer() {
        assert_eq!(SYSTEM_DNS_TARGET, "223.5.5.5");
        assert_ne!(SYSTEM_DNS_TARGET, legacy_peer_address());
        let ip: std::net::Ipv4Addr = SYSTEM_DNS_TARGET.parse().unwrap();
        assert!(
            !ip.is_private() && !ip.is_loopback() && !ip.is_link_local() && !ip.is_multicast(),
            "落进排除段就会被 auto_route 放给物理网卡"
        );
    }

    /// 会动全局快照 `SAVED` 的用例必须串行：测试默认并行跑在同一个进程里。
    static RESTORE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 停止路径要能事后看出「停止前是什么、走了哪个分支、最终写了什么」。
    /// 用假的 scutil：既不改系统 DNS，也能断言日志里的值。
    #[test]
    fn a_stop_restore_reports_the_branch_and_final_addresses() {
        let _serial = RESTORE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        fn dns_state(servers: &[&str]) -> String {
            let mut text = String::from("<dictionary> {\n  ServerAddresses : <array> {\n");
            for (index, value) in servers.iter().enumerate() {
                text.push_str(&format!("    {index} : {value}\n"));
            }
            text.push_str("  }\n}");
            text
        }

        // 快照：用户原来是 10.0.0.53，连接期我们写成了 223.5.5.5。
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(SavedDns {
            service: "ABC".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: Vec::new(),
            global_servers: Vec::new(),
        });

        let mut written = false;
        install_script_fake(Some(Box::new(move |script: &str| {
            if script.contains("set State:/Network/Service/ABC/DNS") {
                written = true;
                return Ok(String::new());
            }
            if script.contains("show State:/Network/Service/ABC/DNS") {
                return Ok(if written {
                    dns_state(&["10.0.0.53"])
                } else {
                    dns_state(&[SYSTEM_DNS_TARGET])
                });
            }
            Ok(String::new())
        })));
        // 这条夹具证明的是「还原值可用 → 不写公网」，所以验证阶段必须是可用：
        // 没有假命令时探测失败会退公网，那是另一个用例的事。
        install_command_fake(Some(Box::new(|program: &str, args: &[&str]| match program {
            "/sbin/route" => Some(Ok(ROUTE_ONLINE.to_string())),
            "/usr/bin/dscacheutil" => {
                if args.contains(&"-flushcache") {
                    Some(Ok(String::new()))
                } else {
                    Some(Ok("name: cp.cloudflare.com\nip_address: 203.0.113.5\n".to_string()))
                }
            }
            _ => None,
        })));

        let report = restore();
        install_script_fake(None);
        install_command_fake(None);
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

        assert_eq!(report.branch, "write");
        assert_eq!(
            report.before.as_deref(),
            Some(&[SYSTEM_DNS_TARGET.to_string()][..])
        );
        assert_eq!(
            report.written.as_deref(),
            Some(&["10.0.0.53".to_string()][..])
        );
        assert!(report.confirmed);
        assert!(report.error.is_none());

        let lines = report.lines().join("\n");
        assert!(lines.contains("处理分支=write"), "{lines}");
        assert!(lines.contains("还原写入 地址=[\"10.0.0.53\"]"), "{lines}");
        assert!(lines.contains("含我们的=true"), "{lines}");
        assert!(lines.contains("回读校验=一致"), "{lines}");
    }

    /// 原本没有快照（没接管过 DNS）：停止路径也要记下「无须处理」。
    #[test]
    fn a_stop_without_a_snapshot_reports_no_snapshot() {
        let _serial = RESTORE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        let report = restore();
        assert_eq!(report.branch, "no_snapshot");
        assert!(report.written.is_none());
        assert!(report.error.is_none());
        assert!(report
            .lines()
            .iter()
            .any(|line| line.contains("处理分支=no_snapshot")));
    }

    // ---- 还原后验证：假的 scutil + 假的外部命令，不碰系统 DNS ----

    fn format_dns_state(servers: &[String]) -> String {
        let mut text = String::from("<dictionary> {\n  ServerAddresses : <array> {\n");
        for (index, value) in servers.iter().enumerate() {
            text.push_str(&format!("    {index} : {value}\n"));
        }
        text.push_str("  }\n}");
        text
    }

    /// 假 scutil：`show` 返回当前值，`set` 把写入的地址变成新的当前值。
    /// 返回的句柄用来断言最终系统里是什么。
    fn install_dns_fake(initial: &[&str]) -> std::rc::Rc<std::cell::RefCell<Vec<String>>> {
        use std::cell::RefCell;
        use std::rc::Rc;

        let current = Rc::new(RefCell::new(
            initial
                .iter()
                .map(|value| (*value).to_string())
                .collect::<Vec<_>>(),
        ));
        let state = Rc::clone(&current);
        install_script_fake(Some(Box::new(move |script: &str| {
            if let Some(rest) = script
                .lines()
                .find_map(|line| line.strip_prefix("d.add ServerAddresses * "))
            {
                *state.borrow_mut() = rest.split_whitespace().map(str::to_string).collect();
            }
            if script.contains("show State:/Network/Service/ABC/DNS") {
                return Ok(format_dns_state(&state.borrow()));
            }
            Ok(String::new())
        })));
        current
    }

    fn snapshot_for_test() -> Option<SavedDns> {
        Some(SavedDns {
            service: "ABC".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: Vec::new(),
            global_servers: Vec::new(),
        })
    }

    const ROUTE_ONLINE: &str = "route to: default\n  gateway: 192.168.1.1\n  interface: en0\n";

    fn install_network_fake(
        route: Option<&'static str>,
        resolves: bool,
    ) -> std::rc::Rc<std::cell::Cell<u32>> {
        use std::cell::Cell;
        use std::rc::Rc;

        let calls = Rc::new(Cell::new(0));
        let probes = Rc::clone(&calls);
        install_command_fake(Some(Box::new(move |program: &str, _args: &[&str]| {
            match program {
                "/sbin/route" => Some(match route {
                    Some(text) => Ok(text.to_string()),
                    // 真机离线时 route 的真实输出：非零退出 + not in table。
                    None => Err("route 退出失败：route: writing to routing socket: not in table"
                        .to_string()),
                }),
                "/usr/bin/dscacheutil" => {
                    probes.set(probes.get() + 1);
                    Some(Ok(if resolves {
                        "name: cp.cloudflare.com\nip_address: 203.0.113.5\n".to_string()
                    } else {
                        "name: cp.cloudflare.com\n".to_string()
                    }))
                }
                _ => None,
            }
        })));
        calls
    }

    fn clear_fakes() {
        install_script_fake(None);
        install_command_fake(None);
    }

    /// 还原值能解析：不写公网，分支仍是 write，且正常路径不拖慢停止。
    #[test]
    fn a_restored_resolver_that_resolves_is_kept() {
        let current = install_dns_fake(&[SYSTEM_DNS_TARGET]);
        install_network_fake(Some(ROUTE_ONLINE), true);

        let mut slot = snapshot_for_test();
        let started = Instant::now();
        let report = restore_locked(&mut slot, None);
        let elapsed = started.elapsed();
        clear_fakes();

        assert_eq!(report.branch, "write");
        assert_eq!(
            report.written.as_deref(),
            Some(&["10.0.0.53".to_string()][..])
        );
        assert!(report.fallback.is_none(), "能解析就不该退公网");
        assert_eq!(report.verify.as_deref(), Some("可用"));
        assert_eq!(&*current.borrow(), &["10.0.0.53".to_string()]);
        let lines = report.lines().join("\n");
        assert!(!lines.contains("已退公网"), "{lines}");
        assert!(lines.contains("还原后验证=可用"), "{lines}");
        assert!(
            elapsed < Duration::from_secs(3),
            "可用路径不该拖慢停止，实际 {elapsed:?}"
        );
    }

    /// 还原值解析不了且本机在线：退到公网兜底，日志带上还原值。
    #[test]
    fn an_unusable_restored_resolver_falls_back_to_public_dns() {
        let current = install_dns_fake(&[SYSTEM_DNS_TARGET]);
        install_network_fake(Some(ROUTE_ONLINE), false);

        let mut slot = snapshot_for_test();
        let report = restore_locked(&mut slot, None);
        clear_fakes();

        let public: Vec<String> = PUBLIC_DNS.iter().map(|value| (*value).to_string()).collect();
        assert_eq!(report.branch, "fallback_public");
        assert_eq!(report.fallback.as_ref(), Some(&public));
        assert_eq!(&*current.borrow(), &public, "系统里最终必须换成公网地址");
        assert!(report.fallback_confirmed);

        let lines = report.lines().join("\n");
        assert!(lines.contains("[warn] 还原值不可用 → 已退公网"), "{lines}");
        assert!(lines.contains("还原值=[\"10.0.0.53\"]"), "{lines}");
        assert!(lines.contains("本机离线=false"), "{lines}");
        assert!(lines.contains("223.5.5.5"), "{lines}");
        assert!(
            lines.contains("还原后验证=不可用（无输出）→ 已退公网"),
            "{lines}"
        );
        assert!(lines.contains("DNS 兜底后验证=仍不可用"), "{lines}");
    }

    /// 本机离线：解析失败属正常，**不**覆盖用户 DNS、不写公网。
    #[test]
    fn an_offline_machine_keeps_the_restored_resolver() {
        let current = install_dns_fake(&[SYSTEM_DNS_TARGET]);
        let probes = install_network_fake(None, true);

        let mut slot = snapshot_for_test();
        let report = restore_locked(&mut slot, None);
        clear_fakes();

        assert_eq!(report.branch, "write");
        assert!(report.fallback.is_none(), "离线时不许写公网地址");
        assert_eq!(&*current.borrow(), &["10.0.0.53".to_string()]);
        assert_eq!(probes.get(), 0, "离线时不该再做解析探测");
        assert!(report
            .verify
            .as_deref()
            .unwrap_or_default()
            .contains("离线"));
    }

    /// 路由命令的**其它**失败（权限、命令不存在、超时）不是「没有默认路由」：
    /// 判不出来就按在线继续，宁可多写一次公网，也不把用户留在坏 DNS 上。
    #[test]
    fn an_unknown_route_failure_is_treated_as_online() {
        let current = install_dns_fake(&[SYSTEM_DNS_TARGET]);
        install_command_fake(Some(Box::new(|program: &str, args: &[&str]| match program {
            "/sbin/route" => Some(Err("route 退出失败：permission denied".to_string())),
            "/usr/bin/dscacheutil" => {
                if args.contains(&"-flushcache") {
                    Some(Ok(String::new()))
                } else {
                    // 解析也不通：在线 + 不可用 → 必须兜底。
                    Some(Ok("name: cp.cloudflare.com\n".to_string()))
                }
            }
            _ => None,
        })));

        let mut slot = snapshot_for_test();
        let report = restore_locked(&mut slot, None);
        clear_fakes();

        let public: Vec<String> = PUBLIC_DNS.iter().map(|value| (*value).to_string()).collect();
        assert_eq!(report.branch, "fallback_public");
        assert_eq!(&*current.borrow(), &public);
        assert_eq!(report.online, None, "判不出来时不能记成离线");
    }

    /// 验证超时 = 不可用 = 必须兜底（线上就是漏了这一条，把用户留在不答的 DNS 上）。
    /// 同时断言验证不会把停止拖过预算。
    #[test]
    fn a_resolution_timeout_falls_back_to_public_dns() {
        let current = install_dns_fake(&[SYSTEM_DNS_TARGET]);
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = std::rc::Rc::clone(&calls);
        install_command_fake(Some(Box::new(move |program: &str, args: &[&str]| {
            match program {
                "/sbin/route" => Some(Ok(ROUTE_ONLINE.to_string())),
                "/usr/bin/dscacheutil" => {
                    if args.contains(&"-flushcache") {
                        return Some(Ok(String::new()));
                    }
                    counter.set(counter.get() + 1);
                    // 模拟「挂到超时」：生产路径由 wait_with_timeout 在 1.5s 处杀掉，
                    // 这里直接给出同样的结论，测试不必真等。
                    std::thread::sleep(Duration::from_millis(20));
                    Some(Err("scutil 超时，已终止".to_string()))
                }
                _ => None,
            }
        })));

        let mut slot = snapshot_for_test();
        let started = Instant::now();
        let report = restore_locked(&mut slot, None);
        let elapsed = started.elapsed();
        clear_fakes();

        let public: Vec<String> = PUBLIC_DNS.iter().map(|value| (*value).to_string()).collect();
        assert_eq!(report.branch, "fallback_public");
        assert_eq!(&*current.borrow(), &public, "超时也必须退到公网");
        assert!(calls.get() >= 2, "应当重试过一次");
        let lines = report.lines().join("\n");
        assert!(
            lines.contains("还原后验证=不可用（超时）→ 已退公网"),
            "{lines}"
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "验证超时不能拖住停止，实际 {elapsed:?}"
        );
    }

    /// 命令失败（起不来/退出非零）与超时同义：照样兜底。
    #[test]
    fn a_failing_probe_command_falls_back_to_public_dns() {
        let current = install_dns_fake(&[SYSTEM_DNS_TARGET]);
        install_command_fake(Some(Box::new(|program: &str, args: &[&str]| match program {
            "/sbin/route" => Some(Ok(ROUTE_ONLINE.to_string())),
            "/usr/bin/dscacheutil" => {
                if args.contains(&"-flushcache") {
                    return Some(Ok(String::new()));
                }
                Some(Err("dscacheutil 退出失败".to_string()))
            }
            _ => None,
        })));

        let mut slot = snapshot_for_test();
        let report = restore_locked(&mut slot, None);
        clear_fakes();

        let public: Vec<String> = PUBLIC_DNS.iter().map(|value| (*value).to_string()).collect();
        assert_eq!(report.branch, "fallback_public");
        assert_eq!(&*current.borrow(), &public);
        let lines = report.lines().join("\n");
        assert!(
            lines.contains("还原后验证=不可用（命令失败）→ 已退公网"),
            "{lines}"
        );
    }

    #[test]
    fn restore_writes_back_the_original_values_not_empty() {
        let saved = SavedDns {
            service: "ABC".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: vec!["lan".into()],
            global_servers: Vec::new(),
        };
        assert_eq!(
            restore_action(&[SYSTEM_DNS_TARGET.to_string()], &saved),
            RestoreAction::Write {
                servers: vec!["10.0.0.53".into()],
                search: vec!["lan".into()],
            },
            "当前值仍是我们的，用户原来的自定义 DNS 必须还原，不能清成自动"
        );
    }

    /// 转发器模式写两条（回环 + 公网）：整组都还是我们写的才还原快照；
    /// 用户手动改过其中一条时只摘掉我们的、保留其余。
    #[test]
    fn a_two_address_activation_restores_as_a_set() {
        let forwarder = crate::helper::macos::dns_forwarder::listen_ip().to_string();
        let saved = SavedDns {
            service: "ABC".into(),
            written: vec![forwarder.clone(), SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: vec!["lan".into()],
            global_servers: Vec::new(),
        };
        let snapshot = RestoreAction::Write {
            servers: vec!["10.0.0.53".into()],
            search: vec!["lan".into()],
        };
        assert_eq!(
            restore_action(&[forwarder.clone(), SYSTEM_DNS_TARGET.to_string()], &saved),
            snapshot
        );
        // 系统可能重排顺序，按集合判定。
        assert_eq!(
            restore_action(&[SYSTEM_DNS_TARGET.to_string(), forwarder.clone()], &saved),
            snapshot
        );
        // 用户连接期间手动加了一条：只摘掉我们的两条。
        assert_eq!(
            restore_action(
                &[
                    forwarder.clone(),
                    SYSTEM_DNS_TARGET.to_string(),
                    "8.8.8.8".to_string()
                ],
                &saved
            ),
            RestoreAction::RemovePeer {
                remaining: vec!["8.8.8.8".to_string()]
            }
        );
        // 一条都不是我们的：什么都不做，别把用户新配的 DNS 抹掉。
        assert_eq!(
            restore_action(&["8.8.8.8".to_string()], &saved),
            RestoreAction::Nothing
        );
    }

    /// 回滚失败不能静默：上报原因里必须带上「回滚也失败了」。
    #[test]
    fn a_failed_rollback_is_visible_in_the_reported_reason() {
        let mut report = RestoreReport::new("write");
        assert!(join_restore_error("写失败".into(), &report).contains("已回滚"));
        report.error = Some("scutil 也写不进去".into());
        let text = join_restore_error("写失败".into(), &report);
        assert!(text.contains("回滚失败"), "{text}");
        assert!(text.contains("scutil 也写不进去"), "{text}");
    }

    fn dns_state_fixture(servers: &[&str]) -> String {
        let mut text = String::from("<dictionary> {\n  ServerAddresses : <array> {\n");
        for (index, value) in servers.iter().enumerate() {
            text.push_str(&format!("    {index} : {value}\n"));
        }
        text.push_str("  }\n}");
        text
    }

    fn dns_state_text(servers: &[String]) -> String {
        let refs: Vec<&str> = servers.iter().map(String::as_str).collect();
        dns_state_fixture(&refs)
    }

    /// 换网络后重接管：旧服务上只剩我们写的地址，必须先用旧快照还原，
    /// 快照随后只保留新服务。否则停止时只还原新服务，旧接口永远指着已停的转发器。
    #[test]
    fn a_network_switch_restores_the_old_service_and_saves_only_the_new_one() {
        use std::cell::RefCell;
        use std::collections::HashMap;
        use std::rc::Rc;

        #[derive(Clone)]
        struct Services {
            primary: String,
            dns: HashMap<String, Vec<String>>,
        }

        let _serial = RESTORE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let targets = vec![
            crate::helper::macos::dns_forwarder::listen_ip().to_string(),
            SYSTEM_DNS_TARGET.to_string(),
        ];
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(SavedDns {
            service: "OLD".into(),
            written: targets.clone(),
            had_state: true,
            servers: vec!["192.168.1.1".into()],
            search: vec!["lan".into()],
            global_servers: Vec::new(),
        });
        let mut dns = HashMap::new();
        dns.insert("OLD".to_string(), targets.clone());
        let state = Rc::new(RefCell::new(Services {
            primary: "NEW".into(),
            dns,
        }));

        let fake_state = Rc::clone(&state);
        install_script_fake(Some(Box::new(move |script: &str| {
            if script.contains("show State:/Network/Global/IPv4") {
                return Ok(format!(
                    "<dictionary> {{\n  PrimaryService : {}\n}}",
                    fake_state.borrow().primary
                ));
            }
            if script.contains("show State:/Network/Global/DNS") {
                // 没有全局 DNS 可用：新服务也没有原始值，走「原本自动」的快照。
                return Ok(String::new());
            }
            if let Some(values) = script
                .lines()
                .find_map(|line| line.strip_prefix("d.add ServerAddresses * "))
            {
                let servers: Vec<String> =
                    values.split_whitespace().map(str::to_string).collect();
                let service = script
                    .lines()
                    .find_map(|line| line.strip_prefix("set State:/Network/Service/"))
                    .and_then(|rest| rest.strip_suffix("/DNS"))
                    .map(str::to_string);
                if let Some(service) = service {
                    fake_state
                        .borrow_mut()
                        .dns
                        .insert(service, servers);
                }
            }
            for service in ["OLD", "NEW"] {
                if script.contains(&format!("show State:/Network/Service/{service}/DNS")) {
                    return Ok(match fake_state.borrow().dns.get(service) {
                        Some(servers) => dns_state_text(servers),
                        None => "No such key".to_string(),
                    });
                }
            }
            Ok(String::new())
        })));

        let hijack = activate_with_targets(&targets, &|_| {});
        let final_state = state.borrow().clone();
        let saved = SAVED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        install_script_fake(None);
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

        assert!(hijack.applied, "{hijack:?}");
        assert_eq!(
            final_state.dns.get("OLD").map(Vec::as_slice),
            Some(&["192.168.1.1".to_string()][..]),
            "旧服务必须还原成它的原始 DNS"
        );
        assert_eq!(
            final_state.dns.get("NEW").map(Vec::as_slice),
            Some(targets.as_slice()),
            "新服务必须被接管"
        );
        let saved = saved.expect("新服务应留下快照，供停止时还原");
        assert_eq!(saved.service, "NEW", "快照只能剩新服务");
        assert!(saved.servers.is_empty(), "新服务原本是自动，不该截到我们的地址");
        assert_eq!(saved.written, targets);
    }

    /// scutil 瞬时读不到主服务：不能当成换网（快照必须保住），写入仍按快照里
    /// 记录的服务走，不能写错服务。
    #[test]
    fn a_failed_primary_read_keeps_the_snapshot_and_writes_the_recorded_service() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let _serial = RESTORE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let targets = vec![SYSTEM_DNS_TARGET.to_string()];
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(SavedDns {
            service: "OLD".into(),
            written: targets.clone(),
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: Vec::new(),
            global_servers: Vec::new(),
        });
        let state = Rc::new(RefCell::new(Vec::<String>::new()));
        let fake_state = Rc::clone(&state);
        install_script_fake(Some(Box::new(move |script: &str| {
            if script.contains("show State:/Network/Global/IPv4") {
                // 模拟瞬时读失败：scutil 没有给出 PrimaryService。
                return Ok(String::new());
            }
            if let Some(values) = script
                .lines()
                .find_map(|line| line.strip_prefix("d.add ServerAddresses * "))
            {
                if script.contains("set State:/Network/Service/OLD/DNS") {
                    *fake_state.borrow_mut() =
                        values.split_whitespace().map(str::to_string).collect();
                }
            }
            if script.contains("show State:/Network/Service/OLD/DNS") {
                let now = fake_state.borrow().clone();
                return Ok(if now.is_empty() {
                    "No such key".to_string()
                } else {
                    dns_state_text(&now)
                });
            }
            Ok(String::new())
        })));

        let hijack = activate_with_targets(&targets, &|_| {});
        let final_state = state.borrow().clone();
        let saved = SAVED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        install_script_fake(None);
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

        assert!(hijack.applied, "{hijack:?}");
        assert_eq!(final_state, targets, "写入必须落到快照记录的服务上");
        let saved = saved.expect("读失败不能丢掉原始快照");
        assert_eq!(saved.service, "OLD");
        assert_eq!(saved.servers, vec!["10.0.0.53".to_string()]);
    }

    /// 复用快照的重接管写回整组目标后，快照里的 `written` 必须同步：否则停止时
    /// `restore_action` 判「当前值不全是我们的」→ RemovePeer，把死回环留在系统里
    /// （`ensure_no_dangling_loopback` 会先把它从快照里摘掉，但目标列表不会变）。
    #[test]
    fn a_rewrite_with_the_full_targets_syncs_the_snapshot() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let _serial = RESTORE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let loopback = crate::helper::macos::dns_forwarder::listen_ip().to_string();
        let targets = vec![loopback, SYSTEM_DNS_TARGET.to_string()];
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(SavedDns {
            service: "OLD".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: Vec::new(),
            global_servers: Vec::new(),
        });
        let state = Rc::new(RefCell::new(Vec::<String>::new()));
        let fake_state = Rc::clone(&state);
        install_script_fake(Some(Box::new(move |script: &str| {
            if script.contains("show State:/Network/Global/IPv4") {
                return Ok("<dictionary> {\n  PrimaryService : OLD\n}".to_string());
            }
            if let Some(values) = script
                .lines()
                .find_map(|line| line.strip_prefix("d.add ServerAddresses * "))
            {
                if script.contains("set State:/Network/Service/OLD/DNS") {
                    *fake_state.borrow_mut() =
                        values.split_whitespace().map(str::to_string).collect();
                }
            }
            if script.contains("show State:/Network/Service/OLD/DNS") {
                return Ok(dns_state_text(fake_state.borrow().as_slice()));
            }
            Ok(String::new())
        })));

        let hijack = activate_with_targets(&targets, &|_| {});
        let saved = SAVED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        install_script_fake(None);
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

        assert!(hijack.applied, "{hijack:?}");
        let saved = saved.expect("快照必须保留");
        assert_eq!(saved.service, "OLD");
        assert_eq!(
            saved.written, targets,
            "写回整组目标后快照必须同步，否则停止时按 RemovePeer 处理会留下死回环"
        );
        assert_eq!(saved.servers, vec!["10.0.0.53".to_string()], "原始值不变");
    }

    /// 本次接管前主服务里已经有上一代留下的回环：先收养成公网目标、落快照，
    /// 再写完整目标。停止时能还原到 223.5.5.5，不会再留下死回环。
    #[test]
    fn a_residual_loopback_is_adopted_as_the_public_target() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let _serial = RESTORE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let loopback = crate::helper::macos::dns_forwarder::listen_ip().to_string();
        let targets = vec![loopback.clone(), SYSTEM_DNS_TARGET.to_string()];
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        let current = Rc::new(RefCell::new(vec![
            loopback.clone(),
            SYSTEM_DNS_TARGET.to_string(),
        ]));
        let writes = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
        let fake_current = Rc::clone(&current);
        let fake_writes = Rc::clone(&writes);
        install_script_fake(Some(Box::new(move |script: &str| {
            if script.contains("show State:/Network/Global/IPv4") {
                return Ok("<dictionary> {\n  PrimaryService : ABC\n}".to_string());
            }
            if script.contains("show State:/Network/Global/DNS") {
                return Ok(String::new());
            }
            if let Some(values) = script
                .lines()
                .find_map(|line| line.strip_prefix("d.add ServerAddresses * "))
            {
                let servers: Vec<String> =
                    values.split_whitespace().map(str::to_string).collect();
                if script.contains("set State:/Network/Service/ABC/DNS") {
                    fake_writes.borrow_mut().push(servers.clone());
                    *fake_current.borrow_mut() = servers;
                }
            }
            if script.contains("show State:/Network/Service/ABC/DNS") {
                return Ok(dns_state_text(fake_current.borrow().as_slice()));
            }
            Ok(String::new())
        })));

        let hijack = activate_with_targets(&targets, &|_| {});
        let final_state = current.borrow().clone();
        let write_order = writes.borrow().clone();
        let saved = SAVED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        install_script_fake(None);
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

        assert!(hijack.applied, "{hijack:?}");
        assert_eq!(hijack.service.as_deref(), Some("ABC"));
        assert_eq!(
            write_order,
            vec![vec![SYSTEM_DNS_TARGET.to_string()], targets.clone()],
            "必须先落公网目标，再写完整目标"
        );
        assert_eq!(final_state, targets);
        let saved = saved.expect("收养后必须留下快照");
        assert_eq!(saved.service, "ABC");
        assert_eq!(
            saved.servers,
            vec![SYSTEM_DNS_TARGET.to_string()],
            "快照记公网目标，停止时才能还原到可用 DNS"
        );
        assert!(saved.had_state);
    }

    /// system 模式（目标只有公网地址）不摘服务里的回环：那只能是用户自己的
    /// 本地解析器（dnsmasq 之类，往往正是转发器绑不上的原因），摘掉会让用户
    /// 断开后永久丢失；只清洗「本次要写回环」的转发器模式。
    #[test]
    fn a_system_mode_activation_keeps_the_users_loopback() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let _serial = RESTORE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let loopback = crate::helper::macos::dns_forwarder::listen_ip().to_string();
        let targets = vec![SYSTEM_DNS_TARGET.to_string()];
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        let current = Rc::new(RefCell::new(vec![
            loopback.clone(),
            "10.0.0.53".to_string(),
        ]));
        let fake_current = Rc::clone(&current);
        install_script_fake(Some(Box::new(move |script: &str| {
            if script.contains("show State:/Network/Global/IPv4") {
                return Ok("<dictionary> {\n  PrimaryService : ABC\n}".to_string());
            }
            if script.contains("show State:/Network/Global/DNS") {
                return Ok(String::new());
            }
            if let Some(values) = script
                .lines()
                .find_map(|line| line.strip_prefix("d.add ServerAddresses * "))
            {
                let servers: Vec<String> =
                    values.split_whitespace().map(str::to_string).collect();
                if script.contains("set State:/Network/Service/ABC/DNS") {
                    *fake_current.borrow_mut() = servers;
                }
            }
            if script.contains("show State:/Network/Service/ABC/DNS") {
                return Ok(dns_state_text(fake_current.borrow().as_slice()));
            }
            Ok(String::new())
        })));

        let hijack = activate_with_targets(&targets, &|_| {});
        let saved = SAVED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        install_script_fake(None);
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

        assert!(hijack.applied, "{hijack:?}");
        let saved = saved.expect("接管后必须留下快照");
        assert_eq!(
            saved.servers,
            vec![loopback, "10.0.0.53".to_string()],
            "system 模式下服务里的回环是用户自己的，必须原样记为原始值"
        );
        assert!(saved.had_state);
    }

    /// 复核入口一次读出「主服务 + 它的 DNS」，整组判定要求每个地址都在。
    #[test]
    fn a_primary_state_reads_the_service_once_and_requires_every_target() {
        use std::cell::Cell;
        use std::rc::Rc;

        // (主服务读取次数, 服务 DNS 读取次数)
        let reads = Rc::new(Cell::new((0u32, 0u32)));
        let counts = Rc::clone(&reads);
        install_script_fake(Some(Box::new(move |script: &str| {
            if script.contains("show State:/Network/Global/IPv4") {
                counts.set((counts.get().0 + 1, counts.get().1));
                return Ok("<dictionary> {\n  PrimaryService : ABC\n}".to_string());
            }
            if script.contains("show State:/Network/Service/ABC/DNS") {
                counts.set((counts.get().0, counts.get().1 + 1));
                return Ok(dns_state_fixture(&["127.0.0.1", "223.5.5.5"]));
            }
            Ok(String::new())
        })));

        let state = primary_dns_state();
        let counts = reads.get();
        install_script_fake(None);

        let state = state.expect("主服务要能读到");
        assert_eq!(state.service, "ABC", "复核必须知道这是哪个服务");
        assert!(servers_contain_all(
            &state.servers,
            &["127.0.0.1".to_string(), "223.5.5.5".to_string()]
        ));
        assert!(
            !servers_contain_all(
                &state.servers,
                &["127.0.0.1".to_string(), "10.9.9.9".to_string()]
            ),
            "整组里缺一个就不算仍接管"
        );
        assert_eq!(counts, (1, 1), "一次复核只允许读一次主服务");
    }

    /// P1：转发器不在、系统 DNS 还指着回环时，必须由我们把 DNS 改回公网，
    /// 不能把「不断网」押在 mDNSResponder 会回落到次选上。
    #[test]
    fn a_dangling_loopback_is_rewritten_to_the_public_target() {
        let _serial = RESTORE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let loopback = crate::helper::macos::dns_forwarder::listen_ip().to_string();
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(SavedDns {
            service: "ABC".into(),
            written: vec![loopback.clone(), SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: vec!["lan".into()],
            global_servers: Vec::new(),
        });
        let state = std::rc::Rc::new(std::cell::RefCell::new(vec![
            loopback.clone(),
            SYSTEM_DNS_TARGET.to_string(),
        ]));
        let shared = state.clone();
        install_script_fake(Some(Box::new(move |script: &str| {
            if script.contains("show State:/Network/Global/IPv4") {
                return Ok("<dictionary> {\n  PrimaryService : ABC\n}".to_string());
            }
            if script.contains("set State:/Network/Service/ABC/DNS") {
                for line in script.lines() {
                    if let Some(rest) = line.strip_prefix("d.add ServerAddresses * ") {
                        *shared.borrow_mut() = rest.split_whitespace().map(str::to_string).collect();
                    }
                }
                return Ok(String::new());
            }
            if script.contains("show State:/Network/Service/ABC/DNS") {
                let servers = shared.borrow();
                let refs: Vec<&str> = servers.iter().map(String::as_str).collect();
                return Ok(dns_state_fixture(&refs));
            }
            Ok(String::new())
        })));

        assert_eq!(ensure_no_dangling_loopback(&|_| {}), Ok(true));
        assert_eq!(*state.borrow(), vec![SYSTEM_DNS_TARGET.to_string()]);
        let saved = SAVED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .expect("快照还在");
        assert_eq!(
            saved.written,
            vec![SYSTEM_DNS_TARGET.to_string()],
            "快照也要同步摘掉回环，否则之后的 restore 会判错"
        );
        // 幂等：第二次什么都不做。
        assert_eq!(ensure_no_dangling_loopback(&|_| {}), Ok(false));

        install_script_fake(None);
        *SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    /// 原本没有服务级 DNS：**不能删键**（删了机器就没 DNS），要用全局快照兜底。
    #[test]
    fn restore_rescues_with_the_global_snapshot_instead_of_removing() {
        let saved = SavedDns {
            service: "ABC".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: false,
            servers: Vec::new(),
            search: Vec::new(),
            global_servers: vec!["192.168.43.1".into()],
        };
        assert_eq!(
            restore_action(&[SYSTEM_DNS_TARGET.to_string()], &saved),
            RestoreAction::Rescue {
                use_snapshot: true
            }
        );
        assert_eq!(
            rescue_candidates(&saved.global_servers, &[], &[legacy_peer_address()]),
            vec!["192.168.43.1".to_string()],
            "写回全局快照里的地址，而不是空"
        );
    }

    /// 服务键是空的（用户清过、别的东西清过）：机器现在没有解析，必须救援。
    /// 此时**不许用快照**——那是旧网络的地址。
    #[test]
    fn an_empty_key_is_rescued_without_the_snapshot() {
        let saved = SavedDns {
            service: "ABC".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: false,
            servers: Vec::new(),
            search: Vec::new(),
            global_servers: vec!["192.168.1.1".into()],
        };
        assert_eq!(
            restore_action(&[], &saved),
            RestoreAction::Rescue {
                use_snapshot: false
            },
            "空键也要救援，而且不能用旧网络的快照"
        );
    }

    /// 用户连接期间手动加过 DNS：只摘掉我们的地址，其余保留。
    #[test]
    fn a_partial_list_only_drops_our_address() {
        let saved = SavedDns {
            service: "ABC".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: Vec::new(),
            global_servers: Vec::new(),
        };
        assert_eq!(
            restore_action(
                &[SYSTEM_DNS_TARGET.to_string(), "1.1.1.1".to_string()],
                &saved
            ),
            RestoreAction::RemovePeer {
                remaining: vec!["1.1.1.1".into()]
            },
            "我们写进去的地址不能留在列表里"
        );
    }

    /// 全局快照里残留旧设计的隧道对端时，不能把它当正常 DNS 写回去。
    #[test]
    fn a_stale_legacy_peer_in_the_global_snapshot_is_not_written_back() {
        assert_eq!(
            rescue_candidates(
                &[legacy_peer_address().to_string()],
                &[],
                &["172.20.0.1", legacy_peer_address()]
            ),
            PUBLIC_DNS
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>(),
            "旧常量也要被排除，落到兜底 DNS"
        );
    }

    /// 救援回读必须命中候选；键里还是旧对端时不能判成功。
    #[test]
    fn rescue_readback_must_hit_one_of_the_candidates() {
        let candidates = vec!["192.168.43.1".to_string()];
        assert!(rescue_confirmed(
            &["192.168.43.1".to_string()],
            &candidates
        ));
        assert!(
            !rescue_confirmed(&[legacy_peer_address().to_string()], &candidates),
            "写入失败时键里还是旧对端，非空不等于成功"
        );
    }

    /// 崩溃兜底同样不能把机器留在「没有 DNS」：候选永远非空。
    #[test]
    fn rescue_never_leaves_dns_empty() {
        assert_eq!(
            rescue_candidates(&[], &[], &[legacy_peer_address()]),
            PUBLIC_DNS.iter().map(|value| value.to_string()).collect::<Vec<_>>(),
            "没有任何来源时写兜底 DNS，宁可改了用户的设置也不能让他没网"
        );
        assert_eq!(
            rescue_candidates(
                &[legacy_peer_address().to_string()],
                &[legacy_peer_address().to_string()],
                &[legacy_peer_address()]
            ),
            PUBLIC_DNS.iter().map(|value| value.to_string()).collect::<Vec<_>>(),
            "全局 DNS 也只剩旧对端时同样要落到兜底 DNS"
        );
    }

    /// 判定只看服务级键：resolver #1 被系统重排成别人也算成功。
    #[test]
    fn readback_accepts_our_target_regardless_of_resolver_order() {
        let target = SYSTEM_DNS_TARGET;
        assert!(readback_confirms(&[target.to_string()], target));
        assert!(readback_confirms(
            &["192.168.43.1".to_string(), target.to_string()],
            target
        ));
        assert!(!readback_confirms(&["192.168.43.1".to_string()], target));
    }

    /// 连接期间换了网络或用户手动改过 DNS：当前值已经不是我们的，
    /// 绝不能把上个网络的原始值写进新网络。
    #[test]
    fn restore_leaves_a_changed_dns_alone() {
        let saved = SavedDns {
            service: "ABC".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec!["192.168.1.1".into()],
            search: Vec::new(),
            global_servers: Vec::new(),
        };
        assert_eq!(
            restore_action(&["192.168.43.1".to_string()], &saved),
            RestoreAction::Nothing,
            "网络换了就什么都别写，否则断连后完全解析不了"
        );
    }

    /// 快照丢失（helper 崩溃重启、active.json 已删）时仍要认出旧版本留下的对端。
    #[test]
    fn a_lost_snapshot_still_recognises_the_legacy_peer() {
        assert!(
            is_leftover(&[legacy_peer_address().to_string()], legacy_peer_address()),
            "没有快照也要能清掉指向旧隧道对端的残留"
        );
        assert!(!is_leftover(&["192.168.43.1".to_string()], legacy_peer_address()));
        assert!(!is_leftover(&[], legacy_peer_address()));
    }

    /// 摘地址时也要摘掉旧设计留下的对端，且搜索域不能丢。
    #[test]
    fn removing_our_address_also_drops_the_stale_constant() {
        let saved = SavedDns {
            service: "ABC".into(),
            written: vec!["172.20.0.1".to_string()],
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: vec!["lan".into()],
            global_servers: Vec::new(),
        };
        assert_eq!(
            restore_action(
                &["172.20.0.1".to_string(), legacy_peer_address().to_string()],
                &saved
            ),
            RestoreAction::Rescue {
                use_snapshot: false
            },
            "两个都是该死/过时的地址，不能改写成只剩旧对端的一组"
        );

        let (servers, search) = remove_peer_plan(&saved, &["1.1.1.1".to_string()]);
        assert_eq!(servers, vec!["1.1.1.1".to_string()]);
        assert_eq!(search, vec!["lan".to_string()], "搜索域是用户的，不能丢");
    }

    /// 崩溃清扫只认「整组恰好等于」：`172.19.0.2` 也是常用内网地址，
    /// 用户真这么配不能每次启动都被我们换掉。
    #[test]
    fn the_crash_sweep_only_touches_an_exact_match() {
        assert!(is_leftover(&[legacy_peer_address().to_string()], legacy_peer_address()));
        assert!(
            !is_leftover(
                &[legacy_peer_address().to_string(), "8.8.8.8".to_string()],
                legacy_peer_address()
            ),
            "包含不等于我们的残留，部分命中交给有快照的 RemovePeer"
        );
    }

    /// 崩溃清扫**不碰**我们新写入的公网地址：那是用户也可能自己设的可用 DNS，
    /// 没有可靠标记就不动，宁可留一组能用的。
    #[test]
    fn the_crash_sweep_never_touches_the_public_address_we_write() {
        let candidates = sweep_candidates(Some(SYSTEM_DNS_TARGET));
        assert!(
            !candidates.iter().any(|peer| peer == SYSTEM_DNS_TARGET),
            "即使配置推得的对端撞上公网地址，也不能把它当残留"
        );
        let refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
        assert_eq!(
            leftover_peer(&[SYSTEM_DNS_TARGET.to_string()], &refs),
            None,
            "用户自己的 [223.5.5.5] 不能被清掉"
        );
        assert_eq!(
            leftover_peer(&[legacy_peer_address().to_string()], &refs),
            Some(legacy_peer_address())
        );
    }

    #[test]
    fn sweep_candidates_keep_both_legacy_peers() {
        assert_eq!(
            sweep_candidates(Some("172.20.0.1")),
            vec!["172.20.0.1".to_string(), legacy_peer_address().to_string()]
        );
        assert_eq!(sweep_candidates(None), vec![legacy_peer_address().to_string()]);
    }

    /// P1：全局 DNS 读到的就是我们自己写的地址时，不能把它当救援结果照抄回去——
    /// 否则「还原」成自己，用户原来的 DHCP / 自定义 DNS 永远回不来。
    #[test]
    fn rescue_does_not_copy_our_own_address_back() {
        let exclude = [SYSTEM_DNS_TARGET, legacy_peer_address()];
        assert_eq!(
            rescue_candidates(&[], &[SYSTEM_DNS_TARGET.to_string()], &exclude),
            PUBLIC_DNS
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>(),
            "只剩我们自己的地址时要继续往下一级候选走"
        );
        assert_eq!(
            rescue_candidates(
                &[],
                &[SYSTEM_DNS_TARGET.to_string(), "192.168.1.1".to_string()],
                &exclude
            ),
            vec!["192.168.1.1".to_string()],
            "live 源里的真实地址要保留，只滤掉我们自己的"
        );
    }

    /// 捕获原始值时，混在列表里的旧对端也要摘掉——它排在 `nameserver[0]`
    /// 会让每次未命中缓存的查询先等它超时。
    #[test]
    fn capturing_the_original_drops_a_mixed_legacy_address() {
        let mut servers = vec![legacy_peer_address().to_string(), "8.8.8.8".to_string()];
        let mut search = vec!["lan".to_string()];
        assert!(strip_legacy_peer(&mut servers, &mut search));
        assert_eq!(servers, vec!["8.8.8.8".to_string()]);
        assert_eq!(search, vec!["lan".to_string()], "用户的搜索域要留");

        let mut only = vec![legacy_peer_address().to_string()];
        let mut search = vec!["lan".to_string()];
        assert!(!strip_legacy_peer(&mut only, &mut search));
        assert!(only.is_empty());
        assert!(search.is_empty(), "只剩我们的残留时按「本来没有」处理");
    }

    /// 崩溃/换网后，系统里可能还留着我们上次写的回环 DNS：这次没有它的快照，
    /// 不能当「原始值」记下来（断开时写回去等于让系统去问没人监听的端口）；
    /// 只剩我们时收养成公网目标，停止时至少能还原到可用 DNS。
    #[test]
    fn capturing_the_original_drops_a_stale_loopback() {
        let loopback = crate::helper::macos::dns_forwarder::listen_ip();
        let targets = vec![loopback.to_string(), SYSTEM_DNS_TARGET.to_string()];
        // 回环在列表里 = 我们上次写的：公网次选也一并当残留，不能写回成用户原始值。
        let mut servers = vec![loopback.to_string(), SYSTEM_DNS_TARGET.to_string()];
        let mut search = vec!["lan".to_string()];
        let (had_state, adopt) =
            strip_stale_targets(&mut servers, &mut search, true, &targets, &|_| {});
        assert!(had_state);
        assert!(adopt, "只剩我们时必须落一次公网目标");
        assert_eq!(servers, vec![SYSTEM_DNS_TARGET.to_string()]);
        assert!(search.is_empty(), "只剩我们的残留时搜索域一并清掉");

        // 用户自己的地址保留，不收养。
        let mut mixed = vec![loopback.to_string(), "8.8.8.8".to_string()];
        let mut search = vec!["lan".to_string()];
        let (had_state, adopt) =
            strip_stale_targets(&mut mixed, &mut search, true, &targets, &|_| {});
        assert!(had_state);
        assert!(!adopt);
        assert_eq!(mixed, vec!["8.8.8.8".to_string()]);
        assert_eq!(search, vec!["lan".to_string()], "用户的搜索域要留");

        // 没有回环：不是我们的，什么都不动（公网地址可能是用户自己设的）。
        let mut clean = vec![SYSTEM_DNS_TARGET.to_string()];
        let mut search = vec!["lan".to_string()];
        let (had_state, adopt) =
            strip_stale_targets(&mut clean, &mut search, true, &targets, &|_| {});
        assert!(had_state);
        assert!(!adopt);
        assert_eq!(clean, vec![SYSTEM_DNS_TARGET.to_string()]);
        assert_eq!(search, vec!["lan".to_string()]);
    }

    /// 这次事故的根因就是「写了一个被排除表覆盖的地址」。直接盯住固定排除表：
    /// 以后把目标改成 `100.64.x` / `198.18.x` 也必须让测试红。
    #[test]
    fn the_takeover_address_is_not_in_any_fixed_exclude() {
        // 排除表现在与 helper 在同一个共享 crate 里，直接读常量，不再解析源码。
        let excludes = crate::FIXED_EXCLUDES;
        assert!(excludes.len() >= 10, "排除表看起来不对：{excludes:?}");
        let target: std::net::Ipv4Addr = SYSTEM_DNS_TARGET.parse().unwrap();
        for entry in excludes {
            if let Some(hit) = cidr_contains_v4(entry, target) {
                assert!(
                    !hit,
                    "目标地址 {SYSTEM_DNS_TARGET} 落在排除段 {entry} 里：查询会出隧道，整台机器解析超时"
                );
            }
        }
    }

    fn cidr_contains_v4(cidr: &str, ip: std::net::Ipv4Addr) -> Option<bool> {
        let (address, length) = cidr.split_once('/')?;
        let base: std::net::Ipv4Addr = address.parse().ok()?;
        let length: u32 = length.parse().ok()?;
        if length > 32 {
            return None;
        }
        let mask = if length == 0 { 0 } else { u32::MAX << (32 - length) };
        Some((u32::from(ip) & mask) == (u32::from(base) & mask))
    }

    #[test]
    fn the_first_snapshot_wins_across_repeated_starts() {
        // 模拟「第二次 start」：已经记过原始值，就不能拿当前值（我们设的地址）覆盖它。
        let first = SavedDns {
            service: "ABC".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: Vec::new(),
            global_servers: Vec::new(),
        };
        let mut slot = Some(first.clone());
        let current = SavedDns {
            service: "ABC".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec![SYSTEM_DNS_TARGET.into()],
            search: Vec::new(),
            global_servers: Vec::new(),
        };
        remember_once(&mut slot, current);
        assert_eq!(slot, Some(first), "原始值只能记录一次");
    }

    #[test]
    fn activation_retries_once_before_reporting_failure() {
        let mut attempts = 0;
        let result = activate_with(
            || {
                attempts += 1;
                if attempts == 1 {
                    Err("服务还没就绪".to_string())
                } else {
                    Ok("ABC".to_string())
                }
            },
            &|_| {},
        );
        assert!(result.applied, "第二次成功就算接管成功");
        assert_eq!(result.service.as_deref(), Some("ABC"), "复核要能知道写进了哪个服务");
        assert_eq!(attempts, 2);

        let mut attempts = 0;
        let logs: std::cell::RefCell<Vec<String>> = Default::default();
        let result = activate_with(
            || {
                attempts += 1;
                Err(format!("第 {attempts} 次失败"))
            },
            &|line| logs.borrow_mut().push(line.to_string()),
        );
        assert!(!result.applied);
        assert_eq!(attempts, 2, "只重试一次，不能无限重试");
        assert_eq!(result.reason.as_deref(), Some("第 2 次失败"));
        assert_eq!(logs.borrow().len(), 1, "失败结论必须经过日志出口，不能只走 stderr");
        assert!(logs.borrow()[0].contains("系统 DNS 未接管"));
    }

    /// TUN 地址改过之后，旧残留还在旧常量上：两个候选都要试。
    #[test]
    fn a_leftover_is_cleared_even_when_the_config_address_changed() {
        let candidates = ["172.20.0.1", legacy_peer_address()];
        assert_eq!(
            leftover_peer(&[legacy_peer_address().to_string()], &candidates),
            Some(legacy_peer_address()),
            "配置换了地址，旧残留要按旧常量认出来"
        );
        assert_eq!(
            leftover_peer(&["172.20.0.1".to_string()], &candidates),
            Some("172.20.0.1")
        );
        assert_eq!(
            leftover_peer(&["192.168.43.1".to_string()], &candidates),
            None
        );
    }

    /// 回读失败时快照必须丢弃：留着它，下次会拿旧 service 写进不存在的服务。
    #[test]
    fn a_failed_read_drops_the_snapshot() {
        let saved = SavedDns {
            service: "ABC".into(),
            written: vec![SYSTEM_DNS_TARGET.to_string()],
            had_state: true,
            servers: vec!["10.0.0.53".into()],
            search: Vec::new(),
            global_servers: Vec::new(),
        };
        let mut slot = Some(saved.clone());
        let mut report = RestoreReport::default();
        let result = apply_restore(&mut slot, &saved, Err("No such key".into()), None, &mut report);
        assert!(result.is_err());
        assert_eq!(slot, None, "读不回来宁可丢原始值，也不能下次写错服务");
        assert_eq!(report.branch, "read_failed");
        assert!(report.error.is_some());
    }

    /// 旧版本崩溃留下的对端不算原始值；但公网目标可能是用户自己设的，必须照常记录。
    #[test]
    fn a_legacy_peer_left_behind_is_not_recorded_as_the_original() {
        assert!(is_leftover(&[legacy_peer_address().to_string()], legacy_peer_address()));
        assert!(!is_leftover(&["10.0.0.53".to_string()], legacy_peer_address()));
        assert!(!is_leftover(&[], legacy_peer_address()));
        assert!(
            !is_leftover(&[SYSTEM_DNS_TARGET.to_string()], legacy_peer_address()),
            "223.5.5.5 是用户可能自己设的值，不能当残留清掉"
        );
    }

    #[test]
    fn joining_rejects_values_that_could_inject_commands() {
        assert!(join_tokens(&["1.1.1.1", "8.8.8.8"]).is_ok());
        assert!(join_tokens(&["1.1.1.1\nremove State:/Network/Global"]).is_err());
        assert!(join_tokens(&["a b"]).is_err());
        assert!(join_tokens(&[""]).is_err());
    }
}
