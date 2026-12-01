//! Shadowsocks 节点解析与导入。
//!
//! 本阶段只做 Shadowsocks 节点：
//! - 订阅 / 文本：`ss://` 列表（含整段 base64）、Clash 配置的块状 `proxies:` 子集，
//!   或 sing-box 配置的 `outbounds` 数组（只取 `type: shadowsocks`）；
//! - 手动模式五个字段：name / server / port / password / method。
//!
//! 密码只在内存与本模块的返回结构里出现，落库时由服务层写入 `secrets.enc`。

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::public_http;

const MAX_SUBSCRIPTION_BYTES: usize = 1024 * 1024;

/// sing-box 支持的 Shadowsocks 方法。只做 shadowsocks，不猜其它协议。
/// 不收 `none`：明文隧道等于没有加密。
pub const SUPPORTED_METHODS: &[&str] = &[
    "aes-128-gcm",
    "aes-192-gcm",
    "aes-256-gcm",
    "aes-128-ctr",
    "aes-192-ctr",
    "aes-256-ctr",
    "chacha20-ietf-poly1305",
    "xchacha20-ietf-poly1305",
    "2022-blake3-aes-128-gcm",
    "2022-blake3-aes-256-gcm",
    "2022-blake3-chacha20-poly1305",
];

#[derive(Clone, Serialize, Deserialize)]
pub struct ParsedNode {
    pub name: String,
    pub server: String,
    pub port: u16,
    pub method: String,
    #[serde(skip_serializing)]
    pub password: String,
}

impl std::fmt::Debug for ParsedNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParsedNode")
            .field("name", &self.name)
            .field("server", &self.server)
            .field("port", &self.port)
            .field("method", &self.method)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// 与 `commands.md` §4.1 的 `ImportSkipReason` 一一对应。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    UnsupportedScheme,
    UnsupportedMethod,
    Malformed,
    Duplicate,
    SubscriptionEmpty,
}

impl SkipReason {
    pub fn as_str(self) -> &'static str {
        match self {
            SkipReason::UnsupportedScheme => "unsupported_scheme",
            SkipReason::UnsupportedMethod => "unsupported_method",
            SkipReason::Malformed => "malformed",
            SkipReason::Duplicate => "duplicate",
            SkipReason::SubscriptionEmpty => "subscription_empty",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SkippedNode {
    pub name: Option<String>,
    pub reason: SkipReason,
    /// 只用于日志，不回显给调用方。
    pub detail: String,
}

impl SkippedNode {
    pub fn new(reason: SkipReason, detail: impl Into<String>) -> Self {
        Self {
            name: None,
            reason,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Subscription {
    pub nodes: Vec<ParsedNode>,
    pub skipped: Vec<SkippedNode>,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Fetch(String),
}

impl ImportError {
    pub fn code(&self) -> &'static str {
        match self {
            ImportError::Unsupported(_) | ImportError::Invalid(_) => "INVALID_ARGUMENT",
            ImportError::Fetch(_) => "UPSTREAM_ERROR",
        }
    }

    pub fn reason(&self) -> &'static str {
        match self {
            // 认出是 Clash / sing-box 配置，但里面没有能用的 Shadowsocks 节点。
            ImportError::Unsupported(_) => "not_subscription",
            // 内容压根不是节点列表（空、乱码、没有 ss://，也不是 Clash / sing-box 配置）。
            ImportError::Invalid(_) => "not_node_text",
            ImportError::Fetch(_) => "fetch_failed",
        }
    }
}

/// 节点去重键：`sha256(name \x1f server \x1f port \x1f method)`。
pub fn source_key(name: &str, server: &str, port: u16, method: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{name}\x1f{server}\x1f{port}\x1f{method}").as_bytes());
    hex::encode(hasher.finalize())
}

/// URL 订阅的稳定键：`sha256(server \x1f port \x1f method)`，**不含名称**。
///
/// 服务商给节点改名不该换节点 id，否则旧行被删、改名与当前节点一起丢。
/// 同一 endpoint 即使名称或密码不同也只保留一行（首个胜出）。
pub fn url_source_key(server: &str, port: u16, method: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{server}\x1f{port}\x1f{method}").as_bytes());
    hex::encode(hasher.finalize())
}

/// 按来源选去重键：`url` 不含名称，`seed` / `manual` / `owned` 仍用含名称的公式。
pub fn source_key_for(source: &str, name: &str, server: &str, port: u16, method: &str) -> String {
    if source == crate::store::configs::SOURCE_URL {
        url_source_key(server, port, method)
    } else {
        source_key(name, server, port, method)
    }
}

/// 节点 id：`nod_` + `sha256(source \x1f source_key)` 前 16 位。
///
/// 不同来源可以有同名同地址的两条（`docs/data-model.md` §3.2）。
pub fn node_id(source: &str, key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{source}\x1f{key}").as_bytes());
    format!("nod_{}", &hex::encode(hasher.finalize())[..16])
}

pub fn password_ref(node_id: &str) -> String {
    format!("node:{node_id}")
}

/// 拉取并解析订阅。只解析，不连接。
pub async fn fetch_subscription(url: &str) -> Result<Subscription, ImportError> {
    let response = public_http::get(url, None, MAX_SUBSCRIPTION_BYTES)
        .await
        .map_err(ImportError::Fetch)?;
    let body = String::from_utf8(response.body)
        .map_err(|_| ImportError::Invalid("链接内容不是 UTF-8 文本".into()))?;
    parse_subscription(&body)
}

/// 解析一段订阅：Clash 配置取其中的 `proxies:` 子集；否则优先按 base64 解码，
/// 失败时接受已经展开的 `ss://` 列表。
pub fn parse_subscription(text: &str) -> Result<Subscription, ImportError> {
    // Windows 编辑器写出的 UTF-8 常带 BOM：不去掉，首行会被当成未知格式。
    let raw = text.trim_start_matches('\u{feff}').trim();
    if raw.is_empty() {
        return Err(ImportError::Invalid("链接内容为空".into()));
    }

    if let Some(subscription) = parse_clash_proxies(raw) {
        return finish_config(subscription);
    }

    // sing-box 配置是 JSON 对象；顶层数组不认，避免把任意 JSON 文本当成配置。
    if raw.starts_with('{') {
        if let Some(subscription) = parse_singbox_outbounds(raw) {
            return finish_config(subscription);
        }
    }

    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let decoded = decode_base64(&compact)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|text| text.contains("ss://"));

    let body = match decoded {
        Some(decoded) => decoded,
        None if raw.contains("ss://") => raw.to_string(),
        None => {
            return Err(ImportError::Invalid(
                "内容里没有 ss:// 链接，也不是 Clash 或 sing-box 配置".into(),
            ))
        }
    };

    let mut subscription = Subscription::default();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !line.starts_with("ss://") {
            subscription
                .skipped
                .push(SkippedNode::new(SkipReason::UnsupportedScheme, "不是 ss:// 链接"));
            continue;
        }
        match parse_ss_uri(line) {
            Ok(node) => subscription.nodes.push(node),
            Err(error) => subscription.skipped.push(error),
        }
    }

    if subscription.nodes.is_empty() {
        if subscription.skipped.is_empty() {
            subscription
                .skipped
                .push(SkippedNode::new(SkipReason::SubscriptionEmpty, "链接里没有节点"));
        }
        return Err(ImportError::Invalid(
            "链接里没有可用的 Shadowsocks 节点".into(),
        ));
    }
    Ok(subscription)
}

/// 配置文件（Clash 或 sing-box）解析完的统一出口：一条 ss 都没有时，
/// 不管上游走的是哪条分支，用户看到的都是同一句话。
fn finish_config(subscription: Subscription) -> Result<Subscription, ImportError> {
    if subscription.nodes.is_empty() {
        return Err(ImportError::Unsupported(
            "配置文件里没有可用的 Shadowsocks 节点".into(),
        ));
    }
    Ok(subscription)
}

/// sing-box 里的组 / 内建出站：是配置结构，不是节点，静默忽略、不计入 skipped。
const SINGBOX_GROUP_TYPES: &[&str] = &["urltest", "selector", "direct", "block", "dns"];

/// 手写解析 sing-box 配置的 `outbounds` 子集：只取 `type: shadowsocks`。
///
/// 完整配置（带 `inbounds` / `route` / `dns`）与只含 `outbounds` 的最小对象都接受；
/// 不是「带 outbounds 数组的 JSON 对象」时返回 `None`，交回调用方继续按其它格式试。
fn parse_singbox_outbounds(text: &str) -> Option<Subscription> {
    let value: Value = serde_json::from_str(text).ok()?;
    let outbounds = value.get("outbounds")?.as_array()?;

    let mut subscription = Subscription::default();
    for outbound in outbounds {
        let Some(object) = outbound.as_object() else {
            subscription
                .skipped
                .push(SkippedNode::new(SkipReason::Malformed, "出站条目不是对象"));
            continue;
        };
        let kind = object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let name = object
            .get("tag")
            .and_then(Value::as_str)
            .map(|tag| tag.trim().to_string())
            .filter(|tag| !tag.is_empty());
        if kind.is_empty() {
            push_clash_skip(
                &mut subscription,
                &name,
                SkipReason::Malformed,
                "缺少 type",
            );
            continue;
        }
        if SINGBOX_GROUP_TYPES.contains(&kind.as_str()) {
            continue;
        }
        if kind != "shadowsocks" {
            push_clash_skip(
                &mut subscription,
                &name,
                SkipReason::UnsupportedScheme,
                "只支持 ss 类型的节点",
            );
            continue;
        }
        let has_plugin = object
            .get("plugin")
            .and_then(Value::as_str)
            .map(|plugin| !plugin.trim().is_empty())
            .unwrap_or(false);
        if has_plugin {
            push_clash_skip(
                &mut subscription,
                &name,
                SkipReason::Malformed,
                "暂不支持带 plugin 的 Shadowsocks 节点",
            );
            continue;
        }

        let server = object
            .get("server")
            .and_then(Value::as_str)
            .map(str::to_string);
        let method = object
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_string);
        let password = object
            .get("password")
            .and_then(Value::as_str)
            .map(str::to_string);
        let port = match outbound_port(object.get("server_port")) {
            Ok(Some(port)) => port,
            Ok(None) => {
                push_clash_skip(
                    &mut subscription,
                    &name,
                    SkipReason::Malformed,
                    "节点信息不完整（server / server_port / method / password）",
                );
                continue;
            }
            Err(detail) => {
                push_clash_skip(&mut subscription, &name, SkipReason::Malformed, detail);
                continue;
            }
        };
        let (Some(server), Some(method), Some(password)) = (server, method, password) else {
            push_clash_skip(
                &mut subscription,
                &name,
                SkipReason::Malformed,
                "节点信息不完整（server / server_port / method / password）",
            );
            continue;
        };
        push_ss_node(&mut subscription, name, server, port, method, password);
    }
    Some(subscription)
}

