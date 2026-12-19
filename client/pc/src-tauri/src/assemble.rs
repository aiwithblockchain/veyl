//! 把服务端下发的 sing-box 配置装配成 veyl-cli 自己的运行时配置。
//!
//! 规则见 `docs/design/client-apps/design.md`「配置装配」：**只改必须改的三处**
//! （`inbounds`、`experimental`、`log`），其余字段原样保留——服务端模板已经过
//! 真机验收（TUN、DNS、规则顺序都踩过坑），自己重拼会丢掉那些结论。
//!
//! 动态值（Clash API 端口与 secret）由调用方传入：连接时重新分配，**不能**
//! 把某次分配的端口当成持久真值。

use serde_json::{json, Map, Value};

use crate::error::{AppError, AppResult};
use crate::models::{ConnectMode, NodeBrief, TrafficScope};
use crate::platform;

/// `outbounds` 里这些类型不是「节点」：出口、拦截、DNS，以及两个把别人编组的
/// 出站（selector / urltest）。节点数指真正能承载流量的节点。
const NON_NODE_TYPES: [&str; 5] = ["direct", "block", "dns", "selector", "urltest"];

/// 流量范围注入的选择器 tag。已存在同名 tag 时加后缀。
pub const SCOPE_SELECTOR_TAG: &str = "veyl-cli-local";
/// 主客户端生成的本地选择器；有就直接复用它的语义。
const REUSABLE_SCOPE_TAGS: [&str; 2] = ["route-local", SCOPE_SELECTOR_TAG];

pub struct ConnectParams {
    pub clash_port: u16,
    pub clash_secret: String,
    pub mode: ConnectMode,
    pub scope: TrafficScope,
    /// system proxy 模式的 mixed 入站端口；TUN 模式不需要。
    pub mixed_port: Option<u16>,
}

/// 智能/全局注入的结果。`selector` 是切换时 PUT 的目标。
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

#[derive(Debug)]
pub struct Assembled {
    pub runtime: Value,
    pub nodes: Vec<NodeBrief>,
    pub scope: ScopePlan,
}

/// 解析成 JSON 对象；不是对象直接拒绝。
pub fn parse(raw: &str) -> AppResult<Value> {
    let value: Value = serde_json::from_str(raw).map_err(|error| {
        AppError::new("CONFIG_INVALID", format!("配置不是合法 JSON：{error}"))
            .with_hint("重新导入一份 sing-box 配置。")
    })?;
    if !value.is_object() {
        return Err(AppError::new("CONFIG_INVALID", "配置必须是一个 JSON 对象")
            .with_hint("重新导入一份 sing-box 配置。"));
    }
    Ok(value)
}

/// 结构校验（§3.2 的第一道门）。零节点允许导入，但不允许带 DNS。
pub fn validate_structure(config: &Value) -> AppResult<()> {
    let outbounds = config
        .get("outbounds")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            AppError::new("CONFIG_INVALID", "配置里没有 outbounds")
                .with_hint("重新导入一份 sing-box 配置。")
        })?;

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
            return Err(AppError::new(
                "CONFIG_INVALID",
                format!("route.final 指向了不存在的出站：{final_tag}"),
            )
            .with_hint("这份配置在服务端就已经不一致，联系支持或重新导出。"));
        }
    }

    // 规则里的 outbound 同样必须是存在的出站：没有内核时这是最后一道网。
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
                return Err(AppError::new(
                    "CONFIG_INVALID",
                    format!("route.rules 指向了不存在的出站：{outbound}"),
                )
                .with_hint("这份配置在服务端就已经不一致，联系支持或重新导出。"));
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
                return Err(AppError::new(
                    "CONFIG_INVALID",
                    format!("DNS 的 detour 指向了不存在的出站：{detour}"),
                )
                .with_hint("这份配置在服务端就已经不一致，联系支持或重新导出。"));
            }
        }
    }

    if nodes_of(config).is_empty() && config.get("dns").is_some() {
        return Err(AppError::new(
            "CONFIG_INVALID",
            "没有可用节点，但配置里带了 DNS",
        )
        .with_hint("回主客户端确认账户下还有可用服务器。"));
    }

    Ok(())
}

