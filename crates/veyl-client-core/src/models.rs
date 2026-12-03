//! 订阅拉取共用的最小模型。
//!
//! 规则见 `client/docs/client-apps-technical.md` §6.2 与 `client/docs/ios-technical.md` §9。
//! 失败原因用固定枚举表达，不携带服务端响应体、URL 或令牌——这些内容一旦进入
//! 日志或被持久化，就可能把凭据带出去（PC 评审 B6）。

use std::fmt;

use serde::{Deserialize, Serialize};

/// 正文上限：真实 profile 几 KB，超过视为异常（§6.2）。
pub const MAX_BODY_BYTES: usize = 512 * 1024;

/// 一次拉取的结果。
///
/// 401/403/429 是「同步状态」而不是错误：调用方要据此保留旧配置，
/// 401 还要停止自动刷新（§6.2）。
#[derive(Clone, PartialEq, Eq)]
pub enum FetchOutcome {
    Ok(String),
    /// 令牌失效或已被轮换（401）。
    Unauthorized,
    /// 账户停用（403）。
    Forbidden,
    /// 限流（429），`retry_after` 是服务端给的等待秒数；调用方自行 clamp（如上限 24h）。
    RateLimited {
        retry_after: Option<u64>,
    },
    Failed(SyncError),
}

impl fmt::Debug for FetchOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // profile 含节点凭据，Debug 只报长度。
            Self::Ok(body) => write!(f, "Ok(<{} bytes>)", body.len()),
            Self::Unauthorized => f.write_str("Unauthorized"),
            Self::Forbidden => f.write_str("Forbidden"),
            Self::RateLimited { retry_after } => f
                .debug_struct("RateLimited")
                .field("retry_after", retry_after)
                .finish(),
            Self::Failed(error) => f.debug_tuple("Failed").field(error).finish(),
        }
    }
}

/// 拉取失败的结构化原因。文案固定，不回显任何外部文本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    /// 本地建 HTTP 客户端失败；不携带底层错误，避免把 URL 带进文案。
    #[error("初始化网络客户端失败")]
    Client,
    #[error("同步超时")]
    Timeout,
    #[error("连不上服务器")]
    Connect,
    #[error("网络请求失败")]
    Network,
    #[error("配置过大（上限 512 KiB）")]
    TooLarge,
    #[error("服务器返回了意外重定向（HTTP {status}）")]
    Redirect { status: u16 },
    #[error("服务器暂时不可用（HTTP {status}）")]
    Server { status: u16 },
    #[error("同步失败（HTTP {status}）")]
    Http { status: u16 },
    #[error("服务器返回的内容不是 UTF-8 文本")]
    NotText,
}

/// 一次拉取失败在元数据里的落盘形态。
///
/// 只由 [`FetchOutcome::failure`] 从拉取结果转换而来，文案全部是客户端固定短语；
/// 服务端响应体、URL、令牌没有进入这里的路径（PC 评审 B6）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncFailure {
    /// 令牌失效或被轮换（401）。
    Unauthorized,
    /// 账户停用（403）。
    Forbidden,
    /// 限流（429）。
    RateLimited { retry_after: Option<u64> },
    /// 网络、超限、非预期状态等。
    Failed(SyncError),
    /// 拉取成功但结构校验失败；保留旧配置。
    InvalidConfig,
}

impl SyncFailure {
    pub const UNAUTHORIZED_MESSAGE: &'static str = "订阅令牌已失效，请重新粘贴链接";
    pub const FORBIDDEN_MESSAGE: &'static str = "账户已停用";

    pub fn state(&self) -> SyncState {
        match self {
            // 401 与 403 都停止自动刷新（总体设计 §8：403 与 401 同处理，文案区分）。
            Self::Unauthorized | Self::Forbidden => SyncState::Unauthorized,
            Self::RateLimited { .. } | Self::Failed(_) | Self::InvalidConfig => SyncState::Failed,
        }
    }

    /// 可落盘、可展示的短语；不含 URL、令牌或响应体。
    pub fn message(&self) -> String {
        match self {
            Self::Unauthorized => Self::UNAUTHORIZED_MESSAGE.to_string(),
            Self::Forbidden => Self::FORBIDDEN_MESSAGE.to_string(),
            Self::RateLimited {
                retry_after: Some(seconds),
            } => format!("请求过于频繁，{seconds} 秒后重试"),
            Self::RateLimited { retry_after: None } => "请求过于频繁，稍后重试".to_string(),
            Self::Failed(error) => error.to_string(),
            Self::InvalidConfig => "配置结构无效".to_string(),
        }
    }
}

