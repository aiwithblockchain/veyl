//! macOS 系统代理的读写原语：`networksetup` 调用与备份载荷。
//!
//! App（`proxy/macos.rs`）与看门狗二进制（`bin/veyl-cli-proxy-guard`）共用这一份。
//! 看门狗刻意不链 `veyl_lib`（避免把 Tauri 拉进几 MB 的常驻进程），所以本文件
//! 必须自包含：只用 `std` / `serde` / `log`，错误一律是给人看的字符串。

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// 与 `RuntimeError::Proxy` 等价的文本错误；调用方决定包成哪种错误类型。
pub type WireResult<T> = Result<T, String>;

/// 写入被系统以「需要管理员」拒绝时怎么办。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompt {
    /// App 的用户主动动作：弹 macOS 管理员授权框，拿到授权后以管理员身份重跑同一条命令。
    Ask,
    /// 启动首次恢复、看门狗这类没有可见窗口 / 后台进程的路径：绝不弹窗，失败只留日志。
    Never,
}

/// osascript 的授权框标题固定是 `osascript`（平台限制，无法改成 Veyl CLI）。
const ADMIN_PROMPT: &str = "Veyl CLI 需要管理员权限修改网络设置";
/// 等用户在授权框里输入密码的上限。超时按取消处理，退出流程不能无限挂住。
const ELEVATION_TIMEOUT: Duration = Duration::from_secs(120);
/// 提示用户取消（osascript 以 AppleScript 的 -128 结束）时的固定说法。
const CANCELLED_MESSAGE: &str = "没有获得管理员授权，网络设置没有修改";
const TIMEOUT_MESSAGE: &str = "等待管理员授权超时，网络设置没有修改";
/// `Prompt::Never` 被拒时错误里必带这一句。启动恢复据此判断「值得等窗口可见
/// 再用 `Ask` 试一次」，避免对所有恢复失败都弹一次授权框。
pub const ADMIN_DENIED_MARK: &str = "需要管理员权限";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub enabled: bool,
    pub server: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceState {
    pub service: String,
    pub http: Setting,
    pub https: Setting,
    pub socks: Setting,
    /// 自动代理（PAC）。老备份里没有这一项：解析成 `None`，还原时不动它
    /// ——那时我们也没关过它。
    #[serde(default)]
    pub auto_proxy: Option<AutoProxy>,
}

/// 自动代理配置：URL 与开关。连接期间我们会临时关掉它（PAC 压过手动代理），
/// 断开照备份还回。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoProxy {
    pub enabled: bool,
    pub url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MacPayload {
    pub services: Vec<ServiceState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Http,
    Https,
    Socks,
}

impl Kind {
    fn get_arg(self) -> &'static str {
        match self {
            Kind::Http => "-getwebproxy",
            Kind::Https => "-getsecurewebproxy",
            Kind::Socks => "-getsocksfirewallproxy",
        }
    }

    fn set_arg(self) -> &'static str {
        match self {
            Kind::Http => "-setwebproxy",
            Kind::Https => "-setsecurewebproxy",
            Kind::Socks => "-setsocksfirewallproxy",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Http => "HTTP 代理",
            Kind::Https => "HTTPS 代理",
            Kind::Socks => "SOCKS 代理",
        }
    }

    fn state_arg(self) -> &'static str {
        match self {
            Kind::Http => "-setwebproxystate",
            Kind::Https => "-setsecurewebproxystate",
            Kind::Socks => "-setsocksfirewallproxystate",
        }
    }
}

const KINDS: [Kind; 3] = [Kind::Http, Kind::Https, Kind::Socks];

pub fn capture() -> WireResult<serde_json::Value> {
    let mut services = Vec::new();
    for service in list_services()? {
        services.push(ServiceState {
            http: read(&service, Kind::Http)?,
            https: read(&service, Kind::Https)?,
            socks: read(&service, Kind::Socks)?,
            auto_proxy: Some(read_auto_proxy(&service)?),
            service,
        });
    }
    serde_json::to_value(MacPayload { services })
        .map_err(|e| format!("serialize macOS proxy backup: {e}"))
}

/// 一次 `apply` 的结果：即使最终失败，也带回已经成功写进去的写命令条数。
/// 调用方靠它区分「首写即失败」与「写了一半」：前者可以当场作废备份，
/// 后者必须保留备份交给还原。
pub struct ApplyOutcome {
    pub written: usize,
    pub result: WireResult<()>,
}

pub fn apply(port: u16, prompt: Prompt) -> ApplyOutcome {
    let services = match list_services() {
        Ok(services) => services,
        Err(error) => {
            return ApplyOutcome {
                written: 0,
                result: Err(error),
            }
        }
    };
    apply_steps(
        &services,
        port,
        &mut |args| run_write(args, prompt),
        &mut |service, kind, server, port, enabled| {
            verify(service, kind, server, port, enabled)
        },
        &mut |service, on| set_auto_proxy_state(service, on, prompt),
        &mut |service| read_auto_proxy(service),
    )
}

/// 写全部服务的代理，并回读确认 PAC 真的被关掉。
///
/// 写命令与回读都通过参数注入，测试可以不碰真实 networksetup。PAC 的
/// `-setautoproxystate` 不在 man 里，只看退出码不够：某些版本可能 rc=0
/// 却没有真正关闭，那样界面显示已连接、流量却被 PAC 抢走。
fn apply_steps(
    services: &[String],
    port: u16,
    write: &mut dyn FnMut(&[&str]) -> WireResult<()>,
    verify_manual: &mut dyn FnMut(&str, Kind, &str, u16, bool) -> WireResult<()>,
    set_pac: &mut dyn FnMut(&str, bool) -> WireResult<()>,
    read_pac: &mut dyn FnMut(&str) -> WireResult<AutoProxy>,
) -> ApplyOutcome {
    let mut written = 0;
    for service in services {
        if !writable_service_name(service) {
            continue;
        }
        for kind in KINDS {
            // 计数粒度是「每条成功的写命令」：地址写成功但开关失败时也算写过，
            // 否则「关闭但配了地址」的服务会被当成一条没写，备份被错误作废。
            let (count, result) =
                write_steps(write, verify_manual, service, kind, "127.0.0.1", port);
            written += count;
            if let Err(error) = result {
                return ApplyOutcome {
                    written,
                    result: Err(error),
                };
            }
        }
        // PAC 压过手动代理：留着它，上面写进去的端点等于没写（界面显示已连接、
        // 流量却没走我们）。放在手动代理之后，这样中途失败也还有路可走。
        if let Err(error) = set_pac(service, false) {
            return ApplyOutcome {
                written,
                result: Err(error),
            };
        }
        let actual = match read_pac(service) {
            Ok(actual) => actual,
            Err(error) => {
                return ApplyOutcome {
                    written,
                    result: Err(error),
                }
            }
        };
        if let Err(error) = check_auto_proxy(service, false, None, &actual) {
            return ApplyOutcome {
                written,
                result: Err(error),
            };
        }
    }
    ApplyOutcome {
        written,
        result: Ok(()),
    }
}

/// 只清掉指向本机代理端口段（veyl-cli 的 17890–17899）的那些设置，返回清掉的条数。
///
/// 别的服务一律原样不动：用户的公司代理、别的客户端写进去的值，不能因为清理
/// 我们自己的残留而被抹掉。没有租约时才用得上（有租约必须走 `restore`）。
pub fn clear_stale_endpoints(
    range: std::ops::RangeInclusive<u16>,
    prompt: Prompt,
) -> WireResult<usize> {
    let services = list_services()?;
    clear_stale_steps(
        &services,
        range,
        &mut |args| run_write(args, prompt),
        &mut |service, kind| read(service, kind),
        &mut |service, kind| verify_cleared(service, kind, false),
    )
}

