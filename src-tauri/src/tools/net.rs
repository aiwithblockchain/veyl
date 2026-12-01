//! 系统网络只读 / 受限修复与默认配置包工具（1.1.0）。
//!
//! 不提供通用 shell：所有系统操作都收敛在固定动作里。

use std::sync::Arc;

use async_trait::async_trait;
use claurst_tools::{PermissionLevel, Tool, ToolContext, ToolResult};
use serde_json::{json, Value};

use super::display::{remaining_days_text, Changed, Fact, FactKey};
use super::envelope::{self, AivpnError, ToolOutcome};
use super::services::{ServiceError, VpnToolServices};

fn tool_error(error: anyhow::Error) -> AivpnError {
    let text = error.to_string();
    match text.split_once(": ") {
        Some((code, message))
            if !code.is_empty()
                && code
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c == '_') =>
        {
            AivpnError::new(code, message)
        }
        _ => AivpnError::new("INTERNAL", text),
    }
}

/// 只有 community 分支透出 details / retryable（consent_required、CONFLICT）；
/// veyl 与 NetConfigGet / NetRepair 保持 3.48.0 的信封形状。
fn service_error(error: anyhow::Error) -> AivpnError {
    if let Some(service) = error.downcast_ref::<ServiceError>() {
        let mut mapped = AivpnError::new(&service.code, &service.message);
        mapped.retryable = service.retryable;
        if let Some(details) = service.details.clone() {
            mapped = mapped.with_details(details);
        }
        return mapped;
    }
    tool_error(error)
}

