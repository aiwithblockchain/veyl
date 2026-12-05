//! 配置与节点的 AI 工具（`docs/contracts/tools.md` 3.0.0）。

use std::sync::Arc;

use async_trait::async_trait;
use claurst_tools::{PermissionLevel, Tool, ToolContext, ToolResult};
use serde_json::{json, Value};

use super::display::{Changed, Fact, FactKey};
use super::envelope::{self, AivpnError, ToolOutcome};
use super::services::{ConfigUpdateInput, NodeCreateInput, ServiceError, VpnToolServices};

fn failure(error: anyhow::Error) -> AivpnError {
    if let Some(service) = error.downcast_ref::<ServiceError>() {
        let mut mapped = AivpnError::new(&service.code, &service.message);
        mapped.retryable = service.retryable;
        mapped.details = service.details.clone();
        return mapped;
    }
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

/// 名称缺失或为空就不推这条 fact：不填中文兜底，句子由前端按语言组装。
fn config_name_fact(data: &Value) -> Option<Fact> {
    data.get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(|name| Fact::with_params(FactKey::ConfigName, json!({ "name": name })))
}

/// 节点来源给模型看的中文名；未知值原样保留，缺省不补。
fn source_text(source: Option<&str>) -> Option<String> {
    let source = source.filter(|value| !value.is_empty())?;
    Some(
        match source {
            "owned" => "托管",
            "manual" => "手动",
            "url" => "订阅",
            "community" => "公开免费",
            "seed" => "试用",
            other => other,
        }
        .to_string(),
    )
}

fn summarise_detail(data: &Value) -> String {
    let name = data.get("name").and_then(Value::as_str).unwrap_or("(未命名)");
    let nodes: Vec<&Value> = data
        .get("nodes")
        .and_then(Value::as_array)
        .map(|items| items.iter().collect())
        .unwrap_or_default();
    let current = data.get("current_node_id").and_then(Value::as_str);
    let mut lines = vec![format!("配置「{name}」：{} 个节点", nodes.len())];
    for node in nodes {
        let id = node.get("node_id").and_then(Value::as_str).unwrap_or("-");
        let node_name = node.get("name").and_then(Value::as_str).unwrap_or("-");
        let server = node.get("server").and_then(Value::as_str).unwrap_or("-");
        let port = node.get("port").and_then(Value::as_u64).unwrap_or(0);
        let mut notes: Vec<String> = source_text(node.get("source").and_then(Value::as_str))
            .into_iter()
            .collect();
        if node.get("unavailable_reason").and_then(Value::as_str) == Some("server_destroyed") {
            notes.push("服务器已销毁".to_string());
        }
        let note = if notes.is_empty() {
            String::new()
        } else {
            format!("（{}）", notes.join("，"))
        };
        let mark = if current == Some(id) { " | 当前" } else { "" };
        lines.push(format!(
            "- {id} | {node_name}{note} | {server}:{port}{mark}"
        ));
    }
    if current.is_none() {
        // 只说「未选定」，不能暗示池里没有节点。
        lines.push("当前节点：未选定".to_string());
    }
    lines.join("\n")
}

/// 模型只读 content：按更新前后的实际值列出哪些字段变了，不能照着入参瞎报。
fn config_update_content(before: Option<&Value>, after: &Value, input: &Value) -> String {
    let node_ids = |data: &Value| -> Vec<String> {
        data.get("nodes")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|node| node.get("node_id").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut parts: Vec<String> = Vec::new();

    let name_changed = match before.and_then(|value| value.get("name")).and_then(Value::as_str) {
        Some(old) => after.get("name").and_then(Value::as_str) != Some(old),
        None => input.get("name").is_some(),
    };
    if name_changed {
        let name = after.get("name").and_then(Value::as_str).unwrap_or("");
        parts.push(format!("名称「{name}」（立即生效）"));
    }

    let field_changed = |key: &str| match before {
        Some(before) => before.get(key) != after.get(key),
        None => input.get(key).is_some(),
    };
    if field_changed("dns") {
        parts.push("DNS（下一次连接生效）".to_string());
    }
    if field_changed("tun_excludes") {
        parts.push("内网排除（下一次连接生效）".to_string());
    }

    let nodes_changed = match before {
        Some(before) => node_ids(before) != node_ids(after),
        None => input.get("node_ids").is_some(),
    };
    if nodes_changed {
        let count = after
            .get("nodes")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        parts.push(format!("节点集（{count} 个，下一次连接生效）"));
    }

    if parts.is_empty() {
        return "参数与当前配置一致，本次未改动。".to_string();
    }
    let mut text = format!("已更新：{}。", parts.join("、"));
    // 节点集变化可能顺带换了当前节点：要说清新的是哪个，或已经清空。
    if let Some(before) = before {
        let old = before.get("current_node_id").and_then(Value::as_str);
        let new = after.get("current_node_id").and_then(Value::as_str);
        if old != new {
            match new {
                Some(id) => {
                    let name = after
                        .get("nodes")
                        .and_then(Value::as_array)
                        .and_then(|items| {
                            items.iter().find(|node| {
                                node.get("node_id").and_then(Value::as_str) == Some(id)
                            })
                        })
                        .and_then(|node| node.get("name"))
                        .and_then(Value::as_str);
                    if let Some(name) = name {
                        text.push_str(&format!("当前节点已改为「{name}」。"));
                    }
                }
                None => text.push_str("当前节点已清空，连接前需要先选一个节点。"),
            }
        }
    }
    text
}

pub struct ConfigDetailTool {
    services: Arc<dyn VpnToolServices>,
}

impl ConfigDetailTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for ConfigDetailTool {
    fn name(&self) -> &str {
        "ConfigDetail"
    }

    fn description(&self) -> &str {
        "读取当前配置的节点集与当前节点。\n\
         回答「我有几个节点」「当前用的是哪个」时直接调用；要测连通性用 NodeProbe。\n\
         说节点名称与来源，不要念 node_id。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::ReadOnly
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> ToolResult {
        let outcome = match self.services.config_detail(None).await {
            Ok(data) => {
                let nodes = data
                    .get("nodes")
                    .and_then(Value::as_array)
                    .map(|items| items.len())
                    .unwrap_or(0);
                let mut facts: Vec<Fact> = config_name_fact(&data).into_iter().collect();
                facts.push(Fact::with_params(
                    FactKey::ConfigNodeCount,
                    json!({ "count": nodes }),
                ));
                let current = data.get("current_node_id").and_then(Value::as_str);
                if let Some(node_name) = data
                    .get("nodes")
                    .and_then(Value::as_array)
                    .and_then(|items| {
                        items.iter().find(|node| {
                            current.is_some()
                                && node.get("node_id").and_then(Value::as_str) == current
                        })
                    })
                    .and_then(|node| node.get("name"))
                    .and_then(Value::as_str)
                {
                    facts.push(Fact::with_params(
                        FactKey::ConfigCurrentNode,
                        json!({ "name": node_name }),
                    ));
                }
                ToolOutcome::ok(summarise_detail(&data), data).with_facts(facts)
            }
            Err(error) => ToolOutcome::fail(failure(error)),
        };
        envelope::finish(ctx, "ConfigDetail", outcome)
    }
}

pub struct ConfigUpdateTool {
    services: Arc<dyn VpnToolServices>,
}

impl ConfigUpdateTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for ConfigUpdateTool {
    fn name(&self) -> &str {
        "ConfigUpdate"
    }

    fn description(&self) -> &str {
        "编辑当前配置（名称 / DNS / 节点集）。\
         没有 connect_mode：改接管方式用 ConfigSetMode。node_ids 是整体替换。\
         分流模式不在这里改，用 RouteSetMode。\n说改了哪些内容、什么时候生效；不要念 node_ids 这类内部字段名。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::Write
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "maxLength": 40 },
                "dns": { "type": "object" },
                "tun_excludes": { "type": "array", "items": { "type": "string" } },
                "node_ids": { "type": "array", "items": { "type": "string" } }
            },
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        // claurst 不做 schema 校验：schema 外的键必须在这里拒绝，
        // 否则会被静默忽略却回「配置已更新」。
        if let Some(error) = unknown_update_argument(&input) {
            return envelope::finish(
                ctx,
                "ConfigUpdate",
                ToolOutcome::fail(error).with_changed(Changed::None),
            );
        }
        // 类型校验：`[1, 2]` 这类数组会被下面的 filter_map 过滤成空集，静默清空节点。
        for (field, reason) in [
            ("node_ids", "invalid_node_ids"),
            ("tun_excludes", "invalid_tun_excludes"),
        ] {
            if let Some(value) = input.get(field) {
                let valid = value
                    .as_array()
                    .map(|items| items.iter().all(Value::is_string))
                    .unwrap_or(false);
                if !valid {
                    return envelope::finish(
                        ctx,
                        "ConfigUpdate",
                        ToolOutcome::fail(invalid(
                            reason,
                            &format!("{field} 必须是字符串数组"),
                        ))
                        .with_changed(Changed::None),
                    );
                }
            }
        }
        // 错类型不能触达服务层：先把所有入参类型校验完，再取快照。
        let name = match super::optional_string(&input, "name") {
            Ok(value) => value,
            Err(error) => {
                return envelope::finish(
                    ctx,
                    "ConfigUpdate",
                    ToolOutcome::fail(error).with_changed(Changed::None),
                )
            }
        };
        // 更新前拿一份现状：content 只报真实变化，不照入参瞎报。拿不到就跳过比较。
        let before = self.services.config_detail(None).await.ok();
        let node_ids = input.get("node_ids").and_then(Value::as_array).map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
        let outcome = match self
            .services
            .config_update(
                None,
                ConfigUpdateInput {
                    name,
                    routing_mode: None,
                    listen_port: None,
                    dns: input.get("dns").cloned(),
                    tun_excludes: input
                        .get("tun_excludes")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        }),
                    node_ids,
                    // 分流分类已随 CategoryList / RouteTargetsSet 退出工具面（3.27.0）。
                    targets: None,
                    connect_mode: None,
                },
            )
            .await
        {
            Ok(data) => {
                let facts: Vec<Fact> = config_name_fact(&data).into_iter().collect();
                let content = config_update_content(before.as_ref(), &data, &input);
                ToolOutcome::ok(content, data).with_facts(facts)
            }
            Err(error) => {
                let mapped = failure(error);
                // 参数 / 前置条件 / 不存在 / 冲突：一个字段都没动；其余状态未知。
                let changed = match mapped.code.as_str() {
                    "INVALID_ARGUMENT" | "PRECONDITION_FAILED" | "NOT_FOUND" | "CONFLICT" => {
                        Changed::None
                    }
                    _ => Changed::Unknown,
                };
                ToolOutcome::fail(mapped).with_changed(changed)
            }
        };
        envelope::finish(ctx, "ConfigUpdate", outcome)
    }
}