/// 清残留的写与回读都通过参数注入，测试可以不碰真实 networksetup。
fn clear_stale_steps(
    services: &[String],
    range: std::ops::RangeInclusive<u16>,
    write: &mut dyn FnMut(&[&str]) -> WireResult<()>,
    read_one: &mut dyn FnMut(&str, Kind) -> WireResult<Setting>,
    verify_cleared: &mut dyn FnMut(&str, Kind) -> WireResult<()>,
) -> WireResult<usize> {
    let mut cleared = 0;
    for service in services {
        if !writable_service_name(service) {
            continue;
        }
        for kind in KINDS {
            let setting = read_one(service, kind)?;
            let ours = setting.enabled
                && (setting.server == "127.0.0.1" || setting.server == "localhost")
                && range.contains(&setting.port);
            if !ours {
                continue;
            }
            write(&[kind.set_arg(), service.as_str(), "", "0"])?;
            write(&[kind.state_arg(), service.as_str(), "off"])?;
            // rc=0 不代表真的生效：残留端点会被连接前的冲突检查当成
            // 「另一个客户端占着端口」，表现为明明没连却连不上。
            verify_cleared(service, kind)?;
            cleared += 1;
        }
    }
    Ok(cleared)
}

/// 一条批量命令执行后对系统状态的断言。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Expect {
    Endpoint { server: String, port: u16 },
    Cleared,
    Enabled { on: bool },
}

/// 一条待执行的 networksetup 命令与它对应的回读断言（一一对应）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchCommand {
    pub argv: Vec<String>,
    pub service: String,
    pub kind: Kind,
    pub expect: Expect,
}

/// 一批按顺序执行的代理写命令。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProxyBatch {
    pub commands: Vec<BatchCommand>,
}

impl ProxyBatch {
    pub fn argvs(&self) -> Vec<Vec<String>> {
        self.commands
            .iter()
            .map(|command| command.argv.clone())
            .collect()
    }
}

/// 批量执行结果：整批是否成功、成功条数、失败原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchReply {
    pub ok: bool,
    pub written: usize,
    pub error: Option<String>,
}

/// 连接模式写系统代理的命令批：每个可写服务 × 三种代理，先地址后开关。
pub(crate) fn apply_commands(services: &[String], port: u16) -> ProxyBatch {
    let port_text = port.to_string();
    let mut commands = Vec::new();
    for service in services {
        if !writable_service_name(service) {
            continue;
        }
        for kind in KINDS {
            commands.push(BatchCommand {
                argv: vec![
                    kind.set_arg().to_string(),
                    service.clone(),
                    "127.0.0.1".to_string(),
                    port_text.clone(),
                ],
                service: service.clone(),
                kind,
                expect: Expect::Endpoint {
                    server: "127.0.0.1".to_string(),
                    port,
                },
            });
            commands.push(BatchCommand {
                argv: vec![
                    kind.state_arg().to_string(),
                    service.clone(),
                    "on".to_string(),
                ],
                service: service.clone(),
                kind,
                expect: Expect::Enabled { on: true },
            });
        }
    }
    ProxyBatch { commands }
}

/// 还原为备份状态的命令批：按 `plan_restore` 逐服务逐项复现。
pub(crate) fn restore_commands(payload: &serde_json::Value) -> WireResult<ProxyBatch> {
    let payload: MacPayload = serde_json::from_value(payload.clone())
        .map_err(|e| format!("parse macOS proxy backup: {e}"))?;
    let mut commands = Vec::new();
    for state in payload.services {
        if !writable_service_name(&state.service) {
            continue;
        }
        for (kind, setting) in [
            (Kind::Http, &state.http),
            (Kind::Https, &state.https),
            (Kind::Socks, &state.socks),
        ] {
            let plan = plan_restore(setting);
            let (server, port) = match &plan.endpoint {
                Some((server, port)) => (server.clone(), *port),
                None => (String::new(), 0),
            };
            let expect = match &plan.endpoint {
                Some((server, port)) => Expect::Endpoint {
                    server: server.clone(),
                    port: *port,
                },
                None => Expect::Cleared,
            };
            commands.push(BatchCommand {
                argv: vec![
                    kind.set_arg().to_string(),
                    state.service.clone(),
                    server,
                    port.to_string(),
                ],
                service: state.service.clone(),
                kind,
                expect,
            });
            if plan.incomplete {
                log::warn!(
                    "{} 的 {} 备份状态不完整（Enabled: Yes 但无地址），已按原状态保持开启；该服务的代理仍处于「开启但无地址」状态，如不需要请在系统设置中关闭",
                    state.service,
                    kind.label()
                );
            }
            commands.push(BatchCommand {
                argv: vec![
                    kind.state_arg().to_string(),
                    state.service.clone(),
                    if plan.enable { "on" } else { "off" }.to_string(),
                ],
                service: state.service.clone(),
                kind,
                expect: Expect::Enabled { on: plan.enable },
            });
        }
    }
    Ok(ProxyBatch { commands })
}

/// 默认回读：按命令携带的断言读一次系统代理（普通用户，不提权）。
pub(crate) fn verify_batch_command(command: &BatchCommand) -> WireResult<()> {
    let setting = read(&command.service, command.kind)?;
    match &command.expect {
        Expect::Endpoint { server, port } => {
            if setting.server != *server || setting.port != *port {
                return Err(format!(
                    "{} 的{} 设置后回读不一致（期望 {server}:{port}；实际 {}:{}）",
                    command.service,
                    command.kind.label(),
                    setting.server,
                    setting.port
                ));
            }
        }
        Expect::Cleared => {
            if setting.port != 0 {
                return Err(format!(
                    "{} 的{} 清空地址后回读不一致（期望端口 0；实际 {}:{}）",
                    command.service,
                    command.kind.label(),
                    setting.server,
                    setting.port
                ));
            }
        }
        Expect::Enabled { on } => {
            if setting.enabled != *on {
                return Err(format!(
                    "{} 的{} 开关回读不一致（期望{}；实际{}）",
                    command.service,
                    command.kind.label(),
                    if *on { "开" } else { "关" },
                    if setting.enabled { "开" } else { "关" }
                ));
            }
        }
    }
    Ok(())
}

/// 执行命令批并回读已执行部分，返回（已写条数，最终结果）。
///
/// 执行失败时仍只回读 `0..written` 覆盖到的命令：它们的断言独立成立，
/// 后面的服务根本没动过。执行错误优先于回读错误返回（更接近根因）。
fn run_batch(
    batch: ProxyBatch,
    exec: &mut dyn FnMut(&[Vec<String>]) -> BatchReply,
    verify: &mut dyn FnMut(&BatchCommand) -> WireResult<()>,
) -> (usize, WireResult<()>) {
    let total = batch.commands.len();
    let reply = exec(&batch.argvs());
    let written = reply.written.min(total);
    let mut failure = if reply.ok {
        if written < total {
            Some(format!(
                "批量写入提前结束（{written}/{total} 条），系统代理可能只改了一半"
            ))
        } else {
            None
        }
    } else {
        Some(
            reply
                .error
                .unwrap_or_else(|| "批量写入系统代理失败".to_string()),
        )
    };
    for command in &batch.commands[..written] {
        if let Err(error) = verify(command) {
            match &mut failure {
                Some(_) => {
                    log::warn!("批量写代理回读不一致（入口已失败，保留原错误）：{error}")
                }
                None => failure = Some(error),
            }
        }
    }
    (
        written,
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        },
    )
}

/// 连接模式：构造命令批、整批执行、按断言回读。
pub(crate) fn apply_batch_with(
    services: &[String],
    port: u16,
    exec: &mut dyn FnMut(&[Vec<String>]) -> BatchReply,
    verify: &mut dyn FnMut(&BatchCommand) -> WireResult<()>,
) -> (usize, WireResult<()>) {
    run_batch(apply_commands(services, port), exec, verify)
}

/// 还原模式：从备份构造命令批、整批执行、按断言回读。
pub(crate) fn restore_batch_with(
    payload: &serde_json::Value,
    exec: &mut dyn FnMut(&[Vec<String>]) -> BatchReply,
    verify: &mut dyn FnMut(&BatchCommand) -> WireResult<()>,
) -> (usize, WireResult<()>) {
    match restore_commands(payload) {
        Ok(batch) => run_batch(batch, exec, verify),
        Err(error) => (0, Err(error)),
    }
}

