use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::runtime::{RuntimeError, RuntimeResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeDescriptor {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub server: String,
    pub server_port: u16,
    pub protocol: ProtocolConfig,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProtocolConfig {
    VlessReality {
        uuid: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        flow: Option<String>,
        server_name: String,
        public_key: String,
        short_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fingerprint: Option<String>,
    },
    Hysteria2 {
        password: String,
        server_name: String,
        #[serde(default)]
        insecure: bool,
    },
    Shadowsocks {
        password: String,
        method: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectMode {
    /// 系统代理 + `mixed` 入站，只听回环。
    SystemProxy,
    /// TUN 入站，接管全部流量。需要 root。
    Tun,
}

impl ConnectMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ConnectMode::SystemProxy => "system_proxy",
            ConnectMode::Tun => "tun",
        }
    }

    pub fn is_tun(&self) -> bool {
        matches!(self, ConnectMode::Tun)
    }
}

#[derive(Clone)]
pub struct BuildInput {
    pub node: NodeDescriptor,
    pub mixed_port: u16,
    pub clash_port: u16,
    pub clash_secret: String,
    pub log_level: String,
    pub connect_mode: ConnectMode,
    /// 仅 TUN 使用：`route_exclude_address`。
    pub tun_excludes: Vec<String>,
}

impl std::fmt::Debug for BuildInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuildInput")
            .field("node", &self.node)
            .field("mixed_port", &self.mixed_port)
            .field("clash_port", &self.clash_port)
            .field("clash_secret", &"<redacted>")
            .field("log_level", &self.log_level)
            .field("connect_mode", &self.connect_mode)
            .field("tun_excludes", &self.tun_excludes)
            .finish()
    }
}

impl std::fmt::Debug for ProtocolConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolConfig::VlessReality { server_name, .. } => f
                .debug_struct("VlessReality")
                .field("server_name", server_name)
                .field("uuid", &"<redacted>")
                .finish(),
            ProtocolConfig::Hysteria2 { server_name, .. } => f
                .debug_struct("Hysteria2")
                .field("server_name", server_name)
                .field("password", &"<redacted>")
                .finish(),
            ProtocolConfig::Shadowsocks { method, .. } => f
                .debug_struct("Shadowsocks")
                .field("method", method)
                .field("password", &"<redacted>")
                .finish(),
        }
    }
}

/// sing-box 的日志级别。
///
/// `info` 会为**每一条连接**写一行：正常浏览一天就是几十 MB，而产品要求
/// 「只写关键内容」。所以 release 用 `warn`（错误照样记，正常连接不记），
/// debug 构建用 `debug`（TUN 排查要看出站拨号失败的原因）。
/// 不用 `error`：连接失败的原因多半在 warn/info 级别，压到 error 就看不见了。
///
/// `VEYL_SINGBOX_LOG=debug|info|warn|error` 可以临时覆盖，调试单个问题用。
fn default_log_level() -> String {
    std::env::var("VEYL_SINGBOX_LOG")
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| matches!(value.as_str(), "debug" | "info" | "warn" | "error"))
        .unwrap_or_else(|| {
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "warn"
            }
            .to_string()
        })
}

impl BuildInput {
    pub fn new(
        node: NodeDescriptor,
        mixed_port: u16,
        clash_port: u16,
        clash_secret: String,
    ) -> Self {
        Self {
            node,
            mixed_port,
            clash_port,
            clash_secret,
            log_level: default_log_level(),
            connect_mode: ConnectMode::SystemProxy,
            tun_excludes: Vec::new(),
        }
    }

    pub fn with_connect_mode(mut self, mode: ConnectMode) -> Self {
        self.connect_mode = mode;
        self
    }

    /// 切成 TUN 并带上排除表。排除表由 `crate::tun::excludes` 生成，
    /// 这里不重新算一遍，避免出现第二份网段清单。
    pub fn with_tun_excludes(mut self, excludes: Vec<String>) -> Self {
        self.connect_mode = ConnectMode::Tun;
        self.tun_excludes = excludes;
        self
    }
}

/// 生成客户端配置（单节点、全部走代理）。
///
/// 只服务系统代理模式。TUN 必须有完整的路由与 DNS 方案，
/// 走 `build_routed_multi`，否则会生成一份能通过 `check` 但抓不住 DNS 的配置。
pub fn build(input: &BuildInput) -> RuntimeResult<Value> {
    if input.connect_mode.is_tun() {
        return Err(RuntimeError::Config(
            "TUN 需要完整的路由与 DNS 方案，请使用 build_routed".into(),
        ));
    }
    validate_input(input)?;
    validate_node(&input.node)?;
    let outbound = node_outbound(&input.node, PROXY_TAG)?;

    Ok(json!({
        "log": {
            "level": input.log_level,
            "timestamp": true,
        },
        "inbounds": [inbound(input)],
        "outbounds": [
            outbound,
            { "type": "direct", "tag": "direct" },
        ],
        "route": { "final": PROXY_TAG },
        "experimental": {
            "clash_api": {
                "external_controller": format!("127.0.0.1:{}", input.clash_port),
                "secret": input.clash_secret,
            }
        },
    }))
}