impl FetchOutcome {
    /// 成功返回 `None`；其余状态转成可安全落盘的失败描述。
    pub fn failure(&self) -> Option<SyncFailure> {
        match self {
            Self::Ok(_) => None,
            Self::Unauthorized => Some(SyncFailure::Unauthorized),
            Self::Forbidden => Some(SyncFailure::Forbidden),
            Self::RateLimited { retry_after } => Some(SyncFailure::RateLimited {
                retry_after: *retry_after,
            }),
            Self::Failed(error) => Some(SyncFailure::Failed(*error)),
        }
    }
}

/// 最近一次同步的结果，对应 `profiles.json` 的 `sync_state`（§6.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    Ok,
    Failed,
    /// 令牌失效；停止自动刷新。
    Unauthorized,
    /// 文件来源从不参与同步。
    Never,
}

/// 分流范围；移动端第一版只保留 Smart/Global 偏好。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrafficScope {
    #[default]
    Smart,
    Global,
}

/// `connecting` 的子状态（iOS 技术设计 §6）：只在 `state = "connecting"` 时出现，
/// 序列化/反序列化都使用小写，宿主侧发大写会被拒绝。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelSubstate {
    RequestingPermission,
    InstallingProfile,
    /// Android 专用：系统 VPN 授权已拿到，正在启动前台服务 / VpnService。
    StartingService,
}

/// 内部代理节点（tag + 类型），用于装配与计数，不给前端。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProxyNode {
    pub tag: String,
    pub kind: String,
}

/// 发给前端的节点摘要：`id` 给 `switch_node`，`name` 是打码后的展示名。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodeBrief {
    pub id: String,
    pub name: String,
}

impl NodeBrief {
    pub fn from_proxy(node: &ProxyNode) -> Self {
        Self {
            id: node.tag.clone(),
            name: masked_node_name(&node.tag),
        }
    }
}

/// 含 `.` / `:` 的 tag 可能是主机名或 IP，统一打码；普通展示名保留。
pub fn masked_node_name(tag: &str) -> String {
    if tag.contains('.') || tag.contains(':') {
        "***".to_string()
    } else {
        tag.to_string()
    }
}

/// 节点测速三态；UI 用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeedState {
    Ok,
    Unreachable,
    Untested,
}

/// 单节点测速结果；camelCase 给 UI。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedTestResult {
    pub tag: String,
    pub state: SpeedState,
    #[serde(default, alias = "delay_ms", skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, alias = "tested_at", skip_serializing_if = "Option::is_none")]
    pub tested_at: Option<i64>,
}

/// 扩展经 `speedChannel` 推送的整包测速快照；给 UI 用 camelCase。
///
/// 扩展落盘 `speeds.json` 时用 snake_case（`delay_ms` / `tested_at`），
/// [`SpeedTestResult`] 的 serde alias 负责兼容；序列化给 UI 一律 camelCase。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub results: Vec<SpeedTestResult>,
    /// 冷启动从 App Group `speeds.json` 读出的上次会话结果；实时推送为 false。
    #[serde(default, skip_serializing_if = "is_false")]
    pub from_cache: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl SpeedSnapshot {
    /// 没有缓存时给 UI 的空快照；`profileId` 回填，避免前端以为拿错配置。
    pub fn empty(profile_id: &str) -> Self {
        Self {
            profile_id: Some(profile_id.to_string()),
            updated_at: None,
            results: Vec::new(),
            from_cache: false,
        }
    }
}

/// 测速命令级错误；映射到 UI 的四个码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpeedTestError {
    #[error("连接后可测")]
    NotReady,
    #[error("测速超时")]
    Timeout,
    #[error("测速失败")]
    UrlTestFailed,
    #[error("当前状态不允许测速")]
    InvalidState,
}

impl SpeedTestError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotReady | Self::InvalidState => "NOT_READY",
            Self::Timeout => "TIMEOUT",
            Self::UrlTestFailed => "URLTEST_FAILED",
        }
    }

    pub fn hint(&self) -> &'static str {
        match self {
            Self::NotReady | Self::InvalidState => "连接这套配置后再测速。",
            Self::Timeout => "节点可能不可用，稍后重试。",
            Self::UrlTestFailed => "重试一次；反复失败时刷新配置。",
        }
    }
}

/// 配置来源。订阅链接的令牌**不在**这里：`secret_ref` 只是密钥存储的账号键，
/// 明文链接只进 Keychain（iOS 技术设计 §7）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProfileSource {
    Subscription {
        host: String,
        /// 不透明占位；本层只透传，不解释内容。
        secret_ref: String,
    },
}

/// 一条配置的元数据（§6.1）。`snake_case` 落盘。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub source: ProfileSource,
    pub node_count: usize,
    pub last_synced_at: Option<i64>,
    pub sync_state: SyncState,
    /// 只放可读短语与状态码，不放 URL/响应体。
    pub sync_error: Option<String>,
    pub created_at: i64,
    /// 用户选过的节点 tag；未连接也要保留。
    #[serde(default)]
    pub selected_node: Option<String>,
    #[serde(default)]
    pub traffic_scope: TrafficScope,
}