/// 没有租约时的残留清理命令批：只清指向本机代理端口段的项。
///
/// 读操作不需要提权；写命令交给 helper 批次执行，连接前不再弹授权框。
pub(crate) fn clear_stale_batch_with(
    range: std::ops::RangeInclusive<u16>,
    exec: &mut dyn FnMut(&[Vec<String>]) -> BatchReply,
    verify: &mut dyn FnMut(&BatchCommand) -> WireResult<()>,
) -> (usize, WireResult<()>) {
    let services = match list_services() {
        Ok(services) => services,
        Err(error) => return (0, Err(error)),
    };
    let mut commands = Vec::new();
    for service in &services {
        if !writable_service_name(service) {
            continue;
        }
        for kind in KINDS {
            let setting = match read(service, kind) {
                Ok(setting) => setting,
                Err(error) => return (0, Err(error)),
            };
            let ours = setting.enabled
                && (setting.server == "127.0.0.1" || setting.server == "localhost")
                && range.contains(&setting.port);
            if !ours {
                continue;
            }
            commands.push(BatchCommand {
                argv: vec![
                    kind.set_arg().to_string(),
                    service.clone(),
                    String::new(),
                    "0".to_string(),
                ],
                service: service.clone(),
                kind,
                expect: Expect::Cleared,
            });
            commands.push(BatchCommand {
                argv: vec![
                    kind.state_arg().to_string(),
                    service.clone(),
                    "off".to_string(),
                ],
                service: service.clone(),
                kind,
                expect: Expect::Enabled { on: false },
            });
        }
    }
    run_batch(ProxyBatch { commands }, exec, verify)
}

/// 备份载荷里的网络服务列表（现取失败时的回退）。
pub(crate) fn services_from_payload(payload: &serde_json::Value) -> WireResult<Vec<String>> {
    let payload: MacPayload = serde_json::from_value(payload.clone())
        .map_err(|e| format!("parse macOS proxy backup: {e}"))?;
    Ok(payload
        .services
        .into_iter()
        .map(|state| state.service)
        .collect())
}

pub fn restore(payload: &serde_json::Value, prompt: Prompt) -> WireResult<()> {
    let payload: MacPayload = serde_json::from_value(payload.clone())
        .map_err(|e| format!("parse macOS proxy backup: {e}"))?;
    for state in payload.services {
        if !writable_service_name(&state.service) {
            continue;
        }
        restore_one(&state.service, Kind::Http, &state.http, prompt)?;
        restore_one(&state.service, Kind::Https, &state.https, prompt)?;
        restore_one(&state.service, Kind::Socks, &state.socks, prompt)?;
        restore_auto_proxy(&state.service, state.auto_proxy.as_ref(), prompt)?;
    }
    Ok(())
}

pub fn current() -> WireResult<Option<String>> {
    for service in list_services()? {
        for kind in KINDS {
            let setting = read(&service, kind)?;
            if setting.enabled && setting.port != 0 {
                return Ok(Some(format!("{}:{}", setting.server, setting.port)));
            }
        }
    }
    Ok(None)
}

pub fn active_endpoints() -> WireResult<Vec<String>> {
    let mut endpoints = Vec::new();
    for service in list_services()? {
        for kind in KINDS {
            let setting = read(&service, kind)?;
            if setting.enabled && setting.port != 0 {
                endpoints.push(format!("{}:{}", setting.server, setting.port));
            }
        }
    }
    Ok(endpoints)
}

/// 备份里的「原始状态」在 `current()` 口径下的读数。
///
/// 与 `current()` 用同一套顺序（服务顺序、HTTP → HTTPS → SOCKS），
/// 这样「当前值 == 备份原值」就是一次朴素的字符串比较，不做模糊匹配。
pub fn original_endpoint(payload: &serde_json::Value) -> Option<String> {
    let payload: MacPayload = serde_json::from_value(payload.clone()).ok()?;
    let found = payload
        .services
        .iter()
        .flat_map(|state| [&state.http, &state.https, &state.socks])
        .find(|setting| setting.enabled && setting.port != 0)
        .map(|setting| format!("{}:{}", setting.server, setting.port));
    found
}

fn list_services() -> WireResult<Vec<String>> {
    let output = run(&["-listallnetworkservices"])?;
    let services: Vec<String> = output
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.contains("denotes that a network service is disabled")
                && !line.starts_with('*')
        })
        .map(str::to_string)
        .collect();

    if services.is_empty() {
        return Err("networksetup reported no enabled network services".into());
    }
    Ok(services)
}

fn read(service: &str, kind: Kind) -> WireResult<Setting> {
    let output = run(&[kind.get_arg(), service])?;
    let mut setting = Setting {
        enabled: false,
        server: String::new(),
        port: 0,
    };
    for line in output.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Enabled:") {
            setting.enabled = value.trim().eq_ignore_ascii_case("yes");
        } else if let Some(value) = line.strip_prefix("Server:") {
            setting.server = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("Port:") {
            setting.port = value.trim().parse().unwrap_or(0);
        }
    }
    Ok(setting)
}

pub(crate) fn read_auto_proxy(service: &str) -> WireResult<AutoProxy> {
    let output = run(&["-getautoproxyurl", service])?;
    Ok(parse_auto_proxy(&output))
}

/// `-getautoproxyurl` 的输出就两行：`URL: …` 与 `Enabled: Yes|No`。
/// 没配过时 URL 是字面量 `(null)`，当空串处理。
fn parse_auto_proxy(text: &str) -> AutoProxy {
    let mut auto = AutoProxy {
        enabled: false,
        url: String::new(),
    };
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("URL:") {
            let value = value.trim();
            if value != "(null)" {
                auto.url = value.to_string();
            }
        } else if let Some(value) = line.strip_prefix("Enabled:") {
            auto.enabled = value.trim().eq_ignore_ascii_case("yes");
        }
    }
    auto
}

/// 服务名会进 shell 命令与 AppleScript：含控制字符的直接跳过（极少见，且无法安全转义）。
fn writable_service_name(service: &str) -> bool {
    if service.chars().any(char::is_control) {
        log::warn!("网络服务名含控制字符，跳过代理设置：{service:?}");
        return false;
    }
    true
}

/// 只写 server/port，不动开关。
fn set_endpoint(
    service: &str,
    kind: Kind,
    server: &str,
    port: u16,
    prompt: Prompt,
) -> WireResult<()> {
    run_write(
        &[kind.set_arg(), service, server, &port.to_string()],
        prompt,
    )
}

fn set_state(service: &str, kind: Kind, on: bool, prompt: Prompt) -> WireResult<()> {
    run_write(
        &[kind.state_arg(), service, if on { "on" } else { "off" }],
        prompt,
    )
}

/// 自动代理的开关。`-setautoproxystate` 没写进本机 man，但 `networksetup` 认它：
/// 用不存在的服务名探过（报「参数不合法」而不是用法），本机三个服务上对已经关着的
/// 状态调用也都是 rc=0、无输出、URL 原样保留。关掉 PAC 只有这一条路，所以失败
/// 要如实报出来，不能咽下去。
fn set_auto_proxy_state(service: &str, on: bool, prompt: Prompt) -> WireResult<()> {
    run_write(
        &["-setautoproxystate", service, if on { "on" } else { "off" }],
        prompt,
    )
}

/// 写一组（地址 + 开关）并回读，返回**已成功的写命令条数**与最终结果。
///
/// 计数按每条成功的 networksetup 写命令算：地址成功 +1，开关成功再 +1。
/// 回读失败不回退计数——地址与开关确实已经写进系统、必须还原。
/// 这样「原服务关闭但配了地址、set_endpoint 成功、set_state 失败」会返回
/// `written == 1`，调用方据此保留备份，而不是当成一条没写。
///
/// 写命令与回读都通过参数注入，测试可以不碰真实 networksetup。
fn write_steps(
    write: &mut dyn FnMut(&[&str]) -> WireResult<()>,
    verify: &mut dyn FnMut(&str, Kind, &str, u16, bool) -> WireResult<()>,
    service: &str,
    kind: Kind,
    server: &str,
    port: u16,
) -> (usize, WireResult<()>) {
    let mut written = 0;
    let port_text = port.to_string();
    if let Err(error) = write(&[kind.set_arg(), service, server, &port_text]) {
        return (written, Err(error));
    }
    written += 1;
    if let Err(error) = write(&[kind.state_arg(), service, "on"]) {
        return (written, Err(error));
    }
    written += 1;
    match verify(service, kind, server, port, true) {
        Ok(()) => (written, Ok(())),
        Err(error) => (written, Err(error)),
    }
}

