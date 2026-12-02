//! macOS 系统代理的读写原语：`networksetup` 调用与备份载荷。
//!
//! App（`proxy/macos.rs`）与看门狗二进制（`bin/veyl-proxy-guard`）共用这一份。
//! 看门狗刻意不链 `veyl_lib`（避免把 Tauri 拉进几 MB 的常驻进程），所以本文件
//! 必须自包含：只用 `std` / `serde` / `log`，错误一律是给人看的字符串。

use std::process::Command;

use serde::{Deserialize, Serialize};

/// 与 `RuntimeError::Proxy` 等价的文本错误；调用方决定包成哪种错误类型。
pub type WireResult<T> = Result<T, String>;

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
            auto_proxy: Some(read_auto_proxy(&service)?),
            service,
        });
    }
    serde_json::to_value(MacPayload { services })
        .map_err(|e| format!("serialize macOS proxy backup: {e}"))
}

pub fn apply(port: u16) -> WireResult<()> {
    for service in list_services()? {
        for kind in KINDS {
            write(&service, kind, "127.0.0.1", port)?;
        }
        // PAC 压过手动代理：留着它，上面写进去的端点等于没写（界面显示已连接、
        // 流量却没走我们）。放在手动代理之后，这样中途失败也还有路可走。
        set_auto_proxy_state(&service, false)?;
    }
    Ok(())
}

/// 只清掉指向本机代理端口段（veyl-cli 的 17890–17899）的那些设置，返回清掉的条数。
///
/// 别的服务一律原样不动：用户的公司代理、别的客户端写进去的值，不能因为清理
/// 我们自己的残留而被抹掉。没有租约时才用得上（有租约必须走 `restore`）。
pub fn clear_stale_endpoints(range: std::ops::RangeInclusive<u16>) -> WireResult<usize> {
    let mut cleared = 0;
    for service in list_services()? {
        for kind in KINDS {
            let setting = read(&service, kind)?;
            let ours = setting.enabled
                && (setting.server == "127.0.0.1" || setting.server == "localhost")
                && range.contains(&setting.port);
            if ours {
                set_endpoint(&service, kind, "", 0)?;
                set_state(&service, kind, false)?;
                cleared += 1;
            }
        }
    }
    Ok(cleared)
}

pub fn restore(payload: &serde_json::Value) -> WireResult<()> {
    let payload: MacPayload = serde_json::from_value(payload.clone())
        .map_err(|e| format!("parse macOS proxy backup: {e}"))?;
    for state in payload.services {
        restore_one(&state.service, Kind::Http, &state.http)?;
        restore_one(&state.service, Kind::Https, &state.https)?;
        restore_one(&state.service, Kind::Socks, &state.socks)?;
        restore_auto_proxy(&state.service, state.auto_proxy.as_ref())?;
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

fn read_auto_proxy(service: &str) -> WireResult<AutoProxy> {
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

/// 只写 server/port，不动开关。
fn set_endpoint(service: &str, kind: Kind, server: &str, port: u16) -> WireResult<()> {
    run(&[kind.set_arg(), service, server, &port.to_string()])?;
    Ok(())
}

fn set_state(service: &str, kind: Kind, on: bool) -> WireResult<()> {
    run(&[kind.state_arg(), service, if on { "on" } else { "off" }])?;
    Ok(())
}

/// 写自动代理的 URL。man 里写明这一步会顺带把它打开。
fn set_auto_proxy_url(service: &str, url: &str) -> WireResult<()> {
    run(&["-setautoproxyurl", service, url])?;
    Ok(())
}

/// 自动代理的开关。`-setautoproxystate` 没写进本机 man，但 `networksetup` 认它：
/// 用不存在的服务名探过（报「参数不合法」而不是用法），本机三个服务上对已经关着的
/// 状态调用也都是 rc=0、无输出、URL 原样保留。关掉 PAC 只有这一条路，所以失败
/// 要如实报出来，不能咽下去。
fn set_auto_proxy_state(service: &str, on: bool) -> WireResult<()> {
    run(&["-setautoproxystate", service, if on { "on" } else { "off" }])?;
    Ok(())
}

fn write(service: &str, kind: Kind, server: &str, port: u16) -> WireResult<()> {
    set_endpoint(service, kind, server, port)?;
    set_state(service, kind, true)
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

fn restore_auto_proxy(service: &str, captured: Option<&AutoProxy>) -> WireResult<()> {
    let plan = plan_restore_auto_proxy(captured);
    if let Some(url) = &plan.url {
        return set_auto_proxy_url(service, url);
    }
    match plan.enable {
        Some(on) => {
            if plan.incomplete {
                log::warn!(
                    "{service} 的自动代理备份不完整（Enabled: Yes 但没有 URL），只按原状态打开开关"
                );
            }
            set_auto_proxy_state(service, on)
        }
        None => Ok(()),
    }
}

fn restore_one(service: &str, kind: Kind, setting: &Setting) -> WireResult<()> {
    let plan = plan_restore(setting);

    if let Some((server, port)) = &plan.endpoint {
        set_endpoint(service, kind, server, *port)?;
    } else {
        // 备份里没有地址：清空，不要把我们写进去的端口留在用户机器上
        //（否则断开后代理还指着一个已关闭的端口，整机会断网）。
        set_endpoint(service, kind, "", 0)?;
        if plan.incomplete {
            log::warn!(
                "{service} 的 {} 备份状态不完整（Enabled: Yes 但无地址），已按原状态保持开启；该服务的代理仍处于「开启但无地址」状态，如不需要请在系统设置中关闭",
                kind.label()
            );
        }
    }

    // 必须在写地址之后：`-setwebproxy` 会顺带把开关打开。
    set_state(service, kind, plan.enable)
}

fn run(args: &[&str]) -> WireResult<String> {
    let output = Command::new("/usr/sbin/networksetup")
        .args(args)
        .output()
        .or_else(|_| Command::new("networksetup").args(args).output())
        .map_err(|e| format!("failed to run networksetup: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let detail = if stderr.is_empty() { &stdout } else { &stderr };

    if !output.status.success() || stdout.starts_with("** Error") {
        return Err(explain(args.first().copied().unwrap_or("networksetup"), detail));
    }
    Ok(stdout)
}

fn explain(command: &str, detail: &str) -> String {
    let lowered = detail.to_ascii_lowercase();
    if lowered.contains("not authorized")
        || lowered.contains("must be root")
        || lowered.contains("operation not permitted")
    {
        return format!("networksetup {command} needs administrator rights: {detail}");
    }
    format!("networksetup {command} failed: {detail}")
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
}