/// `server_port`：认数字，也认被写成字符串的数字；缺省返回 `None`，写了但不合法报错。
fn outbound_port(value: Option<&Value>) -> Result<Option<u16>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|number| u16::try_from(number).ok())
            .filter(|port| *port > 0)
            .map(Some)
            .ok_or_else(|| "端口不合法".to_string()),
        Some(Value::String(text)) => text
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .map(Some)
            .ok_or_else(|| "端口不合法".to_string()),
        Some(_) => Err("端口不合法".to_string()),
    }
}

/// Clash 配置里的一个节点条目。只收块状写法里的六个字段，其余忽略。
#[derive(Default)]
struct ClashEntry {
    name: Option<String>,
    kind: Option<String>,
    server: Option<String>,
    port: Option<String>,
    cipher: Option<String>,
    password: Option<String>,
    plugin: bool,
    malformed: Option<String>,
}

impl ClashEntry {
    fn add_line(&mut self, line: &str) {
        if self.malformed.is_some() {
            return;
        }
        let Some((key, value)) = line.split_once(':') else {
            self.malformed = Some("这一行不是 key: value".into());
            return;
        };
        let key = key.trim().to_ascii_lowercase();
        let scalar = yaml_scalar(value);
        let fail = |entry: &mut Self, detail: String| entry.malformed = Some(detail);
        match key.as_str() {
            "name" | "type" | "server" | "port" | "cipher" | "password" => match scalar {
                Ok(text) => {
                    let slot = match key.as_str() {
                        "name" => &mut self.name,
                        "type" => &mut self.kind,
                        "server" => &mut self.server,
                        "port" => &mut self.port,
                        "cipher" => &mut self.cipher,
                        _ => &mut self.password,
                    };
                    *slot = Some(text);
                }
                Err(detail) => fail(self, detail),
            },
            "plugin" => match scalar {
                Ok(text) => self.plugin = !text.is_empty(),
                Err(detail) => fail(self, detail),
            },
            // 合并键会引入我们没解析过的字段来源，按不认识的写法处理。
            "<<" => self.malformed = Some("暂不支持 YAML 合并键".into()),
            _ => {}
        }
    }
}