/// 写完后用普通读接口核对，不一致就报错。
fn verify(service: &str, kind: Kind, server: &str, port: u16, enabled: bool) -> WireResult<()> {
    let setting = read(service, kind)?;
    if setting.enabled != enabled || setting.server != server || setting.port != port {
        return Err(format!(
            "{service} 的{} 设置后回读不一致（期望 {server}:{port}，开关{}；实际 {}:{}，开关{}）",
            kind.label(),
            if enabled { "开" } else { "关" },
            setting.server,
            setting.port,
            if setting.enabled { "开" } else { "关" }
        ));
    }
    Ok(())
}

/// 还原时要做的事：照备份逐项复现，不再按 `enabled` 分两类。
/// - `endpoint = Some(..)`：备份有地址，原样写回
/// - `clear`：备份既没地址也没开启（用户从没配过），把我们写进去的地址清掉
/// - `incomplete`：备份 enabled=true 但没有地址，捕获状态不完整——不伪造地址、
///   也不静默改成 off，只按原状态保持开启并告警
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    pub endpoint: Option<(String, u16)>,
    pub enable: bool,
    pub clear: bool,
    pub incomplete: bool,
}

pub fn plan_restore(setting: &Setting) -> RestorePlan {
    let has_endpoint = !setting.server.is_empty() && setting.port != 0;
    RestorePlan {
        endpoint: if has_endpoint {
            Some((setting.server.clone(), setting.port))
        } else {
            None
        },
        enable: setting.enabled,
        clear: !has_endpoint && !setting.enabled,
        incomplete: !has_endpoint && setting.enabled,
    }
}

fn restore_one(service: &str, kind: Kind, setting: &Setting, prompt: Prompt) -> WireResult<()> {
    let plan = plan_restore(setting);

    if let Some((server, port)) = &plan.endpoint {
        set_endpoint(service, kind, server, *port, prompt)?;
    } else {
        // 备份里没有地址：清空，不要把我们写进去的端口留在用户机器上
        //（否则断开后代理还指着一个已关闭的端口，整机会断网）。
        set_endpoint(service, kind, "", 0, prompt)?;
        if plan.incomplete {
            log::warn!(
                "{service} 的 {} 备份状态不完整（Enabled: Yes 但无地址），已按原状态保持开启；该服务的代理仍处于「开启但无地址」状态，如不需要请在系统设置中关闭",
                kind.label()
            );
        }
    }

    // 必须在写地址之后：`-setwebproxy` 会顺带把开关打开。
    set_state(service, kind, plan.enable, prompt)?;

    match &plan.endpoint {
        Some((server, port)) => verify(service, kind, server, *port, plan.enable),
        // 清空与「Enabled: Yes 无地址」两种还原只要求端口归零、开关一致。
        // 系统对「无地址」的 server 写法各版本不一（空串、旧值残留），
        // 这里严格比字符串会把成功当失败。
        None => verify_cleared(service, kind, plan.enable),
    }
}

/// 还原为「无地址」状态后的回读：端口归零、开关与备份一致；不校验 server 字符串。
fn verify_cleared(service: &str, kind: Kind, enabled: bool) -> WireResult<()> {
    let setting = read(service, kind)?;
    if setting.enabled != enabled || setting.port != 0 {
        return Err(format!(
            "{service} 的{} 还原后回读不一致（期望无地址、开关{}；实际 {}:{}，开关{}）",
            kind.label(),
            if enabled { "开" } else { "关" },
            setting.server,
            setting.port,
            if setting.enabled { "开" } else { "关" }
        ));
    }
    Ok(())
}

/// 自动代理的还原动作。`None` 的字段意思是「这一项不动」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoProxyPlan {
    pub url: Option<String>,
    pub enable: Option<bool>,
    pub incomplete: bool,
}

/// 备份说开着（且有 URL）→ 写回 URL（man：写 URL 即启用）；
/// 备份说关着 → 只确保它是关的，URL 原样留在系统里，不去动它；
/// 老备份里没有这一项 → 什么都不做（那时我们也没关过它）。
pub fn plan_restore_auto_proxy(captured: Option<&AutoProxy>) -> AutoProxyPlan {
    match captured {
        None => AutoProxyPlan {
            url: None,
            enable: None,
            incomplete: false,
        },
        Some(state) if state.enabled && state.url.is_empty() => AutoProxyPlan {
            url: None,
            enable: Some(true),
            incomplete: true,
        },
        Some(state) => AutoProxyPlan {
            url: (state.enabled && !state.url.is_empty()).then(|| state.url.clone()),
            enable: Some(state.enabled),
            incomplete: false,
        },
    }
}

fn restore_auto_proxy(
    service: &str,
    captured: Option<&AutoProxy>,
    prompt: Prompt,
) -> WireResult<()> {
    restore_auto_proxy_with_prompt(service, captured, &mut |args| run_write(args, prompt))
}

/// 自动代理的还原与回读；写命令注入，helper 路径复用同一份逻辑。
fn restore_auto_proxy_with_prompt(
    service: &str,
    captured: Option<&AutoProxy>,
    write: &mut dyn FnMut(&[&str]) -> WireResult<()>,
) -> WireResult<()> {
    let plan = plan_restore_auto_proxy(captured);
    if let Some(url) = &plan.url {
        write(&["-setautoproxyurl", service, url])?;
        // man 说写 URL 会顺带启用；不同版本行为不一致，再显式打开一次，
        // 后面的回读才有确定的期望值。
        write(&["-setautoproxystate", service, "on"])?;
    } else if let Some(on) = plan.enable {
        if plan.incomplete {
            log::warn!(
                "{service} 的自动代理备份不完整（Enabled: Yes 但没有 URL），只按原状态打开开关"
            );
        }
        write(&["-setautoproxystate", service, if on { "on" } else { "off" }])?;
    }
    verify_auto_proxy(service, &plan)
}

/// 连接时关掉 PAC。常驻 helper 的白名单只有六个手动代理动词，PAC 这两条
/// 不在其中，所以不进批量层：这里只对**当前确实开着**的服务写一条
/// `-setautoproxystate off` 并回读，PAC 本来关着的用户一条写命令都不发。
///
/// **PAC 是 helper 路径下唯一仍走直连提权的写入**（`run_write` 先按普通
/// 用户跑，系统明确要求管理员才 osascript 提权）。触发条件：连接时某个
/// 网络服务的自动代理正开着；断开时备份里 PAC 是开着但当前没开回。它是
/// 1.0.8 修过「界面显示已连接、流量没走我们」的防线（PAC 压过手动代理），
/// 不能因为走 helper 就省掉；要彻底免提权需要 helper 白名单扩动词，那是
/// 共享 crate 的改动，本版按明确例外处理。
///
/// 顺序上放在手动代理写完之后（与直连路径一致）：此刻 PAC 还在，崩溃窗口里
/// 用户至少还有一条走 PAC 的路。
pub(crate) fn disarm_auto_proxy_with(
    services: &[String],
    read: &mut dyn FnMut(&str) -> WireResult<AutoProxy>,
    write: &mut dyn FnMut(&[&str]) -> WireResult<()>,
) -> WireResult<()> {
    for service in services {
        if !writable_service_name(service) {
            continue;
        }
        if !read(service)?.enabled {
            continue;
        }
        write(&["-setautoproxystate", service, "off"])?;
        check_auto_proxy(service, false, None, &read(service)?)?;
    }
    Ok(())
}

/// 按备份还回全部服务的 PAC；helper 路径在手动代理还原后调用。
///
/// 已经处于目标状态（最常见：备份里 PAC 本来就没开）就不写、不回读：
/// 断开不该为「本来就没开」再碰一次系统，更不该为此弹授权框。
pub(crate) fn restore_auto_proxy_all(
    payload: &serde_json::Value,
    read: &mut dyn FnMut(&str) -> WireResult<AutoProxy>,
    write: &mut dyn FnMut(&[&str]) -> WireResult<()>,
) -> WireResult<()> {
    let payload: MacPayload = serde_json::from_value(payload.clone())
        .map_err(|e| format!("parse macOS proxy backup: {e}"))?;
    for state in payload.services {
        if !writable_service_name(&state.service) {
            continue;
        }
        let plan = plan_restore_auto_proxy(state.auto_proxy.as_ref());
        if let Some(on) = plan.enable {
            if plan.url.is_none() && read(&state.service)?.enabled == on {
                continue;
            }
        }
        restore_auto_proxy_with_prompt(&state.service, state.auto_proxy.as_ref(), write)?;
    }
    Ok(())
}