/// 入站。两种模式**只有这一段不同**，路由与 DNS 完全共用。
fn inbound(input: &BuildInput) -> Value {
    match input.connect_mode {
        ConnectMode::SystemProxy => json!({
            "type": "mixed",
            "tag": "mixed-in",
            "listen": "127.0.0.1",
            "listen_port": input.mixed_port,
        }),
        ConnectMode::Tun => {
            // 只有 Windows 会再追加字段，其它平台上这个 `mut` 用不到。
            #[allow(unused_mut)]
            let mut inbound = json!({
                "type": "tun",
                "tag": "tun-in",
                // 留空 interface_name：macOS 只接受 utunN，写死名字会 `bad tun name`；
                // Windows 在下面的 cfg 块里写成本产品自己的名字（sing-box 默认的
                // `tun0` 会与 veyl-cli 的存活隧道撞名，2026-12-05 真机）。
                "address": [crate::tun::tun_address()],
                // stack / mtu 两个平台一致，理由见 `tun::TUN_STACK` / `tun::TUN_MTU`。
                // 不写这两个字段时 macOS 上 TCP 走内核 NAT、握手不完成（2026-11-09 实测）。
                "stack": crate::tun::TUN_STACK,
                "mtu": crate::tun::TUN_MTU,
                // 连接期系统解析器指向公网 DNS，查询进 TUN 后由它接管；没有它收不到任何查询。
                "dns_mode": "hijack",
                "auto_route": true,
                "route_exclude_address": input.tun_excludes,
            });
            #[cfg(target_os = "windows")]
            {
                // 适配器名写死成本产品自己的：sing-box 默认建 `tun0`，会与
                // veyl-cli 正在使用的隧道撞名（create adapter 报 ALREADY_EXISTS）。
                inbound["interface_name"] = json!(veyl_tun::identity::tun_interface_name_windows());
                // 平台差异（`docs/design/platform-runtime/design.md`「Windows TUN」）：
                // strict_route 用 WFP 挡住 TUN 之外的 DNS/流量泄漏。
                inbound["strict_route"] = json!(true);
                // 同时分配一个 IPv6 ULA。sing-tun 在「TUN 只有 IPv4 地址」时会走
                // 「给整机 WFP 加 IPv6 block」的分支（ALE_AUTH_CONNECT_V6），连 ::1
                // 回环一起封掉——绑定 localhost→::1 的本地工具直接 WSAEACCES。
                // 有 IPv6 地址就不再命中那个分支；IPv6 目的地进 TUN 后被路由规则
                // 拒绝（见 `build_routed_multi`），仍不可用、不外泄。
                inbound["address"] =
                    json!([crate::tun::tun_address(), crate::tun::TUN_ADDRESS_WINDOWS6]);
            }
            inbound
        }
    }
}

/// TUN 专属的前置规则。顺序不可变：`sniff` → `hijack-dns` → 其余
/// （`docs/contracts/routing.md` §3.6）。顺序错是静默失效，不报错。
fn transport_rules(input: &BuildInput) -> Vec<Value> {
    if !input.connect_mode.is_tun() {
        return Vec::new();
    }
    vec![
        json!({
            "action": "sniff",
            "sniffer": crate::tun::SNIFFERS,
            "timeout": crate::tun::SNIFF_TIMEOUT,
        }),
        json!({ "protocol": "dns", "action": "hijack-dns" }),
    ]
}

/// 带分流的配置：节点出站 + `proxy` selector + 可选的 `route-local` selector。
///
/// 规则集只包含 `plan` 实际引用的那些（`docs/contracts/routing.md` §2.3）。
pub fn build_routed(
    input: &BuildInput,
    plan: &crate::rules::plan::RoutePlan,
) -> RuntimeResult<Value> {
    build_routed_multi(
        input,
        std::slice::from_ref(&input.node),
        &input.node.id,
        plan,
    )
}

/// 多节点版本：`proxy` selector 列出配置内全部节点，默认选中 `default_node_id`。
/// 这样 Clash API 能对配置内任意节点测延迟，后续也能热切节点。
pub fn build_routed_multi(
    input: &BuildInput,
    nodes: &[NodeDescriptor],
    default_node_id: &str,
    plan: &crate::rules::plan::RoutePlan,
) -> RuntimeResult<Value> {
    validate_input(input)?;
    if nodes.is_empty() {
        return Err(RuntimeError::Config("配置里没有节点".into()));
    }

    let mut outbounds = Vec::new();
    let mut node_tags = Vec::new();
    for node in nodes {
        validate_node(node)?;
        let tag = format!("node-{}", node.id);
        outbounds.push(node_outbound(node, &tag)?);
        node_tags.push(tag);
    }
    let default_tag = format!("node-{default_node_id}");
    let default = if node_tags.contains(&default_tag) {
        default_tag
    } else {
        node_tags[0].clone()
    };

    outbounds.push(json!({
        "type": "selector",
        "tag": PROXY_TAG,
        "outbounds": node_tags,
        "default": default,
    }));
    outbounds.push(json!({ "type": "direct", "tag": "direct" }));
    if let Some(local_default) = plan.outbound_local {
        outbounds.push(json!({
            "type": "selector",
            "tag": "route-local",
            "outbounds": ["direct", PROXY_TAG],
            "default": local_default,
        }));
    }

    let mut rules = transport_rules(input);
    // Windows TUN 带 IPv6 地址（见 `inbound`），auto_route 会把 ::/0 收进隧道；
    // IPv6 目的地一律拒绝：我们不接管 IPv6，也不许它走节点。位置在 plan 规则
    // 之前，不依赖任何分流命中；transport 规则（sniff / hijack-dns）仍在它前面，
    // DNS 不受影响。系统代理模式不走 TUN，不受影响。
    #[cfg(target_os = "windows")]
    if input.connect_mode.is_tun() {
        rules.push(json!({ "ip_version": 6, "action": "reject" }));
    }
    rules.extend(plan.route_rules.iter().cloned());
    // YouTube 等客户端只发起 QUIC，而 UDP 经节点没有回包时，它们会一直等 QUIC
    // 也不回退 TCP，表现是「连上了但视频打不开」（Windows 2026-11-20、
    // Android 2026-12-05 真机同现象）。规则放在分流之后：国内直连规则命中的
    // QUIC 仍走 direct，只有真正要出海的 QUIC 被拒，客户端随即改走 TCP。
    // macOS 与 Windows 的 TUN 一视同仁；系统代理模式不走 TUN，不受影响。
    // 前提是前面的 sniffer 含 quic（transport 规则里已带），否则规则匹配不到。
    if input.connect_mode.is_tun() {
        rules.push(json!({ "protocol": "quic", "action": "reject" }));
    }

    let mut route = json!({
        "rule_set": plan.rule_sets.clone(),
        "rules": rules,
        "final": plan.route_final,
        // 1.14 起缺这个字段是 FATAL，不只是 TUN——proxy 也一样起不来。
        "default_domain_resolver": plan.default_domain_resolver(),
    });
    if input.connect_mode.is_tun() {
        // 必开，否则 direct 出口可能绕回 TUN。
        route["auto_detect_interface"] = json!(true);
    }

    // macOS 的 TUN 仅分配 IPv4；Windows 额外分配 IPv6 ULA（防 sing-tun 全机封禁
    // v6 回环），但隧道内拒绝 v6 目的地，两个平台都不接管 IPv6。不把 DNS 限成 v4，
    // AAAA 要么被 strict_route 黑洞、要么绕开隧道——macOS 真机上就是这样黑洞的。
    let mut dns = plan.dns.clone();
    if input.connect_mode.is_tun() {
        if let Some(object) = dns.as_object_mut() {
            object.insert("strategy".into(), json!(crate::tun::TUN_DNS_STRATEGY));
        }
    }

    Ok(json!({
        "log": {
            "level": input.log_level,
            "timestamp": true,
        },
        "inbounds": [inbound(input)],
        "outbounds": outbounds,
        "route": route,
        "dns": dns,
        "experimental": {
            "clash_api": {
                "external_controller": format!("127.0.0.1:{}", input.clash_port),
                "secret": input.clash_secret,
            }
        },
    }))
}