/// 取一个 YAML 标量：支持单 / 双引号与行尾注释；锚点、别名、未闭合引号都算不合法。
fn yaml_scalar(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    if value.starts_with('*') || value.starts_with('&') {
        return Err("暂不支持 YAML 锚点 / 别名".into());
    }
    if let Some(body) = value.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = body.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                '"' => return Ok(out),
                _ => out.push(ch),
            }
        }
        return Err("引号没有闭合".into());
    }
    if let Some(body) = value.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = body.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    out.push('\'');
                } else {
                    return Ok(out);
                }
            } else {
                out.push(ch);
            }
        }
        return Err("引号没有闭合".into());
    }
    // YAML 的注释必须跟在空白后面：`p@ss#word` 里的 # 是密码的一部分。
    let bare = match value.find(" #") {
        Some(index) => &value[..index],
        None => value,
    };
    Ok(bare.trim_end().to_string())
}

fn push_clash_skip(
    subscription: &mut Subscription,
    name: &Option<String>,
    reason: SkipReason,
    detail: impl Into<String>,
) {
    let mut skipped = SkippedNode::new(reason, detail);
    skipped.name = name.clone();
    subscription.skipped.push(skipped);
}

fn finish_clash_entry(entry: ClashEntry, subscription: &mut Subscription) {
    let name = entry.name.clone();
    if let Some(detail) = entry.malformed {
        push_clash_skip(subscription, &name, SkipReason::Malformed, detail);
        return;
    }
    match entry.kind.as_deref().map(str::trim) {
        Some(kind) if kind.eq_ignore_ascii_case("ss") => {}
        Some(kind) if kind.is_empty() => {
            push_clash_skip(subscription, &name, SkipReason::Malformed, "缺少 type");
            return;
        }
        Some(_) => {
            push_clash_skip(
                subscription,
                &name,
                SkipReason::UnsupportedScheme,
                "只支持 ss 类型的节点",
            );
            return;
        }
        None => {
            push_clash_skip(subscription, &name, SkipReason::Malformed, "缺少 type");
            return;
        }
    }
    if entry.plugin {
        push_clash_skip(
            subscription,
            &name,
            SkipReason::Malformed,
            "暂不支持带 plugin 的 Shadowsocks 节点",
        );
        return;
    }
    let (Some(server), Some(port), Some(cipher), Some(password)) =
        (entry.server, entry.port, entry.cipher, entry.password)
    else {
        push_clash_skip(
            subscription,
            &name,
            SkipReason::Malformed,
            "节点信息不完整（server / port / cipher / password）",
        );
        return;
    };
    let port = match port.trim().parse::<u16>() {
        Ok(port) if port > 0 => port,
        _ => {
            push_clash_skip(subscription, &name, SkipReason::Malformed, "端口不合法");
            return;
        }
    };
    push_ss_node(subscription, name, server, port, cipher, password);
}

/// 一条候选 ss 节点的公共收尾：地址 / 算法 / 密码校验 + 名称兜底。
/// Clash 与 sing-box 两条解析路径共用，别再各写一份。
fn push_ss_node(
    subscription: &mut Subscription,
    name: Option<String>,
    server: String,
    port: u16,
    method: String,
    password: String,
) {
    let server = server.trim().to_string();
    if !server_is_valid(&server) {
        push_clash_skip(subscription, &name, SkipReason::Malformed, "服务器地址不合法");
        return;
    }
    let method = method.trim().to_ascii_lowercase();
    if password.trim().is_empty() {
        push_clash_skip(subscription, &name, SkipReason::Malformed, "缺少密码");
        return;
    }
    if let Err(error) = validate_method_password(&method, &password) {
        push_clash_skip(
            subscription,
            &name,
            SkipReason::UnsupportedMethod,
            error.to_string(),
        );
        return;
    }
    // 名称统一收口：去空白、空名回落到 server:port、按字符截断到数据库上限。
    let name = normalize_node_name(name, &server, port);
    subscription.nodes.push(ParsedNode {
        name,
        server,
        port,
        method,
        password,
    });
}

/// 节点名称的唯一收口：去空白、空名回落到 `server:port`、按字符截断到数据库上限。
///
/// `ss://`、Clash 与 sing-box 三条导入路径都走这里——名称超长时 `upsert_node`
/// 会整条拒绝，用户看到的是「导入失败」而不是「名字被截短」。
fn normalize_node_name(name: Option<String>, server: &str, port: u16) -> String {
    let name = name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{server}:{port}"));
    let mut name: String = name
        .chars()
        .take(crate::store::configs::MAX_NODE_NAME_CHARS)
        .collect();
    if name.is_empty() {
        name = format!("{server}:{port}");
    }
    name
}

fn server_is_valid(server: &str) -> bool {
    !server.is_empty()
        && server.len() <= 253
        && !server.contains("://")
        && !server
            .chars()
            .any(|ch| ch.is_whitespace() || ch == '/' || ch == '\\' || ch.is_control())
}

/// 手写解析 Clash 配置的块状 `proxies:` 子集：不引 YAML 依赖，也就不用担心
/// 别名展开这类以订阅内容为入口的问题。没有根级 `proxies:` 时返回 `None`。
fn parse_clash_proxies(text: &str) -> Option<Subscription> {
    let mut found = false;
    let mut subscription = Subscription::default();
    let mut current: Option<ClashEntry> = None;
    // 只有与条目同缩进的 `-` 才是新条目；字段只认与首字段同缩进的行，
    // 更深的是嵌套 map / list，整段忽略——订阅内容不可信，不能让它覆盖外层字段。
    let mut item_indent: Option<usize> = None;
    let mut field_indent: Option<usize> = None;

    for raw in text.lines() {
        if !found {
            if let Some(rest) = raw.strip_prefix("proxies:") {
                found = true;
                let rest = rest.trim();
                let rest = match rest.find(" #") {
                    Some(index) => rest[..index].trim(),
                    None => rest,
                };
                if !rest.is_empty() && rest != "[]" {
                    subscription.skipped.push(SkippedNode::new(
                        SkipReason::Malformed,
                        "暂不支持 flow 写法的 proxies 列表",
                    ));
                }
            }
            continue;
        }

        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw.len() - raw.trim_start_matches([' ', '\t']).len();
        if indent == 0 && !trimmed.starts_with('-') {
            // 根级其它键：proxies 段到此结束。
            break;
        }

        if trimmed.starts_with('-') {
            match item_indent {
                Some(base) if indent != base => continue, // 嵌套 list，不是条目
                Some(_) => {}
                None => item_indent = Some(indent),
            }
            if let Some(entry) = current.take() {
                finish_clash_entry(entry, &mut subscription);
            }
            let after_dash = &trimmed[1..];
            let lead = after_dash.len() - after_dash.trim_start_matches([' ', '\t']).len();
            let content = after_dash.trim();
            let mut entry = ClashEntry::default();
            if content.starts_with('{') {
                entry.malformed = Some("暂不支持 flow 写法的节点".into());
                field_indent = None;
            } else if content.is_empty() {
                field_indent = None;
            } else {
                field_indent = Some(indent + 1 + lead);
                entry.add_line(content);
            }
            current = Some(entry);
            continue;
        }

        let Some(entry) = current.as_mut() else {
            continue;
        };
        match field_indent {
            None => {
                field_indent = Some(indent);
                entry.add_line(trimmed);
            }
            Some(base) if indent == base => entry.add_line(trimmed),
            Some(_) => {}
        }
    }
    if let Some(entry) = current.take() {
        finish_clash_entry(entry, &mut subscription);
    }

    found.then_some(subscription)
}


