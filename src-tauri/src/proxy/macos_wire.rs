//! macOS 系统代理的读写原语：`networksetup` 调用与备份载荷。
//!
//! App（`proxy/macos.rs`）与看门狗二进制（`bin/veyl-proxy-guard`）共用这一份。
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
    /// App：弹 macOS 管理员授权框，拿到授权后以管理员身份重跑同一条命令。
    Ask,
    /// 看门狗：无 GUI 的后台进程，绝不能弹窗；失败只留日志。
    Never,
}

/// osascript 的授权框标题固定是 `osascript`（平台限制，无法改成 Veyl）。
const ADMIN_PROMPT: &str = "Veyl 需要管理员权限修改网络设置";
/// 等用户在授权框里输入密码的上限。超时按取消处理，退出流程不能无限挂住。
const ELEVATION_TIMEOUT: Duration = Duration::from_secs(120);
/// 提示用户取消（osascript 以 AppleScript 的 -128 结束）时的固定说法。
const CANCELLED_MESSAGE: &str = "没有获得管理员授权，网络设置没有修改";
const TIMEOUT_MESSAGE: &str = "等待管理员授权超时，网络设置没有修改";
/// `Prompt::Never` 被拒时错误里必带这一句。启动恢复据此判断「值得等窗口起来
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
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MacPayload {
    pub services: Vec<ServiceState>,
}

#[derive(Clone, Copy)]
enum Kind {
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
            service,
        });
    }
    serde_json::to_value(MacPayload { services })
        .map_err(|e| format!("serialize macOS proxy backup: {e}"))
}

/// 一次 `apply` 的结果：即使最终失败，也带回已经成功写进去的服务项数。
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
    let mut written = 0;
    for service in services {
        if !writable_service_name(&service) {
            continue;
        }
        for kind in KINDS {
            // 计数粒度是「每条成功的写命令」：地址写成功但开关失败时也算写过，
            // 否则「关闭但配了地址」的服务会被当成一条没写，备份被错误作废。
            let (count, result) = write(&service, kind, "127.0.0.1", port, prompt);
            written += count;
            if let Err(error) = result {
                return ApplyOutcome {
                    written,
                    result: Err(error),
                };
            }
        }
    }
    ApplyOutcome {
        written,
        result: Ok(()),
    }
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

fn write(
    service: &str,
    kind: Kind,
    server: &str,
    port: u16,
    prompt: Prompt,
) -> (usize, WireResult<()>) {
    let mut run = |args: &[&str]| run_write(args, prompt);
    let mut check = |service: &str, kind: Kind, server: &str, port: u16, enabled: bool| {
        // 只信 exit code 不够：提权写完后用不带提权的读接口回读一次。
        verify(service, kind, server, port, enabled)
    };
    write_steps(&mut run, &mut check, service, kind, server, port)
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

/// 连接失败归因用：授权框被取消或等待超时，返回稳定的 `details.admin` 取值。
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
                },
                ServiceState {
                    service: "Ethernet".into(),
                    http: setting(false, "", 0),
                    https: setting(true, "10.0.0.2", 8080),
                    socks: setting(false, "", 0),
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
        let script = admin_script(&["-setwebproxy", "Wi-Fi (5G)", "127.0.0.1", "7890"]).unwrap();
        assert!(
            script.starts_with(
                "do shell script \"/usr/sbin/networksetup '-setwebproxy' 'Wi-Fi (5G)' '127.0.0.1' '7890'\" with administrator privileges with prompt \""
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
}