pub struct NodeSwitchTool {
    services: Arc<dyn VpnToolServices>,
}

/// 模型只读 content：切换到了哪个节点要说名称；名称缺失时退回旧文案。
fn node_switch_content(data: &Value) -> String {
    let connected = data.get("connected").and_then(Value::as_bool).unwrap_or(false);
    let node = data.get("node_id").and_then(Value::as_str);
    let unchanged = node.is_some()
        && node == data.get("previous_node_id").and_then(Value::as_str);
    let name = data
        .get("node_name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty());
    if unchanged {
        match name {
            Some(name) => format!("当前节点「{name}」没有变化。"),
            None => "当前节点没有变化。".to_string(),
        }
    } else if connected {
        match name {
            Some(name) => format!("已切换到节点「{name}」（热切，连接未中断）。"),
            None => "已切换节点（热切，连接未中断）。".to_string(),
        }
    } else {
        match name {
            Some(name) => format!("已切换到节点「{name}」（未连接，下次连接生效）。"),
            None => "已切换当前节点（未连接，未启动 VPN）。".to_string(),
        }
    }
}

impl NodeSwitchTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for NodeSwitchTool {
    fn name(&self) -> &str {
        "NodeSwitch"
    }

    fn description(&self) -> &str {
        "切换当前配置的当前节点。未连接只改选择，不启动 VPN；\
         已连接走 selector 热切，进程不重启、不断流。\
         已连接时若报 runtime_switch_failed，按错误信息处理：\
         若说明这是连接后新增的节点，不要重试、不要自行重连，告诉用户重新连接一次就能用；\
         若说明该节点服务器在本次连接里域名解析失败，建议换节点或检查网络，不要重试。\n\
         说节点名称，不说节点 ID。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::Execute
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "node_id": { "type": "string" }
            },
            "required": ["node_id"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        let Some(node_id) = input.get("node_id").and_then(Value::as_str) else {
            return envelope::finish(
                ctx,
                "NodeSwitch",
                ToolOutcome::fail(AivpnError::new("INVALID_ARGUMENT", "缺少 node_id"))
                    .with_changed(Changed::None),
            );
        };
        let outcome = match self.services.node_switch(None, node_id).await {
            Ok(data) => {
                let connected = data.get("connected").and_then(Value::as_bool).unwrap_or(false);
                // 幂等：点的就是当前节点，什么都没变。重建窗口里这一刻可能恰好没有连接，
                // 但那不是「改成了下次生效」——不要声称未连接，如实说没变化。
                let node = data.get("node_id").and_then(Value::as_str);
                let unchanged = node.is_some()
                    && node == data.get("previous_node_id").and_then(Value::as_str);
                let facts = if unchanged {
                    vec![Fact::with_params(
                        FactKey::ConnectionState,
                        json!({ "state": "unchanged" }),
                    )]
                } else if connected {
                    vec![Fact::with_params(
                        FactKey::ConnectionState,
                        json!({ "state": "intact" }),
                    )]
                } else {
                    vec![Fact::new(FactKey::EffectNextConnect)]
                };
                ToolOutcome::ok(node_switch_content(&data), data).with_display(facts, Changed::None)
            }
            Err(error) => ToolOutcome::fail(failure(error)).with_changed(Changed::Unknown),
        };
        envelope::finish(ctx, "NodeSwitch", outcome)
    }
}

/// 探测结果的正文：Clash 原文（含本地地址/端口与探测 URL）只留 data，不进 content。
fn probe_result(status: &str, data: &Value) -> (String, Vec<Fact>, Changed) {
    let message = data
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str);
    match status {
        "ok" => {
            let latency = data.get("latency_ms").and_then(Value::as_u64).unwrap_or(0);
            (
                format!("节点可达，延迟 {latency} ms。"),
                vec![Fact::with_params(
                    FactKey::ProbeLatencyMs,
                    json!({ "ms": latency }),
                )],
                Changed::None,
            )
        }
        "unreachable" => (
            "节点不可达。".to_string(),
            vec![Fact::new(FactKey::ProbeUnreachable)],
            // 探不通可能顺手停掉隧道：改动情况未知，不能报「没改动」。
            Changed::Unknown,
        ),
        // 没测成不是「连不通」：ok 仍为 true，只说原因。
        _ => (
            message.unwrap_or("暂时测不了，稍后再试。").to_string(),
            vec![Fact::new(FactKey::ProbeUntested)],
            Changed::None,
        ),
    }
}