fn validate_input(input: &BuildInput) -> RuntimeResult<()> {
    validate_port(input.clash_port, "clash_port")?;
    if input.connect_mode.is_tun() {
        // 空排除表 = 本机内网也会被送进隧道，Tailscale / 局域网设备直接失联。
        if input.tun_excludes.is_empty() {
            return Err(RuntimeError::Config(
                "TUN 模式必须给出排除网段，否则内网流量会全部进隧道".into(),
            ));
        }
        // TUN 自己的地址被排除出去，等于把隧道入口也绕开了：启动前就拦住，
        // 不要等到用户看到「已连接」却没有流量。只对 Windows 生效——那边
        // TUN 地址在 fakeip 段内，macOS 的私有段不受本轮调整影响。
        #[cfg(target_os = "windows")]
        if let Some(entry) = crate::tun::cidr::first_covering(
            input.tun_excludes.iter().map(String::as_str),
            crate::tun::tun_address(),
        ) {
            return Err(RuntimeError::Config(format!(
                "排除网段 {entry} 覆盖了 TUN 地址 {}：TUN 自己的流量会绕开隧道",
                crate::tun::tun_address()
            )));
        }
    } else {
        validate_port(input.mixed_port, "mixed_port")?;
        if input.mixed_port == input.clash_port {
            return Err(RuntimeError::Config(
                "mixed_port and clash_port must differ".into(),
            ));
        }
    }
    if input.clash_secret.trim().is_empty() {
        return Err(RuntimeError::Config(
            "clash secret must not be empty".into(),
        ));
    }
    Ok(())
}

fn validate_node(node: &NodeDescriptor) -> RuntimeResult<()> {
    validate_server(&node.server)?;
    validate_port(node.server_port, "server_port")
}

fn node_outbound(node: &NodeDescriptor, tag: &str) -> RuntimeResult<Value> {
    let outbound = match &node.protocol {
        ProtocolConfig::VlessReality {
            uuid,
            flow,
            server_name,
            public_key,
            short_id,
            fingerprint,
        } => {
            require(uuid, "uuid")?;
            require(server_name, "server_name")?;
            require(public_key, "public_key")?;
            let mut outbound = json!({
                "type": "vless",
                "tag": tag,
                "server": node.server,
                "server_port": node.server_port,
                "uuid": uuid,
                "tls": {
                    "enabled": true,
                    "server_name": server_name,
                    "utls": {
                        "enabled": true,
                        "fingerprint": fingerprint.clone().unwrap_or_else(|| "chrome".into()),
                    },
                    "reality": {
                        "enabled": true,
                        "public_key": public_key,
                        "short_id": short_id,
                    },
                },
            });
            if let Some(flow) = flow {
                if !flow.trim().is_empty() {
                    outbound["flow"] = json!(flow);
                }
            }
            outbound
        }
        ProtocolConfig::Shadowsocks { password, method } => {
            require(password, "password")?;
            require(method, "method")?;
            // 配置里既有控制面下发的节点，也有用户自建 / 订阅导入的节点：
            // 后者在写入时按 `nodes::SUPPORTED_METHODS` 放行（commands.md §4.2），
            // 这里必须用同一份白名单，否则一个 chacha20 节点会让整份配置建不出来。
            if !crate::nodes::SUPPORTED_METHODS.contains(&method.as_str()) {
                return Err(RuntimeError::Unsupported {
                    message: format!("shadowsocks method {method} is not supported"),
                    details: serde_json::json!({
                        "method": method,
                        "supported": crate::nodes::SUPPORTED_METHODS,
                    }),
                });
            }
            json!({
                "type": "shadowsocks",
                "tag": tag,
                "server": node.server,
                "server_port": node.server_port,
                "method": method,
                "password": password,
            })
        }
        ProtocolConfig::Hysteria2 {
            password,
            server_name,
            insecure,
        } => {
            require(password, "password")?;
            require(server_name, "server_name")?;
            json!({
                "type": "hysteria2",
                "tag": tag,
                "server": node.server,
                "server_port": node.server_port,
                "password": password,
                "tls": {
                    "enabled": true,
                    "server_name": server_name,
                    "insecure": insecure,
                },
            })
        }
    };
    Ok(outbound)
}