/// 解析单条 `ss://`。
///
/// 支持 SIP002（`ss://base64(method:password)@host:port#tag`）与旧式整段
/// base64（`ss://base64(method:password@host:port)#tag`）。
pub fn parse_ss_uri(uri: &str) -> Result<ParsedNode, SkippedNode> {
    let rest = uri
        .trim()
        .strip_prefix("ss://")
        .ok_or_else(|| SkippedNode::new(SkipReason::UnsupportedScheme, "不是 ss:// 链接"))?;

    let (before_fragment, fragment) = match rest.split_once('#') {
        Some((head, tag)) => (head, percent_decode(tag)),
        None => (rest, String::new()),
    };
    let (body, query) = match before_fragment.split_once('?') {
        Some((head, query)) => (head, query),
        None => (before_fragment, ""),
    };

    if query_has_plugin(query) {
        return Err(SkippedNode::new(
            SkipReason::Malformed,
            "暂不支持带 plugin 的 Shadowsocks 节点",
        ));
    }

    let (userinfo, hostport) = if let Some((userinfo, hostport)) = body.rsplit_once('@') {
        (userinfo.to_string(), hostport.to_string())
    } else {
        let decoded = decode_base64(body).ok_or_else(|| {
            SkippedNode::new(SkipReason::Malformed, "ss 链接不是合法的 base64")
        })?;
        let decoded = String::from_utf8(decoded)
            .map_err(|_| SkippedNode::new(SkipReason::Malformed, "ss 链接解码后不是 UTF-8"))?;
        let (userinfo, hostport) = decoded
            .rsplit_once('@')
            .ok_or_else(|| SkippedNode::new(SkipReason::Malformed, "ss 链接缺少服务器地址"))?;
        (userinfo.to_string(), hostport.to_string())
    };

    let userinfo = percent_decode(&userinfo);
    let credentials = if userinfo.contains(':') {
        userinfo
    } else {
        let decoded = decode_base64(&userinfo)
            .ok_or_else(|| SkippedNode::new(SkipReason::Malformed, "凭据不是合法的 base64"))?;
        String::from_utf8(decoded)
            .map_err(|_| SkippedNode::new(SkipReason::Malformed, "凭据不是 UTF-8"))?
    };
    let (method, password) = credentials
        .split_once(':')
        .ok_or_else(|| SkippedNode::new(SkipReason::Malformed, "缺少 method:password"))?;
    let method = method.trim().to_ascii_lowercase();
    if password.is_empty() {
        return Err(SkippedNode::new(SkipReason::Malformed, "缺少密码"));
    }
    if let Err(error) = validate_method_password(&method, password) {
        let mut skipped = SkippedNode::new(SkipReason::UnsupportedMethod, error.to_string());
        if !fragment.trim().is_empty() {
            skipped.name = Some(fragment.trim().to_string());
        }
        return Err(skipped);
    }

    let (server, port) = split_host_port(&hostport).map_err(|detail| {
        SkippedNode::new(SkipReason::Malformed, detail)
    })?;
    let name = if fragment.trim().is_empty() {
        format!("{server}:{port}")
    } else {
        fragment.trim().to_string()
    };
    let name = normalize_node_name(Some(name), &server, port);

    Ok(ParsedNode {
        name,
        server,
        port,
        method,
        password: password.to_string(),
    })
}

/// 2022 系列的密码是 base64 编码的 PSK，长度固定；普通密码会让 sing-box
/// 拒绝整份配置，所以写入与运行时都要先过这一关。
pub fn validate_method_password(method: &str, password: &str) -> Result<(), ImportError> {
    if !SUPPORTED_METHODS.contains(&method) {
        return Err(ImportError::Unsupported(format!("不支持的加密方式：{method}")));
    }
    let expected = match method {
        "2022-blake3-aes-128-gcm" => 16,
        "2022-blake3-aes-256-gcm" | "2022-blake3-chacha20-poly1305" => 32,
        _ => return Ok(()),
    };
    let decoded = [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD]
        .into_iter()
        .find_map(|engine| engine.decode(password).ok());
    match decoded {
        Some(bytes) if bytes.len() == expected => Ok(()),
        _ => Err(ImportError::Unsupported(format!(
            "{method} 的密码必须是 {expected} 字节的 base64 密钥"
        ))),
    }
}

/// 手动模式的输入校验。返回的字段已 trim（密码除外）。
pub fn validate_manual(
    name: &str,
    server: &str,
    port: u16,
    password: &str,
    method: &str,
) -> Result<ParsedNode, ImportError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ImportError::Invalid("节点名不能为空".into()));
    }
    if name.chars().count() > 64 {
        return Err(ImportError::Invalid("节点名最多 64 个字符".into()));
    }

    let server = server.trim();
    if server.is_empty() || server.len() > 253 {
        return Err(ImportError::Invalid("服务器地址不合法".into()));
    }
    if server.contains("://")
        || server
            .chars()
            .any(|c| c.is_whitespace() || c == '/' || c == '\\' || c.is_control())
    {
        return Err(ImportError::Invalid(
            "服务器地址只填主机名或 IP，不要带协议".into(),
        ));
    }
    if port == 0 {
        return Err(ImportError::Invalid("端口必须在 1-65535 之间".into()));
    }

    if password.trim().is_empty() {
        return Err(ImportError::Invalid("密码不能为空".into()));
    }
    if password.chars().count() > 256 {
        return Err(ImportError::Invalid("密码最多 256 个字符".into()));
    }

    let method = method.trim().to_ascii_lowercase();
    if !SUPPORTED_METHODS.contains(&method.as_str()) {
        return Err(ImportError::Unsupported(format!(
            "不支持的加密方式：{method}"
        )));
    }

    Ok(ParsedNode {
        name: name.to_string(),
        server: server.to_string(),
        port,
        method,
        password: password.to_string(),
    })
}