pub struct NodeProbeTool {
    services: Arc<dyn VpnToolServices>,
}

impl NodeProbeTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for NodeProbeTool {
    fn name(&self) -> &str {
        "NodeProbe"
    }

    fn description(&self) -> &str {
        "测试指定节点的连通性：经后台组件真实转发一次请求测这个节点，结果只代表这个节点。\
         已连接时当前连接只提供探测引擎，不代表在测当前连接（未连接时单独起一个临时测速实例）。\
         结果是三态：能连上、连不上、没测成。\
         节点不可达是正常结果，不算工具错误。\n\
         说「能连上 / 连不上 / 没测成」和毫秒数；没测成时说原因，不要说成连不上。不说 TCP/TLS/握手。\n\
         批量测速只在界面做，不要循环调用本工具模拟批量。"
    }

    fn permission_level(&self) -> PermissionLevel {
        // 探测本身只读，但探不通时会把「已停机销毁」的隧道停掉（2.45.2），
        // 不再是纯只读工具。
        PermissionLevel::Write
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "node_id": { "type": "string" }
            },
            "required": ["node_id"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        let Some(node_id) = input.get("node_id").and_then(Value::as_str) else {
            return envelope::finish(
                ctx,
                "NodeProbe",
                ToolOutcome::fail(AivpnError::new("INVALID_ARGUMENT", "缺少 node_id")),
            );
        };
        // 未连接时要先起临时运行时（8s 上限），再经 Clash 发一次真实请求。
        let mut probed_ok = false;
        let outcome = match tokio::time::timeout(
            std::time::Duration::from_secs(15),
            self.services.node_probe(node_id),
        )
        .await
        {
            Ok(Ok(data)) => {
                let status = data
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("untested");
                probed_ok = status == "ok";
                let (summary, facts, changed) = probe_result(status, &data);
                ToolOutcome::ok(summary, data).with_display(facts, changed)
            }
            Ok(Err(error)) => ToolOutcome::fail(failure(error)),
            Err(_) => ToolOutcome::fail(
                AivpnError::new("TIMEOUT", "测速超过 15 秒，稍后再试").retryable(),
            ),
        };
        // 探不通时顺手确认服务器是否已被停机销毁（AI 路径，用户原话：「顺便检查」）。
        // 这里拿不到 `AppState`，所以只依赖服务层；失败一律吞掉，绝不影响探测结果。
        if !probed_ok {
            if let Some(server_id) = crate::agent::server_watch::owned_server_of_node(node_id) {
                // 超时由 `ensure_current_server_alive` 自己包住「取详情 + 重读」；
                // 确定为已销毁后的 `runtime_stop` 丢到后台任务，既不进超时、也不让
                // 本次探测等它（被取消会把运行时卡在 stopping）。
                crate::agent::server_watch::ensure_current_server_alive(
                    Arc::clone(&self.services),
                    &server_id,
                )
                .await;
            }
        }
        envelope::finish(ctx, "NodeProbe", outcome)
    }
}