/// 直连路径的 PAC 写函数：与手动代理同一套提权规则（明确要求管理员才弹框）。
pub(crate) fn direct_auto_proxy_writer(prompt: Prompt) -> impl FnMut(&[&str]) -> WireResult<()> {
    move |args| run_write(args, prompt)
}

/// 自动代理回读校验：开关必须与期望一致；给了 URL 时 URL 也必须一致。
fn check_auto_proxy(
    service: &str,
    expected_enabled: bool,
    expected_url: Option<&str>,
    actual: &AutoProxy,
) -> WireResult<()> {
    if actual.enabled != expected_enabled {
        return Err(format!(
            "{service} 的自动代理回读不一致（期望开关{}，实际{}）",
            if expected_enabled { "开" } else { "关" },
            if actual.enabled { "开" } else { "关" }
        ));
    }
    if let Some(url) = expected_url {
        if actual.url != url {
            return Err(format!(
                "{service} 的自动代理回读不一致（期望 URL {url}，实际 {}）",
                actual.url
            ));
        }
    }
    Ok(())
}

/// 自动代理还原后的回读：开关与计划一致；写回 URL 时再核对 URL。
fn verify_auto_proxy(service: &str, plan: &AutoProxyPlan) -> WireResult<()> {
    let Some(expected) = plan.enable else {
        return Ok(());
    };
    let actual = read_auto_proxy(service)?;
    check_auto_proxy(service, expected, plan.url.as_deref(), &actual)
}

/// 写命令：先按当前身份跑；只有系统明确说「需要管理员」才提权。
/// 其它失败（服务名无效、参数错误）原样报错，绝不弹授权框。
fn run_write(args: &[&str], prompt: Prompt) -> WireResult<()> {
    match invoke(args) {
        Ok(_) => Ok(()),
        Err(failure) if failure.needs_admin => match prompt {
            Prompt::Never => Err(format!(
                "networksetup {} {ADMIN_DENIED_MARK}，后台进程不会弹授权窗口：{}",
                args.first().copied().unwrap_or("networksetup"),
                failure.detail
            )),
            Prompt::Ask => elevate(args),
        },
        Err(failure) => Err(explain(
            args.first().copied().unwrap_or("networksetup"),
            &failure.detail,
        )),
    }
}

struct Failure {
    detail: String,
    needs_admin: bool,
}

fn invoke(args: &[&str]) -> Result<String, Failure> {
    let output = Command::new("/usr/sbin/networksetup")
        .args(args)
        .output()
        .or_else(|_| Command::new("networksetup").args(args).output())
        .map_err(|e| Failure {
            detail: format!("failed to run networksetup: {e}"),
            needs_admin: false,
        })?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let detail = if stderr.is_empty() { &stdout } else { &stderr };

    if !output.status.success() || stdout.starts_with("** Error") {
        return Err(Failure {
            detail: detail.to_string(),
            needs_admin: needs_admin(detail),
        });
    }
    Ok(stdout)
}

/// 只有这些说法才值得弹授权框；服务名无效等普通失败不弹。
fn needs_admin(detail: &str) -> bool {
    let lowered = detail.to_ascii_lowercase();
    lowered.contains("admin privileges")
        || lowered.contains("administrator privileges")
        || lowered.contains("not authorized")
        || lowered.contains("must be root")
        || lowered.contains("operation not permitted")
}

/// 连接失败归因用：授权框被取消或等待超时，返回稳定的 admin 取值。
/// 只认完整错误串（由本文件生成），不做子串匹配，避免把用户自己的说法算进来。
pub fn admin_outcome(detail: &str) -> Option<&'static str> {
    if detail == CANCELLED_MESSAGE {
        Some("cancelled")
    } else if detail == TIMEOUT_MESSAGE {
        Some("timeout")
    } else {
        None
    }
}

fn run(args: &[&str]) -> WireResult<String> {
    invoke(args).map_err(|failure| {
        explain(args.first().copied().unwrap_or("networksetup"), &failure.detail)
    })
}

fn explain(command: &str, detail: &str) -> String {
    if needs_admin(detail) {
        return format!("networksetup {command} needs administrator rights: {detail}");
    }
    format!("networksetup {command} failed: {detail}")
}

/// 用 osascript 弹管理员授权框，把**同一条** networksetup 命令以管理员身份重跑。
///
/// 每条失败命令单独提权：macOS 会在短时间内缓存这次授权，正常情况下用户只看到
/// 一次密码框；不把多条命令拼成一个巨型 shell 串。
fn elevate(args: &[&str]) -> WireResult<()> {
    let script = admin_script(args)?;
    let mut child = Command::new("/usr/bin/osascript")
        .args(["-e", script.as_str()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("打开管理员授权窗口失败：{e}"))?;

    // 单独线程读 stderr：不能等进程退出后再读，否则管道写满会把 osascript 卡住。
    let stderr = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = pipe.read_to_string(&mut text);
            text
        })
    });

    let deadline = Instant::now() + ELEVATION_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待管理员授权失败：{error}"));
            }
        }
        if Instant::now() >= deadline {
            // 超时按取消处理：用户可能走开了，退出流程不能被无限挂住。
            let _ = child.kill();
            let _ = child.wait();
            return Err(TIMEOUT_MESSAGE.to_string());
        }
        std::thread::sleep(Duration::from_millis(100));
    };

    let detail = stderr
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    Err(elevation_failure(&detail))
}

/// osascript 的 stderr 里 `-128` / `User canceled` 是用户点了取消。
fn elevation_failure(detail: &str) -> String {
    let lowered = detail.to_ascii_lowercase();
    if lowered.contains("user canceled")
        || lowered.contains("user cancelled")
        || lowered.contains("(-128)")
    {
        return CANCELLED_MESSAGE.to_string();
    }
    let detail = detail.trim();
    if detail.is_empty() {
        return "管理员授权后执行 networksetup 失败".to_string();
    }
    format!("管理员授权后执行 networksetup 失败：{detail}")
}

/// 构造 AppleScript：`do shell script "<networksetup ...>" with administrator privileges`。
///
/// 服务名同时过 shell 单引号与 AppleScript 字符串转义；含控制字符的调用直接拒绝
/// （`apply` / `restore` 已在前面跳过这类服务名，这里是第二道闸）。
fn admin_script(args: &[&str]) -> WireResult<String> {
    let mut command = String::from("/usr/sbin/networksetup");
    for arg in args {
        if arg.chars().any(char::is_control) {
            return Err("网络服务名含控制字符，无法提权执行".to_string());
        }
        command.push(' ');
        command.push_str(&shell_quote(arg));
    }
    Ok(format!(
        "do shell script \"{}\" with administrator privileges with prompt \"{}\"",
        apple_script_escape(&command),
        apple_script_escape(ADMIN_PROMPT)
    ))
}