pub const PROXY_TAG: &str = "proxy";

fn validate_port(port: u16, field: &str) -> RuntimeResult<()> {
    if port == 0 {
        return Err(RuntimeError::Config(format!("{field} must not be zero")));
    }
    Ok(())
}

fn require(value: &str, field: &str) -> RuntimeResult<()> {
    if value.trim().is_empty() {
        return Err(RuntimeError::Config(format!("{field} must not be empty")));
    }
    Ok(())
}

fn validate_server(server: &str) -> RuntimeResult<()> {
    if server.is_empty() || server.len() > 253 {
        return Err(RuntimeError::Config("server host is invalid".into()));
    }
    if server.contains("://") {
        return Err(RuntimeError::Config(
            "server must be a bare host, not a URL".into(),
        ));
    }
    if server
        .chars()
        .any(|c| c.is_whitespace() || c == '/' || c == '\\' || c.is_control())
    {
        return Err(RuntimeError::Config(
            "server host contains illegal characters".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vless_node() -> NodeDescriptor {
        NodeDescriptor {
            id: "jp-01".into(),
            name: "东京 01".into(),
            server: "203.0.113.10".into(),
            server_port: 443,
            protocol: ProtocolConfig::VlessReality {
                uuid: "00000000-0000-0000-0000-000000000000".into(),
                flow: Some("xtls-rprx-vision".into()),
                server_name: "www.example.com".into(),
                public_key: "PUBLIC_KEY".into(),
                short_id: "ab12".into(),
                fingerprint: None,
            },
        }
    }

    fn input(node: NodeDescriptor) -> BuildInput {
        BuildInput::new(node, 2080, 19090, "secret".into())
    }

    #[test]
    fn vless_reality_shape_matches_the_template() {
        let config = build(&input(vless_node())).unwrap();
        assert_eq!(config["inbounds"][0]["listen"], "127.0.0.1");
        assert_eq!(config["inbounds"][0]["listen_port"], 2080);
        assert_eq!(config["route"]["final"], "proxy");
        assert_eq!(config["outbounds"][0]["type"], "vless");
        assert_eq!(config["outbounds"][0]["tls"]["reality"]["enabled"], true);
        assert_eq!(
            config["outbounds"][0]["tls"]["utls"]["fingerprint"],
            "chrome"
        );
        assert_eq!(
            config["experimental"]["clash_api"]["external_controller"],
            "127.0.0.1:19090"
        );
        assert_eq!(config["experimental"]["clash_api"]["secret"], "secret");
    }

    #[test]
    fn hysteria2_shape_matches_the_template() {
        let node = NodeDescriptor {
            id: "sg-01".into(),
            name: String::new(),
            server: "198.51.100.7".into(),
            server_port: 8443,
            protocol: ProtocolConfig::Hysteria2 {
                password: "pass".into(),
                server_name: "hy.example.com".into(),
                insecure: false,
            },
        };
        let config = build(&input(node)).unwrap();
        assert_eq!(config["outbounds"][0]["type"], "hysteria2");
        assert_eq!(config["outbounds"][0]["tls"]["enabled"], true);
        assert_eq!(
            config["outbounds"][0]["tls"]["server_name"],
            "hy.example.com"
        );
    }

    #[test]
    fn shadowsocks_outbound_matches_the_template() {
        let node = NodeDescriptor {
            id: "seed-hk-01".into(),
            name: "香港 01".into(),
            server: "198.51.100.9".into(),
            server_port: 8388,
            protocol: ProtocolConfig::Shadowsocks {
                password: "p@ss".into(),
                method: "aes-256-gcm".into(),
            },
        };
        let config = build(&input(node)).unwrap();
        assert_eq!(config["outbounds"][0]["type"], "shadowsocks");
        assert_eq!(config["outbounds"][0]["method"], "aes-256-gcm");
        assert_eq!(config["outbounds"][0]["server_port"], 8388);
        assert_eq!(config["outbounds"][0]["password"], "p@ss");
        // shadowsocks 没有 TLS 块。
        assert!(config["outbounds"][0].get("tls").is_none());
    }

    /// 本地自建 / 订阅节点用的是 `nodes::SUPPORTED_METHODS`（commands.md §4.2），
    /// 这里若查控制面那份只含 aes-256-gcm 的白名单，整份配置会建不出来：
    /// 加过一个 chacha20 节点后，连免费节点也会报 UNSUPPORTED。
    #[test]
    fn a_locally_supported_shadowsocks_method_is_accepted() {
        let node = NodeDescriptor {
            id: "custom-01".into(),
            name: "自建 01".into(),
            server: "198.51.100.10".into(),
            server_port: 8388,
            protocol: ProtocolConfig::Shadowsocks {
                password: "p@ss".into(),
                method: "chacha20-ietf-poly1305".into(),
            },
        };
        let config = build(&input(node)).unwrap();
        assert_eq!(config["outbounds"][0]["method"], "chacha20-ietf-poly1305");
    }

    #[test]
    fn an_unsupported_shadowsocks_method_is_rejected() {
        let node = NodeDescriptor {
            id: "seed-hk-01".into(),
            name: "香港 01".into(),
            server: "198.51.100.9".into(),
            server_port: 8388,
            protocol: ProtocolConfig::Shadowsocks {
                password: "p@ss".into(),
                method: "rc4-md5".into(),
            },
        };
        let error = build(&input(node)).unwrap_err();
        assert_eq!(error.code(), "UNSUPPORTED");
    }

    #[test]
    fn shadowsocks_debug_output_redacts_the_password() {
        let node = NodeDescriptor {
            id: "seed-hk-01".into(),
            name: "香港 01".into(),
            server: "198.51.100.9".into(),
            server_port: 8388,
            protocol: ProtocolConfig::Shadowsocks {
                password: "p@ss".into(),
                method: "aes-256-gcm".into(),
            },
        };
        let text = format!("{:?}", input(node));
        assert!(!text.contains("p@ss"), "{text}");
        assert!(text.contains("<redacted>"), "{text}");
    }

    #[test]
    fn rejects_a_url_in_the_server_field() {
        let mut node = vless_node();
        node.server = "https://evil.example.com".into();
        assert!(build(&input(node)).is_err());
    }

    #[test]
    fn rejects_port_collision_between_inbound_and_clash() {
        let node = vless_node();
        let err = build(&BuildInput::new(node, 2080, 2080, "s".into())).unwrap_err();
        assert!(matches!(err, RuntimeError::Config(_)));
    }

    #[test]
    fn never_embeds_the_display_name() {
        let config = build(&input(vless_node())).unwrap();
        let text = serde_json::to_string(&config).unwrap();
        assert!(!text.contains("东京"));
    }

    #[test]
    fn debug_output_redacts_credentials() {
        let text = format!("{:?}", input(vless_node()));
        assert!(!text.contains("00000000-0000-0000-0000-000000000000"));
        assert!(!text.contains("\"secret\""));
        assert!(text.contains("<redacted>"));
    }

    #[test]
    fn routed_config_uses_selector_and_only_referenced_rule_sets() {
        let plan = crate::rules::plan::RoutePlan {
            rule_sets: vec![json!({
                "tag": "geosite-cn", "type": "local", "format": "binary", "path": "/rules/geosite/cn.srs"
            })],
            route_rules: vec![json!({
                "rule_set": ["geosite-cn"], "action": "route", "outbound": "route-local"
            })],
            route_final: "proxy",
            dns: json!({
                // 本地 DNS **不带** `detour`：我们的 `direct` 出站是空对象，
                // 1.14 的 run 会 FATAL，check 查不出来（见 `rules/plan.rs`）。
                "servers": [{"type": "udp", "tag": "dns-local-1", "server": "223.5.5.5"}],
                "rules": [{"rule_set": ["geosite-cn"], "server": "dns-local-1"}],
                "final": "dns-local-1",
                "strategy": "prefer_ipv4"
            }),
            outbound_local: Some("direct"),
            referenced: vec!["geosite-cn".into()],
        };
        let config = build_routed(&input(vless_node()), &plan).unwrap();

        let tags = config["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|outbound| outbound["tag"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(tags, vec!["node-jp-01", "proxy", "direct", "route-local"]);
        assert_eq!(config["outbounds"][1]["outbounds"][0], "node-jp-01");
        assert_eq!(config["outbounds"][3]["default"], "direct");
        assert_eq!(config["route"]["final"], "proxy");
        assert_eq!(config["route"]["rule_set"].as_array().unwrap().len(), 1);
        assert_eq!(config["route"]["rule_set"][0]["tag"], "geosite-cn");
        assert!(config.get("dns").is_some());
    }

    fn routed_plan() -> crate::rules::plan::RoutePlan {
        crate::rules::plan::RoutePlan {
            rule_sets: vec![json!({
                "tag": "geosite-cn", "type": "local", "format": "binary", "path": "/rules/geosite/cn.srs"
            })],
            route_rules: vec![
                json!({ "ip_is_private": true, "action": "route", "outbound": "direct" }),
                json!({
                    "rule_set": ["geosite-cn"], "action": "route", "outbound": "route-local"
                }),
            ],
            route_final: "proxy",
            dns: json!({
                "servers": [
                    {"type": "udp", "tag": "dns-local-1", "server": "223.5.5.5"},
                    {"type": "https", "tag": "dns-remote-1", "server": "1.1.1.1", "detour": "proxy"}
                ],
                "rules": [{"rule_set": ["geosite-cn"], "server": "dns-local-1"}],
                "final": "dns-remote-1",
                "strategy": "prefer_ipv4"
            }),
            outbound_local: Some("direct"),
            referenced: vec!["geosite-cn".into()],
        }
    }

    fn tun_input() -> BuildInput {
        input(vless_node()).with_tun_excludes(crate::tun::excludes(&[], &[]))
    }

    #[test]
    fn tun_differs_from_proxy_only_in_inbound_and_dns_strategy() {
        let tun = build_routed(&tun_input(), &routed_plan()).unwrap();
        let proxy = build_routed(&input(vless_node()), &routed_plan()).unwrap();

        assert_eq!(tun["inbounds"][0]["type"], "tun");
        assert_eq!(tun["inbounds"][0]["tag"], "tun-in");
        assert_eq!(tun["inbounds"][0]["address"][0], crate::tun::tun_address());
        assert_eq!(tun["inbounds"][0]["auto_route"], true);
        // 这两个字段不能省：空 `stack` 在 macOS 上落到 mixed，TCP 走内核 NAT，
        // 实测握手永远不完成；空 `mtu` 落到 65535，MSS 会变成 65495。
        assert_eq!(tun["inbounds"][0]["stack"], "gvisor");
        assert_eq!(tun["inbounds"][0]["mtu"], 9000);
        // 系统解析器连接期指向公网 DNS 223.5.5.5（不是 TUN 对端：对端在排除段里），
        // 查询被 auto_route 收进隧道后由 dns_mode 接管。
        assert_eq!(tun["inbounds"][0]["dns_mode"], "hijack");
        assert!(
            tun["inbounds"][0].get("listen_port").is_none(),
            "TUN 没有代理端口"
        );
        #[cfg(target_os = "windows")]
        assert_eq!(
            tun["inbounds"][0]["interface_name"],
            veyl_tun::identity::tun_interface_name_windows(),
            "Windows 必须写死本产品自己的适配器名，默认 tun0 会与另一个产品撞名"
        );
        #[cfg(not(target_os = "windows"))]
        assert!(
            tun["inbounds"][0].get("interface_name").is_none(),
            "interface_name 留空；写死名字在 macOS 上会 bad tun name"
        );
        assert!(
            tun["inbounds"][0].get("auto_detect_interface").is_none(),
            "它属于 route，不属于 inbound——写在 inbound 会让整个配置解析失败"
        );

        assert_eq!(proxy["inbounds"][0]["type"], "mixed");
        assert_eq!(proxy["inbounds"][0]["listen"], "127.0.0.1");

        // 出站、route.rule_set 与 final 必须逐字相同。**有意为之的差异**：入站
        // （tun vs mixed）、TUN 的 DNS 强制 `ipv4_only`（我们不接管 IPv6，见
        // `tun::TUN_DNS_STRATEGY`），以及 Windows TUN 的 route.rules 多一条
        // IPv6 reject（`build_routed_multi`，macOS 与系统代理模式没有）。再改
        // 策略时这条会提醒。
        assert_eq!(tun["outbounds"], proxy["outbounds"]);
        assert_eq!(tun["route"]["final"], proxy["route"]["final"]);
        assert_eq!(tun["route"]["rule_set"], proxy["route"]["rule_set"]);
        assert_eq!(tun["dns"]["strategy"], "ipv4_only");
        assert_eq!(proxy["dns"]["strategy"], "prefer_ipv4");
        // 除 strategy 外，DNS 配置必须逐字相同。
        let mut tun_dns = tun["dns"].clone();
        let mut proxy_dns = proxy["dns"].clone();
        assert!(tun_dns.as_object_mut().unwrap().remove("strategy").is_some());
        assert!(proxy_dns
            .as_object_mut()
            .unwrap()
            .remove("strategy")
            .is_some());
        assert_eq!(tun_dns, proxy_dns, "DNS 除 strategy 外不许有差异");
    }

    #[test]
    fn tun_rule_order_is_sniff_hijack_then_routing() {
        let config = build_routed(&tun_input(), &routed_plan()).unwrap();
        let rules = config["route"]["rules"].as_array().unwrap();

        assert_eq!(rules[0]["action"], "sniff", "嗅探必须最前");
        assert_eq!(rules[1]["protocol"], "dns");
        assert_eq!(rules[1]["action"], "hijack-dns", "DNS 劫持必须早于分流");
        // Windows TUN 在 transport 与 plan 之间多一条 IPv6 reject（见
        // `build_routed_multi`），plan 起始下标后移一位。
        let plan_start = if cfg!(target_os = "windows") { 3 } else { 2 };
        assert_eq!(rules[plan_start]["ip_is_private"], true);

        let last = rules.last().unwrap();
        assert_eq!(last["protocol"], "quic");
        assert_eq!(last["action"], "reject", "TUN 必须在分流后拒绝 QUIC");

        let sniffers = rules[0]["sniffer"].as_array().unwrap();
        assert!(
            sniffers.iter().any(|item| item == "dns"),
            "sniffer 不含 dns 时 hijack-dns 永远不命中"
        );
    }

    #[test]
    fn tun_sets_auto_detect_interface_on_route() {
        let config = build_routed(&tun_input(), &routed_plan()).unwrap();
        assert_eq!(config["route"]["auto_detect_interface"], true);
    }

    #[test]
    fn tun_inbound_carries_the_exclusion_table() {
        let user = vec!["172.30.0.0/16".to_string()];
        let input = input(vless_node()).with_tun_excludes(crate::tun::excludes(&[], &user));
        let config = build_routed(&input, &routed_plan()).unwrap();
        let excluded = config["inbounds"][0]["route_exclude_address"]
            .as_array()
            .unwrap();
        assert!(excluded.iter().any(|item| item == "100.64.0.0/10"));
        assert!(excluded.iter().any(|item| item == "172.30.0.0/16"));
    }

    #[test]
    fn tun_without_excludes_is_rejected() {
        // 空表意味着内网也进隧道，必须从生成阶段拦住。
        let input = input(vless_node()).with_connect_mode(ConnectMode::Tun);
        let error = build_routed(&input, &routed_plan()).unwrap_err();
        assert!(matches!(error, RuntimeError::Config(_)), "{error}");
    }

    /// Windows 的 TUN 地址落在 fakeip 段里：排除表必须先把它摘掉，
    /// 否则「TUN 地址 ∩ 排除段」这条校验会拒绝掉我们自己生成的配置。
    #[test]
    fn the_windows_exclusion_table_can_hold_its_own_tun_address() {
        let excludes = crate::tun::cidr::remove_covering(
            crate::tun::FIXED_EXCLUDES.iter().copied(),
            crate::tun::tun_address_windows(),
        );
        assert!(!excludes.iter().any(|entry| entry == "198.18.0.0/15"));
        assert_eq!(
            crate::tun::cidr::first_covering(
                excludes.iter().map(String::as_str),
                crate::tun::tun_address_windows()
            ),
            None
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_user_exclusion_covering_the_tun_address_by_bare_ip_is_rejected() {
        // 裸 IP 必须按 /32 参与判定；去掉这个默认值这条会变红。
        let user = vec!["198.18.0.1".to_string()];
        let input = input(vless_node()).with_tun_excludes(crate::tun::excludes(&[], &user));
        let error = build_routed(&input, &routed_plan()).unwrap_err();
        assert!(matches!(error, RuntimeError::Config(_)), "{error}");
        assert!(format!("{error}").contains("198.18.0.1"), "{error}");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_inbound_uses_strict_route_and_the_gvisor_stack() {
        let config = build_routed(&tun_input(), &routed_plan()).unwrap();
        let inbound = &config["inbounds"][0];
        assert_eq!(inbound["address"][0], crate::tun::tun_address_windows());
        // 第二个地址是 IPv6 ULA：没有它 sing-tun 会给整机 WFP 加 IPv6 block，
        // 连 ::1 回环一起封掉（绑定 localhost→::1 的工具报 WSAEACCES）。
        assert_eq!(
            inbound["address"][1],
            crate::tun::TUN_ADDRESS_WINDOWS6,
            "Windows TUN 必须带 IPv6 地址，否则 ::1 回环也被封"
        );
        assert_eq!(inbound["stack"], crate::tun::TUN_STACK);
        assert_eq!(inbound["mtu"], crate::tun::TUN_MTU);
        assert_eq!(inbound["strict_route"], true);
        assert_eq!(
            inbound["interface_name"],
            veyl_tun::identity::tun_interface_name_windows(),
            "Windows 必须写死本产品自己的适配器名，默认 tun0 会与另一个产品撞名"
        );

        // 生成的排除表里不能有覆盖 TUN 地址的段。
        let excluded = inbound["route_exclude_address"].as_array().unwrap();
        assert_eq!(
            crate::tun::cidr::first_covering(
                excluded.iter().filter_map(|value| value.as_str()),
                crate::tun::tun_address_windows()
            ),
            None
        );
    }

    /// Windows TUN 的地址是配置对 sing-tun 的承诺：v6 ULA 一旦被改掉/删掉，
    /// sing-tun 会重新走「全机 WFP IPv6 block」分支（连 ::1 回环一起封）。
    /// golden 值直接钉字面量，并与常量互相对照——两边任何一侧漂移都会红。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_addresses_are_pinned_to_golden_values() {
        assert_eq!(crate::tun::tun_address_windows(), "198.18.0.1/15");
        assert_eq!(crate::tun::TUN_ADDRESS_WINDOWS6, "fdfe:7665:796c::1/64");
        let config = build_routed(&tun_input(), &routed_plan()).unwrap();
        assert_eq!(
            config["inbounds"][0]["address"],
            json!(["198.18.0.1/15", "fdfe:7665:796c::1/64"])
        );
    }

    /// Windows TUN 的 IPv6 拒绝规则必须在 plan 规则之前：IPv6 目的地一律拒绝，
    /// 不依赖任何分流命中；transport 规则仍是最前两条（DNS 不受影响），
    /// QUIC 拒绝仍在 plan 之后（既有行为不挪位置）。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_tun_rejects_ipv6_before_plan_rules() {
        let config = build_routed(&tun_input(), &routed_plan()).unwrap();
        let rules = config["route"]["rules"].as_array().unwrap();

        let reject6 = rules
            .iter()
            .position(|rule| rule["ip_version"] == 6 && rule["action"] == "reject")
            .expect("Windows TUN 必须拒绝 IPv6 目的地");
        let first_plan = rules
            .iter()
            .position(|rule| rule["ip_is_private"] == true)
            .expect("plan 的第一条规则应存在");
        assert!(reject6 < first_plan, "IPv6 拒绝必须先于 plan 规则");

        assert_eq!(rules[0]["action"], "sniff");
        assert_eq!(rules[1]["action"], "hijack-dns", "DNS 劫持不受影响");
        assert!(reject6 > 1, "IPv6 拒绝必须在 transport 规则之后");

        let quic = rules
            .iter()
            .position(|rule| rule["protocol"] == "quic")
            .expect("QUIC 拒绝规则应存在");
        assert!(quic > first_plan, "QUIC 拒绝仍在 plan 规则之后");
    }

    #[test]
    fn both_modes_declare_default_domain_resolver() {
        // 1.14 起缺它是 FATAL，不是降级。
        let proxy = build_routed(&input(vless_node()), &routed_plan()).unwrap();
        let tun = build_routed(&tun_input(), &routed_plan()).unwrap();
        assert_eq!(proxy["route"]["default_domain_resolver"], "dns-local-1");
        assert_eq!(tun["route"]["default_domain_resolver"], "dns-local-1");
    }

    #[test]
    fn tun_dns_strategy_is_ipv4_only_on_both_platforms() {
        let tun = build_routed(&tun_input(), &routed_plan()).unwrap();
        assert_eq!(tun["dns"]["strategy"], "ipv4_only");
        assert_eq!(tun["dns"]["strategy"], crate::tun::TUN_DNS_STRATEGY);
        // 将来给 TUN 做 IPv6 接管时，把这里、TUN_DNS_STRATEGY 与 routing.md §6.3
        // 一起改回来；在那之前放 AAAA 进去只会指向一个没有出口的 TUN。
    }

    #[test]
    fn tun_forces_ipv4_only_dns_but_proxy_mode_is_untouched() {
        let tun = build_routed(&tun_input(), &routed_plan()).unwrap();
        assert_eq!(tun["dns"]["strategy"], "ipv4_only");
        // 系统代理模式不经过 TUN，IPv6 仍然可用，不要一起改。
        let proxy = build_routed(&input(vless_node()), &routed_plan()).unwrap();
        assert_eq!(proxy["dns"]["strategy"], "prefer_ipv4");
    }

    #[test]
    fn proxy_mode_never_gets_sniff_rules() {
        let config = build_routed(&input(vless_node()), &routed_plan()).unwrap();
        let rules = config["route"]["rules"].as_array().unwrap();
        assert!(
            rules.iter().all(|rule| rule["action"] != "sniff"),
            "系统代理模式下不需要嗅探"
        );
    }

    /// IPv6 reject 只在 Windows TUN 里生成。系统代理模式不经过 TUN，
    /// IPv6 仍然可用，不能把整条 v6 一起拒掉。
    #[test]
    fn proxy_mode_never_gets_the_ipv6_reject_rule() {
        let config = build_routed(&input(vless_node()), &routed_plan()).unwrap();
        let rules = config["route"]["rules"].as_array().unwrap();
        assert!(
            rules.iter().all(|rule| rule.get("ip_version").is_none()),
            "系统代理模式不能出现 ip_version 规则"
        );
    }

    #[test]
    fn build_refuses_tun_without_a_route_plan() {
        let error = build(&tun_input()).unwrap_err();
        assert!(matches!(error, RuntimeError::Config(_)));
        assert!(format!("{error}").contains("build_routed"));
    }

    #[test]
    fn routed_multi_selector_lists_every_node_for_probing() {
        let plan = crate::rules::plan::RoutePlan {
            rule_sets: vec![],
            route_rules: vec![],
            route_final: "proxy",
            dns: json!({ "servers": [], "rules": [], "final": "dns-local-1" }),
            outbound_local: Some("direct"),
            referenced: vec![],
        };
        let first = vless_node();
        let mut second = vless_node();
        second.id = "sg-01".into();
        second.server = "198.51.100.7".into();
        let config =
            build_routed_multi(&input(first.clone()), &[first, second], "sg-01", &plan).unwrap();

        let selector = config["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|outbound| outbound["tag"] == "proxy")
            .unwrap();
        assert_eq!(
            selector["outbounds"],
            json!(["node-jp-01", "node-sg-01"]),
            "配置内每个节点都要在 selector 里，Clash 才能逐个测延迟"
        );
        assert_eq!(selector["default"], "node-sg-01");
    }
}

/// 补充的负向用例：已有模块覆盖了结构形状与端口冲突，
/// 这里补「关键字段缺失」和「产品标识不落配置」两类——
/// 前者是 `sing-box check` 拦不住的（它只做 schema 校验）。
#[cfg(test)]
mod negative_tests {
    use super::*;

    fn node_with(protocol: ProtocolConfig) -> NodeDescriptor {
        NodeDescriptor {
            id: "jp-01".into(),
            name: "东京 01".into(),
            server: "203.0.113.10".into(),
            server_port: 443,
            protocol,
        }
    }

    fn vless_protocol() -> ProtocolConfig {
        ProtocolConfig::VlessReality {
            uuid: "00000000-0000-0000-0000-000000000000".into(),
            flow: Some("xtls-rprx-vision".into()),
            server_name: "www.example.com".into(),
            public_key: "PUBLIC_KEY".into(),
            short_id: "ab12".into(),
            fingerprint: None,
        }
    }

    #[test]
    fn rejects_empty_uuid_before_sing_box_check() {
        // TC-CFG-003：实测 `sing-box check` 会放过缺 uuid 的 vless 出站，
        // 所以生成阶段必须自己拦住。
        let mut protocol = vless_protocol();
        if let ProtocolConfig::VlessReality { uuid, .. } = &mut protocol {
            *uuid = String::new();
        }
        let error = build(&BuildInput::new(
            node_with(protocol),
            2080,
            19090,
            "secret".into(),
        ))
        .expect_err("缺 uuid 必须在生成阶段报错");
        assert!(format!("{error}").contains("uuid"), "错误信息应指向 uuid");
    }

    #[test]
    fn rejects_blank_public_key() {
        let mut protocol = vless_protocol();
        if let ProtocolConfig::VlessReality { public_key, .. } = &mut protocol {
            *public_key = "   ".into();
        }
        assert!(build(&BuildInput::new(
            node_with(protocol),
            2080,
            19090,
            "secret".into()
        ))
        .is_err());
    }

    #[test]
    fn rejects_zero_ports_and_blank_secret() {
        assert!(build(&BuildInput::new(
            node_with(vless_protocol()),
            0,
            19090,
            "s".into()
        ))
        .is_err());
        assert!(build(&BuildInput::new(
            node_with(vless_protocol()),
            2080,
            0,
            "s".into()
        ))
        .is_err());
        assert!(
            build(&BuildInput::new(
                node_with(vless_protocol()),
                2080,
                19090,
                "  ".into()
            ))
            .is_err(),
            "空 clash secret 必须拒绝"
        );
    }

    #[test]
    fn config_contains_no_product_identity() {
        // TC-CFG-006：配置里不得出现我们的标识或遥测字段。
        let config = build(&BuildInput::new(
            node_with(vless_protocol()),
            2080,
            19090,
            "secret".into(),
        ))
        .unwrap();
        let text = serde_json::to_string(&config).unwrap();
        for needle in ["veyl", "Veyl", "aivpn", "AIVPN", "telemetry", "device_id"] {
            assert!(!text.contains(needle), "配置里不应出现 {needle}");
        }
        assert!(!text.contains("东京 01"), "节点名称不应写进配置");
    }
}