/// content 里逐节点明细的上限：订阅可达 1 MB，不能把模型上下文吃满。
const IMPORT_CONTENT_MAX_NODES: usize = 20;

/// 跳过原因给模型看的中文；未知值原样保留。
fn skip_reason_text(reason: &str) -> &str {
    match reason {
        "duplicate" => "重复",
        "malformed" => "格式不合法",
        "unsupported_scheme" => "不支持的链接类型",
        "unsupported_method" => "不支持的加密方式",
        "subscription_empty" => "链接里没有可用的节点",
        other => other,
    }
}

/// 逐节点一行 + 跳过原因汇总 + 末尾计数：模型只看得到 content（`tools.md` §4.10）。
fn import_outcome(data: Value) -> ToolOutcome {
    let imported = data.get("imported").and_then(Value::as_i64).unwrap_or(0);
    let skipped_items = data
        .get("skipped")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let skipped = skipped_items.len() as i64;

    let mut facts = Vec::new();
    if imported > 0 {
        facts.push(Fact::with_params(
            FactKey::ImportAdded,
            json!({ "count": imported }),
        ));
    }
    if skipped > 0 {
        facts.push(Fact::with_params(
            FactKey::ImportSkipped,
            json!({ "count": skipped }),
        ));
    }

    let mut lines = Vec::new();
    if let Some(nodes) = data.get("nodes").and_then(Value::as_array) {
        for node in nodes.iter().take(IMPORT_CONTENT_MAX_NODES) {
            lines.push(imported_node_line(node));
        }
        if nodes.len() > IMPORT_CONTENT_MAX_NODES {
            lines.push(format!(
                "…还有 {} 个未列出",
                nodes.len() - IMPORT_CONTENT_MAX_NODES
            ));
        }
    }
    if skipped > 0 {
        let mut counts: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for item in &skipped_items {
            let reason = skip_reason_text(
                item.get("reason").and_then(Value::as_str).unwrap_or("unknown"),
            );
            *counts.entry(reason.to_string()).or_default() += 1;
        }
        let summary = counts
            .iter()
            .map(|(reason, count)| format!("{reason} × {count}"))
            .collect::<Vec<_>>()
            .join("、");
        lines.push(format!("跳过原因：{summary}。"));
    }
    lines.push(format!("共导入 {imported} 个节点，跳过 {skipped} 个。"));
    ToolOutcome::ok(lines.join("\n"), data).with_display(facts, Changed::None)
}

/// 连接中导入会重建运行配置：模型要能说清「短暂断连」、回滚失败与用户断开的差别。
fn rebuild_note(data: &Value) -> Option<String> {
    let rebuild = data
        .get("runtime_rebuild")
        .filter(|value| !value.is_null())?;
    let status = rebuild.get("status").and_then(Value::as_str)?;
    let restored = rebuild.get("restored").and_then(Value::as_bool);
    let reason = rebuild.get("reason").and_then(Value::as_str);
    match status {
        "applied" => Some("已连接，运行配置已重建（连接可能短暂中断）。".to_string()),
        "failed" if reason == Some("user_disconnected") => Some(
            "重建被断开操作取消，未回滚；改动已落库，下次连接生效。".to_string(),
        ),
        "failed" if reason == Some("replaced_by_new_connection") => Some(
            "重建期间连接被新的操作接管，连接仍在；改动已落库，下次连接生效。".to_string(),
        ),
        "failed" if restored == Some(true) => {
            Some("重建失败，已回滚（连接可能短暂中断）。".to_string())
        }
        "failed" => Some(
            "重建失败，当前连接状态无法确认；改动已落库，下次连接生效。".to_string(),
        ),
        "skipped" => Some("节点已入池，本次未重建运行配置，下次连接生效。".to_string()),
        _ => None,
    }
}

/// 节点名来自订阅的 `#fragment`：换行 / 控制字符 / 竖线会破坏行结构，统一折叠。
fn content_text(value: &str) -> String {
    let folded: String = value
        .chars()
        .map(|c| if c.is_control() || c == '|' { ' ' } else { c })
        .collect();
    let trimmed = folded.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() {
        "-".to_string()
    } else {
        trimmed
    }
}

/// 新节点一行：名称 | server:port | 加密方式（不含密码）。
fn imported_node_line(node: &Value) -> String {
    let name = content_text(node.get("name").and_then(Value::as_str).unwrap_or("-"));
    let server = content_text(node.get("server").and_then(Value::as_str).unwrap_or("-"));
    let port = node
        .get("port")
        .and_then(Value::as_u64)
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_string());
    let method = content_text(node.get("method").and_then(Value::as_str).unwrap_or("-"));
    format!("- {name} | {server}:{port} | {method}")
}