/// shell 单引号转义：`'` 变成 `'\''`，其余原样。
fn shell_quote(arg: &str) -> String {
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('\'');
    for ch in arg.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

/// AppleScript 字符串转义：反斜杠与双引号前加反斜杠。
fn apple_script_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\\' || ch == '"' {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(enabled: bool, server: &str, port: u16) -> Setting {
        Setting {
            enabled,
            server: server.to_string(),
            port,
        }
    }

    #[test]
    fn a_disabled_backup_restores_its_endpoint_and_stays_off() {
        assert_eq!(
            plan_restore(&setting(false, "127.0.0.1", 2080)),
            RestorePlan {
                endpoint: Some(("127.0.0.1".into(), 2080)),
                enable: false,
                clear: false,
                incomplete: false,
            }
        );
    }

    #[test]
    fn an_enabled_backup_restores_its_endpoint_and_stays_on() {
        assert_eq!(
            plan_restore(&setting(true, "10.0.0.2", 8080)),
            RestorePlan {
                endpoint: Some(("10.0.0.2".into(), 8080)),
                enable: true,
                clear: false,
                incomplete: false,
            }
        );
    }

    #[test]
    fn an_enabled_backup_without_an_endpoint_is_kept_on_and_flagged() {
        assert_eq!(
            plan_restore(&setting(true, "", 0)),
            RestorePlan {
                endpoint: None,
                enable: true,
                clear: false,
                incomplete: true,
            }
        );
    }

    #[test]
    fn an_unconfigured_backup_clears_the_endpoint() {
        assert_eq!(
            plan_restore(&setting(false, "", 0)),
            RestorePlan {
                endpoint: None,
                enable: false,
                clear: true,
                incomplete: false,
            }
        );
    }

    #[test]
    fn parses_a_proxy_block() {
        let text = "Enabled: Yes\nServer: 127.0.0.1\nPort: 2080\nAuthenticated Proxy Enabled: 0";
        let mut parsed = Setting {
            enabled: false,
            server: String::new(),
            port: 0,
        };
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("Enabled:") {
                parsed.enabled = value.trim().eq_ignore_ascii_case("yes");
            } else if let Some(value) = line.strip_prefix("Server:") {
                parsed.server = value.trim().into();
            } else if let Some(value) = line.strip_prefix("Port:") {
                parsed.port = value.trim().parse().unwrap_or(0);
            }
        }
        assert_eq!(
            parsed,
            Setting {
                enabled: true,
                server: "127.0.0.1".into(),
                port: 2080
            }
        );
    }

    #[test]
    fn the_original_endpoint_follows_the_backup_order() {
        let payload = serde_json::to_value(MacPayload {
            services: vec![
                ServiceState {
                    service: "Wi-Fi".into(),
                    http: setting(false, "", 0),
                    https: setting(false, "", 0),
                    socks: setting(false, "", 0),
                    auto_proxy: None,
                },
                ServiceState {
                    service: "Ethernet".into(),
                    http: setting(false, "", 0),
                    https: setting(true, "10.0.0.2", 8080),
                    socks: setting(false, "", 0),
                    auto_proxy: None,
                },
            ],
        })
        .unwrap();
        assert_eq!(
            original_endpoint(&payload).as_deref(),
            Some("10.0.0.2:8080")
        );
    }

    #[test]
    fn an_empty_backup_has_no_original_endpoint() {
        let payload = serde_json::to_value(MacPayload::default()).unwrap();
        assert_eq!(original_endpoint(&payload), None);
        assert_eq!(original_endpoint(&serde_json::json!({ "bogus": 1 })), None);
    }

    // ---- 管理员授权 ----

    #[test]
    fn only_permission_failures_are_treated_as_admin_required() {
        for detail in [
            "** Error: Command requires admin privileges.",
            "** Error: This command requires administrator privileges.",
            "Error: You are not authorized to perform this operation",
            "You must be root to run this command",
            "Operation not permitted",
        ] {
            assert!(needs_admin(detail), "{detail}");
        }
        for detail in ["** Error: Invalid service name", "Unable to find service", ""] {
            assert!(!needs_admin(detail), "{detail}");
        }
    }

    #[test]
    fn only_our_own_cancel_and_timeout_messages_report_an_admin_outcome() {
        assert_eq!(admin_outcome(CANCELLED_MESSAGE), Some("cancelled"));
        assert_eq!(admin_outcome(TIMEOUT_MESSAGE), Some("timeout"));
        assert_eq!(admin_outcome("networksetup 执行失败"), None);
        assert_eq!(admin_outcome("没有获得管理员授权的其他说法"), None);
    }

    #[test]
    fn shell_quoting_wraps_every_argument() {
        assert_eq!(shell_quote("Wi-Fi Home"), "'Wi-Fi Home'");
        assert_eq!(shell_quote("Bob's Wi-Fi"), r"'Bob'\''s Wi-Fi'");
        assert_eq!(shell_quote("Wi-Fi \"Guest\""), r#"'Wi-Fi "Guest"'"#);
    }

    #[test]
    fn apple_script_strings_escape_backslashes_and_quotes() {
        assert_eq!(apple_script_escape(r#"a "b" c"#), r#"a \"b\" c"#);
        assert_eq!(apple_script_escape(r"C:\Users\a"), r"C:\\Users\\a");
    }

    #[test]
    fn elevated_commands_are_built_as_a_single_shell_command() {
        let script = admin_script(&["-setwebproxy", "Wi-Fi (5G)", "127.0.0.1", "17890"]).unwrap();
        assert!(
            script.starts_with(
                "do shell script \"/usr/sbin/networksetup '-setwebproxy' 'Wi-Fi (5G)' '127.0.0.1' '17890'\" with administrator privileges with prompt \""
            ),
            "{script}"
        );
        assert!(script.contains(ADMIN_PROMPT));

        // 控制字符无法安全转义：直接拒绝。
        assert!(admin_script(&["-setwebproxy", "Wi\u{7}Fi", "127.0.0.1", "1"]).is_err());
    }

    #[test]
    fn control_characters_in_service_names_are_skipped() {
        assert!(writable_service_name("Wi-Fi"));
        assert!(!writable_service_name("Wi\nFi"));
        assert!(!writable_service_name("Wi\u{7}Fi"));
    }

    #[test]
    fn an_endpoint_written_before_the_state_failure_is_counted_as_written() {
        // 「原服务关闭但配了地址」：地址写成功、开关失败。
        // 这一组失败，但已经改过系统，必须报 written ≥ 1，调用方才会保留备份。
        let mut calls = 0;
        let mut write = |args: &[&str]| {
            calls += 1;
            if args.first() == Some(&"-setwebproxy") {
                Ok(())
            } else {
                Err("state denied".to_string())
            }
        };
        let mut verify = |_: &str, _: Kind, _: &str, _: u16, _: bool| Ok(());

        let (written, result) =
            write_steps(&mut write, &mut verify, "Wi-Fi", Kind::Http, "127.0.0.1", 2080);

        assert_eq!(written, 1, "地址写成功、开关失败必须计 1 条");
        assert!(result.is_err());
        assert_eq!(calls, 2, "应当先试地址、再试开关");
    }

    #[test]
    fn a_failed_readback_does_not_undo_the_written_count() {
        let mut write = |_: &[&str]| Ok(());
        let mut verify = |_: &str, _: Kind, _: &str, _: u16, _: bool| {
            Err("回读不一致".to_string())
        };

        let (written, result) =
            write_steps(&mut write, &mut verify, "Wi-Fi", Kind::Https, "127.0.0.1", 2080);

        assert_eq!(written, 2, "地址与开关都写成功了，回读失败不回退计数");
        assert!(result.is_err());
    }

    #[test]
    fn user_cancel_has_its_own_message_and_is_not_retried() {
        assert_eq!(
            elevation_failure("execution error: User canceled. (-128)"),
            CANCELLED_MESSAGE
        );
        assert_eq!(elevation_failure("User Cancelled"), CANCELLED_MESSAGE);
        assert!(CANCELLED_MESSAGE.contains("没有获得管理员授权"));
        assert!(TIMEOUT_MESSAGE.contains("超时"));
        assert!(elevation_failure("shell exit 1").contains("管理员授权后执行 networksetup 失败"));
    }

    // ---- 写后回读：自动代理（PAC） ----

    /// `-setautoproxystate` 不在 man 里：rc=0 不代表真的关掉了。关完必须回读，
    /// 否则界面显示已连接、流量却被 PAC 抢走。
    #[test]
    fn a_pac_that_stays_enabled_after_closing_fails_apply() {
        let services = vec!["Wi-Fi".to_string()];
        let mut write = |_: &[&str]| -> WireResult<()> { Ok(()) };
        let mut verify_manual =
            |_: &str, _: Kind, _: &str, _: u16, _: bool| -> WireResult<()> { Ok(()) };
        let mut set_pac = |_: &str, _: bool| -> WireResult<()> { Ok(()) };
        let mut read_pac = |_: &str| -> WireResult<AutoProxy> {
            Ok(AutoProxy {
                enabled: true,
                url: String::new(),
            })
        };

        let outcome = apply_steps(
            &services,
            17890,
            &mut write,
            &mut verify_manual,
            &mut set_pac,
            &mut read_pac,
        );

        assert_eq!(outcome.written, 6, "三个代理类型各两条写命令");
        assert!(outcome.result.is_err(), "PAC 没关掉不能当成功");
        assert!(outcome.result.unwrap_err().contains("自动代理回读不一致"));
    }

    #[test]
    fn a_pac_that_reports_off_lets_apply_succeed() {
        let services = vec!["Wi-Fi".to_string()];
        let mut write = |_: &[&str]| -> WireResult<()> { Ok(()) };
        let mut verify_manual =
            |_: &str, _: Kind, _: &str, _: u16, _: bool| -> WireResult<()> { Ok(()) };
        let mut set_pac = |_: &str, _: bool| -> WireResult<()> { Ok(()) };
        let mut read_pac = |_: &str| -> WireResult<AutoProxy> {
            Ok(AutoProxy {
                enabled: false,
                url: String::new(),
            })
        };

        let outcome = apply_steps(
            &services,
            17890,
            &mut write,
            &mut verify_manual,
            &mut set_pac,
            &mut read_pac,
        );

        assert_eq!(outcome.written, 6);
        assert!(outcome.result.is_ok());
    }

    #[test]
    fn a_pac_that_was_not_closed_on_a_later_service_keeps_the_partial_count() {
        let services = vec!["Wi-Fi".to_string(), "Ethernet".to_string()];
        let mut write = |_: &[&str]| -> WireResult<()> { Ok(()) };
        let mut verify_manual =
            |_: &str, _: Kind, _: &str, _: u16, _: bool| -> WireResult<()> { Ok(()) };
        let mut set_pac = |_: &str, _: bool| -> WireResult<()> { Ok(()) };
        let mut read_pac = |service: &str| -> WireResult<AutoProxy> {
            Ok(AutoProxy {
                enabled: service == "Ethernet",
                url: String::new(),
            })
        };

        let outcome = apply_steps(
            &services,
            17890,
            &mut write,
            &mut verify_manual,
            &mut set_pac,
            &mut read_pac,
        );

        // 第一台 6 条写命令 + 第二台 6 条写命令，PAC 在第二台失败。
        assert_eq!(outcome.written, 12, "必须带回已写条数，交给还原");
        assert!(outcome.result.is_err());
    }

    #[test]
    fn a_pac_readback_error_is_a_failure_not_a_success() {
        let services = vec!["Wi-Fi".to_string()];
        let mut write = |_: &[&str]| -> WireResult<()> { Ok(()) };
        let mut verify_manual =
            |_: &str, _: Kind, _: &str, _: u16, _: bool| -> WireResult<()> { Ok(()) };
        let mut set_pac = |_: &str, _: bool| -> WireResult<()> { Ok(()) };
        let mut read_pac = |_: &str| -> WireResult<AutoProxy> {
            Err("读自动代理失败".to_string())
        };

        let outcome = apply_steps(
            &services,
            17890,
            &mut write,
            &mut verify_manual,
            &mut set_pac,
            &mut read_pac,
        );

        assert_eq!(outcome.written, 6);
        assert_eq!(outcome.result.unwrap_err(), "读自动代理失败");
    }

    /// 还原侧同样走回读：开关必须一致；写回 URL 时 URL 也要一致。
    #[test]
    fn auto_proxy_readback_checks_enabled_and_url() {
        let on = AutoProxy {
            enabled: true,
            url: "http://corp.example/proxy.pac".into(),
        };
        assert!(check_auto_proxy("Wi-Fi", true, Some("http://corp.example/proxy.pac"), &on).is_ok());
        assert!(check_auto_proxy("Wi-Fi", false, None, &on).is_err());
        assert!(check_auto_proxy("Wi-Fi", true, Some("http://other"), &on).is_err());

        let off = AutoProxy {
            enabled: false,
            url: String::new(),
        };
        assert!(check_auto_proxy("Wi-Fi", false, None, &off).is_ok());
        // 关着时我们没动 URL，不比较它。
        let off_with_url = AutoProxy {
            enabled: false,
            url: "http://corp.example/proxy.pac".into(),
        };
        assert!(check_auto_proxy("Wi-Fi", false, None, &off_with_url).is_ok());
    }

    // ---- 自动代理（PAC） ----

    #[test]
    fn parses_the_real_getautoproxyurl_shapes() {
        // 本机实测的两种输出：没配过是字面量 `(null)`；配过但关着时 URL 还在。
        assert_eq!(
            parse_auto_proxy("URL: (null)\nEnabled: No"),
            AutoProxy {
                enabled: false,
                url: String::new()
            }
        );
        assert_eq!(
            parse_auto_proxy("URL: http://127.0.0.1:33331/commands/pac\nEnabled: No"),
            AutoProxy {
                enabled: false,
                url: "http://127.0.0.1:33331/commands/pac".into()
            }
        );
        assert_eq!(
            parse_auto_proxy("URL: http://corp.example/proxy.pac\nEnabled: Yes"),
            AutoProxy {
                enabled: true,
                url: "http://corp.example/proxy.pac".into()
            }
        );
    }

    /// 开着且有 URL：按 URL 写回去（man 说这一步顺带启用），不用碰开关。
    #[test]
    fn an_enabled_pac_is_restored_by_writing_its_url() {
        let captured = AutoProxy {
            enabled: true,
            url: "http://corp.example/proxy.pac".into(),
        };
        assert_eq!(
            plan_restore_auto_proxy(Some(&captured)),
            AutoProxyPlan {
                url: Some("http://corp.example/proxy.pac".into()),
                enable: Some(true),
                incomplete: false,
            }
        );
    }

    /// 关着（但 URL 还在系统里）：只确保开关是关的，不去动用户那个 URL。
    #[test]
    fn a_disabled_pac_is_only_switched_off() {
        let captured = AutoProxy {
            enabled: false,
            url: "http://127.0.0.1:33331/commands/pac".into(),
        };
        assert_eq!(
            plan_restore_auto_proxy(Some(&captured)),
            AutoProxyPlan {
                url: None,
                enable: Some(false),
                incomplete: false,
            }
        );
    }

    /// 备份说开着却没有 URL：不伪造地址，只按原状态打开开关并告警。
    #[test]
    fn an_enabled_pac_without_a_url_is_incomplete() {
        let captured = AutoProxy {
            enabled: true,
            url: String::new(),
        };
        assert_eq!(
            plan_restore_auto_proxy(Some(&captured)),
            AutoProxyPlan {
                url: None,
                enable: Some(true),
                incomplete: true,
            }
        );
    }

    /// 老备份里没有这一项：解析成 None，还原时什么都不动。
    #[test]
    fn an_old_backup_leaves_the_auto_proxy_alone() {
        assert_eq!(
            plan_restore_auto_proxy(None),
            AutoProxyPlan {
                url: None,
                enable: None,
                incomplete: false,
            }
        );
        let old = serde_json::json!({
            "services": [{
                "service": "Wi-Fi",
                "http": {"enabled": false, "server": "", "port": 0},
                "https": {"enabled": false, "server": "", "port": 0},
                "socks": {"enabled": false, "server": "", "port": 0}
            }]
        });
        let payload: MacPayload = serde_json::from_value(old).unwrap();
        assert_eq!(payload.services[0].auto_proxy, None);
    }

    fn stale_range() -> std::ops::RangeInclusive<u16> {
        17890..=17899
    }

    #[test]
    fn clearing_stale_endpoints_writes_both_steps_and_verifies() {
        let mut writes: Vec<Vec<String>> = Vec::new();
        let mut verified = 0;
        let cleared = clear_stale_steps(
            &["Wi-Fi".to_string()],
            stale_range(),
            &mut |args| {
                writes.push(args.iter().map(|arg| arg.to_string()).collect());
                Ok(())
            },
            // 三个 kind 是三份独立的系统设置：只有 HTTP 指向我们的残留。
            &mut |_service, kind| match kind {
                Kind::Http => Ok(setting(true, "127.0.0.1", 17890)),
                Kind::Https | Kind::Socks => Ok(setting(false, "", 0)),
            },
            &mut |_service, kind| {
                assert!(matches!(kind, Kind::Http), "只清命中的那一条");
                verified += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(cleared, 1);
        assert_eq!(verified, 1, "清完必须回读确认，不能只看退出码");
        assert_eq!(writes[0], ["-setwebproxy", "Wi-Fi", "", "0"]);
        assert_eq!(writes[1], ["-setwebproxystate", "Wi-Fi", "off"]);
    }

    #[test]
    fn every_stale_kind_of_a_service_is_cleared() {
        let mut verified = 0;
        let cleared = clear_stale_steps(
            &["Wi-Fi".to_string()],
            stale_range(),
            &mut |_args| Ok(()),
            &mut |_service, kind| {
                let port = match kind {
                    Kind::Http => 17890,
                    Kind::Https => 17891,
                    Kind::Socks => 17892,
                };
                Ok(setting(true, "127.0.0.1", port))
            },
            &mut |_service, _kind| {
                verified += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(cleared, 3, "每个 kind 都是独立设置，命中几条清几条");
        assert_eq!(verified, 3);
    }

    #[test]
    fn a_clear_that_does_not_take_effect_is_an_error() {
        let error = clear_stale_steps(
            &["Wi-Fi".to_string()],
            stale_range(),
            &mut |_args| Ok(()),
            &mut |_service, _kind| Ok(setting(true, "127.0.0.1", 17891)),
            &mut |_service, _kind| Err("回读仍指向本机端口".into()),
        )
        .unwrap_err();
        assert!(error.contains("回读"));
    }

    #[test]
    fn clearing_leaves_other_endpoints_alone() {
        let mut writes = 0;
        let untouched = [
            setting(true, "127.0.0.1", 7890),
            setting(true, "10.0.0.2", 17890),
            setting(false, "127.0.0.1", 17890),
        ];
        let cleared = clear_stale_steps(
            &["Wi-Fi".to_string()],
            stale_range(),
            &mut |_args| {
                writes += 1;
                Ok(())
            },
            &mut |_service, kind| {
                let index = match kind {
                    Kind::Http => 0,
                    Kind::Https => 1,
                    Kind::Socks => 2,
                };
                Ok(untouched[index].clone())
            },
            &mut |_service, _kind| unreachable!("没有我们的端点就不该回读"),
        )
        .unwrap();
        assert_eq!(cleared, 0);
        assert_eq!(writes, 0, "主客户端端口段、用户自己的代理、已关闭的都不要动");
    }

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    fn payload_with_one_service() -> serde_json::Value {
        serde_json::json!({
            "services": [{
                "service": "Wi-Fi",
                "http": {"enabled": true, "server": "10.0.0.2", "port": 8080},
                "https": {"enabled": false, "server": "", "port": 0},
                "socks": {"enabled": false, "server": "127.0.0.1", "port": 2080},
                "auto_proxy": {"enabled": true, "url": "http://pac.local/proxy.pac"}
            }]
        })
    }

    #[test]
    fn a_batch_covers_every_service_and_protocol_address_before_state() {
        let batch = apply_commands(&["Wi-Fi".to_string(), "USB LAN".to_string()], 17890);
        assert_eq!(batch.commands.len(), 12, "两个服务 × 三种代理 × 地址+开关");
        assert_eq!(
            batch.commands[0].argv,
            argv(&["-setwebproxy", "Wi-Fi", "127.0.0.1", "17890"])
        );
        assert_eq!(
            batch.commands[1].argv,
            argv(&["-setwebproxystate", "Wi-Fi", "on"])
        );
        assert_eq!(batch.commands[5].kind, Kind::Socks);
        assert_eq!(
            batch.commands[6].argv,
            argv(&["-setwebproxy", "USB LAN", "127.0.0.1", "17890"])
        );
    }

    #[test]
    fn restore_replays_the_backup_and_leaves_pac_to_its_own_step() {
        let batch = restore_commands(&payload_with_one_service()).unwrap();
        assert_eq!(batch.commands.len(), 6);
        assert_eq!(
            batch.commands[0].argv,
            argv(&["-setwebproxy", "Wi-Fi", "10.0.0.2", "8080"])
        );
        assert_eq!(
            batch.commands[1].argv,
            argv(&["-setwebproxystate", "Wi-Fi", "on"])
        );
        // 备份里没地址也没开：清空地址，开关保持关。
        assert_eq!(
            batch.commands[2].argv,
            argv(&["-setsecurewebproxy", "Wi-Fi", "", "0"])
        );
        assert_eq!(
            batch.commands[3].argv,
            argv(&["-setsecurewebproxystate", "Wi-Fi", "off"])
        );
        // 备份关了但配了地址：写回地址、开关仍旧关。
        assert_eq!(
            batch.commands[4].argv,
            argv(&["-setsocksfirewallproxy", "Wi-Fi", "127.0.0.1", "2080"])
        );
        assert_eq!(
            batch.commands[5].argv,
            argv(&["-setsocksfirewallproxystate", "Wi-Fi", "off"])
        );
        // PAC 两条动词不在 helper 白名单里，不能混进这批（整批会被拒绝）。
        assert!(
            batch
                .commands
                .iter()
                .all(|command| !command.argv[0].contains("autoproxy")),
            "PAC 不能进 helper 批量层"
        );
    }

    #[test]
    fn a_batch_stops_at_the_first_failure_and_reads_back_only_what_was_written() {
        let batch = apply_commands(&["Wi-Fi".to_string(), "Ethernet".to_string()], 17890);
        let mut verified = Vec::new();
        let (written, result) = run_batch(
            batch,
            &mut |_commands| BatchReply {
                ok: false,
                written: 3,
                error: Some("第 4 条被拒绝".into()),
            },
            &mut |command| {
                verified.push(command.argv[0].clone());
                Ok(())
            },
        );
        assert_eq!(written, 3);
        assert_eq!(result.unwrap_err(), "第 4 条被拒绝");
        assert_eq!(verified.len(), 3, "只回读 helper 实际执行过的部分");
    }

    #[test]
    fn a_reply_that_stops_early_is_a_failure_even_when_it_reports_ok() {
        let batch = apply_commands(&["Wi-Fi".to_string()], 17890);
        let (written, result) = run_batch(
            batch,
            &mut |_commands| BatchReply {
                ok: true,
                written: 2,
                error: None,
            },
            &mut |_command| Ok(()),
        );
        assert_eq!(written, 2);
        assert!(result.unwrap_err().contains("提前结束"));
    }

    #[test]
    fn a_readback_mismatch_fails_a_command_that_reported_success() {
        let batch = apply_commands(&["Wi-Fi".to_string()], 17890);
        let mut readbacks = 0;
        let (_written, result) = run_batch(
            batch,
            &mut |commands| BatchReply {
                ok: true,
                written: commands.len(),
                error: None,
            },
            &mut |_command| {
                readbacks += 1;
                Err("回读不一致".to_string())
            },
        );
        assert_eq!(readbacks, 6);
        assert_eq!(result.unwrap_err(), "回读不一致");
    }

    #[test]
    fn pac_is_disarmed_only_where_it_is_currently_on() {
        let pac = std::cell::RefCell::new([
            AutoProxy {
                enabled: true,
                url: "http://pac.local/proxy.pac".into(),
            },
            AutoProxy {
                enabled: false,
                url: String::new(),
            },
        ]);
        let mut writes = Vec::new();
        let mut read = |service: &str| {
            let index = usize::from(service != "Wi-Fi");
            Ok(pac.borrow()[index].clone())
        };
        let mut write = |args: &[&str]| {
            writes.push(argv(args));
            if args.len() == 3 && args[1] == "Wi-Fi" {
                pac.borrow_mut()[0].enabled = false;
            }
            Ok(())
        };
        disarm_auto_proxy_with(
            &["Wi-Fi".to_string(), "Ethernet".to_string()],
            &mut read,
            &mut write,
        )
        .unwrap();
        assert_eq!(writes, vec![argv(&["-setautoproxystate", "Wi-Fi", "off"])]);
    }

    #[test]
    fn a_pac_read_failure_stops_before_writing() {
        let mut read = |_service: &str| Err("读自动代理失败".to_string());
        let mut write = |_args: &[&str]| unreachable!("读不出来就不能写");
        assert_eq!(
            disarm_auto_proxy_with(&["Wi-Fi".to_string()], &mut read, &mut write).unwrap_err(),
            "读自动代理失败"
        );
    }

    #[test]
    fn restoring_pac_skips_services_already_in_the_target_state() {
        let payload = serde_json::json!({
            "services": [{
                "service": "Wi-Fi",
                "http": {"enabled": true, "server": "127.0.0.1", "port": 17890},
                "https": {"enabled": true, "server": "127.0.0.1", "port": 17890},
                "socks": {"enabled": true, "server": "127.0.0.1", "port": 17890},
                "auto_proxy": {"enabled": false, "url": ""}
            }]
        });
        let mut writes = Vec::new();
        let mut read = |_service: &str| {
            Ok(AutoProxy {
                enabled: false,
                url: String::new(),
            })
        };
        let mut write = |args: &[&str]| {
            writes.push(argv(args));
            Ok(())
        };
        restore_auto_proxy_all(&payload, &mut read, &mut write).unwrap();
        assert!(
            writes.is_empty(),
            "备份里 PAC 本来就没开：断开不该为它再写一次系统，更不能为此弹授权框"
        );
    }
}