/// 代理节点（排除 direct / block / dns）。
pub fn nodes_of(config: &Value) -> Vec<NodeBrief> {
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
                    Some(NodeBrief {
                        tag: tag.to_string(),
                        kind: kind.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 装配。零节点时返回错误——没有代理出站的配置不能启动。
pub fn assemble(config: &Value, params: &ConnectParams) -> AppResult<Assembled> {
    validate_structure(config)?;

    let nodes = nodes_of(config);
    if nodes.is_empty() {
        return Err(AppError::new("NO_NODES", "这套配置里没有可用节点")
            .with_hint("回主客户端确认账户下还有可用服务器，然后刷新。"));
    }

    let mut runtime = config.clone();
    let object = runtime
        .as_object_mut()
        .ok_or_else(|| AppError::new("CONFIG_INVALID", "配置必须是一个 JSON 对象"))?;

    let inbounds = match params.mode {
        ConnectMode::Tun => vec![tun_inbound(config)],
        ConnectMode::SystemProxy => {
            let port = params.mixed_port.ok_or_else(|| {
                AppError::internal("system proxy 模式缺少 mixed 端口").with_hint("重试一次。")
            })?;
            vec![mixed_inbound(port)]
        }
    };
    object.insert("inbounds".into(), Value::Array(inbounds));
    object.insert("experimental".into(), clash_api(params));
    object.insert(
        "log".into(),
        json!({"level": "warn", "timestamp": true}),
    );

    let route = object
        .entry("route")
        .or_insert_with(|| Value::Object(Map::new()));
    if params.mode == ConnectMode::Tun {
        // 没有它，TUN 不接管默认路由：表现是「已连接但流量为 0」。
        // system proxy 模式不碰路由接管。
        if let Some(route) = route.as_object_mut() {
            route.insert("auto_detect_interface".into(), Value::Bool(true));
        }
    }

    // 智能/全局共用同一份规则结构；只差本地选择器的默认项。
    let scope = inject_scope(&mut runtime, params.scope);

    Ok(Assembled {
        runtime,
        nodes,
        scope,
    })
}

/// system proxy 模式的入站：只监听回环的 mixed（HTTP + SOCKS）。
fn mixed_inbound(port: u16) -> Value {
    json!({
        "type": "mixed",
        "tag": "mixed-in",
        "listen": platform::CLASH_LISTEN,
        "listen_port": port,
    })
}

// ---------------------------------------------------------------------------
// 流量范围：智能 / 全局
// ---------------------------------------------------------------------------

/// 只分析不改写：界面据此决定「流量范围」控件是否可用。
pub fn scope_support(config: &Value) -> bool {
    let (Some(direct), Some(proxy)) = (direct_tag(config), proxy_tag(config)) else {
        return false;
    };
    let final_tag = config
        .get("route")
        .and_then(|route| route.get("final"))
        .and_then(Value::as_str);
    // final 是 direct / 缺失时，全局模式靠兜底规则也能生效。
    let final_is_direct_or_missing = final_tag.map(|tag| tag == direct).unwrap_or(true);
    let has_rewritable = rules_of(config)
        .iter()
        .any(|rule| is_rewritable_direct_rule(rule, &direct));
    // 规则已经指向一个可复用的本地选择器（主客户端导出的配置）时也算支持。
    let has_existing = config
        .get("outbounds")
        .and_then(Value::as_array)
        .map(|outbounds| existing_scope_selector(outbounds, &direct, &proxy).is_some())
        .unwrap_or(false);
    final_is_direct_or_missing || has_rewritable || has_existing
}

/// 只分析不改写：返回这次装配会用的选择器与目标（给接手隧道、界面判断用）。
pub fn scope_plan(config: &Value, scope: TrafficScope) -> ScopePlan {
    let mut probe = config.clone();
    inject_scope(&mut probe, scope)
}

fn rules_of(config: &Value) -> &[Value] {
    config
        .get("route")
        .and_then(|route| route.get("rules"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// 配置里的直连出口 tag：唤醒探活靠它分辨「节点不可用」与「链路没起来」。
pub fn direct_tag(config: &Value) -> Option<String> {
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

/// 配置自带的默认节点：没有记住任何节点时，内核实际会用的那一个。
///
/// selector 的选法与连接/切节点一致（`connection::selector_of`：`route.final`
/// 指向的优先，其次第一个 selector），再按内核在该 selector 里的默认项取：
/// `default`（必须是真正的节点）→ 该 selector 的第一个节点成员 →
/// `route.final` 本身是节点 → 节点列表第一个。注入的 scope selector 成员是
/// direct / proxy，不是节点 tag，因此不会被误选。
pub fn default_node(config: &Value) -> Option<String> {
    let nodes = nodes_of(config);
    if nodes.is_empty() {
        return None;
    }
    let is_node = |tag: &str| nodes.iter().any(|node| node.tag == tag);

    if let Some(selector) = crate::connection::selector_of(config) {
        let outbound = config
            .get("outbounds")
            .and_then(Value::as_array)
            .and_then(|outbounds| {
                outbounds.iter().find(|outbound| {
                    outbound.get("tag").and_then(Value::as_str) == Some(selector.as_str())
                })
            });
        if let Some(outbound) = outbound {
            if let Some(tag) = outbound.get("default").and_then(Value::as_str) {
                if is_node(tag) {
                    return Some(tag.to_string());
                }
            }
            if let Some(tag) = outbound
                .get("outbounds")
                .and_then(Value::as_array)
                .and_then(|members| {
                    members
                        .iter()
                        .filter_map(Value::as_str)
                        .find(|member| is_node(member))
                })
            {
                return Some(tag.to_string());
            }
        }
    }

    if let Some(final_tag) = config
        .get("route")
        .and_then(|route| route.get("final"))
        .and_then(Value::as_str)
    {
        if is_node(final_tag) {
            return Some(final_tag.to_string());
        }
    }
    nodes.first().map(|node| node.tag.clone())
}

/// 主客户端生成的 `route-local` 若是 [direct, proxy]，直接复用。
fn existing_scope_selector(outbounds: &[Value], direct: &str, proxy: &str) -> Option<String> {
    outbounds.iter().find_map(|outbound| {
        if outbound.get("type").and_then(Value::as_str) != Some("selector") {
            return None;
        }
        let tag = outbound.get("tag").and_then(Value::as_str)?;
        if !REUSABLE_SCOPE_TAGS.contains(&tag) {
            return None;
        }
        let members = outbound.get("outbounds").and_then(Value::as_array)?;
        let has = |wanted: &str| members.iter().any(|member| member.as_str() == Some(wanted));
        (has(direct) && has(proxy)).then(|| tag.to_string())
    })
}

fn unique_scope_tag(outbounds: &[Value]) -> String {
    let taken = |tag: &str| {
        outbounds
            .iter()
            .any(|outbound| outbound.get("tag").and_then(Value::as_str) == Some(tag))
    };
    if !taken(SCOPE_SELECTOR_TAG) {
        return SCOPE_SELECTOR_TAG.to_string();
    }
    for index in 2..100 {
        let tag = format!("{SCOPE_SELECTOR_TAG}-{index}");
        if !taken(&tag) {
            return tag;
        }
    }
    format!("{SCOPE_SELECTOR_TAG}-{}", rand::random::<u16>())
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

fn inject_scope(runtime: &mut Value, scope: TrafficScope) -> ScopePlan {
    // 没有可改的分流规则、final 也不是 direct 时，智能与全局等价：
    // 不注入选择器，保持配置原样。
    if !scope_support(runtime) {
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
        match existing_scope_selector(outbounds, &direct, &proxy) {
            Some(tag) => {
                // 复用：把默认项覆盖成本次 scope 的目标。
                if let Some(object) = outbounds
                    .iter_mut()
                    .find(|outbound| outbound.get("tag").and_then(Value::as_str) == Some(tag.as_str()))
                    .and_then(Value::as_object_mut)
                {
                    object.insert("default".into(), Value::String(target));
                }
                tag
            }
            None => {
                let tag = unique_scope_tag(outbounds);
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

    let route = map.entry("route").or_insert_with(|| Value::Object(Map::new()));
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
            if final_tag.as_deref().map(|tag| tag == direct).unwrap_or(true) {
                entries.push(json!({ "outbound": selector }));
            }
        }
    }

    ScopePlan {
        selector: Some(selector),
        direct: Some(direct),
        proxy: Some(proxy),
    }
}

/// 取服务端模板里的 TUN 入站，改掉必须改的字段；模板没有就补一个最小的。
fn tun_inbound(config: &Value) -> Value {
    let template = config
        .get("inbounds")
        .and_then(Value::as_array)
        .and_then(|inbounds| {
            inbounds
                .iter()
                .find(|inbound| inbound.get("type").and_then(Value::as_str) == Some("tun"))
                .cloned()
        })
        .unwrap_or_else(|| json!({"type": "tun", "tag": "tun-in"}));

    let mut inbound = template.as_object().cloned().unwrap_or_default();
    inbound.insert("type".into(), Value::String("tun".into()));
    if !inbound.contains_key("tag") {
        inbound.insert("tag".into(), Value::String("tun-in".into()));
    }
    // 模板可能带 interface_name。macOS 写死名字是 `bad tun name`（主客户端实测）：
    // 留空让系统分配 utunN。Windows 反过来必须写死本产品自己的名字——sing-box
    // 默认建的 `tun0` 两个产品会撞名，一方启动时另一方正在使用的适配器会让
    // create adapter 报「文件已存在」（2026-12-05 真机）。
    inbound.remove("interface_name");
    #[cfg(target_os = "windows")]
    inbound.insert(
        "interface_name".into(),
        Value::String(veyl_tun::identity::tun_interface_name_windows().into()),
    );
    // Windows 必须同时分配 IPv6 ULA：sing-tun 在「TUN 只有 IPv4 地址」时会给
    // 整机 WFP 加 IPv6 block（`ALE_AUTH_CONNECT_V6`），连 `::1` 回环一起封——
    // 绑定 localhost 的本地工具直接 WSAEACCES。有 v6 地址就不再命中那个分支；
    // 进入隧道的 IPv6 目的地由 `ensure_ipv6_reject_rule` 一律拒绝。
    // Windows 才追加 IPv6 ULA；macOS 下这个 mut 用不到，告警只是条件编译的副产物。
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut addresses = vec![Value::String(platform::tun_address().into())];
    #[cfg(target_os = "windows")]
    addresses.push(Value::String(platform::TUN_ADDRESS_WINDOWS6.into()));
    inbound.insert("address".into(), Value::Array(addresses));
    inbound.insert("stack".into(), Value::String(platform::TUN_STACK.into()));
    inbound.insert("mtu".into(), json!(platform::TUN_MTU));
    inbound.insert("auto_route".into(), Value::Bool(true));
    // 连接期系统解析器指向公网 DNS，查询进 TUN 后由它接管。
    inbound.insert("dns_mode".into(), Value::String("hijack".into()));
    // 服务端模板里的 dns_address 属于它自己的网段，必须换成本平台网段内的地址；
    // IPv6 不接管，模板里的 v6 项一并丢掉。
    inbound.insert(
        "dns_address".into(),
        Value::Array(vec![Value::String(platform::dns_address().into())]),
    );
    #[cfg(target_os = "windows")]
    {
        // 用 WFP 挡住 TUN 之外的 DNS / 流量泄漏。
        inbound.insert("strict_route".into(), Value::Bool(true));
        // 与主客户端对齐：v6 的内网 / 链路本地 / 回环 / 组播 / NAT64 / 6to4
        // 直连物理网卡，不进隧道。只取固定表里的 v6 项——固定表的 Windows
        // 分支会对 v4 做 remove_covering(主客户端 TUN 地址)，那段语义绑定
        // 主客户端的网段，不能整套照搬。模板已有这些项时不重复添加。
        let mut excludes = match inbound.get("route_exclude_address") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::String(item)) => vec![Value::String(item.clone())],
            _ => Vec::new(),
        };
        for entry in veyl_tun::FIXED_EXCLUDES.iter().copied().filter(|entry| {
            entry
                .split_once('/')
                .and_then(|(address, _)| address.parse::<std::net::Ipv6Addr>().ok())
                .is_some()
        }) {
            if !excludes.iter().any(|value| value.as_str() == Some(entry)) {
                excludes.push(Value::String(entry.to_string()));
            }
        }
        inbound.insert("route_exclude_address".into(), Value::Array(excludes));
    }
    Value::Object(inbound)
}

fn clash_api(params: &ConnectParams) -> Value {
    json!({
        "clash_api": {
            "external_controller": format!("{}:{}", platform::CLASH_LISTEN, params.clash_port),
            "secret": params.clash_secret,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows 的 interface_name 取自注入的身份；测试进程不经过 `run()`，
    /// 没有入口点调 `install()`，这里补装一次（重复调用无害）。
    fn install_identity() {
        crate::tun_identity::install();
    }

    fn params() -> ConnectParams {
        install_identity();
        ConnectParams {
            clash_port: 19090,
            clash_secret: "preview-secret".into(), // secret-scan:allow 测试夹具
            mode: ConnectMode::Tun,
            scope: TrafficScope::Smart,
            mixed_port: None,
        }
    }

    fn sample() -> Value {
        json!({
            "log": {"level": "info", "output": "/tmp/server.log"},
            "dns": {
                "servers": [{"tag": "dns-remote", "address": "https://1.1.1.1/dns-query", "detour": "proxy"}],
                "final": "dns-remote"
            },
            "inbounds": [
                {"type": "mixed", "tag": "mixed-in", "listen": "127.0.0.1", "listen_port": 7890},
                {"type": "tun", "tag": "server-tun", "address": ["172.19.0.1/30"], "stack": "mixed", "interface_name": "utun9", "dns_address": ["172.18.0.2", "fdfe:dcba:9876::2"]} // secret-scan:allow 测试夹具
            ],
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": ["node-a"], "default": "node-a"},
                {"type": "vless", "tag": "node-a", "server": "a.example.com", "server_port": 443},
                {"type": "hysteria2", "tag": "node-b", "server": "b.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {"final": "proxy", "rules": [{"outbound": "proxy", "domain_suffix": [".example.com"]}]},
            "http_clients": [{"tag": "custom"}],
            "some_future_field": {"kept": true}
        })
    }

    #[test]
    fn keeps_everything_it_does_not_have_to_change() {
        let assembled = assemble(&sample(), &params()).unwrap();
        let runtime = &assembled.runtime;
        assert_eq!(runtime["outbounds"], sample()["outbounds"]);
        assert_eq!(runtime["dns"], sample()["dns"]);
        assert_eq!(runtime["route"]["rules"], sample()["route"]["rules"]);
        assert_eq!(runtime["http_clients"], sample()["http_clients"]);
        assert_eq!(runtime["some_future_field"], sample()["some_future_field"]);
    }

    #[test]
    fn keeps_only_one_tun_inbound_and_rewrites_its_address() {
        let assembled = assemble(&sample(), &params()).unwrap();
        let inbounds = assembled.runtime["inbounds"].as_array().unwrap();
        assert_eq!(inbounds.len(), 1);
        assert_eq!(inbounds[0]["type"], "tun");
        assert_eq!(inbounds[0]["tag"], "server-tun");
        assert_eq!(inbounds[0]["address"][0], platform::tun_address());
        // Windows 额外带 IPv6 ULA：纯 IPv4 TUN 会让 sing-tun 给整机 WFP 加
        // IPv6 block，连 `::1` 回环一起封。macOS 保持只有 IPv4。
        #[cfg(target_os = "windows")]
        assert_eq!(inbounds[0]["address"][1], platform::TUN_ADDRESS_WINDOWS6);
        #[cfg(not(target_os = "windows"))]
        assert_eq!(inbounds[0]["address"].as_array().unwrap().len(), 1);
        assert_eq!(inbounds[0]["stack"], platform::TUN_STACK);
        assert_eq!(inbounds[0]["mtu"], platform::TUN_MTU);
        assert_eq!(inbounds[0]["auto_route"], true);
        assert_eq!(inbounds[0]["dns_mode"], "hijack");
        // 服务端模板宣告的 DNS 地址属于它自己的网段，必须换掉，且不再带 IPv6。
        assert_eq!(inbounds[0]["dns_address"], json!([platform::dns_address()]));
        assert!(!inbounds[0]["dns_address"].to_string().contains("172.18.0.2"));
        // 模板里的 interface_name 必须被替换：macOS 留空（写死名字 bad tun name）；
        // Windows 写成本产品自己的名字（默认 `tun0` 会与另一个产品的存活隧道撞名）。
        #[cfg(target_os = "windows")]
        assert_eq!(
            inbounds[0]["interface_name"],
            veyl_tun::identity::tun_interface_name_windows()
        );
        #[cfg(not(target_os = "windows"))]
        assert!(inbounds[0].get("interface_name").is_none());
    }

    #[test]
    fn injects_its_own_clash_api_and_drops_the_servers() {
        let mut config = sample();
        config["experimental"] = json!({"clash_api": {"external_controller": "0.0.0.0:9090"}});
        let assembled = assemble(&config, &params()).unwrap();
        let experimental = &assembled.runtime["experimental"];
        assert_eq!(experimental["clash_api"]["external_controller"], "127.0.0.1:19090");
        assert_eq!(experimental["clash_api"]["secret"], "preview-secret");
        assert_eq!(experimental.as_object().unwrap().len(), 1);
    }

    #[test]
    fn normalizes_log_and_forces_auto_detect_interface() {
        let assembled = assemble(&sample(), &params()).unwrap();
        assert_eq!(assembled.runtime["log"]["level"], "warn");
        assert_eq!(assembled.runtime["log"]["output"], Value::Null);
        assert_eq!(assembled.runtime["route"]["auto_detect_interface"], true);
    }

    #[test]
    fn counts_only_proxy_nodes() {
        let nodes = nodes_of(&sample());
        let tags: Vec<&str> = nodes.iter().map(|node| node.tag.as_str()).collect();
        assert_eq!(tags, vec!["node-a", "node-b"]);
        assert_eq!(nodes[0].kind, "vless");
    }

    #[test]
    fn a_config_without_a_tun_inbound_gets_a_minimal_one() {
        let mut config = sample();
        config["inbounds"] = json!([]);
        let assembled = assemble(&config, &params()).unwrap();
        let inbound = &assembled.runtime["inbounds"][0];
        assert_eq!(inbound["tag"], "tun-in");
        assert_eq!(inbound["address"][0], platform::tun_address());
    }

    /// 与主客户端对齐：v6 的内网 / 链路本地 / 回环 / 组播 / NAT64 / 6to4
    /// 直连物理网卡。模板没有排除表时只补 v6 项，不能把固定表的 v4 项整套
    /// 抄过来（那段语义绑定主客户端的 TUN 网段）。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_merges_the_fixed_ipv6_excludes() {
        let assembled = assemble(&sample(), &params()).unwrap();
        let excludes = assembled.runtime["inbounds"][0]["route_exclude_address"]
            .as_array()
            .expect("Windows TUN 必须带排除表");
        let entries: Vec<&str> = excludes.iter().filter_map(Value::as_str).collect();
        for expected in [
            "fc00::/7",
            "fe80::/10",
            "ff00::/8",
            "::1/128",
            "64:ff9b::/96",
            "2002::/16",
        ] {
            assert!(entries.contains(&expected), "缺 {expected}：{entries:?}");
        }
        assert!(
            !entries.iter().any(|entry| entry.starts_with("198.18.")),
            "不能把主客户端的 v4 固定表抄过来：{entries:?}"
        );
    }

    /// 模板自带的排除项必须保留，固定 v6 项重复时只留一份。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_keeps_template_excludes_without_duplicates() {
        let mut config = sample();
        config["inbounds"][1]["route_exclude_address"] = json!(["10.0.0.0/8", "fc00::/7"]);
        let assembled = assemble(&config, &params()).unwrap();
        let excludes = assembled.runtime["inbounds"][0]["route_exclude_address"]
            .as_array()
            .unwrap();
        let entries: Vec<&str> = excludes.iter().filter_map(Value::as_str).collect();
        assert!(entries.contains(&"10.0.0.0/8"), "{entries:?}");
        assert_eq!(
            entries.iter().filter(|entry| **entry == "fc00::/7").count(),
            1,
            "{entries:?}"
        );
    }

    #[test]
    fn zero_nodes_is_structure_ok_but_cannot_be_assembled() {
        let config = json!({
            "outbounds": [{"type": "direct", "tag": "direct"}],
            "route": {"final": "direct"}
        });
        validate_structure(&config).unwrap();
        let error = assemble(&config, &params()).unwrap_err();
        assert_eq!(error.code, "NO_NODES");
    }

    #[test]
    fn zero_nodes_with_dns_is_rejected() {
        let config = json!({
            "outbounds": [{"type": "direct", "tag": "direct"}],
            "dns": {"servers": [{"tag": "d", "address": "1.1.1.1"}]}
        });
        let error = validate_structure(&config).unwrap_err();
        assert!(error.message.contains("没有可用节点"));
    }

    #[test]
    fn dangling_route_final_is_rejected() {
        let mut config = sample();
        config["route"]["final"] = json!("missing");
        let error = validate_structure(&config).unwrap_err();
        assert!(error.message.contains("route.final"));
    }

    #[test]
    fn dangling_rule_outbound_is_rejected() {
        let mut config = sample();
        config["route"]["rules"][0]["outbound"] = json!("missing");
        let error = validate_structure(&config).unwrap_err();
        assert!(error.message.contains("route.rules"), "{}", error.message);
    }

    #[test]
    fn dangling_dns_detour_is_rejected() {
        let mut config = sample();
        config["dns"]["servers"][0]["detour"] = json!("missing");
        let error = validate_structure(&config).unwrap_err();
        assert!(error.message.contains("detour"));
    }

    #[test]
    fn missing_outbounds_is_rejected() {
        let config = json!({"dns": {}});
        let error = validate_structure(&config).unwrap_err();
        assert!(error.message.contains("outbounds"));
    }

    #[test]
    fn a_non_object_config_is_rejected() {
        assert!(parse("[]").is_err());
        assert!(parse("not json").is_err());
        assert!(parse("{}").unwrap().is_object());
    }

    // -----------------------------------------------------------------------
    // 流量范围与接管方式
    // -----------------------------------------------------------------------

    fn scoped() -> Value {
        json!({
            "inbounds": [{"type": "tun", "tag": "tun-in"}],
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
            },
            "http_clients": [{"tag": "veyl-download", "detour": "proxy"}]
        })
    }

    fn with_scope(scope: TrafficScope) -> ConnectParams {
        install_identity();
        ConnectParams {
            clash_port: 19090,
            clash_secret: "s".into(), // secret-scan:allow 测试夹具
            mode: ConnectMode::Tun,
            scope,
            mixed_port: None,
        }
    }

    fn selector_of_tag<'a>(runtime: &'a Value, tag: &str) -> &'a Value {
        runtime["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|outbound| outbound["tag"] == tag)
            .unwrap()
    }

    #[test]
    fn smart_rewrites_only_split_rules_to_direct() {
        let assembled = assemble(&scoped(), &with_scope(TrafficScope::Smart)).unwrap();
        assert!(assembled.scope.supported());
        let tag = assembled.scope.selector.clone().unwrap();
        assert_eq!(tag, SCOPE_SELECTOR_TAG);
        let selector = selector_of_tag(&assembled.runtime, &tag);
        assert_eq!(selector["type"], "selector");
        assert_eq!(selector["outbounds"], json!(["direct", "proxy"]));
        assert_eq!(selector["default"], "direct");

        let rules = assembled.runtime["route"]["rules"].as_array().unwrap();
        // sniff / hijack 不动
        assert_eq!(rules[0]["action"], "sniff");
        assert_eq!(rules[1]["action"], "hijack-dns");
        // DNS 控制面与私网保持直连
        assert_eq!(rules[2]["outbound"], "direct");
        assert_eq!(rules[4]["outbound"], "direct");
        // 只有 rule_set 分流规则被改写
        assert_eq!(rules[3]["outbound"], tag);
        // final 已是 proxy，不追加兜底
        assert_eq!(assembled.runtime["route"]["final"], "proxy");
        assert_eq!(rules.len(), 5);
    }

    #[test]
    fn global_defaults_the_local_selector_to_the_proxy() {
        let assembled = assemble(&scoped(), &with_scope(TrafficScope::Global)).unwrap();
        let tag = assembled.scope.selector.clone().unwrap();
        assert_eq!(selector_of_tag(&assembled.runtime, &tag)["default"], "proxy");
        let rules = assembled.runtime["route"]["rules"].as_array().unwrap();
        assert_eq!(rules[3]["outbound"], tag);
        assert_eq!(rules[2]["outbound"], "direct");
    }

    #[test]
    fn default_node_follows_the_final_selector_then_its_first_member() {
        assert_eq!(default_node(&sample()).as_deref(), Some("node-a"));

        // final 指向的 selector 没有 default：用它的第一个节点成员，而不是全球第一个节点。
        let mut config = sample();
        config["outbounds"][0] = json!({"type": "selector", "tag": "proxy", "outbounds": ["node-b"]});
        assert_eq!(default_node(&config).as_deref(), Some("node-b"));

        // 没有任何 selector 时，final 指向的节点就是默认。
        let mut config = sample();
        config["outbounds"] = json!([
            {"type": "vless", "tag": "node-a", "server": "a.example.com", "server_port": 443},
            {"type": "hysteria2", "tag": "node-b", "server": "b.example.com", "server_port": 443},
            {"type": "direct", "tag": "direct"}
        ]);
        config["route"]["final"] = json!("node-b");
        assert_eq!(default_node(&config).as_deref(), Some("node-b"));

        // final 也不是节点：退到节点列表第一个。
        config["route"]["final"] = json!("direct");
        assert_eq!(default_node(&config).as_deref(), Some("node-a"));

        config["outbounds"] = json!([]);
        assert_eq!(default_node(&config), None);
    }

    /// 多个 selector：跟 `route.final` 指向的那个，而不是排在前面的。
    #[test]
    fn default_node_follows_the_final_selector_not_the_first_one() {
        let mut config = sample();
        config["outbounds"] = json!([
            {"type": "selector", "tag": "hk", "outbounds": ["node-hk"], "default": "node-hk"},
            {"type": "vless", "tag": "node-hk", "server": "hk.example.com", "server_port": 443},
            {"type": "selector", "tag": "proxy", "outbounds": ["node-b"]},
            {"type": "vless", "tag": "node-a", "server": "a.example.com", "server_port": 443},
            {"type": "hysteria2", "tag": "node-b", "server": "b.example.com", "server_port": 443},
            {"type": "direct", "tag": "direct"}
        ]);
        config["route"] = json!({"final": "proxy"});
        assert_eq!(default_node(&config).as_deref(), Some("node-b"));
    }

    /// 注入的 scope selector 的 default 是 direct / proxy，不能被当成默认节点。
    #[test]
    fn default_node_ignores_the_injected_scope_selector() {
        let mut params = params();
        params.scope = TrafficScope::Global;
        let assembled = assemble(&sample(), &params).unwrap();
        assert_eq!(default_node(&assembled.runtime).as_deref(), Some("node-a"));
    }

    #[test]
    fn an_existing_route_local_selector_is_reused() {
        let mut config = scoped();
        config["outbounds"].as_array_mut().unwrap().push(json!({
            "type": "selector",
            "tag": "route-local",
            "outbounds": ["direct", "proxy"],
            "default": "direct"
        }));
        config["route"]["rules"][3]["outbound"] = json!("route-local");

        let assembled = assemble(&config, &with_scope(TrafficScope::Global)).unwrap();
        assert_eq!(assembled.scope.selector.as_deref(), Some("route-local"));
        assert_eq!(
            selector_of_tag(&assembled.runtime, "route-local")["default"],
            "proxy"
        );
        // 没有注入第二个选择器
        let injected = assembled.runtime["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|outbound| outbound["tag"] == SCOPE_SELECTOR_TAG)
            .count();
        assert_eq!(injected, 0);
    }

    #[test]
    fn a_direct_final_gets_a_fallback_rule() {
        let mut config = scoped();
        config["route"]["final"] = json!("direct");
        let assembled = assemble(&config, &with_scope(TrafficScope::Global)).unwrap();
        let tag = assembled.scope.selector.clone().unwrap();
        let rules = assembled.runtime["route"]["rules"].as_array().unwrap();
        assert_eq!(rules.last().unwrap()["outbound"], tag);
        // final 仍是 direct，兜底规则负责把未匹配流量交给选择器。
        assert_eq!(assembled.runtime["route"]["final"], "direct");
    }

    #[test]
    fn a_config_without_split_rules_keeps_its_outbounds() {
        // sample()：final=proxy，且没有指向 direct 的分流规则 → 两档等价。
        assert!(!scope_support(&sample()));
        let assembled = assemble(&sample(), &with_scope(TrafficScope::Global)).unwrap();
        assert!(!assembled.scope.supported());
        assert_eq!(assembled.runtime["outbounds"], sample()["outbounds"]);
    }

    #[test]
    fn proxy_mode_gets_a_mixed_inbound_and_keeps_remote_rule_sets() {
        let params = ConnectParams {
            clash_port: 19090,
            clash_secret: "s".into(), // secret-scan:allow 测试夹具
            mode: ConnectMode::SystemProxy,
            scope: TrafficScope::Smart,
            mixed_port: Some(17890),
        };
        let assembled = assemble(&scoped(), &params).unwrap();
        let inbounds = assembled.runtime["inbounds"].as_array().unwrap();
        assert_eq!(inbounds.len(), 1);
        assert_eq!(inbounds[0]["type"], "mixed");
        assert_eq!(inbounds[0]["listen"], "127.0.0.1");
        assert_eq!(inbounds[0]["listen_port"], 17890);
        // 没有 TUN 就不强行接管默认路由
        assert!(assembled.runtime["route"].get("auto_detect_interface").is_none());
        // 用户级内核允许远程规则与 http_clients，一律保留
        assert_eq!(assembled.runtime["route"]["rule_set"][0]["type"], "remote");
        assert_eq!(assembled.runtime["http_clients"][0]["tag"], "veyl-download");
    }

    #[test]
    fn proxy_mode_needs_a_port() {
        let params = ConnectParams {
            clash_port: 19090,
            clash_secret: "s".into(), // secret-scan:allow 测试夹具
            mode: ConnectMode::SystemProxy,
            scope: TrafficScope::Smart,
            mixed_port: None,
        };
        let error = assemble(&scoped(), &params).unwrap_err();
        assert!(error.message.contains("mixed"));
    }
}

// ---------------------------------------------------------------------------
// 交给 helper 的形态
// ---------------------------------------------------------------------------


/// 装配后转成 helper 可接受的形态（TUN 模式）。
pub fn for_helper(config: &Value, scope: TrafficScope) -> AppResult<Value> {
    let assembled = assemble(
        config,
        &ConnectParams {
            clash_port: 0,
            clash_secret: String::new(),
            mode: ConnectMode::Tun,
            scope,
            mixed_port: None,
        },
    )?;
    sanitize_for_helper(assembled)
}

/// 把 `assemble()` 的结果改成交给 helper 的最终形态。
///
/// 三件事只有 helper 能做：注入自己的 clash_api、给规则补本地路径、校验配置。
/// 我们不能把这些字段发过去——发过去会被 allowlist 直接拒绝：
/// - `experimental`：helper 用 `force_clash_api` 覆盖，发过去也没用；
/// - `http_clients` / `route.default_http_client`：只服务远程规则下载，而 helper
///   禁止远程规则；
/// - `inbounds[].dns_address`：不在 helper 的 inbound 白名单里；
/// - `rule_set[]` 的 `type/format/path`：由 helper 按 tag 补。
pub fn sanitize_for_helper(assembled: Assembled) -> AppResult<Value> {
    let mut out = assembled.runtime;
    let direct = direct_tag(&out);
    let object = out
        .as_object_mut()
        .ok_or_else(|| AppError::new("CONFIG_INVALID", "配置必须是一个 JSON 对象"))?;

    object.remove("experimental");
    object.remove("http_clients");

    // Windows TUN 带 IPv6 ULA，必须靠 route.rules 里的 reject 规则把 v6
    // 挡在隧道里。route 不是对象时后面整段清洗都会被跳过（reject 静默缺失，
    // v6 会落到 final 走节点）——失败关闭，别放行一份没注入规则的配置。
    #[cfg(target_os = "windows")]
    if !matches!(object.get("route"), Some(Value::Object(_))) {
        return Err(AppError::new(
            "CONFIG_INVALID",
            "Windows TUN 需要 route 对象，才能注入 IPv6 拒绝规则",
        )
        .with_hint("重新导入配置；反复出现就回主客户端重新导出。"));
    }

    // Windows 隧道只有 IPv4 出口（v6 ULA 只为避开 sing-tun 的 WFP 阻断）。
    // 两层一起上，与主客户端 `config/builder.rs` 的做法一致：
    // 1) DNS 限定 `ipv4_only`：AAAA 不返回，应用（浏览器）根本不会尝试 v6；
    // 2) 路由层 `ip_version: 6 → reject` 兜底字面量 v6 与 DNS 缓存里的旧 AAAA。
    // 只靠路由 reject 不够：reject 对 TCP 是握手后关闭，Chrome 把它当
    // 「连上了又断」，不触发 IPv4 回退、反复重试 v6——2026-12-04 真机：同一
    // AAAA 重试 340 次，页面 CSS/JS 全部 ERR_CONNECTION_CLOSED。
    #[cfg(target_os = "windows")]
    ensure_ipv4_only_dns(object)?;

    if let Some(route) = object.get_mut("route").and_then(Value::as_object_mut) {
        route.remove("default_http_client");

        if let Some(entries) = route.get_mut("rule_set").and_then(Value::as_array_mut) {
            let mut rewritten = Vec::with_capacity(entries.len());
            for entry in entries.iter() {
                let tag = entry
                    .get("tag")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        AppError::new("CONFIG_INVALID", "rule_set 缺少 tag")
                            .with_hint("重新导入配置；反复出现就回主客户端重新导出。")
                    })?
                    .to_string();
                rewritten.push(json!({ "tag": tag }));
            }
            *entries = rewritten;
        }

        ensure_transport_rules(route);
        #[cfg(target_os = "windows")]
        ensure_ipv6_reject_rule(route)?;
        ensure_quic_reject_rule(route, direct.as_deref());

        if let Some(unknown) = route
            .keys()
            .find(|key| !veyl_tun::protocol::ROUTE_KEYS.contains(&key.as_str()))
        {
            return Err(AppError::new(
                "CONFIG_FORBIDDEN",
                format!("路由里有这一版客户端还不支持的字段：{unknown}"),
            )
            .with_hint("更新客户端，或回主客户端重新导出配置。"));
        }
    }

    if let Some(inbounds) = object.get_mut("inbounds").and_then(Value::as_array_mut) {
        for inbound in inbounds.iter_mut() {
            if let Some(map) = inbound.as_object_mut() {
                map.remove("dns_address");
            }
        }
    }

    if let Some(unknown) = object
        .keys()
        .find(|key| !veyl_tun::protocol::TOP_LEVEL.contains(&key.as_str()))
    {
        return Err(AppError::new(
            "CONFIG_FORBIDDEN",
            format!("配置顶层有这一版客户端还不支持的字段：{unknown}"),
        )
        .with_hint("更新客户端，或回主客户端重新导出配置。"));
    }

    Ok(out)
}

/// sniff 与 hijack-dns 必须在规则最前面；缺了 DNS 劫持会静默失效。
fn ensure_transport_rules(route: &mut Map<String, Value>) {
    let rules = route
        .entry("rules")
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(rules) = rules.as_array_mut() else {
        return;
    };

    let action_is = |rule: &Value, action: &str| {
        rule.get("action").and_then(Value::as_str) == Some(action)
    };
    let has_hijack = rules.iter().any(|rule| action_is(rule, "hijack-dns"));
    let has_sniff = rules.iter().any(|rule| action_is(rule, "sniff"));

    if !has_hijack {
        rules.insert(0, json!({ "protocol": "dns", "action": "hijack-dns" }));
    }
    if !has_sniff {
        rules.insert(
            0,
            json!({
                "action": "sniff",
                "sniffer": veyl_tun::SNIFFERS,
                "timeout": veyl_tun::SNIFF_TIMEOUT,
            }),
        );
    }
}

/// Windows TUN 的 IPv6 拒绝规则：`ip_version: 6` 的目的地一律 reject。
///
/// TUN 分配了 IPv6 ULA（见 `tun_inbound`），auto_route 会把 v6 目的地收进
/// 隧道。我们不接管 IPv6，也不许它走节点：在 transport 规则（sniff /
/// hijack-dns）之后、分流规则之前拒绝，不依赖任何分流命中。
/// 只在交给 helper 的 TUN 形态里生成；系统代理模式不经过这里。
///
/// `route.rules` 不是数组时无法注入，必须失败关闭：放行一份没有这条规则的
/// 配置，v6 进隧道后会落到 final 走节点，正好与防泄漏目标相反。
#[cfg(target_os = "windows")]
fn ensure_ipv6_reject_rule(route: &mut Map<String, Value>) -> AppResult<()> {
    let rules = route
        .get_mut("rules")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| {
            AppError::new(
                "CONFIG_INVALID",
                "Windows TUN 的 route.rules 必须是数组，才能拒绝 IPv6 目的地",
            )
            .with_hint("重新导入配置；反复出现就回主客户端重新导出。")
        })?;
    let is_reject6 = |rule: &Value| {
        rule.get("ip_version").and_then(Value::as_i64) == Some(6)
            && rule.get("action").and_then(Value::as_str) == Some("reject")
    };
    if rules.iter().any(is_reject6) {
        return Ok(());
    }

    let is_transport = |rule: &Value| {
        matches!(
            rule.get("action").and_then(Value::as_str),
            Some("sniff") | Some("hijack-dns")
        )
    };
    let index = rules
        .iter()
        .position(|rule| !is_transport(rule))
        .unwrap_or(rules.len());
    rules.insert(index, json!({ "ip_version": 6, "action": "reject" }));
    Ok(())
}

/// Windows TUN 的 AAAA 抑制：DNS 默认策略限定为 `ipv4_only`。
///
/// 与主客户端 `config/builder.rs` 同一结论（常量 `veyl_tun::TUN_DNS_STRATEGY`）：
/// 隧道没有 IPv6 出口，DNS 就不能返回 AAAA，否则浏览器会为每个 v6 地址发起
/// 被 reject 的连接，且不优雅回退（见 `sanitize_for_helper` 里的说明）。
///
/// `dns` 缺失或不是对象时失败关闭：放行等于让每个 AAAA 变一次被重置的连接。
/// 配置里已有 `strategy` 时强制覆盖为 `ipv4_only`——隧道没有 v6 出口，
/// `prefer_ipv4` 之类的偏好会重新引入 v6 尝试。
#[cfg(target_os = "windows")]
fn ensure_ipv4_only_dns(object: &mut Map<String, Value>) -> AppResult<()> {
    let dns = object
        .get_mut("dns")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            AppError::new(
                "CONFIG_INVALID",
                "Windows TUN 需要 dns 对象，才能把解析限定为 IPv4",
            )
            .with_hint("重新导入配置；反复出现就回主客户端重新导出。")
        })?;
    dns.insert(
        "strategy".into(),
        json!(veyl_tun::TUN_DNS_STRATEGY),
    );
    Ok(())
}

/// TUN（macOS 与 Windows）：拒绝要出海的 QUIC（UDP）连接，浏览器随即回退 TCP。
///
/// 2026-11-20 Windows 真机与 2026-12-05 Android 真机同一教训：YouTube 页面
/// 只用 QUIC 发起，经节点的 UDP 没有回包，客户端一直等 QUIC 也不回退 TCP，
/// 表现是「连上了但视频打不开」。规则放在所有分流之后：命中直连规则的 QUIC
/// 不受影响，只有落到 `final` 的 QUIC 被拒，客户端随即改走 TCP。
/// `final` 缺失或指向直连出站时没有要出海的流量，不拦（与 `veyl-client-core`
/// 一致）。幂等。
///
/// 前提：入站 sniffer 含 `quic`，否则规则匹配不到任何连接。各端模板与
/// `veyl_tun::SNIFFERS` 都带，换模板时别漏。
fn ensure_quic_reject_rule(route: &mut Map<String, Value>, direct: Option<&str>) {
    let Some(final_tag) = route.get("final").and_then(Value::as_str) else {
        return;
    };
    if Some(final_tag) == direct {
        return;
    }
    let Some(rules) = route.get_mut("rules").and_then(Value::as_array_mut) else {
        // route.rules 缺失或不是数组：没有可注入的位置，保持原样。
        return;
    };
    let is_quic_reject = |rule: &Value| {
        rule.get("protocol").and_then(Value::as_str) == Some("quic")
            && rule.get("action").and_then(Value::as_str) == Some("reject")
    };
    if rules.iter().any(is_quic_reject) {
        return;
    }
    rules.push(json!({ "protocol": "quic", "action": "reject" }));
}

#[cfg(test)]
mod helper_tests {
    use super::*;

    fn routed() -> Value {
        json!({
            "log": {"level": "info"},
            "http_clients": [{"tag": "veyl-download", "detour": "proxy"}],
            "dns": {
                "servers": [
                    {"type": "https", "tag": "dns", "server": "1.1.1.1", "detour": "proxy"},
                    {"type": "udp", "tag": "dns-cn", "server": "223.5.5.5"}
                ],
                "rules": [{"rule_set": ["geosite-cn"], "server": "dns-cn"}],
                "final": "dns"
            },
            "inbounds": [{"type": "tun", "tag": "tun-in", "address": ["172.19.0.1/30"], "dns_address": ["172.18.0.2"]}],
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": ["node-a"], "default": "node-a"},
                {"type": "vless", "tag": "node-a", "server": "a.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {
                "final": "proxy",
                "default_http_client": "veyl-download",
                "rule_set": [
                    {"type": "remote", "tag": "geosite-cn", "format": "binary", "url": "https://example.com/g.srs"},
                    {"type": "remote", "tag": "geoip-cn", "format": "binary", "url": "https://example.com/i.srs"}
                ],
                "rules": [
                    {"action": "sniff", "sniffer": ["http", "tls", "quic", "dns"], "timeout": "300ms"},
                    {"action": "hijack-dns", "protocol": "dns"},
                    {"action": "route", "rule_set": ["geosite-cn"], "outbound": "direct"}
                ]
            },
            "experimental": {"clash_api": {"external_controller": "0.0.0.0:9090"}}
        })
    }

    #[test]
    fn drops_what_the_helper_rejects_or_overrides() {
        let out = for_helper(&routed(), TrafficScope::Smart).unwrap();
        assert!(out.get("experimental").is_none(), "helper 会自己注入 clash_api");
        assert!(out.get("http_clients").is_none(), "helper 不允许顶层 http_clients");
        assert!(
            out["route"].get("default_http_client").is_none(),
            "它指向的客户端已经删了"
        );
        assert!(
            out["inbounds"][0].get("dns_address").is_none(),
            "dns_address 不在 helper 的 inbound 白名单里"
        );
    }

    #[test]
    fn rule_sets_become_tags_only() {
        let out = for_helper(&routed(), TrafficScope::Smart).unwrap();
        assert_eq!(
            out["route"]["rule_set"],
            json!([{"tag": "geosite-cn"}, {"tag": "geoip-cn"}])
        );
    }

    #[test]
    fn unknown_route_keys_are_rejected_with_a_readable_code() {
        let mut config = routed();
        config["route"]["geoip"] = json!({"path": "/tmp/x"});
        let error = for_helper(&config, TrafficScope::Smart).unwrap_err();
        assert_eq!(error.code, "CONFIG_FORBIDDEN");
        assert!(error.message.contains("geoip"));
    }

    #[test]
    fn unknown_top_level_keys_are_rejected() {
        let mut config = routed();
        config["some_future_field"] = json!(true);
        let error = for_helper(&config, TrafficScope::Smart).unwrap_err();
        assert_eq!(error.code, "CONFIG_FORBIDDEN");
        assert!(error.message.contains("some_future_field"));
    }

    #[test]
    fn transport_rules_are_guaranteed() {
        let mut config = routed();
        config["route"]["rules"] = json!([{"action": "route", "outbound": "direct"}]);
        let out = for_helper(&config, TrafficScope::Smart).unwrap();
        let rules = out["route"]["rules"].as_array().unwrap();
        assert_eq!(rules[0]["action"], "sniff");
        assert_eq!(rules[1]["action"], "hijack-dns");
    }

    /// macOS 的 TUN 只有 IPv4，不接受也不生成 IPv6 拒绝规则——这台机器上
    /// 有原生 IPv6 直连可用，配置必须逐字保持原样。
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn macos_helper_config_never_gets_the_ipv6_reject_rule() {
        let out = for_helper(&routed(), TrafficScope::Smart).unwrap();
        let rules = out["route"]["rules"].as_array().unwrap();
        assert!(
            rules.iter().all(|rule| rule.get("ip_version").is_none()),
            "macOS 不能出现 ip_version 规则"
        );
        assert_eq!(out["inbounds"][0]["address"], json!([platform::tun_address()]));
    }

    /// Windows TUN 带 IPv6 ULA 后，v6 目的地必须一律拒绝：位置在 transport
    /// 规则（sniff / hijack-dns）之后、分流规则之前。系统代理模式不经过
    /// `sanitize_for_helper`，不会生成这条。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_rejects_ipv6_after_transport_rules() {
        let out = for_helper(&routed(), TrafficScope::Smart).unwrap();
        let rules = out["route"]["rules"].as_array().unwrap();
        let reject6 = rules
            .iter()
            .position(|rule| rule["ip_version"] == 6 && rule["action"] == "reject")
            .expect("Windows TUN 必须拒绝 IPv6 目的地");
        assert_eq!(reject6, 2, "sniff / hijack-dns 之后");
        assert_eq!(rules[0]["action"], "sniff");
        assert_eq!(rules[1]["action"], "hijack-dns");
        assert_eq!(rules[3]["action"], "route", "原分流规则紧跟其后");
        assert_eq!(rules[4]["protocol"], "quic", "QUIC 拒绝在最后");
        assert_eq!(rules.len(), 5);
    }

    /// 模板里已经带了同类规则时不重复插入（服务端模板将来同步这条时）。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_ipv6_reject_is_not_duplicated() {
        let mut config = routed();
        config["route"]["rules"]
            .as_array_mut()
            .unwrap()
            .insert(2, json!({"ip_version": 6, "action": "reject"}));
        let out = for_helper(&config, TrafficScope::Smart).unwrap();
        let count = out["route"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|rule| rule["ip_version"] == 6 && rule["action"] == "reject")
            .count();
        assert_eq!(count, 1);
    }

    /// Windows TUN 必须在 DNS 层限定 ipv4_only：路由层 reject 是握手后关闭，
    /// 浏览器不回落 IPv4、反复重试 v6（2026-12-04 真机 Chrome 340 次重试）。
    /// 与主客户端 `config/builder.rs` 用同一个常量。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_sets_ipv4_only_dns() {
        let out = for_helper(&routed(), TrafficScope::Smart).unwrap();
        assert_eq!(out["dns"]["strategy"], veyl_tun::TUN_DNS_STRATEGY);
    }

    /// 配置里带了别的 strategy 也必须覆盖为 ipv4_only：隧道没有 v6 出口，
    /// `prefer_ipv4` 之类偏好会重新引入 v6 尝试。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_overrides_any_dns_strategy() {
        let mut config = routed();
        config["dns"]["strategy"] = json!("prefer_ipv4");
        let out = for_helper(&config, TrafficScope::Smart).unwrap();
        assert_eq!(out["dns"]["strategy"], veyl_tun::TUN_DNS_STRATEGY);
    }

    /// QUIC 拒绝规则追加在分流规则之后：命中直连规则的 QUIC 不受影响，
    /// 只有落不到直连（最终走节点）的 QUIC 被拒，浏览器回退 TCP。
    #[test]
    fn tun_rejects_egress_quic_after_split_rules() {
        let out = for_helper(&routed(), TrafficScope::Smart).unwrap();
        let rules = out["route"]["rules"].as_array().unwrap();
        let last = rules.last().unwrap();
        assert_eq!(last["protocol"], "quic");
        assert_eq!(last["action"], "reject");
        let split = rules
            .iter()
            .position(|rule| rule["rule_set"] == json!(["geosite-cn"]))
            .unwrap();
        assert!(split < rules.len() - 1, "QUIC 规则必须在分流规则之后");
    }

    #[test]
    fn tun_quic_reject_is_not_duplicated() {
        let mut config = routed();
        config["route"]["rules"]
            .as_array_mut()
            .unwrap()
            .push(json!({"protocol": "quic", "action": "reject"}));
        let out = for_helper(&config, TrafficScope::Smart).unwrap();
        let count = out["route"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|rule| rule["protocol"] == "quic" && rule["action"] == "reject")
            .count();
        assert_eq!(count, 1);
    }

    /// `final` 指向直连的导入配置没有要出海的流量，不注入 QUIC 拒绝
    /// （与 `veyl-client-core` 的守卫一致）。
    #[test]
    fn tun_with_final_direct_does_not_reject_quic() {
        let mut config = routed();
        config["route"]["final"] = json!("direct");
        let out = for_helper(&config, TrafficScope::Smart).unwrap();
        let rules = out["route"]["rules"].as_array().unwrap();
        assert!(
            rules.iter().all(|rule| rule["protocol"] != "quic"),
            "final=direct 时不该有 QUIC 拒绝规则"
        );
    }

    /// `dns` 缺失时注入不了 ipv4_only 策略，失败关闭。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_refuses_missing_dns() {
        let mut config = routed();
        config.as_object_mut().unwrap().remove("dns");
        let error = for_helper(&config, TrafficScope::Smart).unwrap_err();
        assert_eq!(error.code, "CONFIG_INVALID");
    }

    /// macOS 的 DNS 必须逐字保留（不注入 strategy）；QUIC 拒绝规则与 Windows 一致。
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn macos_helper_keeps_dns_but_rejects_quic() {
        let out = for_helper(&routed(), TrafficScope::Smart).unwrap();
        assert!(out["dns"].get("strategy").is_none(), "macOS 不能注入 strategy");
        let rules = out["route"]["rules"].as_array().unwrap();
        let last = rules.last().unwrap();
        assert_eq!(last["protocol"], "quic");
        assert_eq!(last["action"], "reject", "macOS TUN 同样要拒绝出海 QUIC");
    }

    /// 注入失败必须失败关闭：`route` 不是对象时整段清洗会被跳过，
    /// 放行就会带着 ULA 启动却没有 reject 规则，v6 进隧道后落到 final 走节点。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_refuses_a_non_object_route() {
        let mut config = routed();
        config["route"] = json!(null);
        let error = for_helper(&config, TrafficScope::Smart).unwrap_err();
        assert_eq!(error.code, "CONFIG_INVALID");
    }

    /// `route.rules` 不是数组时同样注入不了 reject 规则，必须失败关闭。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_refuses_non_array_rules() {
        let mut config = routed();
        config["route"]["rules"] = json!(null);
        let error = for_helper(&config, TrafficScope::Smart).unwrap_err();
        assert_eq!(error.code, "CONFIG_INVALID");
    }

    /// 系统代理模式不经过 TUN，IPv6 仍然可用，不能出现这条规则。
    #[test]
    fn proxy_mode_never_gets_the_ipv6_reject_rule() {
        let params = ConnectParams {
            clash_port: 19090,
            clash_secret: "s".into(), // secret-scan:allow 测试夹具
            mode: ConnectMode::SystemProxy,
            scope: TrafficScope::Smart,
            mixed_port: Some(17890),
        };
        let assembled = assemble(&routed(), &params).unwrap();
        let rules = assembled.runtime["route"]["rules"].as_array().unwrap();
        assert!(
            rules.iter().all(|rule| rule.get("ip_version").is_none()),
            "系统代理模式不能出现 ip_version 规则"
        );
        assert!(
            rules.iter().all(|rule| rule["protocol"] != "quic"),
            "系统代理模式不能出现 QUIC 拒绝规则"
        );
        assert!(
            assembled.runtime["dns"].get("strategy").is_none(),
            "系统代理模式不能注入 DNS strategy"
        );
    }

    #[test]
    fn zero_nodes_still_cannot_be_assembled() {
        let config = json!({
            "outbounds": [{"type": "direct", "tag": "direct"}],
            "route": {"final": "direct"}
        });
        assert_eq!(for_helper(&config, TrafficScope::Smart).unwrap_err().code, "NO_NODES");
    }

    /// 注入的选择器必须能过 helper 的清洗与白名单。
    #[test]
    fn a_global_scope_survives_the_helper_sanitizer() {
        let out = for_helper(&routed(), TrafficScope::Global).unwrap();
        let selector = out["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|outbound| outbound["tag"] == SCOPE_SELECTOR_TAG)
            .expect("注入的本地选择器要保留");
        assert_eq!(selector["type"], "selector");
        assert_eq!(selector["default"], "proxy");
        // 分流规则指向它了
        let rules = out["route"]["rules"].as_array().unwrap();
        assert!(rules.iter().any(|rule| rule["outbound"] == SCOPE_SELECTOR_TAG));
    }
}