fn invalid(reason: &str, message: &str) -> AivpnError {
    AivpnError::new("INVALID_ARGUMENT", message).with_details(json!({ "reason": reason }))
}

/// `ConfigUpdate` 的白名单：只认 schema 里的四个键。
const CONFIG_UPDATE_KEYS: [&str; 4] = ["name", "dns", "tun_excludes", "node_ids"];

/// 返回第一个 schema 之外的键；不是对象也算无效参数。
fn unknown_update_argument(input: &Value) -> Option<AivpnError> {
    let Some(object) = input.as_object() else {
        return Some(invalid("invalid_argument", "参数必须是一个对象"));
    };
    // 契约给了专用错误码：字段名没写错，是这个键不归 ConfigUpdate 管。
    if object.contains_key("connect_mode") {
        return Some(invalid(
            "use_config_set_mode",
            "改接管方式请到设置里切换",
        ));
    }
    object
        .keys()
        .find(|key| !CONFIG_UPDATE_KEYS.contains(&key.as_str()))
        .map(|key| invalid("unknown_argument", &format!("不支持的参数 {key}")))
}

/// 缺来源必填字段：指名道姓，并把来源带上（`tools.md` §4.10）。
fn missing_source_field(source: Option<&str>, field: &str) -> AivpnError {
    AivpnError::new("INVALID_ARGUMENT", format!("缺少 {field}")).with_details(json!({
        "reason": "missing_source_field",
        "source": source,
        "field": field,
    }))
}

/// 节点写入的三条路径合成一个工具（tools.md 3.28.0）：`source` 决定节点从哪来。
pub struct NodeImportTool {
    services: Arc<dyn VpnToolServices>,
}

impl NodeImportTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for NodeImportTool {
    fn name(&self) -> &str {
        "NodeImport"
    }

