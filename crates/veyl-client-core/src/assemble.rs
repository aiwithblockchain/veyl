//! 纯逻辑装配：结构校验、节点列表、Smart/Global 规则改写与节点选择。
//!
//! 规格来自 PC `client/pc/src-tauri/src/assemble.rs`。移动端差异：
//! - 零节点是合法配置（结构校验通过），连接时才报 `NO_NODES`；
//! - 注入的选择器 tag 由调用方传入（各端用 `<平台>-local` 形式）。
//! 本层不接隧道，也不改写入站 / experimental / log。

use serde_json::{Map, Value, json};

use crate::models::{ProxyNode, TrafficScope};

/// 这些类型不是「节点」：出口、拦截、DNS，以及两个编组出站。
const NON_NODE_TYPES: [&str; 5] = ["direct", "block", "dns", "selector", "urltest"];

/// 主客户端生成的本地选择器；有就直接复用它的语义。
const REUSABLE_SCOPE_TAG: &str = "route-local";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AssembleError {
    #[error("配置不是合法的 JSON")]
    InvalidJson,
    #[error("配置必须是一个 JSON 对象")]
    NotObject,
    #[error("配置里没有 outbounds")]
    MissingOutbounds,
    #[error("{0}")]
    Invalid(String),
    #[error("这套配置里没有可用节点")]
    NoNodes,
    #[error("找不到可切换的选择器")]
    NoSelector,
    #[error("配置里没有这个节点")]
    UnknownNode(String),
}

impl AssembleError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoNodes => "NO_NODES",
            Self::NoSelector | Self::UnknownNode(_) => "INVALID_ARGUMENT",
            _ => "CONFIG_INVALID",
        }
    }

    pub fn hint(&self) -> &'static str {
        match self {
            Self::NoNodes => "回主客户端确认账户下还有可用服务器，然后刷新。",
            Self::NoSelector => "这份配置没有可切换的节点选择器。",
            Self::UnknownNode(_) => "刷新配置后重试。",
            _ => "重新导入一次；仍然失败就联系支持或重新导出配置。",
        }
    }
}

/// 智能/全局注入的结果。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScopePlan {
    pub selector: Option<String>,
    pub direct: Option<String>,
    pub proxy: Option<String>,
}

impl ScopePlan {
    pub fn supported(&self) -> bool {
        self.selector.is_some() && self.direct.is_some() && self.proxy.is_some()
    }
}

/// 解析成 JSON 对象；不是对象直接拒绝。
pub fn parse(raw: &str) -> Result<Value, AssembleError> {
    let value: Value = serde_json::from_str(raw).map_err(|_| AssembleError::InvalidJson)?;
    if !value.is_object() {
        return Err(AssembleError::NotObject);
    }
    Ok(value)
}

/// 结构校验（iOS 技术设计 §5）。零节点合法，但零节点又带 DNS 视为无效。
pub fn validate_structure(config: &Value) -> Result<(), AssembleError> {
    let outbounds = config
        .get("outbounds")
        .and_then(Value::as_array)
        .ok_or(AssembleError::MissingOutbounds)?;
    let tags: Vec<&str> = outbounds
        .iter()
        .filter_map(|outbound| outbound.get("tag").and_then(Value::as_str))
        .collect();

    if let Some(final_tag) = config
        .get("route")
        .and_then(|route| route.get("final"))
        .and_then(Value::as_str)
    {
        if !tags.contains(&final_tag) {
            return Err(AssembleError::Invalid(format!(
                "route.final 指向了不存在的出站：{final_tag}"
            )));
        }
    }

    if let Some(rules) = config
        .get("route")
        .and_then(|route| route.get("rules"))
        .and_then(Value::as_array)
    {
        for outbound in rules
            .iter()
            .filter_map(|rule| rule.get("outbound").and_then(Value::as_str))
        {
            if !tags.contains(&outbound) {
                return Err(AssembleError::Invalid(format!(
                    "route.rules 指向了不存在的出站：{outbound}"
                )));
            }
        }
    }

    if let Some(servers) = config
        .get("dns")
        .and_then(|dns| dns.get("servers"))
        .and_then(Value::as_array)
    {
        for detour in servers
            .iter()
            .filter_map(|server| server.get("detour").and_then(Value::as_str))
        {
            if !tags.contains(&detour) {
                return Err(AssembleError::Invalid(format!(
                    "DNS 的 detour 指向了不存在的出站：{detour}"
                )));
            }
        }
    }

    if nodes_of(config).is_empty() && config.get("dns").is_some() {
        return Err(AssembleError::Invalid(
            "没有可用节点，但配置里带了 DNS".to_string(),
        ));
    }

    Ok(())
}