/// 发给前端的配置 DTO。
///
/// **刻意不含 `source`**：`host` / `secret_ref` 都不出 Rust。前端的类型省略
/// `source` 不构成保护，必须由序列化边界保证。
///
/// 字段名保持 §6.1 的 snake_case（`node_count` / `last_synced_at` /
/// `sync_state` …）。连接快照 `ConnectionSnapshot` 用的是另一套 camelCase
/// （`profileId`、`since` 等），两者**有意不同**，不要统一。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileView {
    pub id: String,
    pub name: String,
    pub node_count: usize,
    pub last_synced_at: Option<i64>,
    pub sync_state: SyncState,
    pub sync_error: Option<String>,
    pub created_at: i64,
    pub selected_node: Option<String>,
    pub traffic_scope: TrafficScope,
}

impl From<&Profile> for ProfileView {
    fn from(profile: &Profile) -> Self {
        Self {
            id: profile.id.clone(),
            name: profile.name.clone(),
            node_count: profile.node_count,
            last_synced_at: profile.last_synced_at,
            sync_state: profile.sync_state,
            sync_error: profile.sync_error.clone(),
            created_at: profile.created_at,
            selected_node: profile.selected_node.clone(),
            traffic_scope: profile.traffic_scope,
        }
    }
}

impl From<Profile> for ProfileView {
    fn from(profile: Profile) -> Self {
        Self::from(&profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_the_body_limit_from_the_contract() {
        assert_eq!(MAX_BODY_BYTES, 512 * 1024);
    }

    #[test]
    fn failure_messages_are_fixed_and_readable() {
        let cases = [
            (SyncError::Client, "初始化网络客户端失败"),
            (SyncError::Timeout, "同步超时"),
            (SyncError::Connect, "连不上服务器"),
            (SyncError::Network, "网络请求失败"),
            (SyncError::TooLarge, "配置过大（上限 512 KiB）"),
            (SyncError::Redirect { status: 302 }, "HTTP 302"),
            (SyncError::Server { status: 503 }, "HTTP 503"),
            (SyncError::Http { status: 418 }, "HTTP 418"),
            (SyncError::NotText, "UTF-8"),
        ];
        for (error, expected) in cases {
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    /// profile 正文含节点凭据，Debug 不能把它带进日志。
    #[test]
    fn debug_does_not_echo_the_profile_body() {
        let outcome = FetchOutcome::Ok("{\"password\":\"node-secret\"}".to_string());
        let shown = format!("{outcome:?}");
        assert!(!shown.contains("node-secret"), "{shown}");
        assert!(shown.contains("bytes"), "{shown}");
    }

    fn profile() -> Profile {
        Profile {
            id: "p1".into(),
            name: "我的订阅".into(),
            source: ProfileSource::Subscription {
                host: "vpn.example.com".into(),
                secret_ref: "p1".into(),
            },
            node_count: 3,
            last_synced_at: Some(1_763_000_000_000),
            sync_state: SyncState::Ok,
            sync_error: None,
            created_at: 1_763_000_000_000,
            selected_node: None,
            traffic_scope: TrafficScope::Smart,
        }
    }

    /// 元数据只出现 host 与不透明 secret_ref，不能出现完整链接或令牌。
    #[test]
    fn source_serializes_without_a_url_or_token() {
        let value = serde_json::to_value(profile()).unwrap();
        let source = &value["source"];
        assert_eq!(source["kind"], "subscription");
        assert_eq!(source["host"], "vpn.example.com");
        assert_eq!(source["secret_ref"], "p1");
        assert!(source.get("url").is_none());
        let text = value.to_string();
        assert!(!text.contains("https://"), "{text}");
        assert!(!text.contains("mp_"), "{text}");
    }

    #[test]
    fn profile_round_trips_with_snake_case() {
        let value = serde_json::to_value(profile()).unwrap();
        assert!(value.get("sync_state").is_some());
        assert!(value.get("last_synced_at").is_some());
        assert!(value.get("selected_node").is_some());
        assert!(value.get("traffic_scope").is_some());
        let back: Profile = serde_json::from_value(value).unwrap();
        assert_eq!(back, profile());
    }

    /// 前端 DTO 不序列化 source；即使底层字段被污染，也不能把 host/secret_ref 带出去。
    #[test]
    fn profile_view_never_serializes_source() {
        let mut profile = profile();
        profile.source = ProfileSource::Subscription {
            host: "https://veyl:mp_leaked@vpn.example.com".into(),
            secret_ref: format!("mp_{}", "a".repeat(43)),
        };
        let view = ProfileView::from(&profile);
        let text = serde_json::to_string(&view).unwrap();
        assert!(!text.contains("source"), "{text}");
        assert!(!text.contains("secret_ref"), "{text}");
        assert!(!text.contains("host"), "{text}");
        assert!(!text.contains("mp_"), "{text}");
        assert!(!text.contains("https://"), "{text}");
        assert!(text.contains("\"id\":\"p1\""), "{text}");
        assert!(text.contains("\"sync_state\":\"ok\""), "{text}");
        // ProfileView 保持 §6.1 的 snake_case；连接快照才用 camelCase。
        for key in [
            "node_count",
            "last_synced_at",
            "selected_node",
            "traffic_scope",
        ] {
            assert!(text.contains(&format!("\"{key}\"")), "{key}: {text}");
        }
    }

    /// 缺少两个偏好字段的旧元数据按 Smart / None 读入。
    #[test]
    fn preferences_default_when_absent() {
        let value = serde_json::json!({
            "id": "p1",
            "name": "旧配置",
            "source": {"kind": "subscription", "host": "vpn.example.com", "secret_ref": "p1"},
            "node_count": 1,
            "last_synced_at": null,
            "sync_state": "never",
            "sync_error": null,
            "created_at": 0
        });
        let profile: Profile = serde_json::from_value(value).unwrap();
        assert_eq!(profile.selected_node, None);
        assert_eq!(profile.traffic_scope, TrafficScope::Smart);
    }

    #[test]
    fn speed_result_serializes_camel_case() {
        let result = SpeedTestResult {
            tag: "node-a".into(),
            state: SpeedState::Ok,
            delay_ms: Some(123),
            error: None,
            tested_at: Some(1_796_256_000_123),
        };
        let value = serde_json::to_value(&result).unwrap();
        assert_eq!(value["tag"], "node-a");
        assert_eq!(value["state"], "ok");
        assert_eq!(value["delayMs"], 123);
        assert_eq!(value["testedAt"], 1_796_256_000_123_i64);
        assert!(value.get("delay_ms").is_none());
        assert!(value.get("tested_at").is_none());
    }

    #[test]
    fn speed_snapshot_marks_cold_cache_in_camel_case() {
        let snapshot = SpeedSnapshot {
            profile_id: Some("p1".into()),
            updated_at: None,
            results: Vec::new(),
            from_cache: true,
        };
        let value = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(value["profileId"], "p1");
        assert_eq!(value["fromCache"], true);
        // 实时快照不出现 fromCache。
        let value = serde_json::to_value(SpeedSnapshot::empty("p1")).unwrap();
        assert!(value.get("fromCache").is_none());
    }

    /// 子状态必须是小写；大写输入要被拒绝，避免 Swift 侧漂移。
    #[test]
    fn tunnel_substate_is_lowercase_snake_case() {
        assert_eq!(
            serde_json::to_value(TunnelSubstate::RequestingPermission).unwrap(),
            serde_json::json!("requesting_permission")
        );
        assert_eq!(
            serde_json::to_value(TunnelSubstate::InstallingProfile).unwrap(),
            serde_json::json!("installing_profile")
        );
        assert_eq!(
            serde_json::to_value(TunnelSubstate::StartingService).unwrap(),
            serde_json::json!("starting_service")
        );
        assert_eq!(
            serde_json::from_str::<TunnelSubstate>("\"starting_service\"").unwrap(),
            TunnelSubstate::StartingService
        );
        assert!(serde_json::from_str::<TunnelSubstate>("\"RequestingPermission\"").is_err());
    }

    #[test]
    fn fetch_failures_map_to_safe_metadata() {
        assert!(FetchOutcome::Ok("{}".into()).failure().is_none());

        let failure = FetchOutcome::Failed(SyncError::Server { status: 503 })
            .failure()
            .unwrap();
        assert_eq!(failure.state(), SyncState::Failed);
        assert!(failure.message().contains("503"));
        assert!(!failure.message().contains("http"));
        assert!(!failure.message().contains("mp_"));

        let failure = FetchOutcome::Forbidden.failure().unwrap();
        assert_eq!(failure.state(), SyncState::Unauthorized);
        assert!(failure.message().contains("账户"));

        let failure = FetchOutcome::Unauthorized.failure().unwrap();
        assert_eq!(failure.state(), SyncState::Unauthorized);
        assert!(failure.message().contains("令牌"));

        let failure = FetchOutcome::RateLimited {
            retry_after: Some(30),
        }
        .failure()
        .unwrap();
        assert!(failure.message().contains("30"));

        let failure = SyncFailure::InvalidConfig;
        assert_eq!(failure.state(), SyncState::Failed);
        assert!(failure.message().contains("结构"));
    }
}