    fn description(&self) -> &str {
        "把节点导入节点池，用 source 区分来源：\
         url = 从 HTTPS 链接一次性导入节点（base64 的 ss:// 列表、Clash 的 `proxies:` 块或 sing-box 的 `outbounds` 数组，只收 Shadowsocks 条目，必填 url）；\
         text = 粘贴的节点列表，格式同上、ss:// 逐行（必填 text，最多 64 KiB），坏行只跳过、不影响其余，重复节点会标出来；\
         manual = 逐项填写一个节点（必填 name / server / port / method / password），密码只进本地加密文件。\
         url 与 text 都只建节点、不创建订阅，也不会自动更新；用户需要持续更新时，引导到控制台「自定义节点」里的订阅分组。\
         已连接时，手动添加会重建运行配置并可能短暂断连；链接与粘贴导入只写库，下次连接生效。\
         只解析、不连接；返回值不含密码；\
         导入成功后要复述节点名、地址、端口与加密方式。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::Write
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "source": { "type": "string", "enum": ["url", "text", "manual"] },
                "url": { "type": "string", "format": "uri", "sensitive": true },
                "text": { "type": "string", "maxLength": 65536, "sensitive": true },
                "name": { "type": "string", "maxLength": 64 },
                "server": { "type": "string" },
                "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                "method": { "type": "string" },
                "password": { "type": "string", "sensitive": true, "maxLength": 256 }
            },
            "required": ["source"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        let reject = |error: AivpnError| {
            envelope::finish(
                ctx,
                "NodeImport",
                ToolOutcome::fail(error).with_changed(Changed::None),
            )
        };
        let Some(object) = input.as_object() else {
            return reject(invalid("invalid_argument", "参数必须是一个对象"));
        };

        // source 单独判类型：数字 / null / 数组都要和「没给」区分开。
        let source = match object.get("source") {
            None | Some(Value::Null) => {
                return reject(missing_source_field(None, "source"));
            }
            Some(Value::String(value))
                if matches!(value.as_str(), "url" | "text" | "manual") =>
            {
                value.clone()
            }
            Some(Value::String(_)) => {
                return reject(invalid(
                    "invalid_argument",
                    "source 只能是 url / text / manual",
                ));
            }
            Some(_) => return reject(invalid("invalid_argument", "source 必须是字符串")),
        };

        // schema 里这些字段都是合法属性，additionalProperties 管不到：
        // 按来源白名单拒绝不属于当前来源的字段（`tools.md` §4.10）。
        let allowed: &[&str] = match source.as_str() {
            "url" => &["source", "url"],
            "text" => &["source", "text"],
            _ => &["source", "name", "server", "port", "method", "password"],
        };
        for key in object.keys() {
            if !allowed.contains(&key.as_str()) {
                return reject(invalid("unknown_argument", &format!("不支持的参数 {key}")));
            }
        }

        // 错类型不能被当成「没给」：本来源的字符串字段先做一次类型校验。
        for field in allowed
            .iter()
            .copied()
            .filter(|field| *field != "source" && *field != "port")
        {
            if object.get(field).is_some() {
                if let Err(error) = super::optional_string(&input, field) {
                    return reject(error);
                }
            }
        }

        let outcome = match source.as_str() {
            "url" => {
                let Some(url) = input.get("url").and_then(Value::as_str) else {
                    return reject(missing_source_field(Some("url"), "url"));
                };
                match self.services.node_import_url(None, url).await {
                    Ok(data) => import_outcome(data),
                    Err(error) => ToolOutcome::fail(failure(error)).with_changed(Changed::Unknown),
                }
            }
            "text" => {
                let Some(text) = input.get("text").and_then(Value::as_str) else {
                    return reject(missing_source_field(Some("text"), "text"));
                };
                match self.services.node_import_text(None, text).await {
                    Ok(data) => import_outcome(data),
                    Err(error) => ToolOutcome::fail(failure(error)).with_changed(Changed::Unknown),
                }
            }
            _ => {
                for field in ["name", "server", "method", "password"] {
                    if input.get(field).and_then(Value::as_str).is_none() {
                        return reject(missing_source_field(Some("manual"), field));
                    }
                }
                let Some(port) = input
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|port| u16::try_from(port).ok())
                else {
                    return reject(if input.get("port").is_none() {
                        missing_source_field(Some("manual"), "port")
                    } else {
                        invalid("invalid_argument", "port 不合法")
                    });
                };
                let name = input["name"].as_str().unwrap_or_default().to_string();
                let server = input["server"].as_str().unwrap_or_default().to_string();
                let method = input["method"].as_str().unwrap_or_default().to_string();
                match self
                    .services
                    .node_create(NodeCreateInput {
                        config_id: None,
                        name: name.clone(),
                        server: server.clone(),
                        port,
                        password: input["password"].as_str().unwrap_or_default().to_string(),
                        method: method.clone(),
                    })
                    .await
                {
                    Ok(data) => {
                        // 服务层会 trim 名字 / 地址并把 method 转小写：以返回值为准，拿不到再退回入参。
                        let shown_name = data
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(&name)
                            .to_string();
                        let shown_server = data
                            .get("server")
                            .and_then(Value::as_str)
                            .unwrap_or(&server)
                            .to_string();
                        let shown_port = data
                            .get("port")
                            .and_then(Value::as_u64)
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| port.to_string());
                        let shown_method = data
                            .get("method")
                            .and_then(Value::as_str)
                            .unwrap_or(&method)
                            .to_string();
                        let mut summary = format!(
                            "节点「{}」已创建：{}:{} | {}。密码只进本地加密文件，未回显。",
                            content_text(&shown_name),
                            content_text(&shown_server),
                            shown_port,
                            content_text(&shown_method)
                        );
                        if let Some(note) = rebuild_note(&data) {
                            summary.push('\n');
                            summary.push_str(&note);
                        }
                        ToolOutcome::ok(summary, data)
                        .with_facts(vec![Fact::with_params(
                            FactKey::NodeName,
                            json!({ "name": shown_name }),
                        )])
                    }
                    Err(error) => {
                        ToolOutcome::fail(failure(error)).with_changed(Changed::Unknown)
                    }
                }
            }
        };
        envelope::finish(ctx, "NodeImport", outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_probe_description_scopes_the_result_to_the_named_node() {
        use std::sync::Arc;

        let tool = NodeProbeTool::new(Arc::new(crate::tools::services::NotWiredServices));
        let description = Tool::description(&tool);
        assert!(description.contains("测试指定节点"));
        assert!(description.contains("探测引擎"));
    }

    /// 缺字段不推 fact：英文界面不能收到「未命名」这样的中文兜底。
    #[test]
    fn a_missing_config_name_is_not_pushed_as_a_fact() {
        for data in [json!({}), json!({ "name": null }), json!({ "name": "" })] {
            assert!(
                config_name_fact(&data).is_none(),
                "缺名称时不能推 config.name：{data}"
            );
        }
        assert_eq!(
            config_name_fact(&json!({ "name": "东京" })),
            Some(Fact::with_params(
                FactKey::ConfigName,
                json!({ "name": "东京" })
            ))
        );
    }

    /// content 是模型唯一看得到的部分：来源与不可用原因都必须在正文里。
    #[test]
    fn detail_content_carries_sources_and_unavailable_reason() {
        let data = json!({
            "config_id": "cfg_1",
            "name": "东京",
            "current_node_id": "n1",
            "nodes": [
                { "node_id": "n1", "name": "东京 01", "server": "1.2.3.4", "port": 443, "source": "owned" },
                { "node_id": "n2", "name": "东京 02", "server": "5.6.7.8", "port": 443,
                  "source": "manual", "unavailable_reason": "server_destroyed" },
                { "node_id": "n3", "name": "试用节点", "server": "9.9.9.9", "port": 443, "source": "seed" },
                { "node_id": "n4", "name": "订阅节点", "server": "8.8.8.8", "port": 443, "source": "url" },
                { "node_id": "n5", "name": "未知来源", "server": "7.7.7.7", "port": 443, "source": "other" },
                { "node_id": "n6", "name": "公开节点", "server": "6.6.6.6", "port": 443, "source": "community" }
            ]
        });
        let content = summarise_detail(&data);
        assert!(content.starts_with("配置「东京」：6 个节点"), "{content}");
        assert!(!content.contains("cfg_1"), "content 不应再带 config_id：{content}");
        assert!(content.contains("东京 01（托管）"), "{content}");
        assert!(content.contains("东京 02（手动，服务器已销毁）"), "{content}");
        assert!(content.contains("试用节点（试用）"), "{content}");
        assert!(content.contains("订阅节点（订阅）"), "{content}");
        assert!(content.contains("未知来源（other）"), "{content}");
        assert!(content.contains("公开节点（公开免费）"), "{content}");
        assert!(content.contains("1.2.3.4:443 | 当前"), "{content}");
    }

    /// ConfigUpdate 的 content 只报实际变化，并把生效时机分开说。
    #[test]
    fn config_update_content_lists_only_real_changes() {
        let before = json!({
            "name": "旧名字",
            "dns": { "servers": ["1.1.1.1"] },
            "tun_excludes": [],
            "current_node_id": "a",
            "nodes": [{ "node_id": "a", "name": "节点 A" }],
        });
        let after = json!({
            "name": "家里",
            "dns": { "servers": ["1.1.1.1"] },
            "tun_excludes": [],
            "current_node_id": "b",
            "nodes": [
                { "node_id": "a", "name": "节点 A" },
                { "node_id": "b", "name": "节点 B" }
            ],
        });
        assert_eq!(
            config_update_content(
                Some(&before),
                &after,
                &json!({ "name": "家里", "node_ids": ["a", "b"] })
            ),
            "已更新：名称「家里」（立即生效）、节点集（2 个，下一次连接生效）。\
             当前节点已改为「节点 B」。"
        );

        // 入参带了 DNS 但值没变：不能报「已更新 DNS」。
        assert_eq!(
            config_update_content(
                Some(&before),
                &before,
                &json!({ "dns": { "servers": ["1.1.1.1"] } })
            ),
            "参数与当前配置一致，本次未改动。"
        );

        // 节点集换空：当前节点被清空要说清。
        let cleared = json!({
            "name": "旧名字",
            "dns": { "servers": ["1.1.1.1"] },
            "tun_excludes": [],
            "current_node_id": null,
            "nodes": [],
        });
        let content = config_update_content(Some(&before), &cleared, &json!({ "node_ids": [] }));
        assert!(
            content.contains("节点集（0 个，下一次连接生效）"),
            "{content}"
        );
        assert!(
            content.contains("当前节点已清空，连接前需要先选一个节点。"),
            "{content}"
        );
    }

    /// 拿不到更新前快照时退回按入参报告，不假装知道没变化。
    #[test]
    fn config_update_content_falls_back_to_the_input_without_a_snapshot() {
        let after = json!({
            "name": "家里",
            "dns": null,
            "tun_excludes": null,
            "current_node_id": null,
            "nodes": [{ "node_id": "a", "name": "节点 A" }],
        });
        assert_eq!(
            config_update_content(None, &after, &json!({ "name": "家里" })),
            "已更新：名称「家里」（立即生效）。"
        );
    }

    /// `[1, 2]` 不能被过滤成空集静默清空节点。
    #[tokio::test]
    async fn config_update_rejects_non_string_arrays() {
        let result = not_wired_update()
            .execute(json!({ "node_ids": [1, 2] }), &context())
            .await;
        assert!(result.is_error);
        let env = envelope_of(&result);
        assert_eq!(
            env["error"]["details"]["reason"], "invalid_node_ids",
            "{env}"
        );

        let result = not_wired_update()
            .execute(json!({ "tun_excludes": ["a", 1] }), &context())
            .await;
        let env = envelope_of(&result);
        assert_eq!(
            env["error"]["details"]["reason"], "invalid_tun_excludes",
            "{env}"
        );
    }

    /// 重建结果的分支文案：回滚失败与用户断开都不能说成「已回滚」。
    #[test]
    fn rebuild_notes_match_the_actual_outcome() {
        let note = |rebuild: Value| rebuild_note(&json!({ "runtime_rebuild": rebuild }));
        assert_eq!(
            note(json!({ "status": "applied" })).unwrap(),
            "已连接，运行配置已重建（连接可能短暂中断）。"
        );
        assert_eq!(
            note(json!({ "status": "failed", "restored": true })).unwrap(),
            "重建失败，已回滚（连接可能短暂中断）。"
        );
        assert_eq!(
            note(json!({
                "status": "failed", "restored": false, "reason": "user_disconnected"
            }))
            .unwrap(),
            "重建被断开操作取消，未回滚；改动已落库，下次连接生效。"
        );
        assert_eq!(
            note(json!({
                "status": "failed", "restored": false, "reason": "replaced_by_new_connection"
            }))
            .unwrap(),
            "重建期间连接被新的操作接管，连接仍在；改动已落库，下次连接生效。"
        );
        assert_eq!(
            note(json!({ "status": "failed", "restored": false })).unwrap(),
            "重建失败，当前连接状态无法确认；改动已落库，下次连接生效。"
        );
        for reason in ["switch_in_progress", "runtime_busy", "config_missing"] {
            assert_eq!(
                note(json!({ "status": "skipped", "reason": reason })).unwrap(),
                "节点已入池，本次未重建运行配置，下次连接生效。"
            );
        }
        assert!(note(Value::Null).is_none());
    }

    /// 没有当前节点只写「未选定」，不能暗示池里没有节点。
    #[test]
    fn a_config_without_a_current_node_says_it_is_not_chosen() {
        let content = summarise_detail(&json!({
            "name": "家里",
            "nodes": [
                { "node_id": "a", "name": "节点 A", "server": "1.2.3.4", "port": 443, "source": "manual" }
            ],
            "current_node_id": null,
        }));
        assert!(content.contains("当前节点：未选定"), "{content}");
        assert!(!content.contains("没有节点"), "{content}");
    }

    /// 不可达固定一句话：Clash 原文带本地地址/端口与探测 URL，不能进 content。
    #[test]
    fn unreachable_probe_content_is_fixed_and_change_is_unknown() {
        let (summary, facts, changed) = probe_result(
            "unreachable",
            &json!({
                "status": "unreachable",
                "error": { "message": "dial tcp 127.0.0.1:58432 -> https://example.com: timeout" },
            }),
        );
        assert_eq!(summary, "节点不可达。");
        assert!(!summary.contains("127.0.0.1"), "{summary}");
        assert_eq!(facts, vec![Fact::new(FactKey::ProbeUnreachable)]);
        assert_eq!(changed, Changed::Unknown);
    }

    /// 可达只报延迟；没测成如实给原因，两者都不算「改动了什么」。
    #[test]
    fn reachable_and_untested_probes_report_no_change() {
        let (summary, _, changed) = probe_result("ok", &json!({ "latency_ms": 42 }));
        assert_eq!(summary, "节点可达，延迟 42 ms。");
        assert_eq!(changed, Changed::None);

        let (summary, facts, changed) = probe_result(
            "untested",
            &json!({ "error": { "message": "没有可用的临时端口" } }),
        );
        assert_eq!(summary, "没有可用的临时端口");
        assert_eq!(facts, vec![Fact::new(FactKey::ProbeUntested)]);
        assert_eq!(changed, Changed::None);
    }

    /// NodeSwitch 的 content 带节点名称；名称缺失时退回旧文案。
    #[test]
    fn node_switch_content_names_the_target_node() {
        assert_eq!(
            node_switch_content(&json!({
                "node_id": "n1", "node_name": "东京 01",
                "previous_node_id": "n0", "connected": true
            })),
            "已切换到节点「东京 01」（热切，连接未中断）。"
        );
        assert_eq!(
            node_switch_content(&json!({
                "node_id": "n1", "node_name": "东京 01",
                "previous_node_id": "n1", "connected": false
            })),
            "当前节点「东京 01」没有变化。"
        );
        assert_eq!(
            node_switch_content(&json!({
                "node_id": "n1", "node_name": "东京 01",
                "previous_node_id": "n0", "connected": false
            })),
            "已切换到节点「东京 01」（未连接，下次连接生效）。"
        );
        assert_eq!(
            node_switch_content(&json!({
                "node_id": "n1", "previous_node_id": "n0", "connected": true
            })),
            "已切换节点（热切，连接未中断）。"
        );
    }

    /// 跳过原因进 content 前要翻译成中文；未知值原样保留。
    #[test]
    fn import_skip_reasons_are_translated_for_the_model() {
        let outcome = import_outcome(json!({
            "imported": 0,
            "skipped": [
                { "reason": "duplicate" },
                { "reason": "malformed" },
                { "reason": "unsupported_scheme" },
                { "reason": "unsupported_method" },
                { "reason": "subscription_empty" },
                { "reason": "weird" }
            ],
            "nodes": []
        }));
        let content = outcome.summary;
        for expected in [
            "重复 × 1",
            "格式不合法 × 1",
            "不支持的链接类型 × 1",
            "不支持的加密方式 × 1",
            "链接里没有可用的节点 × 1",
            "weird × 1",
        ] {
            assert!(content.contains(expected), "缺少 {expected}：{content}");
        }
    }

    fn context() -> ToolContext {
        let dir = std::env::temp_dir();
        ToolContext {
            working_dir: dir.clone(),
            permission_mode: claurst_core::PermissionMode::BypassPermissions,
            permission_handler: Arc::new(
                crate::agent::permission_handler::AivpnPermissionHandler::new(Vec::new()),
            ),
            cost_tracker: claurst_core::CostTracker::with_model("test"),
            session_id: "config-update-test".to_string(),
            file_history: Arc::new(parking_lot::Mutex::new(
                claurst_core::file_history::FileHistory::new(),
            )),
            current_turn: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            non_interactive: true,
            mcp_manager: None,
            config: Default::default(),
            managed_agent_config: None,
            completion_notifier: None,
            pending_permissions: None,
            permission_manager: None,
            user_question_tx: None,
            cancel_token: tokio_util::sync::CancellationToken::new(),
            batch_rejection: Default::default(),
        }
    }

    fn envelope_of(result: &ToolResult) -> Value {
        result
            .metadata
            .as_ref()
            .and_then(|meta| meta.get("aivpn").cloned())
            .unwrap_or_else(|| panic!("工具结果必须带 aivpn 信封"))
    }

    fn not_wired_update() -> ConfigUpdateTool {
        ConfigUpdateTool::new(Arc::new(crate::tools::services::NotWiredServices))
    }

    #[tokio::test]
    async fn targets_is_rejected_as_an_unknown_argument() {
        let result = not_wired_update()
            .execute(json!({ "targets": ["ai"] }), &context())
            .await;
        assert!(result.is_error);
        let env = envelope_of(&result);
        assert_eq!(env["error"]["code"], "INVALID_ARGUMENT", "{env}");
        assert_eq!(
            env["error"]["details"]["reason"], "unknown_argument",
            "{env}"
        );
        assert_eq!(env["summary"], "不支持的参数 targets", "{env}");
    }

    #[tokio::test]
    async fn connect_mode_is_rejected_with_a_settings_pointer() {
        let result = not_wired_update()
            .execute(json!({ "connect_mode": "tun" }), &context())
            .await;
        assert!(result.is_error);
        let env = envelope_of(&result);
        assert_eq!(env["error"]["code"], "INVALID_ARGUMENT", "{env}");
        assert_eq!(
            env["error"]["details"]["reason"], "use_config_set_mode",
            "{env}"
        );
        assert_eq!(env["summary"], "改接管方式请到设置里切换", "{env}");
    }

    #[test]
    fn schema_keys_pass_the_key_check() {
        assert!(unknown_update_argument(&json!({
            "name": "新名字",
            "dns": {},
            "tun_excludes": [],
            "node_ids": []
        }))
        .is_none());
        // config_id 已退出工具面：多传要按未知参数拒绝，不能静默忽略。
        let error = unknown_update_argument(&json!({ "config_id": "cfg_1" }))
            .expect("config_id 必须被拒绝");
        assert_eq!(
            error.details.as_ref().unwrap()["reason"],
            "unknown_argument"
        );
        // 分流只走 RouteSetMode：这个键必须按未知参数拒绝，不能静默忽略。
        let error = unknown_update_argument(&json!({ "routing_mode": "proxy_all" }))
            .expect("routing_mode 必须被拒绝");
        assert_eq!(
            error.details.as_ref().unwrap()["reason"],
            "unknown_argument"
        );
    }

    #[tokio::test]
    async fn a_known_argument_is_not_rejected_by_the_key_check() {
        // 服务层未接线：这里只证明键校验没有误伤合法输入。
        let result = not_wired_update()
            .execute(json!({ "name": "新名字" }), &context())
            .await;
        let env = envelope_of(&result);
        assert_ne!(env["error"]["code"], "INVALID_ARGUMENT", "{env}");
    }
}