/// 默认接口缺失或为空时不推 fact：不填中文兜底，句子由前端按语言组装。
fn default_interface(data: &Value) -> Option<&str> {
    data.get("route")
        .and_then(|route| route.get("default_interface"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
}

fn net_config_facts(services: usize, interface: Option<&str>) -> Vec<Fact> {
    let mut facts = vec![Fact::with_params(
        FactKey::NetServiceCount,
        json!({ "count": services }),
    )];
    if let Some(interface) = interface {
        facts.push(Fact::with_params(
            FactKey::NetDefaultInterface,
            json!({ "name": interface }),
        ));
    }
    facts
}

/// 一个代理项在 content 里的指向；`enabled` 即算「已设代理」，端口缺失时只写地址。
fn proxy_pointer(entry: &Value) -> Option<String> {
    if entry.get("enabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let server = entry
        .get("server")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|server| !server.is_empty());
    // 地址缺失时不能编一个 127.0.0.1：那会被当成真实代理地址。
    let Some(server) = server else {
        return Some("已启用（地址未配置）".to_string());
    };
    Some(match entry.get("port").and_then(Value::as_u64) {
        Some(port) => format!("{server}:{port}"),
        None => server.to_string(),
    })
}

/// 模型只读 content：代理指向、DNS、默认接口与回环监听数都要在这里给全。
fn net_config_summary(data: &Value) -> String {
    let proxies: Vec<&Value> = data
        .get("proxies")
        .and_then(Value::as_array)
        .map(|items| items.iter().collect())
        .unwrap_or_default();
    let mut configured = Vec::new();
    for proxy in &proxies {
        let pointer = ["http", "https", "socks"]
            .iter()
            .find_map(|key| proxy.get(*key).and_then(proxy_pointer));
        if let Some(pointer) = pointer {
            let service = proxy.get("service").and_then(Value::as_str).unwrap_or("-");
            configured.push(format!("{service} {pointer}"));
        }
    }
    let proxy_line = if configured.is_empty() {
        format!("代理：{} 个网络服务，都没有设置代理", proxies.len())
    } else {
        format!(
            "代理：{}/{} 个网络服务已设代理（{}）",
            configured.len(),
            proxies.len(),
            configured.join("、")
        )
    };

    let dns = data.get("dns");
    let resolvable = dns
        .and_then(|dns| dns.get("resolvable"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let probe_domain = dns
        .and_then(|dns| dns.get("probe_domain"))
        .and_then(Value::as_str);
    let server_count = dns
        .and_then(|dns| dns.get("servers"))
        .and_then(Value::as_array)
        .map(|servers| servers.len())
        .unwrap_or(0);
    let mut dns_line = format!("DNS：{}", if resolvable { "可解析" } else { "不可解析" });
    match probe_domain {
        Some(domain) => dns_line.push_str(&format!("（探测 {domain}，{server_count} 个服务器）")),
        None => dns_line.push_str(&format!("（{server_count} 个服务器）")),
    }

    let interface = default_interface(data).unwrap_or("未知");
    let listeners = data
        .get("listeners")
        .and_then(Value::as_array)
        .map(|items| items.len())
        .unwrap_or(0);
    [
        proxy_line,
        dns_line,
        format!("默认接口：{interface}"),
        format!("回环监听端口：{listeners} 个"),
    ]
    .join("\n")
}

pub struct NetConfigGetTool {
    services: Arc<dyn VpnToolServices>,
}

impl NetConfigGetTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for NetConfigGetTool {
    fn name(&self) -> &str {
        "NetConfigGet"
    }

    fn description(&self) -> &str {
        "读取本机网络配置：逐网络服务的系统代理、DNS、默认路由与接口、回环监听端口。\
         只读，不修改任何设置，不返回 MAC / Wi-Fi 名称。\n说检查结果；不出现 DNS 地址列表、路由表、字段名。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::ReadOnly
    }

    fn input_schema(&self) -> Value {
        json!({ "type": "object", "properties": {}, "additionalProperties": false })
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> ToolResult {
        let outcome = match self.services.net_config_get().await {
            Ok(data) => {
                let services = data
                    .get("proxies")
                    .and_then(Value::as_array)
                    .map(|items| items.len())
                    .unwrap_or(0);
                let interface = default_interface(&data);
                let summary = net_config_summary(&data);
                let facts = net_config_facts(services, interface);
                ToolOutcome::ok(summary, data).with_facts(facts)
            }
            Err(error) => {
                let mapped = tool_error(error);
                // 平台不支持不是用户操作错误：正文要给出可替代的诊断路径。
                if mapped.code == "UNSUPPORTED" {
                    let mut summary = mapped.message.clone();
                    if !summary.ends_with('。') {
                        summary.push('。');
                    }
                    summary.push_str("当前平台不支持读取这些信息；可以用 DiagRun 做网络诊断。");
                    let mut outcome = ToolOutcome::fail(mapped);
                    outcome.summary = summary;
                    outcome
                } else {
                    ToolOutcome::fail(mapped)
                }
            }
        };
        envelope::finish(ctx, "NetConfigGet", outcome)
    }
}

pub struct NetRepairTool {
    services: Arc<dyn VpnToolServices>,
}

impl NetRepairTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for NetRepairTool {
    fn name(&self) -> &str {
        "NetRepair"
    }

    fn description(&self) -> &str {
        "有限的网络修复：restore_direct（撤销 Veyl 的代理并停后台组件）、flush_dns（刷新 DNS 缓存）、\
         set_proxy / clear_proxy（只改 Veyl 自己的代理端口）。\
         不要用本工具修改与 Veyl 无关的网络配置。\n说检查结果；不出现 DNS 地址列表、路由表、字段名。失败必须说明是否已恢复。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::Execute
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["restore_direct", "flush_dns", "set_proxy", "clear_proxy"]
                },
                "port": { "type": "integer", "minimum": 1024, "maximum": 65535 }
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        let Some(action) = input.get("action").and_then(Value::as_str) else {
            return envelope::finish(
                ctx,
                "NetRepair",
                ToolOutcome::fail(AivpnError::new("INVALID_ARGUMENT", "缺少 action")),
            );
        };
        let port = input
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|port| u16::try_from(port).ok());

        let outcome = match self.services.net_repair(action, port).await {
            Ok(data) => {
                let detail = data
                    .get("detail")
                    .and_then(Value::as_str)
                    .unwrap_or("已执行")
                    .to_string();
                let verified = data.get("verified").and_then(Value::as_bool).unwrap_or(false);
                if verified {
                    ToolOutcome::ok(detail, data).with_display(Vec::new(), Changed::None)
                } else {
                    ToolOutcome::fail(
                        AivpnError::new("PRECONDITION_FAILED", detail).with_details(json!({
                            "reason": "verify_failed",
                            "action": action,
                        })),
                    )
                    .with_display(Vec::new(), Changed::Unknown)
                }
            }
            Err(error) => {
                ToolOutcome::fail(tool_error(error)).with_display(Vec::new(), Changed::Unknown)
            }
        };
        envelope::finish(ctx, "NetRepair", outcome)
    }
}

pub struct CatalogRefreshTool {
    services: Arc<dyn VpnToolServices>,
}

/// 更新 / 已最新 / 沿用缓存三种结局要说清楚：只写「已检查」时模型分不清。
fn refresh_content(data: &Value) -> String {
    let node_count = data
        .get("node_count")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let changed = data.get("changed").and_then(Value::as_bool).unwrap_or(false);
    match data.get("source").and_then(Value::as_str) {
        Some("network") if changed => {
            let mut counts = Vec::new();
            if let Some(added) = data.get("added").and_then(Value::as_i64) {
                counts.push(format!("新增 {added}"));
            }
            if let Some(removed) = data.get("removed").and_then(Value::as_i64) {
                counts.push(format!("移除 {removed}"));
            }
            let counts = if counts.is_empty() {
                String::new()
            } else {
                format!("：{}", counts.join("、"))
            };
            format!(
                "Veyl 免费节点已更新{counts}，现有 {node_count} 个。已并入节点池，下次连接生效。"
            )
        }
        Some("network") => format!(
            "Veyl 免费节点已是最新（{node_count} 个）。已并入节点池，下次连接生效。"
        ),
        Some("cache") => {
            let reason = match data.get("reason").and_then(Value::as_str) {
                Some("offline") => "网络不可达",
                Some("invalid_content") => "内容不合法",
                Some("local_write") => "本地写入失败",
                Some(other) => other,
                None => "未知",
            };
            format!(
                "这次没有更新免费节点（原因：{reason}），沿用本地缓存，现有 {node_count} 个。"
            )
        }
        _ => format!("Veyl 免费节点已检查（{node_count} 个）"),
    }
}

/// 公开免费节点（`community_nodes`）的三种结局；措辞与 veyl 对齐，避免模型分不清。
fn community_refresh_content(data: &Value) -> String {
    let node_count = data
        .get("node_count")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    match data.get("state").and_then(Value::as_str) {
        Some("updated") => {
            let mut counts = Vec::new();
            if let Some(added) = data.get("added").and_then(Value::as_i64) {
                counts.push(format!("新增 {added}"));
            }
            if let Some(removed) = data.get("removed").and_then(Value::as_i64) {
                counts.push(format!("移除 {removed}"));
            }
            let counts = if counts.is_empty() {
                String::new()
            } else {
                format!("：{}", counts.join("、"))
            };
            format!(
                "公开免费节点已更新{counts}，现有 {node_count} 个。已并入节点池，下次连接生效。"
            )
        }
        Some("unchanged") => format!(
            "公开免费节点已是最新（{node_count} 个）。已并入节点池，下次连接生效。"
        ),
        Some("offline") => {
            let reason = match data.get("reason").and_then(Value::as_str) {
                Some("offline") => "网络不可达",
                Some("invalid_content") => "内容不合法",
                Some("local_write") => "本地写入失败",
                Some(other) => other,
                None => "未知",
            };
            let cached = data.get("cached").and_then(Value::as_bool).unwrap_or(false);
            if cached {
                format!("这次没有更新公开免费节点（原因：{reason}），沿用本地缓存。")
            } else {
                format!("这次没有更新公开免费节点（原因：{reason}），本地也没有可用缓存。")
            }
        }
        Some("not_consented") => "公开免费节点：还没有同意使用，未刷新。".into(),
        _ => "公开免费节点状态未知。".into(),
    }
}

impl CatalogRefreshTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for CatalogRefreshTool {
    fn name(&self) -> &str {
        "CatalogRefresh"
    }

    fn description(&self) -> &str {
        "拉取并应用免费节点，`source` 选来源（默认 veyl）：\
         veyl = Veyl 试用节点（veyl_seed.json），有本地缓存时离线不算错误，\
         按内容哈希判断是否变化，不依赖 version 字段；\
         community = 公开免费节点，需要用户先在界面确认同意，未同意返回 PRECONDITION_FAILED，\
         本工具不会代开同意。\
         用户明确选过节点来源之前，不得凭本工具拉取并应用免费节点；没问过就先问。\
         两种来源都不触碰我的服务器与订阅。\
         试用到期后不再更新 veyl 节点：返回 PRECONDITION_FAILED，换用用户自己的节点。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::Write
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "force": { "type": "boolean", "default": false },
                "source": { "type": "string", "enum": ["veyl", "community"], "default": "veyl" }
            },
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        let force = input.get("force").and_then(Value::as_bool).unwrap_or(false);
        let source = match input.get("source") {
            None => "veyl",
            Some(Value::String(source)) if source == "veyl" || source == "community" => {
                source.as_str()
            }
            Some(_) => {
                let error = AivpnError::new("INVALID_ARGUMENT", "source 只能是 veyl 或 community")
                    .with_details(json!({ "reason": "invalid_source" }));
                return envelope::finish(ctx, "CatalogRefresh", ToolOutcome::fail(error));
            }
        };
        let outcome = if source == "community" {
            match self.services.community_nodes_refresh().await {
                Ok(data) => {
                    let node_count = data
                        .get("node_count")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    // 离线时 data 里没有节点数，推 0 会让卡片谎报「0 个」。
                    let facts = match data.get("state").and_then(Value::as_str) {
                        Some("updated") | Some("unchanged") => vec![Fact::with_params(
                            FactKey::NetFreeNodeCount,
                            json!({ "count": node_count }),
                        )],
                        _ => Vec::new(),
                    };
                    ToolOutcome::ok(community_refresh_content(&data), data)
                        .with_display(facts, Changed::None)
                }
                Err(error) => ToolOutcome::fail(service_error(error)),
            }
        } else {
            match self.services.default_profile_refresh(force).await {
                Ok(data) => {
                    let node_count = data
                        .get("node_count")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    // content 由 `refresh_content` 按更新 / 已最新 / 沿用缓存三种结局生成。
                    ToolOutcome::ok(refresh_content(&data), data)
                        .with_display(
                            vec![Fact::with_params(
                                FactKey::NetFreeNodeCount,
                                json!({ "count": node_count }),
                            )],
                            Changed::None,
                        )
                }
                Err(error) => ToolOutcome::fail(tool_error(error)),
            }
        };
        envelope::finish(ctx, "CatalogRefresh", outcome)
    }
}

pub struct DefaultProfileStatusTool {
    services: Arc<dyn VpnToolServices>,
}

impl DefaultProfileStatusTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

/// 日期只取 ISO 8601 的前 10 位（YYYY-MM-DD）；读不到或为空时返回 `None`。
fn iso_date(value: Option<&str>) -> Option<String> {
    value
        .map(|at| at.chars().take(10).collect::<String>())
        .filter(|date| !date.is_empty())
}

/// 试用状态那句。读不到或状态不认识时整句省略，不编。
fn trial_sentence(trial: Option<&Value>) -> Option<String> {
    let trial = trial?;
    let state = trial.get("state").and_then(Value::as_str)?;
    let pool = trial
        .get("seed_node_count")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    Some(match state {
        "expired" if pool > 0 => format!(
            "免费节点试用已到期：免费节点将被移出节点池，刷新不会加回。池内免费节点 {pool} 个。"
        ),
        "expired" => {
            "免费节点试用已到期：节点已从节点池移除，刷新不会加回。池内免费节点 0 个。".into()
        }
        "active" => {
            let remaining = trial
                .get("remaining_ms")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            format!(
                "免费节点试用中：还剩 {}。池内免费节点 {pool} 个。",
                remaining_days_text(remaining)
            )
        }
        "available" => {
            format!("免费节点试用还没有开始：第一次连上免费节点起算。池内免费节点 {pool} 个。")
        }
        _ => return None,
    })
}

/// 公开免费的只读摘要：是否启用（同意）、节点数、最近检查。字段缺失（旧服务）时整句省略。
fn public_free_sentence(data: &Value) -> Option<String> {
    let block = data.get("public_free")?;
    let consented = block.get("consented").and_then(Value::as_bool)?;
    if !consented {
        return Some("公开免费节点：还没有同意使用，未刷新。".into());
    }
    let count = block.get("node_count").and_then(Value::as_i64).unwrap_or(0);
    Some(
        match iso_date(block.get("last_checked_at").and_then(Value::as_str)) {
            Some(date) => format!("公开免费节点：已启用，池内 {count} 个，最近检查于 {date}。"),
            None => format!("公开免费节点：已启用，池内 {count} 个，还没有检查记录。"),
        },
    )
}

/// 我的服务器的只读摘要：开关、登录、上次尝试同步。字段缺失（旧服务）时整句省略。
fn managed_sentence(data: &Value) -> Option<String> {
    let block = data.get("servers")?;
    let enabled = block.get("enabled").and_then(Value::as_bool)?;
    let logged_in = block.get("logged_in").and_then(Value::as_bool);
    let date = iso_date(block.get("checked_at").and_then(Value::as_str));
    if !enabled {
        return Some(match date {
            Some(date) => format!("我的服务器：自动同步已关闭；上次尝试同步于 {date}。"),
            None => "我的服务器：自动同步已关闭。".into(),
        });
    }
    if logged_in == Some(false) {
        return Some(match date {
            Some(date) => {
                format!("我的服务器：还没有登录，自动同步不会运行；上次尝试同步于 {date}。")
            }
            None => "我的服务器：还没有登录，自动同步不会运行。".into(),
        });
    }
    // 时间戳在尝试后就会推进，失败时也是——不能写成「同步成功」。
    Some(match date {
        Some(date) => format!("我的服务器：上次尝试同步于 {date}。"),
        None => "我的服务器：还没有同步记录。".into(),
    })
}

/// 试用节点是否会自动更新。字段缺失（旧服务）时整句省略。
fn seed_switch_sentence(data: &Value) -> Option<String> {
    let enabled = data.get("seed_enabled").and_then(Value::as_bool)?;
    Some(if enabled {
        "试用节点：自动更新已开启。".into()
    } else {
        "试用节点：自动更新已关闭。".into()
    })
}

/// 试用状态 + 缓存状态两句话。模型只看得到 `content`，两份事实都要落在这里。
fn default_profile_summary(data: &Value, trial: Option<&Value>) -> String {
    let expired = trial
        .and_then(|trial| trial.get("state"))
        .and_then(Value::as_str)
        == Some("expired");
    let cache = if data.get("content_sha256").and_then(Value::as_str).is_some() {
        let count = data.get("node_count").and_then(Value::as_i64).unwrap_or(0);
        match data.get("checked_at").and_then(Value::as_i64) {
            Some(checked) => match iso_date(Some(&crate::store::db::iso_from_ms(checked))) {
                Some(date) => format!("缓存里 {count} 个，检查于 {date}。"),
                None => format!("缓存里 {count} 个，检查时间未知。"),
            },
            None => format!("缓存里 {count} 个，检查时间未知。"),
        }
    } else if expired {
        // 到期清理会连缓存一起删；这时不能提示去刷新——刷新已经被闸门拒绝。
        "种子缓存已在到期时清空，不再更新。".into()
    } else {
        "还没有 Veyl 免费节点缓存；要用免费节点时，先确认用户选择了这个来源，再运行 CatalogRefresh。"
            .into()
    };
    let mut lines = Vec::new();
    if let Some(sentence) = trial_sentence(trial) {
        lines.push(sentence);
    }
    lines.push(cache);
    if let Some(sentence) = public_free_sentence(data) {
        lines.push(sentence);
    }
    if let Some(sentence) = seed_switch_sentence(data) {
        lines.push(sentence);
    }
    if let Some(sentence) = managed_sentence(data) {
        lines.push(sentence);
    }
    lines.join("\n")
}

/// 试用状态读不到时的摘要：缓存句照常给，末尾说明试用这句缺失，不能静默。
fn unreadable_trial_summary(data: &Value) -> String {
    format!(
        "{}\n试用状态暂时读不到。",
        default_profile_summary(data, None)
    )
}

#[async_trait]
impl Tool for DefaultProfileStatusTool {
    fn name(&self) -> &str {
        "DefaultProfileStatus"
    }

    fn description(&self) -> &str {
        "读取 Veyl 免费节点缓存状态（不联网）：节点数、内容哈希、检查时间，以及免费节点试用状态\
         （阶段、剩余天数、池内免费节点数）。回答「试用还剩几天 / 是不是到期了」用它；\
         试用到期后仍可读（缓存已在到期时清空），它不触发刷新；\
         缓存里的节点数不等于池内节点数，也不是用户的节点总量——「我有几个节点」要用 ConfigDetail。\
         同时汇总公开免费节点的同意状态、节点数与最近检查时间、试用节点是否自动更新，\
         以及我的服务器是否登录、自动同步开关与上次尝试同步时间；\
         未登录或从未同步时如实说明，不报错。不返回订阅信息；\
         用户问订阅时，引导到控制台「自定义节点」里的订阅分组，AI 不代查订阅。\
         只回答免费节点缓存与试用状态；不要用它回答分流规则是否最新——规则随应用预置，读不到版本。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::ReadOnly
    }

    fn input_schema(&self) -> Value {
        json!({ "type": "object", "properties": {}, "additionalProperties": false })
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> ToolResult {
        let outcome = match self.services.default_profile_status().await {
            Ok(data) => {
                let available = data
                    .get("content_sha256")
                    .and_then(Value::as_str)
                    .is_some();
                let trial = self.services.trial_status().await;
                let expired = trial
                    .as_ref()
                    .ok()
                    .and_then(|trial| trial.get("state"))
                    .and_then(Value::as_str)
                    == Some("expired");
                let summary = match trial.as_ref() {
                    Ok(trial) => default_profile_summary(&data, Some(trial)),
                    Err(error) => {
                        log::debug!("读取试用状态失败：{error}");
                        unreadable_trial_summary(&data)
                    }
                };
                let facts = if available {
                    let count = data
                        .get("node_count")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    vec![Fact::with_params(
                        FactKey::NetFreeNodeCount,
                        json!({ "count": count }),
                    )]
                } else if expired {
                    // 到期清理连缓存一起删了：这不等于「播放器没缓存」，不该推缺失提示。
                    vec![]
                } else {
                    vec![Fact::new(FactKey::NetFreeCacheMissing)]
                };
                ToolOutcome::ok(summary, data).with_display(facts, Changed::None)
            }
            Err(error) => ToolOutcome::fail(tool_error(error)),
        };
        envelope::finish(ctx, "DefaultProfileStatus", outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 缺字段不推 fact：英文界面不能收到「未知」这样的中文兜底。
    #[test]
    fn a_missing_default_interface_is_not_pushed_as_a_fact() {
        for data in [
            json!({}),
            json!({ "route": {} }),
            json!({ "route": { "default_interface": null } }),
            json!({ "route": { "default_interface": "" } }),
        ] {
            assert!(
                default_interface(&data).is_none(),
                "缺接口时不能推 net.default_interface：{data}"
            );
        }
        assert_eq!(
            net_config_facts(3, None),
            vec![Fact::with_params(
                FactKey::NetServiceCount,
                json!({ "count": 3 })
            )]
        );
        let connected = json!({ "route": { "default_interface": "en0" } });
        assert_eq!(
            net_config_facts(3, default_interface(&connected)),
            vec![
                Fact::with_params(FactKey::NetServiceCount, json!({ "count": 3 })),
                Fact::with_params(FactKey::NetDefaultInterface, json!({ "name": "en0" })),
            ]
        );
    }

    /// content 必须给代理指向、DNS 结论与监听数，不能只说「读取到 N 个服务」。
    #[test]
    fn net_config_content_carries_proxy_targets_dns_and_listeners() {
        let data = json!({
            "proxies": [
                { "service": "Wi-Fi",
                  "http": { "enabled": true, "server": "127.0.0.1", "port": 7890 },
                  "https": { "enabled": true, "server": "127.0.0.1", "port": 7890 },
                  "socks": { "enabled": false, "server": null, "port": null } },
                { "service": "Thunderbolt 网桥",
                  "http": { "enabled": false, "server": null, "port": null },
                  "https": { "enabled": false, "server": null, "port": null },
                  "socks": { "enabled": false, "server": null, "port": null } }
            ],
            "dns": {
                "servers": ["1.1.1.1", "8.8.8.8"],
                "probe_domain": "platform.deepseek.com",
                "resolvable": true
            },
            "route": { "default_interface": "en0", "default_gateway": "192.168.1.1" },
            "interfaces": [],
            "listeners": [
                { "port": 7890, "loopback_only": true, "process": "sing-box" },
                { "port": 7891, "loopback_only": true, "process": "sing-box" }
            ]
        });
        let content = net_config_summary(&data);
        assert!(content.contains("1/2 个网络服务已设代理"), "{content}");
        assert!(content.contains("Wi-Fi 127.0.0.1:7890"), "{content}");
        assert!(!content.contains("Thunderbolt"), "{content}");
        assert!(
            content.contains("DNS：可解析（探测 platform.deepseek.com，2 个服务器）"),
            "{content}"
        );
        assert!(content.contains("默认接口：en0"), "{content}");
        assert!(content.contains("回环监听端口：2 个"), "{content}");
    }

    /// 启用了代理但地址缺失：不能编一个 127.0.0.1 当真实地址。
    #[test]
    fn an_enabled_proxy_without_a_server_is_named_as_unconfigured() {
        let content = net_config_summary(&json!({
            "proxies": [{
                "service": "Wi-Fi",
                "http": { "enabled": true, "server": null, "port": 7890 }
            }],
            "listeners": []
        }));
        assert!(content.contains("Wi-Fi 已启用（地址未配置）"), "{content}");
        assert!(!content.contains("127.0.0.1"), "{content}");
    }

    #[test]
    fn net_config_content_handles_empty_network_data() {
        let content = net_config_summary(&json!({ "proxies": [], "listeners": [] }));
        assert!(
            content.contains("代理：0 个网络服务，都没有设置代理"),
            "{content}"
        );
        assert!(content.contains("DNS：不可解析（0 个服务器）"), "{content}");
        assert!(content.contains("默认接口：未知"), "{content}");
        assert!(content.contains("回环监听端口：0 个"), "{content}");
    }

    fn cache(count: i64, checked_at: Option<i64>) -> Value {
        json!({
            "content_sha256": "abc",
            "node_count": count,
            "checked_at": checked_at,
        })
    }

    #[test]
    fn an_expired_trial_says_refresh_will_not_bring_nodes_back() {
        let trial = json!({
            "state": "expired",
            "expires_at": "2026-11-20T00:00:00Z",
            "remaining_ms": 0,
            "seed_node_count": 0,
        });
        let text = default_profile_summary(&cache(2, Some(0)), Some(&trial));
        assert!(
            text.starts_with(
                "免费节点试用已到期：节点已从节点池移除，刷新不会加回。池内免费节点 0 个。"
            ),
            "{text}"
        );
        assert!(!text.contains("结束"), "{text}");
        assert!(text.contains("缓存里 2 个，检查于 1970-01-01。"), "{text}");
    }

    #[test]
    fn an_expired_trial_with_nodes_left_in_the_pool_says_they_will_be_removed() {
        let trial = json!({
            "state": "expired",
            "expires_at": "2026-11-20T00:00:00Z",
            "remaining_ms": 0,
            "seed_node_count": 2,
        });
        let text = default_profile_summary(&cache(2, Some(0)), Some(&trial));
        assert!(
            text.starts_with(
                "免费节点试用已到期：免费节点将被移出节点池，刷新不会加回。池内免费节点 2 个。"
            ),
            "{text}"
        );
    }

    #[test]
    fn an_active_trial_floors_the_remaining_days_like_the_ui() {
        let trial = json!({
            "state": "active",
            "expires_at": "2026-12-01T00:00:00Z",
            "remaining_ms": 24 * 60 * 60 * 1000 + 1,
            "seed_node_count": 2,
        });
        let text = default_profile_summary(&cache(3, Some(0)), Some(&trial));
        assert!(
            text.contains("免费节点试用中：还剩 1 天。池内免费节点 2 个。"),
            "{text}"
        );
        assert!(!text.contains("到期）"), "{text}");
        assert!(text.contains("\n缓存里 3 个"), "{text}");
    }

    #[test]
    fn a_trial_that_has_not_started_says_when_it_starts() {
        let trial = json!({
            "state": "available",
            "expires_at": null,
            "remaining_ms": null,
            "seed_node_count": 2,
        });
        let text = default_profile_summary(&cache(2, Some(0)), Some(&trial));
        assert!(
            text.starts_with("免费节点试用还没有开始：第一次连上免费节点起算。池内免费节点 2 个。"),
            "{text}"
        );
    }

    /// 到期后缓存已被清理：不能提示模型去跑 CatalogRefresh（那条会被闸门拒绝）。
    #[test]
    fn an_expired_trial_without_cache_does_not_tell_the_model_to_refresh() {
        let trial = json!({
            "state": "expired",
            "expires_at": "2026-11-20T00:00:00Z",
            "remaining_ms": 0,
            "seed_node_count": 0,
        });
        let text = default_profile_summary(&json!({}), Some(&trial));
        assert!(
            text.starts_with(
                "免费节点试用已到期：节点已从节点池移除，刷新不会加回。池内免费节点 0 个。"
            ),
            "{text}"
        );
        assert!(text.contains("种子缓存已在到期时清空，不再更新。"), "{text}");
        assert!(!text.contains("CatalogRefresh"), "{text}");
    }

    #[test]
    fn an_unreadable_trial_leaves_only_the_cache_sentence() {
        let text = default_profile_summary(&cache(2, Some(0)), None);
        assert!(!text.contains("试用"), "{text}");
        assert!(!text.contains('\n'), "{text}");
        assert!(text.starts_with("缓存里 2 个"), "{text}");
        let missing = default_profile_summary(&json!({}), None);
        assert_eq!(
            missing,
            "还没有 Veyl 免费节点缓存；要用免费节点时，先确认用户选择了这个来源，再运行 CatalogRefresh。"
        );
    }

    /// S6：读不到试用时不能静默，摘要末尾必须说明。
    #[test]
    fn an_unreadable_trial_adds_a_note_instead_of_staying_silent() {
        let text = unreadable_trial_summary(&cache(2, Some(0)));
        assert!(text.contains("试用状态暂时读不到。"), "{text}");
        assert!(text.contains("缓存里 2 个"), "{text}");
    }
}

#[cfg(test)]
mod catalog_refresh_tests {
    use super::*;

    /// 三种结局各自的话术：更新、已最新、沿用缓存。
    #[test]
    fn refresh_content_distinguishes_updated_latest_and_cache() {
        let updated = refresh_content(&json!({
            "source": "network", "changed": true,
            "added": 3, "removed": 1, "node_count": 12
        }));
        assert_eq!(
            updated,
            "Veyl 免费节点已更新：新增 3、移除 1，现有 12 个。已并入节点池，下次连接生效。"
        );

        let latest = refresh_content(&json!({
            "source": "network", "changed": false, "node_count": 12
        }));
        assert_eq!(
            latest,
            "Veyl 免费节点已是最新（12 个）。已并入节点池，下次连接生效。"
        );

        let cache = refresh_content(&json!({
            "source": "cache", "changed": false, "reason": "offline", "node_count": 12
        }));
        assert_eq!(
            cache,
            "这次没有更新免费节点（原因：网络不可达），沿用本地缓存，现有 12 个。"
        );
    }

    /// added / removed 为 null 时不写「新增 / 移除」；未知 reason 原样保留。
    #[test]
    fn refresh_content_omits_absent_counts_and_keeps_unknown_reasons() {
        let content = refresh_content(&json!({
            "source": "network", "changed": true,
            "added": null, "removed": null, "node_count": 5
        }));
        assert_eq!(
            content,
            "Veyl 免费节点已更新，现有 5 个。已并入节点池，下次连接生效。"
        );
        assert!(!content.contains("新增"), "{content}");
        assert!(!content.contains("移除"), "{content}");

        let cache = refresh_content(&json!({
            "source": "cache", "reason": "proxy_down", "node_count": 5
        }));
        assert!(cache.contains("原因：proxy_down"), "{cache}");
    }
}