/// 代理节点（排除 direct / block / dns / selector / urltest）。
pub fn nodes_of(config: &Value) -> Vec<ProxyNode> {
    config
        .get("outbounds")
        .and_then(Value::as_array)
        .map(|outbounds| {
            outbounds
                .iter()
                .filter_map(|outbound| {
                    let tag = outbound.get("tag").and_then(Value::as_str)?;
                    let kind = outbound.get("type").and_then(Value::as_str)?;
                    if NON_NODE_TYPES.contains(&kind) {
                        return None;
                    }
                    Some(ProxyNode {
                        tag: tag.to_string(),
                        kind: kind.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 连接前检查：零节点在这里报 `NO_NODES`，导入阶段不拒绝。
pub fn ensure_connectable(config: &Value) -> Result<(), AssembleError> {
    if nodes_of(config).is_empty() {
        Err(AssembleError::NoNodes)
    } else {
        Ok(())
    }
}

/// 主选择器：`route.final` 指向的 selector；否则第一个 selector。
///
/// 热切换（`selectOutbound`）要传这个 selector 的 tag 作为 group，
/// 与 [`select_node`] 改写的对象保持一致。
pub fn main_selector_tag(config: &Value) -> Option<String> {
    let outbounds = config.get("outbounds")?.as_array()?;
    let final_tag = config
        .get("route")
        .and_then(|route| route.get("final"))
        .and_then(Value::as_str);
    let find = |tag: &str| {
        outbounds
            .iter()
            .find(|outbound| {
                outbound.get("tag").and_then(Value::as_str) == Some(tag)
                    && outbound.get("type").and_then(Value::as_str) == Some("selector")
            })
            .and_then(|outbound| outbound.get("tag").and_then(Value::as_str))
            .map(str::to_string)
    };
    final_tag
        .and_then(find)
        .or_else(|| {
            outbounds
                .iter()
                .find(|outbound| outbound.get("type").and_then(Value::as_str) == Some("selector"))
                .and_then(|outbound| outbound.get("tag").and_then(Value::as_str))
                .map(str::to_string)
        })
}

/// 改写主选择器的 `default`。
///
/// 主选择器：`route.final` 指向的 selector；否则第一个 selector。
/// `tag` 必须属于代理节点集合。
pub fn select_node(runtime: &mut Value, tag: &str) -> Result<(), AssembleError> {
    if !nodes_of(runtime).iter().any(|node| node.tag == tag) {
        return Err(AssembleError::UnknownNode(tag.to_string()));
    }
    let selector_tag = main_selector_tag(runtime).ok_or(AssembleError::NoSelector)?;
    let Some(map) = runtime.as_object_mut() else {
        return Err(AssembleError::NotObject);
    };
    let outbounds = map
        .get_mut("outbounds")
        .and_then(Value::as_array_mut)
        .ok_or(AssembleError::MissingOutbounds)?;

    let selector = outbounds
        .iter_mut()
        .find(|outbound| outbound.get("tag").and_then(Value::as_str) == Some(selector_tag.as_str()))
        .ok_or(AssembleError::NoSelector)?;
    let object = selector
        .as_object_mut()
        .ok_or_else(|| AssembleError::Invalid("选择器不是 JSON 对象".to_string()))?;
    object.insert("default".into(), Value::String(tag.to_string()));
    Ok(())
}

/// 只分析不改写：界面据此决定「流量范围」控件是否可用。
///
/// `scope_tag` 是各端要注入的选择器 tag，用来判断配置里是否已有可复用的选择器。
pub fn scope_support(config: &Value, scope_tag: &str) -> bool {
    let (Some(direct), Some(proxy)) = (direct_tag(config), proxy_tag(config)) else {
        return false;
    };
    let final_tag = config
        .get("route")
        .and_then(|route| route.get("final"))
        .and_then(Value::as_str);
    let final_is_direct_or_missing = final_tag.map(|tag| tag == direct).unwrap_or(true);
    let has_rewritable = rules_of(config)
        .iter()
        .any(|rule| is_rewritable_direct_rule(rule, &direct));
    let has_existing = config
        .get("outbounds")
        .and_then(Value::as_array)
        .map(|outbounds| existing_scope_selector(outbounds, &direct, &proxy, scope_tag).is_some())
        .unwrap_or(false);
    final_is_direct_or_missing || has_rewritable || has_existing
}

/// 只分析不改写：返回这次装配会用的选择器与目标。
pub fn scope_plan(config: &Value, scope: TrafficScope, scope_tag: &str) -> ScopePlan {
    let mut probe = config.clone();
    inject_scope(&mut probe, scope, scope_tag)
}

fn rules_of(config: &Value) -> &[Value] {
    config
        .get("route")
        .and_then(|route| route.get("rules"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn direct_tag(config: &Value) -> Option<String> {
    config
        .get("outbounds")
        .and_then(Value::as_array)?
        .iter()
        .find(|outbound| outbound.get("type").and_then(Value::as_str) == Some("direct"))
        .and_then(|outbound| outbound.get("tag").and_then(Value::as_str))
        .map(str::to_string)
}

fn outbound_kind<'a>(outbounds: &'a [Value], tag: &str) -> Option<&'a str> {
    outbounds
        .iter()
        .find(|outbound| outbound.get("tag").and_then(Value::as_str) == Some(tag))
        .and_then(|outbound| outbound.get("type").and_then(Value::as_str))
}

/// 全局模式下「走节点」的目标：优先 `route.final` 指向的非 direct 出站，
/// 其次第一个 selector，最后第一个真正的节点。
fn proxy_tag(config: &Value) -> Option<String> {
    let outbounds = config.get("outbounds")?.as_array()?;
    if let Some(final_tag) = config
        .get("route")
        .and_then(|route| route.get("final"))
        .and_then(Value::as_str)
    {
        if let Some(kind) = outbound_kind(outbounds, final_tag) {
            if kind != "direct" && kind != "block" && kind != "dns" {
                return Some(final_tag.to_string());
            }
        }
    }
    outbounds
        .iter()
        .find(|outbound| outbound.get("type").and_then(Value::as_str) == Some("selector"))
        .and_then(|outbound| outbound.get("tag").and_then(Value::as_str))
        .map(str::to_string)
        .or_else(|| {
            outbounds
                .iter()
                .find(|outbound| {
                    outbound
                        .get("type")
                        .and_then(Value::as_str)
                        .map(|kind| !NON_NODE_TYPES.contains(&kind))
                        .unwrap_or(false)
                })
                .and_then(|outbound| outbound.get("tag").and_then(Value::as_str))
                .map(str::to_string)
        })
}

/// 主客户端生成的 `route-local` 若是 [direct, proxy]，直接复用；
/// 调用方自己的 `scope_tag` 同名且形状正确时同样复用。
fn existing_scope_selector(
    outbounds: &[Value],
    direct: &str,
    proxy: &str,
    scope_tag: &str,
) -> Option<String> {
    outbounds.iter().find_map(|outbound| {
        if outbound.get("type").and_then(Value::as_str) != Some("selector") {
            return None;
        }
        let tag = outbound.get("tag").and_then(Value::as_str)?;
        if tag != REUSABLE_SCOPE_TAG && tag != scope_tag {
            return None;
        }
        let members = outbound.get("outbounds").and_then(Value::as_array)?;
        let has = |wanted: &str| members.iter().any(|member| member.as_str() == Some(wanted));
        (has(direct) && has(proxy)).then(|| tag.to_string())
    })
}

fn unique_scope_tag(outbounds: &[Value], scope_tag: &str) -> String {
    let taken = |tag: &str| {
        outbounds
            .iter()
            .any(|outbound| outbound.get("tag").and_then(Value::as_str) == Some(tag))
    };
    if !taken(scope_tag) {
        return scope_tag.to_string();
    }
    for index in 2..1000 {
        let tag = format!("{scope_tag}-{index}");
        if !taken(&tag) {
            return tag;
        }
    }
    format!("{scope_tag}-{}", uuid::Uuid::new_v4())
}

/// 只改「分流类」的直连规则：带 `rule_set` 或域名条件的那种。
///
/// 私网、DNS 控制面（如 `223.5.5.5/32`）、进程、入站、reject/sniff/hijack-dns
/// 在全局模式下也必须保持原样——否则局域网或 DNS 会被绕进隧道。
fn is_rewritable_direct_rule(rule: &Value, direct: &str) -> bool {
    let Some(object) = rule.as_object() else {
        return false;
    };
    if object.get("outbound").and_then(Value::as_str) != Some(direct) {
        return false;
    }
    if let Some(action) = object.get("action").and_then(Value::as_str) {
        if action != "route" {
            return false;
        }
    }
    let has_rule_set = object
        .get("rule_set")
        .map(|value| {
            value
                .as_array()
                .map(|entries| !entries.is_empty())
                .unwrap_or(true)
        })
        .unwrap_or(false);
    let has_domain = ["domain", "domain_suffix", "domain_keyword"]
        .iter()
        .any(|key| object.get(*key).is_some());
    has_rule_set || has_domain
}

/// 注入（或复用）本地选择器并改写分流规则。`ScopePlan` 告诉调用方用了谁。
pub fn inject_scope(runtime: &mut Value, scope: TrafficScope, scope_tag: &str) -> ScopePlan {
    // 没有可改的分流规则、final 也不是 direct 时，智能与全局等价。
    if !scope_support(runtime, scope_tag) {
        return ScopePlan::default();
    }
    let (Some(direct), Some(proxy)) = (direct_tag(runtime), proxy_tag(runtime)) else {
        return ScopePlan::default();
    };
    let target = match scope {
        TrafficScope::Smart => direct.clone(),
        TrafficScope::Global => proxy.clone(),
    };

    let Some(map) = runtime.as_object_mut() else {
        return ScopePlan::default();
    };

    let selector = {
        let Some(outbounds) = map.get_mut("outbounds").and_then(Value::as_array_mut) else {
            return ScopePlan::default();
        };
        match existing_scope_selector(outbounds, &direct, &proxy, scope_tag) {
            Some(tag) => {
                if let Some(object) = outbounds
                    .iter_mut()
                    .find(|outbound| {
                        outbound.get("tag").and_then(Value::as_str) == Some(tag.as_str())
                    })
                    .and_then(Value::as_object_mut)
                {
                    object.insert("default".into(), Value::String(target));
                }
                tag
            }
            None => {
                let tag = unique_scope_tag(outbounds, scope_tag);
                outbounds.push(json!({
                    "type": "selector",
                    "tag": tag,
                    "outbounds": [direct.clone(), proxy.clone()],
                    "default": target,
                }));
                tag
            }
        }
    };

    let route = map
        .entry("route")
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(route) = route.as_object_mut() {
        let final_tag = route
            .get("final")
            .and_then(Value::as_str)
            .map(str::to_string);
        let entries = route
            .entry("rules")
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(entries) = entries.as_array_mut() {
            for rule in entries.iter_mut() {
                if is_rewritable_direct_rule(rule, &direct) {
                    if let Some(object) = rule.as_object_mut() {
                        object.insert("outbound".into(), Value::String(selector.clone()));
                    }
                }
            }
            // final 指向 direct（或没有 final）时补一条兜底，全局才有可走的路。
            if final_tag
                .as_deref()
                .map(|tag| tag == direct)
                .unwrap_or(true)
            {
                entries.push(json!({ "outbound": selector.clone() }));
            }
        }
    }

    ScopePlan {
        selector: Some(selector),
        direct: Some(direct),
        proxy: Some(proxy),
    }
}

/// 拒绝要出海的 QUIC。节点 UDP 没有回包时，客户端会一直等 QUIC 而不回退 TCP
/// （Windows 2026-11-20、Android 2026-12-05 真机同现象：连上了但视频打不开）。
/// 规则放在所有分流之后：国内/内网直连命中的 QUIC 不受影响，只有落到
/// `final` 为代理的 QUIC 被拒，客户端随即改走 TCP。幂等。
///
/// 前提：入站 sniffer 含 `quic`，否则规则匹配不到任何连接。各端模板都带，
/// 换模板时别漏。
fn ensure_quic_reject_rule(runtime: &mut Value) {
    let direct = direct_tag(runtime);
    let final_tag = runtime
        .get("route")
        .and_then(|route| route.get("final"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let Some(final_tag) = final_tag else {
        return;
    };
    // 纯直连配置没有要出海的流量，不拦。
    if Some(&final_tag) == direct.as_ref() {
        return;
    }
    let Some(route) = runtime.get_mut("route").and_then(Value::as_object_mut) else {
        return;
    };
    let rules = route
        .entry("rules")
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(rules) = rules.as_array_mut() else {
        return;
    };
    let exists = rules.iter().any(|rule| {
        rule.get("protocol").and_then(Value::as_str) == Some("quic")
            && rule.get("action").and_then(Value::as_str) == Some("reject")
    });
    if !exists {
        rules.push(json!({ "protocol": "quic", "action": "reject" }));
    }
}

/// 生成交给宿主的最终配置：丢弃 `experimental`、`log` 固定 warn，
/// 应用 Smart/Global 注入与节点选择。节点偏好过期时保持模板默认，不阻断连接。
pub fn runtime_config(
    config: &Value,
    scope: TrafficScope,
    selected_node: Option<&str>,
    scope_tag: &str,
) -> String {
    let mut runtime = config.clone();
    if let Some(map) = runtime.as_object_mut() {
        map.remove("experimental");
        map.insert("log".into(), json!({"level": "warn"}));
    }
    let _ = inject_scope(&mut runtime, scope, scope_tag);
    ensure_quic_reject_rule(&mut runtime);
    if let Some(tag) = selected_node {
        let _ = select_node(&mut runtime, tag);
    }
    serde_json::to_string(&runtime).unwrap_or_else(|_| "{}".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用注入 tag；各端实际值由壳传入。
    const TAG: &str = "veyl-test-local";

    fn sample() -> Value {
        json!({
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": ["node-a", "node-b"], "default": "node-a"},
                {"type": "vless", "tag": "node-a", "server": "a.example.com", "server_port": 443},
                {"type": "hysteria2", "tag": "node-b", "server": "b.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {
                "final": "proxy",
                "rules": [{"outbound": "proxy", "domain_suffix": [".example.com"]}]
            },
            "dns": {
                "servers": [
                    {"tag": "dns-remote", "address": "https://1.1.1.1/dns-query", "detour": "proxy"}
                ]
            }
        })
    }

    fn scoped() -> Value {
        json!({
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": ["node-a"], "default": "node-a"},
                {"type": "vless", "tag": "node-a", "server": "a.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {
                "final": "proxy",
                "rule_set": [{"type": "remote", "tag": "geosite-cn", "url": "https://example.com/g.srs"}],
                "rules": [
                    {"action": "sniff", "sniffer": ["http", "tls"], "timeout": "300ms"},
                    {"action": "hijack-dns", "protocol": "dns"},
                    {"action": "route", "ip_cidr": ["223.5.5.5/32"], "outbound": "direct"},
                    {"action": "route", "rule_set": ["geosite-cn"], "outbound": "direct"},
                    {"action": "route", "ip_is_private": true, "outbound": "direct"}
                ]
            }
        })
    }

    fn selector_of<'a>(runtime: &'a Value, tag: &str) -> &'a Value {
        runtime["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|outbound| outbound["tag"] == tag)
            .unwrap()
    }

    // -----------------------------------------------------------------------
    // 结构校验
    // -----------------------------------------------------------------------

    #[test]
    fn zero_nodes_pass_structure_but_cannot_connect() {
        let config = json!({
            "outbounds": [{"type": "direct", "tag": "direct"}],
            "route": {"final": "direct"}
        });
        validate_structure(&config).unwrap();
        assert!(matches!(
            ensure_connectable(&config),
            Err(AssembleError::NoNodes)
        ));
    }

    #[test]
    fn zero_nodes_with_dns_is_rejected() {
        let config = json!({
            "outbounds": [{"type": "direct", "tag": "direct"}],
            "dns": {"servers": []}
        });
        let error = validate_structure(&config).unwrap_err();
        assert!(error.to_string().contains("没有可用节点"), "{error}");
    }

    #[test]
    fn dangling_route_final_is_rejected() {
        let mut config = sample();
        config["route"]["final"] = json!("missing");
        let error = validate_structure(&config).unwrap_err();
        assert!(error.to_string().contains("route.final"), "{error}");
    }

    #[test]
    fn dangling_rule_outbound_is_rejected() {
        let mut config = sample();
        config["route"]["rules"][0]["outbound"] = json!("missing");
        let error = validate_structure(&config).unwrap_err();
        assert!(error.to_string().contains("route.rules"), "{error}");
    }

    #[test]
    fn dangling_dns_detour_is_rejected() {
        let mut config = sample();
        config["dns"]["servers"][0]["detour"] = json!("missing");
        let error = validate_structure(&config).unwrap_err();
        assert!(error.to_string().contains("detour"), "{error}");
    }

    #[test]
    fn missing_outbounds_is_rejected() {
        let error = validate_structure(&json!({"dns": {}})).unwrap_err();
        assert!(error.to_string().contains("outbounds"), "{error}");
    }

    #[test]
    fn parse_rejects_non_objects() {
        assert!(matches!(parse("[]"), Err(AssembleError::NotObject)));
        assert!(matches!(parse("not json"), Err(AssembleError::InvalidJson)));
        assert!(parse("{}").unwrap().is_object());
    }

    #[test]
    fn counts_only_proxy_nodes() {
        let nodes = nodes_of(&sample());
        let tags: Vec<&str> = nodes.iter().map(|node| node.tag.as_str()).collect();
        assert_eq!(tags, vec!["node-a", "node-b"]);
        assert_eq!(nodes[0].kind, "vless");
    }

    #[test]
    fn a_node_config_is_connectable() {
        assert!(ensure_connectable(&sample()).is_ok());
    }

    // -----------------------------------------------------------------------
    // 流量范围
    // -----------------------------------------------------------------------

    #[test]
    fn smart_rewrites_only_split_rules_to_direct() {
        let mut runtime = scoped();
        let plan = inject_scope(&mut runtime, TrafficScope::Smart, TAG);
        assert!(plan.supported());
        assert_eq!(plan.selector.as_deref(), Some(TAG));

        let selector = selector_of(&runtime, TAG);
        assert_eq!(selector["type"], "selector");
        assert_eq!(selector["outbounds"], json!(["direct", "proxy"]));
        assert_eq!(selector["default"], "direct");

        let rules = runtime["route"]["rules"].as_array().unwrap();
        assert_eq!(rules[0]["action"], "sniff");
        assert_eq!(rules[1]["action"], "hijack-dns");
        assert_eq!(rules[2]["outbound"], "direct");
        assert_eq!(rules[3]["outbound"], TAG);
        assert_eq!(rules[4]["outbound"], "direct");
        // final 已是 proxy，不追加兜底。
        assert_eq!(runtime["route"]["final"], "proxy");
        assert_eq!(rules.len(), 5);
    }

    #[test]
    fn global_defaults_the_local_selector_to_the_proxy() {
        let mut runtime = scoped();
        let plan = inject_scope(&mut runtime, TrafficScope::Global, TAG);
        let selector = selector_of(&runtime, plan.selector.as_deref().unwrap());
        assert_eq!(selector["default"], "proxy");
        let rules = runtime["route"]["rules"].as_array().unwrap();
        assert_eq!(rules[3]["outbound"], TAG);
    }

    #[test]
    fn private_and_dns_control_rules_stay_direct() {
        let mut runtime = scoped();
        inject_scope(&mut runtime, TrafficScope::Global, TAG);
        let rules = runtime["route"]["rules"].as_array().unwrap();
        // 223.5.5.5/32 与 ip_is_private 必须保持直连。
        assert_eq!(rules[2]["outbound"], "direct");
        assert_eq!(rules[4]["outbound"], "direct");
    }

    #[test]
    fn an_existing_route_local_selector_is_reused() {
        let mut runtime = scoped();
        runtime["outbounds"].as_array_mut().unwrap().push(json!({
            "type": "selector",
            "tag": "route-local",
            "outbounds": ["direct", "proxy"],
            "default": "direct"
        }));
        runtime["route"]["rules"][3]["outbound"] = json!("route-local");

        let plan = inject_scope(&mut runtime, TrafficScope::Global, TAG);
        assert_eq!(plan.selector.as_deref(), Some("route-local"));
        assert_eq!(selector_of(&runtime, "route-local")["default"], "proxy");
        let injected = runtime["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|outbound| outbound["tag"] == TAG)
            .count();
        assert_eq!(injected, 0);
    }

    #[test]
    fn an_existing_selector_with_the_caller_tag_is_reused() {
        let mut runtime = scoped();
        runtime["outbounds"].as_array_mut().unwrap().push(json!({
            "type": "selector",
            "tag": TAG,
            "outbounds": ["direct", "proxy"],
            "default": "direct"
        }));

        let plan = inject_scope(&mut runtime, TrafficScope::Global, TAG);
        assert_eq!(plan.selector.as_deref(), Some(TAG));

        let selectors: Vec<&Value> = runtime["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|outbound| outbound["tag"] == TAG)
            .collect();
        assert_eq!(selectors.len(), 1, "不应再注入同 tag 的选择器");
        assert_eq!(selectors[0]["outbounds"], json!(["direct", "proxy"]));
        assert_eq!(selectors[0]["default"], "proxy");
    }

    #[test]
    fn duplicate_scope_tag_gets_a_suffix() {
        let mut runtime = scoped();
        runtime["outbounds"].as_array_mut().unwrap().push(json!({
            "type": "selector",
            "tag": TAG,
            "outbounds": ["node-a"],
            "default": "node-a"
        }));
        let plan = inject_scope(&mut runtime, TrafficScope::Global, TAG);
        assert_eq!(plan.selector.as_deref(), Some("veyl-test-local-2"));

        let original = runtime["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|outbound| outbound["tag"] == TAG)
            .unwrap();
        assert_eq!(original["outbounds"], json!(["node-a"]));
        assert_eq!(original["default"], "node-a");
    }

    #[test]
    fn a_direct_final_gets_a_fallback_rule() {
        let mut runtime = scoped();
        runtime["route"]["final"] = json!("direct");
        let plan = inject_scope(&mut runtime, TrafficScope::Global, TAG);
        let selector = plan.selector.clone().unwrap();
        let rules = runtime["route"]["rules"].as_array().unwrap();
        assert_eq!(rules.last().unwrap()["outbound"], selector);
        // final 仍是 direct，兜底规则负责把未匹配流量交给选择器。
        assert_eq!(runtime["route"]["final"], "direct");
    }

    #[test]
    fn a_missing_final_gets_a_fallback_rule() {
        let mut runtime = scoped();
        runtime["route"].as_object_mut().unwrap().remove("final");
        let plan = inject_scope(&mut runtime, TrafficScope::Global, TAG);
        assert!(plan.supported());
        let selector = plan.selector.clone().unwrap();
        let rules = runtime["route"]["rules"].as_array().unwrap();
        assert_eq!(rules.last().unwrap()["outbound"], selector);
    }

    #[test]
    fn a_config_without_split_rules_is_unsupported() {
        assert!(!scope_support(&sample(), TAG));
        let mut runtime = sample();
        let original = runtime["outbounds"].clone();
        let plan = inject_scope(&mut runtime, TrafficScope::Global, TAG);
        assert!(!plan.supported());
        assert_eq!(runtime["outbounds"], original);
    }

    #[test]
    fn scope_plan_does_not_mutate_the_input() {
        let config = scoped();
        let before = config.clone();
        let plan = scope_plan(&config, TrafficScope::Global, TAG);
        assert!(plan.supported());
        assert_eq!(config, before);
    }

    // -----------------------------------------------------------------------
    // 交给宿主的最终配置
    // -----------------------------------------------------------------------

    #[test]
    fn runtime_config_drops_experimental_and_sets_log() {
        let mut config = sample();
        config["experimental"] = json!({"cache_file": {"enabled": true}});
        config["log"] = json!({"level": "info"});
        let output = runtime_config(&config, TrafficScope::Global, Some("node-b"), TAG);
        let value: Value = serde_json::from_str(&output).unwrap();
        assert!(value.get("experimental").is_none());
        assert_eq!(value["log"], json!({"level": "warn"}));
        // sample 没有可注入的分流规则；节点选择仍作用在主选择器上。
        assert_eq!(selector_of(&value, "proxy")["default"], "node-b");
    }

    #[test]
    fn runtime_config_applies_scope_and_node_selection() {
        let output = runtime_config(&scoped(), TrafficScope::Smart, Some("node-a"), TAG);
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(selector_of(&value, TAG)["default"], "direct");
        assert_eq!(selector_of(&value, "proxy")["default"], "node-a");
    }

    #[test]
    fn runtime_config_ignores_a_stale_selected_node() {
        let output = runtime_config(&sample(), TrafficScope::Smart, Some("missing"), TAG);
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(selector_of(&value, "proxy")["default"], "node-a");
    }

    #[test]
    fn runtime_config_rejects_proxy_bound_quic() {
        let output = runtime_config(&scoped(), TrafficScope::Smart, None, TAG);
        let value: Value = serde_json::from_str(&output).unwrap();
        let rules = value["route"]["rules"].as_array().unwrap();
        assert_eq!(rules.last().unwrap()["protocol"], "quic");
        assert_eq!(rules.last().unwrap()["action"], "reject");
    }

    #[test]
    fn runtime_config_keeps_quic_when_everything_is_direct() {
        let mut config = scoped();
        config["route"]["final"] = json!("direct");
        let output = runtime_config(&config, TrafficScope::Smart, None, TAG);
        let value: Value = serde_json::from_str(&output).unwrap();
        assert!(
            value["route"]["rules"]
                .as_array()
                .unwrap()
                .iter()
                .all(|rule| rule["protocol"] != "quic"),
            "纯直连配置不拦 QUIC"
        );
    }

    #[test]
    fn runtime_config_does_not_duplicate_the_quic_reject() {
        let mut config = scoped();
        config["route"]["rules"]
            .as_array_mut()
            .unwrap()
            .push(json!({"protocol": "quic", "action": "reject"}));
        let output = runtime_config(&config, TrafficScope::Smart, None, TAG);
        let value: Value = serde_json::from_str(&output).unwrap();
        let count = value["route"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|rule| rule["protocol"] == "quic" && rule["action"] == "reject")
            .count();
        assert_eq!(count, 1);
    }

    // -----------------------------------------------------------------------
    // 节点选择
    // -----------------------------------------------------------------------

    #[test]
    fn main_selector_prefers_the_final_selector() {
        let config = json!({
            "outbounds": [
                {"type": "selector", "tag": "other", "outbounds": ["node-a"]},
                {"type": "selector", "tag": "proxy", "outbounds": ["node-a"]},
                {"type": "vless", "tag": "node-a"}
            ],
            "route": {"final": "proxy"}
        });
        assert_eq!(main_selector_tag(&config).as_deref(), Some("proxy"));
    }

    #[test]
    fn main_selector_falls_back_to_the_first_selector() {
        let config = json!({
            "outbounds": [
                {"type": "vless", "tag": "node-a"},
                {"type": "selector", "tag": "proxy", "outbounds": ["node-a"]}
            ]
        });
        assert_eq!(main_selector_tag(&config).as_deref(), Some("proxy"));
        assert_eq!(
            main_selector_tag(&json!({"outbounds": [{"type": "vless", "tag": "node-a"}]})),
            None
        );
    }

    #[test]
    fn selects_the_selector_pointed_to_by_final() {
        let mut runtime = sample();
        select_node(&mut runtime, "node-b").unwrap();
        assert_eq!(selector_of(&runtime, "proxy")["default"], "node-b");
    }

    #[test]
    fn falls_back_to_the_first_selector() {
        let mut runtime = sample();
        runtime["route"].as_object_mut().unwrap().remove("final");
        select_node(&mut runtime, "node-b").unwrap();
        assert_eq!(selector_of(&runtime, "proxy")["default"], "node-b");
    }

    #[test]
    fn rejects_an_unknown_node() {
        let mut runtime = sample();
        assert!(matches!(
            select_node(&mut runtime, "missing"),
            Err(AssembleError::UnknownNode(_))
        ));
    }

    #[test]
    fn errors_when_there_is_no_selector() {
        let mut runtime = json!({
            "outbounds": [{"type": "vless", "tag": "node-a"}],
            "route": {"final": "node-a"}
        });
        assert!(matches!(
            select_node(&mut runtime, "node-a"),
            Err(AssembleError::NoSelector)
        ));
    }
}