fn query_has_plugin(query: &str) -> bool {
    query.split('&').any(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        key.eq_ignore_ascii_case("plugin") && !value.trim().is_empty()
    })
}

fn split_host_port(hostport: &str) -> Result<(String, u16), String> {
    let hostport = hostport.trim().trim_end_matches('/');
    let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
        let (host, after) = rest
            .split_once(']')
            .ok_or_else(|| "IPv6 地址缺少右括号".to_string())?;
        let port = after
            .strip_prefix(':')
            .ok_or_else(|| "缺少端口".to_string())?;
        (host.to_string(), port)
    } else {
        let (host, port) = hostport
            .rsplit_once(':')
            .ok_or_else(|| "缺少端口".to_string())?;
        (host.to_string(), port)
    };

    if host.trim().is_empty() {
        return Err("缺少服务器地址".into());
    }
    let port: u16 = port
        .parse()
        .map_err(|_| "端口不是 1-65535 之间的数字".to_string())?;
    if port == 0 {
        return Err("端口必须在 1-65535 之间".into());
    }
    Ok((host, port))
}

fn decode_base64(value: &str) -> Option<Vec<u8>> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(bytes) = engine.decode(trimmed) {
            return Some(bytes);
        }
    }
    None
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;

    fn encode(value: &str) -> String {
        STANDARD.encode(value.as_bytes())
    }

    #[test]
    fn parses_sip002_with_base64_userinfo_and_tag() {
        let uri = format!(
            "ss://{}@203.0.113.10:8388#%E6%B4%9B%E6%9D%89%E7%9F%B6",
            encode("aes-256-gcm:pa:ss")
        );
        let node = parse_ss_uri(&uri).unwrap();
        assert_eq!(node.name, "洛杉矶");
        assert_eq!(node.server, "203.0.113.10");
        assert_eq!(node.port, 8388);
        assert_eq!(node.method, "aes-256-gcm");
        assert_eq!(node.password, "pa:ss");
    }

    #[test]
    fn parses_plaintext_userinfo() {
        let node = parse_ss_uri("ss://chacha20-ietf-poly1305:pw@example.com:443#Tokyo").unwrap();
        assert_eq!(node.method, "chacha20-ietf-poly1305");
        assert_eq!(node.name, "Tokyo");
    }

    #[test]
    fn parses_legacy_fully_base64_uri() {
        let uri = format!("ss://{}#Legacy", encode("aes-128-gcm:secret@198.51.100.7:9000"));
        let node = parse_ss_uri(&uri).unwrap();
        assert_eq!(node.server, "198.51.100.7");
        assert_eq!(node.port, 9000);
        assert_eq!(node.name, "Legacy");
    }

    #[test]
    fn parses_ipv6_hosts() {
        let uri = "ss://aes-256-gcm:pw@[2001:4860::1]:8388#v6";
        let node = parse_ss_uri(uri).unwrap();
        assert_eq!(node.server, "2001:4860::1");
        assert_eq!(node.port, 8388);
    }

    #[test]
    fn rejects_plugins_unsupported_methods_and_bad_ports() {
        let cases = [
            ("ss://aes-256-gcm:pw@example.com:8388/?plugin=obfs-local", SkipReason::Malformed),
            ("ss://rc4-md5:pw@example.com:8388", SkipReason::UnsupportedMethod),
            ("ss://aes-256-gcm:pw@example.com:0", SkipReason::Malformed),
            ("ss://aes-256-gcm:@example.com:8388", SkipReason::Malformed),
            ("vmess://abc", SkipReason::UnsupportedScheme),
        ];
        for (uri, expected) in cases {
            let skipped = parse_ss_uri(uri).unwrap_err();
            assert_eq!(skipped.reason, expected, "{uri}");
        }
    }

    #[test]
    fn parses_a_base64_multi_node_subscription() {
        let list = [
            format!("ss://{}@203.0.113.10:8388#A", encode("aes-256-gcm:pw-a")),
            format!("ss://{}@203.0.113.11:8388#B", encode("aes-256-gcm:pw-b")),
            "vmess://unsupported".to_string(),
        ]
        .join("\n");
        let subscription = parse_subscription(&encode(&list)).unwrap();
        assert_eq!(subscription.nodes.len(), 2);
        assert_eq!(subscription.skipped.len(), 1);
        assert_eq!(
            subscription.skipped[0].reason,
            SkipReason::UnsupportedScheme
        );
        assert_eq!(subscription.nodes[0].name, "A");
        assert_eq!(subscription.nodes[1].password, "pw-b");
    }

    #[test]
    fn accepts_a_plain_ss_list_too_and_reports_garbage() {
        let text = "ss://aes-256-gcm:pw@203.0.113.10:8388#A\nnot-a-node";
        let subscription = parse_subscription(text).unwrap();
        assert_eq!(subscription.nodes.len(), 1);
        assert_eq!(subscription.skipped.len(), 1);
    }

    #[test]
    fn a_subscription_without_nodes_reports_not_node_text() {
        let error = parse_subscription("vmess://a\nvmess://b").unwrap_err();
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert_eq!(error.reason(), "not_node_text");
        assert!(matches!(error, ImportError::Invalid(_)));
    }

    /// Clash 配置的最小外形：根级 `proxies:` + 后面的其它根键。
    fn clash(proxies: &str) -> String {
        format!(
            "port: 7890\nproxies:\n{proxies}\nproxy-groups:\n  - name: PROXY\n    type: select\n    proxies:\n      - 东京 01\n"
        )
    }

    #[test]
    fn parses_shadowsocks_entries_from_a_clash_proxies_block() {
        let text = clash(
            r#"  - name: "东京 01"
    type: ss
    server: 203.0.113.10
    port: 8388
    cipher: aes-256-gcm
    password: pw-tokyo
  - name: 'SGP'
    type: ss
    server: sgp.example.com
    port: 443
    cipher: chacha20-ietf-poly1305
    password: "p@ss:word" // secret-scan:allow 测试夹具
  - name: 坏类型
    type: vmess
    server: 203.0.113.12
    port: 443
    cipher: auto
    password: uuid"#,
        );

        let subscription = parse_subscription(&text).unwrap();
        assert_eq!(subscription.nodes.len(), 2);
        assert_eq!(subscription.nodes[0].name, "东京 01");
        assert_eq!(subscription.nodes[0].server, "203.0.113.10");
        assert_eq!(subscription.nodes[0].port, 8388);
        assert_eq!(subscription.nodes[0].method, "aes-256-gcm");
        assert_eq!(subscription.nodes[0].password, "pw-tokyo");
        assert_eq!(subscription.nodes[1].name, "SGP");
        assert_eq!(subscription.nodes[1].method, "chacha20-ietf-poly1305");
        assert_eq!(subscription.nodes[1].password, "p@ss:word");
        assert_eq!(subscription.skipped.len(), 1);
        assert_eq!(subscription.skipped[0].reason, SkipReason::UnsupportedScheme);
        assert_eq!(subscription.skipped[0].name.as_deref(), Some("坏类型"));
    }

    #[test]
    fn clash_values_support_quotes_comments_and_default_names() {
        let text = clash(
            "  - name: '狮城'   # 备注\n    type: \"ss\"\n    server: \"198.51.100.20\"\n    port: \"8388\"\n    cipher: AES-256-GCM\n    password: 'it''s'\n  - type: ss\n    server: 198.51.100.21\n    port: 8388\n    cipher: aes-256-gcm\n    password: pw",
        );

        let subscription = parse_subscription(&text).unwrap();
        assert_eq!(subscription.nodes.len(), 2);
        assert_eq!(subscription.nodes[0].name, "狮城");
        assert_eq!(subscription.nodes[0].port, 8388);
        assert_eq!(subscription.nodes[0].method, "aes-256-gcm");
        assert_eq!(subscription.nodes[0].password, "it's");
        assert_eq!(subscription.nodes[1].name, "198.51.100.21:8388");
    }

    #[test]
    fn clash_skips_incomplete_entries() {
        let text = clash(
            r#"  - name: 缺密码
    type: ss
    server: 198.51.100.30
    port: 8388
    cipher: aes-256-gcm
  - name: 端口越界
    type: ss
    server: 198.51.100.31
    port: 70000
    cipher: aes-256-gcm
    password: pw
  - name: 缺地址
    type: ss
    port: 8388
    cipher: aes-256-gcm
    password: pw"#,
        );

        let subscription = parse_subscription(&text).unwrap_err();
        assert_eq!(subscription.reason(), "not_subscription", "一条都用不了");
    }

    #[test]
    fn clash_incomplete_entries_are_skipped_but_good_ones_remain() {
        let text = clash(
            r#"  - name: 缺密码
    type: ss
    server: 198.51.100.30
    port: 8388
    cipher: aes-256-gcm
  - name: 正常
    type: ss
    server: 198.51.100.31
    port: 8388
    cipher: aes-256-gcm
    password: pw"#,
        );

        let subscription = parse_subscription(&text).unwrap();
        assert_eq!(subscription.nodes.len(), 1);
        assert_eq!(subscription.skipped.len(), 1);
        assert_eq!(subscription.skipped[0].reason, SkipReason::Malformed);
        assert_eq!(subscription.skipped[0].name.as_deref(), Some("缺密码"));
    }

    #[test]
    fn clash_rejects_unknown_ciphers_and_bad_psk() {
        let text = clash(
            r#"  - name: 旧算法
    type: ss
    server: 198.51.100.40
    port: 8388
    cipher: rc4-md5
    password: pw
  - name: 普通密码
    type: ss
    server: 198.51.100.41
    port: 8388
    cipher: 2022-blake3-aes-128-gcm
    password: plain-password"#,
        );

        let subscription = parse_subscription(&text).unwrap_err();
        assert_eq!(subscription.reason(), "not_subscription");
    }

    #[test]
    fn clash_accepts_a_2022_entry_with_a_real_psk() {
        let key = STANDARD.encode([3u8; 16]);
        let text = clash(&format!(
            "  - name: PSK\n    type: ss\n    server: 198.51.100.42\n    port: 8388\n    cipher: 2022-blake3-aes-128-gcm\n    password: {key}"
        ));

        let subscription = parse_subscription(&text).unwrap();
        assert_eq!(subscription.nodes.len(), 1);
        assert_eq!(subscription.nodes[0].method, "2022-blake3-aes-128-gcm");
        assert_eq!(subscription.nodes[0].password, key);
    }

    #[test]
    fn clash_rejects_an_empty_password() {
        let text = clash(
            "  - name: 空密码\n    type: ss\n    server: 198.51.100.45\n    port: 8388\n    cipher: aes-256-gcm\n    password: \"\"",
        );

        let subscription = parse_subscription(&text).unwrap_err();
        assert_eq!(subscription.reason(), "not_subscription");
    }

    #[test]
    fn a_bom_does_not_hide_the_first_line() {
        // 带 BOM 的文件（Windows 编辑器常见）首行不能被当成未知格式。
        let text = "\u{feff}proxies:\n  - name: BOM\n    type: ss\n    server: 198.51.100.46\n    port: 8388\n    cipher: aes-256-gcm\n    password: pw";
        assert_eq!(parse_subscription(&text).unwrap().nodes.len(), 1);
        assert_eq!(
            parse_subscription("\u{feff}ss://aes-256-gcm:pw@203.0.113.10:8388#A")
                .unwrap()
                .nodes
                .len(),
            1
        );
    }

    #[test]
    fn clash_ignores_fields_nested_deeper_than_the_entry() {
        let text = clash(
            r#"  - name: 嵌套
    type: ss
    server: 198.51.100.47
    port: 8388
    cipher: aes-256-gcm
    password: outer
    ws-opts:
      password: inner
      cipher: rc4-md5
      server: 203.0.113.99"#,
        );

        let subscription = parse_subscription(&text).unwrap();
        assert_eq!(subscription.nodes.len(), 1, "外层字段不能被嵌套 map 覆盖");
        assert_eq!(subscription.nodes[0].server, "198.51.100.47");
        assert_eq!(subscription.nodes[0].method, "aes-256-gcm");
        assert_eq!(subscription.nodes[0].password, "outer");
    }

    #[test]
    fn clash_ignores_nested_lists_instead_of_forging_entries() {
        let text = clash(
            r#"  - name: 嵌套列表
    type: ss
    server: 198.51.100.48
    port: 8388
    cipher: aes-256-gcm
    password: pw
    alpn:
      - h2
      - ss"#,
        );

        let subscription = parse_subscription(&text).unwrap();
        assert_eq!(subscription.nodes.len(), 1, "嵌套列表不能伪造条目");
        assert!(subscription.skipped.is_empty(), "{:?}", subscription.skipped);
        assert_eq!(subscription.nodes[0].name, "嵌套列表");
    }

    #[test]
    fn clash_type_and_cipher_are_case_insensitive() {
        let text = clash(
            "  - name: 大写\n    type: SS\n    server: 198.51.100.49\n    port: 8388\n    cipher: AES-256-GCM\n    password: pw",
        );
        let subscription = parse_subscription(&text).unwrap();
        assert_eq!(subscription.nodes.len(), 1);
        assert_eq!(subscription.nodes[0].method, "aes-256-gcm");
    }

    #[test]
    fn clash_skips_plugin_entries() {
        let text = clash(
            r#"  - name: 带插件
    type: ss
    server: 198.51.100.50
    port: 8388
    cipher: aes-256-gcm
    password: pw
    plugin: obfs
    plugin-opts:
      mode: tls"#,
        );

        let error = parse_subscription(&text).unwrap_err();
        assert_eq!(error.reason(), "not_subscription");
    }

    #[test]
    fn clash_skips_flow_style_and_anchors() {
        let text = clash(
            r#"  - {name: 流式, type: ss, server: 198.51.100.60, port: 8388, cipher: aes-256-gcm, password: pw}
  - name: 锚点
    type: ss
    server: 198.51.100.61
    port: 8388
    cipher: aes-256-gcm
    password: &psk pw
  - name: 别名
    type: ss
    server: 198.51.100.62
    port: 8388
    cipher: aes-256-gcm
    password: *psk"#,
        );

        let error = parse_subscription(&text).unwrap_err();
        assert_eq!(error.reason(), "not_subscription");
    }

    #[test]
    fn a_clash_config_without_shadowsocks_is_not_a_subscription() {
        let text = clash(
            "  - name: v\n    type: vmess\n    server: 198.51.100.70\n    port: 443\n    cipher: auto\n    password: uuid",
        );

        let error = parse_subscription(&text).unwrap_err();
        assert_eq!(error.reason(), "not_subscription");
        assert!(matches!(error, ImportError::Unsupported(_)));
    }

    /// sing-box 配置的最小外形：根级 `outbounds`，外面包一层真实配置里常见的其它键。
    fn singbox(outbounds: &str) -> String {
        format!(
            r#"{{"log":{{"level":"info"}},"inbounds":[],"outbounds":{outbounds},"route":{{"final":"direct"}}}}"#
        )
    }

    #[test]
    fn parses_shadowsocks_outbounds_from_a_full_singbox_config() {
        let text = singbox(
            r#"[{"type":"shadowsocks","tag":"东京 01","server":"203.0.113.10","server_port":8388,"method":"aes-256-gcm","password":"pw-tokyo"}]"#,
        );
        let subscription = parse_subscription(&text).unwrap();
        assert_eq!(subscription.nodes.len(), 1);
        assert_eq!(subscription.nodes[0].name, "东京 01");
        assert_eq!(subscription.nodes[0].server, "203.0.113.10");
        assert_eq!(subscription.nodes[0].port, 8388);
        assert_eq!(subscription.nodes[0].method, "aes-256-gcm");
        assert_eq!(subscription.nodes[0].password, "pw-tokyo");
        assert!(subscription.skipped.is_empty(), "组条目不应被计入跳过");
    }

    #[test]
    fn long_node_names_are_truncated_to_the_database_limit() {
        let long = "节".repeat(80);
        let text = singbox(&format!(
            r#"[{{"type":"shadowsocks","tag":"{long}","server":"198.51.100.8","server_port":8388,"method":"aes-256-gcm","password":"pw"}}]"#
        ));
        let subscription = parse_subscription(&text).unwrap();
        let name = &subscription.nodes[0].name;
        assert_eq!(
            name.chars().count(),
            crate::store::configs::MAX_NODE_NAME_CHARS,
            "名称必须按字符截断到数据库上限"
        );
        assert!(name.starts_with('节'));

        // ss:// 的 tag 走同一个收口，同样要截断。
        let tag = "%E8%8A%82".repeat(80);
        let uri = format!(
            "ss://{}@198.51.100.9:8388#{tag}",
            encode("aes-256-gcm:pw-long")
        );
        let node = parse_ss_uri(&uri).unwrap();
        assert_eq!(
            node.name.chars().count(),
            crate::store::configs::MAX_NODE_NAME_CHARS,
            "ss:// 的 tag 也要截断"
        );

        // 截断后的名称必须能落库：数据库按字符校验 1..=64。
        let store = crate::store::Store::open_in_memory().unwrap();
        let conn = store.conn();
        crate::store::configs::upsert_node(
            &conn,
            &crate::store::configs::NewNode {
                id: "nod_long_name",
                name,
                server: "198.51.100.8",
                port: 8388,
                method: "aes-256-gcm",
                password_ref: "node:nod_long_name",
                source: crate::store::configs::SOURCE_MANUAL,
                source_key: "long-name",
            },
        )
        .unwrap();
    }

    #[test]
    fn singbox_accepts_a_minimal_outbounds_only_object() {
        let text = r#"{"outbounds":[{"type":"shadowsocks","server":"198.51.100.7","server_port":"9000","method":"chacha20-ietf-poly1305","password":"pw"}]}"#;
        let subscription = parse_subscription(text).unwrap();
        assert_eq!(subscription.nodes.len(), 1);
        assert_eq!(subscription.nodes[0].port, 9000, "字符串端口也认");
        assert_eq!(
            subscription.nodes[0].name, "198.51.100.7:9000",
            "没有 tag 时用地址做名字"
        );
    }

    #[test]
    fn singbox_keeps_only_ss_and_ignores_group_outbounds() {
        let text = singbox(
            r#"[
                {"type":"selector","tag":"proxy","outbounds":["a"]},
                {"type":"urltest","tag":"auto","outbounds":["a"]},
                {"type":"direct","tag":"direct"},
                {"type":"shadowsocks","tag":"a","server":"203.0.113.10","server_port":8388,"method":"aes-256-gcm","password":"pw"},
                {"type":"vmess","tag":"v","server":"203.0.113.11","server_port":443},
                {"type":"hysteria2","tag":"h","server":"203.0.113.12","server_port":443,"password":"pw"}
            ]"#,
        );
        let subscription = parse_subscription(&text).unwrap();
        assert_eq!(subscription.nodes.len(), 1);
        let skipped: Vec<_> = subscription
            .skipped
            .iter()
            .map(|skip| (skip.name.as_deref(), skip.reason))
            .collect();
        assert_eq!(
            skipped,
            vec![
                (Some("v"), SkipReason::UnsupportedScheme),
                (Some("h"), SkipReason::UnsupportedScheme),
            ]
        );
    }

    #[test]
    fn singbox_skips_bad_ports_incomplete_entries_and_bad_psks() {
        let text = singbox(
            r#"[
                {"type":"shadowsocks","tag":"越界","server":"203.0.113.20","server_port":70000,"method":"aes-256-gcm","password":"pw"},
                {"type":"shadowsocks","tag":"缺字段","server":"203.0.113.21","server_port":8388,"method":"aes-256-gcm"},
                {"type":"shadowsocks","tag":"坏 PSK","server":"203.0.113.22","server_port":8388,"method":"2022-blake3-aes-128-gcm","password":"plain"},
                {"type":"shadowsocks","tag":"正常","server":"203.0.113.23","server_port":8388,"method":"aes-256-gcm","password":"pw"}
            ]"#,
        );
        let subscription = parse_subscription(&text).unwrap();
        assert_eq!(subscription.nodes.len(), 1);
        let reasons: Vec<_> = subscription.skipped.iter().map(|skip| skip.reason).collect();
        assert_eq!(
            reasons,
            vec![
                SkipReason::Malformed,
                SkipReason::Malformed,
                SkipReason::UnsupportedMethod,
            ]
        );
    }

    #[test]
    fn singbox_skips_shadowsocks_entries_with_a_plugin() {
        let text = singbox(
            r#"[{"type":"shadowsocks","tag":"插件","server":"203.0.113.40","server_port":8388,"method":"aes-256-gcm","password":"pw","plugin":"obfs-local","plugin_opts":"obfs=http"}]"#,
        );
        let error = parse_subscription(&text).unwrap_err();
        assert_eq!(error.reason(), "not_subscription", "带 plugin 的 ss 不算可用节点");
    }

    #[test]
    fn a_singbox_config_without_ss_is_not_a_subscription() {
        let text = singbox(r#"[{"type":"urltest","tag":"auto","outbounds":[]},{"type":"direct","tag":"direct"}]"#);
        let error = parse_subscription(&text).unwrap_err();
        assert_eq!(error.reason(), "not_subscription");
        assert!(error
            .to_string()
            .contains("配置文件里没有可用的 Shadowsocks 节点"));
    }

    #[test]
    fn a_top_level_json_array_or_broken_json_is_not_node_text() {
        let array = r#"[{"type":"shadowsocks","server":"203.0.113.10","server_port":8388,"method":"aes-256-gcm","password":"pw"}]"#;
        assert_eq!(
            parse_subscription(array).unwrap_err().reason(),
            "not_node_text",
            "顶层数组不认，避免误判普通 JSON"
        );
        assert_eq!(
            parse_subscription("{oops").unwrap_err().reason(),
            "not_node_text"
        );
    }

    #[test]
    fn manual_validation_normalises_fields() {
        let node = validate_manual(
            "  洛杉矶 ",
            " 203.0.113.10 ",
            8388,
            "pw",
            "AES-256-GCM",
        )
        .unwrap();
        assert_eq!(node.name, "洛杉矶");
        assert_eq!(node.server, "203.0.113.10");
        assert_eq!(node.method, "aes-256-gcm");
        assert_eq!(node.password, "pw");
    }

    #[test]
    fn manual_validation_rejects_bad_input() {
        assert!(validate_manual("", "203.0.113.10", 8388, "pw", "aes-256-gcm").is_err());
        assert!(validate_manual("n", "https://x", 8388, "pw", "aes-256-gcm").is_err());
        assert!(validate_manual("n", "203.0.113.10", 0, "pw", "aes-256-gcm").is_err());
        assert!(validate_manual("n", "203.0.113.10", 8388, " ", "aes-256-gcm").is_err());
        assert!(validate_manual("n", "203.0.113.10", 8388, "pw", "rc4-md5").is_err());
    }

    /// 明文加密方式等于没有加密，任何入口都不再接受。
    #[test]
    fn rejects_the_none_method_everywhere() {
        assert!(validate_manual("n", "203.0.113.10", 8388, "pw", "none").is_err());
        let skipped = parse_ss_uri("ss://none:pw@example.com:8388").unwrap_err();
        assert_eq!(skipped.reason, SkipReason::UnsupportedMethod);
        assert!(validate_method_password("none", "pw").is_err());
    }

    /// 2022 系列的密码是 base64 的 PSK，长度固定；普通密码会让 sing-box
    /// 拒绝整份配置，所以要在写入前拦住。
    #[test]
    fn psk_methods_need_a_base64_key_of_the_right_length() {
        let key16 = STANDARD.encode([7u8; 16]);
        let key32 = STANDARD.encode([7u8; 32]);
        assert!(validate_method_password("2022-blake3-aes-128-gcm", &key16).is_ok());
        assert!(validate_method_password("2022-blake3-aes-256-gcm", &key32).is_ok());
        assert!(validate_method_password("2022-blake3-chacha20-poly1305", &key32).is_ok());
        assert!(validate_method_password("2022-blake3-aes-128-gcm", "plain-password").is_err());
        assert!(validate_method_password("2022-blake3-aes-256-gcm", &key16).is_err());
        // 其它方法的密码就是密码，不按 PSK 校验。
        assert!(validate_method_password("aes-256-gcm", "pw").is_ok());
    }

    #[test]
    fn a_2022_link_needs_a_decodable_key_too() {
        let plain = parse_ss_uri("ss://2022-blake3-aes-128-gcm:pw@example.com:8388").unwrap_err();
        assert_eq!(plain.reason, SkipReason::UnsupportedMethod);
        let good = format!(
            "ss://2022-blake3-aes-128-gcm:{}@example.com:8388#PSK",
            STANDARD.encode([3u8; 16])
        );
        let node = parse_ss_uri(&good).unwrap();
        assert_eq!(node.method, "2022-blake3-aes-128-gcm");
    }

    #[test]
    fn parsed_nodes_never_serialise_or_debug_the_password() {
        let node = validate_manual("n", "203.0.113.10", 8388, "pw", "aes-256-gcm").unwrap();
        let text = serde_json::to_string(&node).unwrap();
        assert!(!text.contains("pw"), "{text}");
        assert!(!text.contains("password"), "{text}");
        let debug = format!("{node:?}");
        assert!(!debug.contains("pw"), "{debug}");
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn identity_helpers_are_stable_and_source_sensitive() {
        let key = source_key("A", "203.0.113.10", 8388, "aes-256-gcm");
        assert_eq!(key.len(), 64);
        assert_eq!(
            node_id("url", &key),
            node_id("url", &key),
            "同来源同身份必须稳定"
        );
        assert_ne!(
            node_id("url", &key),
            node_id("manual", &key),
            "不同来源允许同名同地址两条"
        );
        assert!(node_id("url", &key).starts_with("nod_"));
    }
}
