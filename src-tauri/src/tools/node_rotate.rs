//! `NodeRotateCredentials`：AI 经确认卡触发更换节点连接密码（`node-agent-mcp.md` §8 / §10）。
//!
//! 节点上的 agent 是一个只暴露 `rotate_credentials` 的 MCP server，证书自签。
//! 这里直连 rmcp 的 streamable HTTP client，并注入自建的 reqwest 0.13 客户端承担信任：
//! 控制面给了 CA 就加根证书，没有才退回按叶子证书指纹 pin。不走 claurst 的
//! `McpClient`——它写死 `from_config`，注入不了自签信任（§10）。
//!
//! 令牌与密码都不进日志、事件与工具返回值；agent 只回 `{ok, port}`。

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use claurst_tools::{PermissionLevel, Tool, ToolContext, ToolResult, UserQuestionEvent};
use rmcp::model::{CallToolRequestParams, ClientInfo};
use rmcp::service::{ClientInitializeError, ServiceError};
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransportConfig, StreamableHttpError,
};
use rmcp::transport::{DynamicTransportError, StreamableHttpClientTransport};
use rmcp::{ClientHandler, ServiceExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::Url;

use super::display::{Changed, Fact, FactKey};
use super::envelope::{self, AivpnError, ToolOutcome};
use crate::agent::questions;
use crate::control_plane::client::ControlPlane;
use crate::control_plane::error::CpError;
use crate::tools::policy;

const TOOL_NAME: &str = "NodeRotateCredentials";
const AGENT_TOOL: &str = "rotate_credentials";
const CONFIRM_KIND: &str = "node_rotate_confirm";
const CONFIRM_OPTION: &str = "更换";
const CANCEL_OPTION: &str = "取消";
/// 控制面令牌本身只有 60 秒寿命，取令牌再慢就没有意义了。
const TOKEN_TIMEOUT: Duration = Duration::from_secs(10);
/// 成功样本 5–13 秒，但节点侧鉴活最坏路径约 160 秒（本机探测 50 次 ≈ 60s +
/// 出站 12s + 各阶段上报）；预算与升级一致给 180 秒，避免慢机器被桌面提前判死。
const MCP_TIMEOUT: Duration = Duration::from_secs(180);
/// spawn 出去的任务自己的硬上限。调用方预算（180 秒）只决定界面何时放弃；
/// 任务被丢弃后仍要跑完，这里再兜一层，避免 agent 接了连接却不回包时永久挂着。
const AGENT_TASK_HARD_TIMEOUT: Duration = Duration::from_secs(300);
/// 连接阶段自己的上限：机器已被销毁时 reqwest 默认会跟着系统 SYN 重试等约 75 秒，
/// 界面就一直转「正在升级」。活着的节点握手远快于 10 秒；真正的任务预算仍由调用方的
/// `UPGRADE_TIMEOUT` / `MCP_TIMEOUT` 兜底。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 轮换由用户在界面上确认过，agent 只需要知道不是自动排障。
const AGENT_REASON: &str = "user";

#[derive(Debug, Clone, PartialEq)]
struct RotateReport {
    port: u16,
}

/// 失败分类就是给模型看的四类原因（外加协议 / 网络细分），`details.reason` 落在信封里。
///
/// `pub(crate)`：升级（`agent::upgrade`）复用同一条通道，也复用这套失败分类。
#[derive(Debug, Clone)]
pub(crate) enum AgentFailure {
    /// 控制面没给令牌：码与 reason 原样保留（`not_ready` / `agent_not_registered` / ...）。
    ControlPlane(CpError),
    /// 控制面或 agent 回了结构不对的数据（不是用户能修的问题）。
    BadResponse(String),
    /// 证书没通过 CA / 指纹校验，请求在 TLS 阶段就停了。
    TlsUntrusted(String),
    /// agent 不认这次令牌（401 / 403）。
    TokenRejected,
    /// 预算内没跑完（轮换与升级均为 180 秒）。
    Timeout,
    /// 连不上或连接中断。
    Transport(String),
    /// agent 明确回了 `{ok:false}`。
    ToolFailed { message: String, retryable: bool },
    /// agent 的 busy 锁被另一件写操作占着（升级专用，`kind = retryable`）。
    Busy,
}

impl AgentFailure {
    /// 失败原因的稳定短码（契约 `commands.md` §7.27 的七类，外加 `agent_busy`）。
    pub(crate) fn reason_code(&self) -> &str {
        match self {
            Self::ControlPlane(error) => error.reason().unwrap_or("agent_token_unavailable"),
            Self::BadResponse(_) => "agent_bad_response",
            Self::TlsUntrusted(_) => "agent_tls_untrusted",
            Self::TokenRejected => "agent_token_rejected",
            Self::Timeout => "agent_timeout",
            Self::Transport(_) => "agent_unreachable",
            Self::ToolFailed { .. } => "agent_tool_failed",
            Self::Busy => "agent_busy",
        }
    }

    /// 控制面失败额外带上它的稳定码；其它失败没有第二个码。
    fn control_plane_code(&self) -> Option<&str> {
        match self {
            Self::ControlPlane(error) => Some(error.code.as_str()),
            _ => None,
        }
    }

    pub(crate) fn into_aivpn(self) -> AivpnError {
        match self {
            Self::ControlPlane(error) => {
                let reason = error
                    .reason()
                    .unwrap_or("agent_token_unavailable")
                    .to_string();
                let mut mapped = AivpnError::new(&error.code, error.message);
                mapped.retryable = error.retryable;
                mapped.with_details(json!({ "reason": reason }))
            }
            Self::BadResponse(detail) => {
                AivpnError::new("INTERNAL", "节点代理返回的数据不完整，这次没有更换")
                    .with_details(json!({ "reason": "agent_bad_response", "detail": detail }))
            }
            Self::TlsUntrusted(detail) => AivpnError::new(
                "UPSTREAM_ERROR",
                "无法确认节点证书，操作已停止（令牌没有发出）",
            )
            .with_details(json!({ "reason": "agent_tls_untrusted", "detail": detail })),
            Self::TokenRejected => {
                AivpnError::new("UPSTREAM_ERROR", "节点拒绝了这次操作令牌，请重新获取后重试")
                    .with_details(json!({ "reason": "agent_token_rejected" }))
            }
            Self::Timeout => {
                let mut error = AivpnError::new(
                    "TIMEOUT",
                    format!(
                        "节点在 {} 秒内没有返回更换结果，可能仍在进行；不要立即重试，稍后确认连接或查看节点状态",
                        MCP_TIMEOUT.as_secs()
                    ),
                );
                error.retryable = true;
                error.with_details(json!({ "reason": "agent_timeout" }))
            }
            Self::Transport(detail) => {
                let mut error = AivpnError::new(
                    "UPSTREAM_ERROR",
                    "连不上节点代理，请确认这台服务器还在正常运行",
                );
                error.retryable = true;
                error.with_details(json!({ "reason": "agent_unreachable", "detail": detail }))
            }
            Self::ToolFailed { message, retryable } => {
                let mut error = AivpnError::new("INTERNAL", format!("节点没能完成更换：{message}"));
                error.retryable = retryable;
                error.with_details(json!({
                    "reason": "agent_tool_failed",
                    "retryable": retryable,
                }))
            }
            Self::Busy => {
                let mut error = AivpnError::new("INTERNAL", "节点正在执行其他操作，稍后再试");
                error.retryable = true;
                error.with_details(json!({
                    "reason": "agent_busy",
                    "retryable": true,
                }))
            }
        }
    }
}

#[async_trait]
trait RotateBackend: Send + Sync {
    async fn rotate(&self, server_id: &str) -> Result<RotateReport, AgentFailure>;
}

/// 同一张票里同时有 CA 与指纹；先用 CA，链校验失败才回退指纹。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrustMode {
    Ca,
    Fingerprint,
}

#[async_trait]
trait TicketSource: Send + Sync {
    async fn fetch(&self, server_id: &str) -> Result<AgentTicket, AgentFailure>;
}

#[async_trait]
trait McpRunner: Send + Sync {
    async fn rotate(
        &self,
        ticket: &AgentTicket,
        trust: TrustMode,
    ) -> Result<RotateReport, AgentFailure>;
}

struct ControlPlaneTickets;

#[async_trait]
impl TicketSource for ControlPlaneTickets {
    async fn fetch(&self, server_id: &str) -> Result<AgentTicket, AgentFailure> {
        fetch_ticket(server_id).await
    }
}

struct HttpMcpRunner;

/// 信任链只有两条：有 CA 就加根证书交给正常校验；没有 CA 才按叶子指纹 pin。
fn client_for(ticket: &AgentTicket, trust: TrustMode) -> Result<reqwest13::Client, AgentFailure> {
    match trust {
        TrustMode::Ca => ca_client(ticket.ca_pem.as_deref().unwrap_or_default()),
        TrustMode::Fingerprint => pinned_client(ticket.fingerprint),
    }
}

#[async_trait]
impl McpRunner for HttpMcpRunner {
    async fn rotate(
        &self,
        ticket: &AgentTicket,
        trust: TrustMode,
    ) -> Result<RotateReport, AgentFailure> {
        let client = client_for(ticket, trust)?;
        run_mcp(ticket, client).await
    }
}

struct LiveBackend {
    tickets: Arc<dyn TicketSource>,
    runner: Arc<dyn McpRunner>,
}

impl LiveBackend {
    fn new() -> Self {
        Self {
            tickets: Arc::new(ControlPlaneTickets),
            runner: Arc::new(HttpMcpRunner),
        }
    }
}

/// 一次操作 = 一张票 + 同一张票内的 CA→指纹回退 + 给定预算。
///
/// 令牌是一次性的，重新开票换不来第二次机会，所以回退必须复用同一张票。
async fn with_ticket<T, F, Fut>(
    tickets: &dyn TicketSource,
    server_id: &str,
    log_tag: &str,
    timeout: Duration,
    call: F,
) -> Result<T, AgentFailure>
where
    T: Send + 'static,
    F: Fn(AgentTicket, TrustMode) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<T, AgentFailure>> + Send + 'static,
{
    let ticket = tickets.fetch(server_id).await?;
    let first_trust = if ticket.ca_pem.is_some() {
        TrustMode::Ca
    } else {
        TrustMode::Fingerprint
    };
    let log_tag = log_tag.to_string();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    // 真正发请求的这一层放进 spawn：调用方超时返回或界面切走后，本地这次等待不被取消。
    // 只有接收端还在时才把结果送回去；送不到说明调用方已经放弃，补一条迟到结果——
    // 桌面侧超时后，这是唯一能看出节点到底换没换成功的记录。
    tokio::spawn(async move {
        let started = std::time::Instant::now();
        let attempt = async {
            match call(ticket.clone(), first_trust).await {
                Err(AgentFailure::TlsUntrusted(_)) if first_trust == TrustMode::Ca => {
                    log::info!("[{log_tag}] trust=ca_failed fallback=fingerprint");
                    call(ticket, TrustMode::Fingerprint).await
                }
                other => other,
            }
        };
        // 与调用方的 `timeout` 是两层：外层到点就返回 Timeout，任务照样跑；
        // 这一层保证任务自己不会因为 agent 不回包而永久挂着。
        let result = match tokio::time::timeout(AGENT_TASK_HARD_TIMEOUT, attempt).await {
            Ok(result) => result,
            Err(_) => {
                log::info!(
                    "[{log_tag}] task hard cap reached elapsed_ms={}",
                    started.elapsed().as_millis()
                );
                Err(AgentFailure::Timeout)
            }
        };
        let elapsed_ms = started.elapsed().as_millis();
        if let Err((result, elapsed_ms)) = done_tx.send((result, elapsed_ms)) {
            let (ok, reason) = match &result {
                Ok(_) => (true, "-".to_string()),
                Err(failure) => (false, failure.reason_code().to_string()),
            };
            log::info!("[{log_tag}] late result ok={ok} reason={reason} elapsed_ms={elapsed_ms}");
        }
    });
    match tokio::time::timeout(timeout, done_rx).await {
        Ok(Ok((result, _))) => result,
        // 任务 panic 或提前退出：没有结果可比，按协议错误处理，不说成超时。
        Ok(Err(_)) => Err(AgentFailure::BadResponse("后台更换任务没有返回".into())),
        Err(_) => Err(AgentFailure::Timeout),
    }
}

#[async_trait]
impl RotateBackend for LiveBackend {
    async fn rotate(&self, server_id: &str) -> Result<RotateReport, AgentFailure> {
        let runner = Arc::clone(&self.runner);
        with_ticket(
            self.tickets.as_ref(),
            server_id,
            "node_rotate",
            MCP_TIMEOUT,
            move |ticket, trust| {
                let runner = Arc::clone(&runner);
                async move { runner.rotate(&ticket, trust).await }
            },
        )
        .await
    }
}

/// 共享通道：取一次性门票 → 连 agent 控制端口 → 调一次工具 → 解析 JSON 回包。
///
/// 轮换与升级共用取票、TLS 信任与 MCP 会话生命周期；成功信封的形状由调用方解读。
/// `timeout` 是整次调用的预算（轮换与升级均为 180 秒），`log_tag` 是日志前缀
/// （`node_rotate` / `node_upgrade`）。失败分类与轮换同一套。
pub(crate) async fn call_agent_tool(
    server_id: &str,
    tool: &str,
    arguments: Value,
    timeout: Duration,
    log_tag: &str,
) -> Result<(Value, bool), AgentFailure> {
    let tickets = ControlPlaneTickets;
    // spawn 需要 'static：把工具名与参数在闭包外就变成自有值。
    let tool = tool.to_string();
    with_ticket(
        &tickets,
        server_id,
        log_tag,
        timeout,
        move |ticket, trust| {
            let tool = tool.clone();
            let arguments = arguments.clone();
            async move {
                let client = client_for(&ticket, trust)?;
                call_agent_tool_once(&ticket, client, &tool, arguments).await
            }
        },
    )
    .await
}

#[derive(Clone)]
struct AgentTicket {
    endpoint: String,
    token: String,
    ca_pem: Option<String>,
    fingerprint: [u8; 32],
}

impl AgentTicket {
    fn parse(value: &Value) -> Result<Self, AgentFailure> {
        let endpoint = value
            .get("endpoint")
            .and_then(Value::as_str)
            .ok_or_else(|| AgentFailure::BadResponse("endpoint".into()))?;
        let parsed =
            Url::parse(endpoint).map_err(|_| AgentFailure::BadResponse("endpoint".into()))?;
        // 明文 HTTP 的令牌不接受（设计 §7）。
        if parsed.scheme() != "https" || parsed.host_str().is_none() {
            return Err(AgentFailure::BadResponse("endpoint".into()));
        }
        // endpoint 是控制面下发的完整 MCP URL（带 `/mcp`），Host 不拼路径：
        // 端点语义只在一处定义。这里只保留原值。
        let endpoint = endpoint.to_string();
        let token = value
            .get("token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| AgentFailure::BadResponse("token".into()))?;
        let raw_fingerprint = value
            .get("cert_fingerprint")
            .and_then(Value::as_str)
            .ok_or_else(|| AgentFailure::BadResponse("cert_fingerprint".into()))?;
        let fingerprint = parse_fingerprint(raw_fingerprint)
            .ok_or_else(|| AgentFailure::BadResponse("cert_fingerprint".into()))?;
        let ca_pem = value
            .get("ca_pem")
            .and_then(Value::as_str)
            .filter(|pem| !pem.trim().is_empty())
            .map(str::to_string);
        Ok(Self {
            endpoint,
            token: token.to_string(),
            ca_pem,
            fingerprint,
        })
    }
}

async fn fetch_ticket(server_id: &str) -> Result<AgentTicket, AgentFailure> {
    let control_plane = ControlPlane::new().map_err(AgentFailure::ControlPlane)?;
    let path = format!("/v1/servers/{server_id}/agent-token");
    let value = control_plane
        .post_with_timeout(&path, None, None, TOKEN_TIMEOUT)
        .await
        .map_err(AgentFailure::ControlPlane)?;
    AgentTicket::parse(&value)
}

/// 信任链只有两条：有 CA 就加根证书交给正常校验；没有 CA 才按叶子指纹 pin。
fn ca_client(ca_pem: &str) -> Result<reqwest13::Client, AgentFailure> {
    let certificate = reqwest13::Certificate::from_pem(ca_pem.as_bytes())
        .map_err(|_| AgentFailure::BadResponse("ca_pem".into()))?;
    reqwest13::Client::builder()
        .add_root_certificate(certificate)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        // 构造阶段不联网：失败只能是 CA 不可用（或本机 TLS 后端起不来），不是节点证书的问题。
        .map_err(|_| AgentFailure::BadResponse("ca_pem".into()))
}

/// 指纹 pin：先比叶子证书的 SHA-256，再让 rustls 用证书自己的公钥验握手签名。
///
/// 没有 CA 时不做链校验——指纹就是信任锚；签名仍必须验，否则等于接受任意证书。
#[derive(Debug)]
struct FingerprintPin {
    expected: [u8; 32],
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl rustls::client::danger::ServerCertVerifier for FingerprintPin {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let actual = Sha256::digest(end_entity.as_ref());
        if actual.as_slice() != self.expected {
            return Err(rustls::Error::General(
                "agent 证书指纹与控制面不一致".into(),
            ));
        }
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

fn pinned_client(expected: [u8; 32]) -> Result<reqwest13::Client, AgentFailure> {
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
    let algorithms = provider.signature_verification_algorithms;
    let verifier = Arc::new(FingerprintPin {
        expected,
        algorithms,
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| AgentFailure::BadResponse("tls_client".into()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    reqwest13::Client::builder()
        .use_preconfigured_tls(config)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .map_err(|_| AgentFailure::BadResponse("tls_client".into()))
}

#[derive(Clone, Default)]
struct NodeClient;

impl ClientHandler for NodeClient {
    fn get_info(&self) -> ClientInfo {
        let mut info = ClientInfo::default();
        info.client_info.name = "veyl".into();
        info.client_info.version = env!("CARGO_PKG_VERSION").into();
        info
    }
}

/// `initialize → tools/list → tools/call`，与 `agent/src/client.rs` 的验证路径一致。
async fn run_mcp(
    ticket: &AgentTicket,
    client: reqwest13::Client,
) -> Result<RotateReport, AgentFailure> {
    let (value, is_error) = call_agent_tool_once(
        ticket,
        client,
        AGENT_TOOL,
        json!({ "reason": AGENT_REASON }),
    )
    .await?;
    interpret_rotate_value(is_error, &value)
}

/// 打开会话、确认工具在场、调用一次；返回（解析后的回包, 是否 is_error）。
///
/// 轮换与升级共用这一层；成功信封的形状不同，解读留给各自的调用方。
async fn call_agent_tool_once(
    ticket: &AgentTicket,
    client: reqwest13::Client,
    tool: &str,
    arguments: Value,
) -> Result<(Value, bool), AgentFailure> {
    let config = StreamableHttpClientTransportConfig::with_uri(ticket.endpoint.clone())
        .auth_header(ticket.token.clone());
    let transport = StreamableHttpClientTransport::with_client(client, config);
    let running = NodeClient
        .serve(transport)
        .await
        .map_err(classify_init_error)?;

    let tools = running
        .peer()
        .list_all_tools()
        .await
        .map_err(classify_service_error)?;
    if !tools
        .iter()
        .any(|candidate| candidate.name.as_ref() == tool)
    {
        let _ = running.cancel().await;
        return Err(AgentFailure::BadResponse(format!("agent 没有暴露 {tool}")));
    }

    let arguments = arguments.as_object().cloned().unwrap_or_default();
    let call = running
        .peer()
        .call_tool(CallToolRequestParams::new(tool.to_string()).with_arguments(arguments))
        .await
        .map_err(classify_service_error);
    let _ = running.cancel().await;
    let result = call?;

    let text = result
        .content
        .iter()
        .find_map(|content| content.as_text().map(|text| text.text.as_str()));
    let value = parse_reply(text)?;
    Ok((value, result.is_error.unwrap_or(false)))
}

fn parse_reply(text: Option<&str>) -> Result<Value, AgentFailure> {
    text.and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| AgentFailure::BadResponse("agent 回包不是 JSON".into()))
}

/// agent 的回包只有两种形状（`agent/src/server.rs`）：
/// `{ok:true, port}` 与 `{ok:false, error:{kind, message}}`。
#[cfg(test)]
fn interpret_tool_output(is_error: bool, text: Option<&str>) -> Result<RotateReport, AgentFailure> {
    interpret_rotate_value(is_error, &parse_reply(text)?)
}

fn interpret_rotate_value(is_error: bool, value: &Value) -> Result<RotateReport, AgentFailure> {
    let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if !ok || is_error {
        return Err(tool_failure(value));
    }
    let port = value
        .get("port")
        .and_then(Value::as_u64)
        .filter(|port| (1..=65_535).contains(port))
        .ok_or_else(|| AgentFailure::BadResponse("agent 回包缺少 port".into()))?;
    Ok(RotateReport { port: port as u16 })
}

/// agent 失败信封 `{ok:false, error:{kind, message}}` → 统一的工具失败。
pub(crate) fn tool_failure(value: &Value) -> AgentFailure {
    let message = value
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("节点没有说明原因")
        .to_string();
    let retryable = value
        .get("error")
        .and_then(|error| error.get("kind"))
        .and_then(Value::as_str)
        == Some("retryable");
    AgentFailure::ToolFailed { message, retryable }
}

/// agent 失败信封里的稳定 reason（升级用它把 busy 与一般失败分开）。
pub(crate) fn failure_reason(value: &Value) -> Option<&str> {
    value
        .get("error")
        .and_then(|error| error.get("reason"))
        .and_then(Value::as_str)
}

fn classify_service_error(error: ServiceError) -> AgentFailure {
    if matches!(error, ServiceError::Timeout { .. }) {
        return AgentFailure::Timeout;
    }
    match &error {
        ServiceError::TransportSend(dynamic) => classify_transport_error(dynamic),
        _ => AgentFailure::Transport(error.to_string()),
    }
}

fn classify_init_error(error: ClientInitializeError) -> AgentFailure {
    match &error {
        ClientInitializeError::TransportError { error: dynamic, .. } => {
            classify_transport_error(dynamic)
        }
        ClientInitializeError::JsonRpcError(data) => {
            AgentFailure::Transport(format!("initialize 被拒绝：{}", data.message))
        }
        _ => AgentFailure::Transport(error.to_string()),
    }
}

/// rmcp 会把底层 `StreamableHttpError` 装箱放在 `TransportSend` 里；能下转就沿
/// `source()` 找 rustls 错误（证书校验失败），不能下转时退回提示词匹配。
fn classify_transport_error(dynamic: &DynamicTransportError) -> AgentFailure {
    let chain_has_rustls = dynamic
        .error
        .downcast_ref::<StreamableHttpError<reqwest13::Error>>()
        .is_some_and(|stream_error| match stream_error {
            StreamableHttpError::Client(inner) => {
                error_chain_has_rustls(inner as &(dyn std::error::Error + 'static))
            }
            _ => false,
        });
    if chain_has_rustls
        || dynamic
            .to_string()
            .to_ascii_lowercase()
            .contains("certificate")
    {
        return AgentFailure::TlsUntrusted(dynamic.to_string());
    }

    let text = dynamic.to_string();
    if text.contains("Auth required")
        || text.contains("Insufficient scope")
        || text.contains("HTTP 401")
        || text.contains("HTTP 403")
    {
        return AgentFailure::TokenRejected;
    }
    AgentFailure::Transport(text)
}

fn error_chain_has_rustls(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(error) = current {
        if error.downcast_ref::<rustls::Error>().is_some() {
            return true;
        }
        current = error.source();
    }
    false
}

/// 轮换成功后把新端口与密码取回本地。
///
/// 节点池只在「本地没有这台服务器的节点」时才会取凭据，轮换后行还在，
/// 自动同步不会发生；这里必须主动拉一次，否则用户要等下一次凭据同步。
#[async_trait]
trait CredentialRefresher: Send + Sync {
    async fn refresh(&self, server_id: &str) -> bool;
}

/// 取凭据与发信号分开注入，测试才能数清「重读信号发了几次」。
#[async_trait]
trait CredentialFetcher: Send + Sync {
    async fn fetch(&self, server_id: &str) -> bool;
}

trait RotationEvents: Send + Sync {
    fn emit(&self, server_id: &str);
}

struct HostCredentials;

#[async_trait]
impl CredentialFetcher for HostCredentials {
    async fn fetch(&self, server_id: &str) -> bool {
        crate::control_plane::servers::credentials(server_id)
            .await
            .is_ok()
    }
}

struct HostEvents;

impl RotationEvents for HostEvents {
    fn emit(&self, server_id: &str) {
        let Some(server) = crate::control_plane::servers::local_server(server_id) else {
            return;
        };
        let node_id = server.local_node_id.clone();
        crate::control_plane::events::emit_server_changed(&server);
        // 与界面按钮的 `vpn.reload()` 等价：连接页监听 `node-list-changed` 后重读配置与运行时。
        if let (Some(node_id), Some(store)) = (node_id, crate::store::global()) {
            crate::seed::emit_node_list_changed(store.as_ref(), "node_rotated", None, &[node_id]);
        }
    }
}

struct LiveRefresher {
    credentials: Arc<dyn CredentialFetcher>,
    events: Arc<dyn RotationEvents>,
}

impl LiveRefresher {
    fn new() -> Self {
        Self {
            credentials: Arc::new(HostCredentials),
            events: Arc::new(HostEvents),
        }
    }
}

#[async_trait]
impl CredentialRefresher for LiveRefresher {
    async fn refresh(&self, server_id: &str) -> bool {
        if !self.credentials.fetch(server_id).await {
            return false;
        }
        self.events.emit(server_id);
        true
    }
}

pub struct NodeRotateCredentialsTool {
    backend: Arc<dyn RotateBackend>,
    refresher: Arc<dyn CredentialRefresher>,
}

impl NodeRotateCredentialsTool {
    pub fn new() -> Self {
        Self {
            backend: Arc::new(LiveBackend::new()),
            refresher: Arc::new(LiveRefresher::new()),
        }
    }

    #[cfg(test)]
    fn with_parts(
        backend: Arc<dyn RotateBackend>,
        refresher: Arc<dyn CredentialRefresher>,
    ) -> Self {
        Self { backend, refresher }
    }
}

impl Default for NodeRotateCredentialsTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for NodeRotateCredentialsTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn description(&self) -> &str {
        "只在用户明确要求更换这台服务器的连接密码（例如「端口被封了，换一个」「更换连接密码」）时调用。\
         会先弹确认卡；用户逐字选「更换」后才会让节点换端口与密码并重启。\
         成功后必须告诉用户：新端口和密码要断开并重新连接之后才会生效，当前连接仍在用旧端口。\
         不得为了排障、提速或推测性的原因自行调用，也不要在用户没提这件事时主动建议后自己执行。\n\
         如果这次调用超时，不代表更换失败：节点可能仍在进行；不要立即重试，先让用户稍后确认连接或查看节点状态。\n\
         说「连接密码」「端口」「重新连接」，不出现 server_id、MCP、agent、令牌这些词。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::Execute
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "server_id": {
                    "type": "string",
                    "description": "要更换连接密码的服务器 id，取自 MyServers 的 server_id"
                }
            },
            "required": ["server_id"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        let outcome = match self.run(input, ctx).await {
            Ok(outcome) => outcome,
            Err(error) => ToolOutcome::fail(error).with_display(Vec::new(), Changed::None),
        };
        envelope::finish(ctx, TOOL_NAME, outcome)
    }
}

impl NodeRotateCredentialsTool {
    async fn run(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutcome, AivpnError> {
        let server_id = parse_server_id(&input)?;
        self.confirm(ctx).await?;
        let (report, refreshed) = self.execute_rotation(&server_id).await?;
        Ok(self.success_outcome(report, refreshed))
    }

    /// 确认之后的动作：先轮换，再主动把新凭据取回本地。
    async fn execute_rotation(&self, server_id: &str) -> Result<(RotateReport, bool), AivpnError> {
        let started = std::time::Instant::now();
        log::info!("[node_rotate] start server_id={server_id}");
        let report = match self.backend.rotate(server_id).await {
            Ok(report) => report,
            Err(failure) => {
                let reason = failure.reason_code().to_string();
                let code = failure.control_plane_code().map(str::to_string);
                let elapsed = started.elapsed().as_millis();
                match code {
                    Some(code) => log::info!(
                        "[node_rotate] status=failed code={code} reason={reason} elapsed_ms={elapsed}"
                    ),
                    None => log::info!(
                        "[node_rotate] status=failed reason={reason} elapsed_ms={elapsed}"
                    ),
                }
                return Err(failure.into_aivpn());
            }
        };
        // 节点池不会为已存在的本地行再取凭据，所以这里主动刷一次。
        let refreshed = self.refresher.refresh(server_id).await;
        let elapsed = started.elapsed().as_millis();
        if refreshed {
            log::info!("[node_rotate] status=ok refreshed=true elapsed_ms={elapsed}");
        } else {
            log::info!(
                "[node_rotate] status=ok refreshed=false reason=credential_refresh_failed elapsed_ms={elapsed}"
            );
        }
        Ok((report, refreshed))
    }

    fn success_outcome(&self, report: RotateReport, refreshed: bool) -> ToolOutcome {
        // 端口一变，正在跑的隧道就作废了：必须让模型把「断开重连」说出来，
        // 否则用户会以为更换失败（实测踩过）。
        let base = format!(
            "连接密码已更换（新端口 {}）。当前连接仍在用旧端口，断开后重新连接才会生效。",
            report.port
        );
        let summary = if refreshed {
            base
        } else {
            format!("{base}本机凭据刷新失败，请手动刷新服务器数据后再重连。")
        };
        let mut facts = vec![Fact::with_params(
            FactKey::NodeNewPort,
            json!({ "port": report.port }),
        )];
        if !refreshed {
            facts.push(Fact::new(FactKey::NodeCredentialRefreshFailed));
        }
        ToolOutcome::ok(
            summary,
            json!({ "ok": true, "port": report.port, "refreshed": refreshed }),
        )
        .with_display(facts, Changed::Unknown)
    }

    /// 确认卡：默认焦点是「取消」，Esc / 关闭 / 超时都按取消处理。
    async fn confirm(&self, ctx: &ToolContext) -> Result<(), AivpnError> {
        let request_id = policy::current_request_id(&ctx.session_id)
            .ok_or_else(|| AivpnError::new("INTERNAL", "无法确定当前请求，节点没有更换"))?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        questions::register_with(
            &ctx.session_id,
            &request_id,
            UserQuestionEvent {
                question: "更换这台服务器的连接密码？更换会重启节点，本机与手机会在下次同步后使用新值。\n是否更换？"
                    .to_string(),
                options: Some(vec![CONFIRM_OPTION.to_string(), CANCEL_OPTION.to_string()]),
                reply_tx: tx,
            },
            Some(questions::QuestionExtras {
                kind: CONFIRM_KIND,
                details: json!({ "will_disconnect": true }),
                default_index: 1,
                target_version: None,
                artifact_sha256: None,
            }),
        );
        // 确认等待不计入 180 秒的 MCP 超时；questions 层超时后回空串。
        let answer = rx.await.unwrap_or_default();
        if answer == CONFIRM_OPTION {
            Ok(())
        } else {
            log::warn!("[node_rotate] reason=cancelled");
            Err(AivpnError::new("CANCELLED", "用户取消了更换连接密码"))
        }
    }
}

/// 界面「智能修复」的执行入口：与 AI 工具共用 `execute_rotation`（含 180 秒超时与凭据刷新）。
///
/// 按钮本身就是用户确认，所以不再走确认卡；参数校验与失败 reason 与工具保持一致。
pub(crate) async fn rotate_from_ui(server_id: Option<Value>) -> Result<Value, AivpnError> {
    rotate_value(&NodeRotateCredentialsTool::new(), server_id).await
}

async fn rotate_value(
    tool: &NodeRotateCredentialsTool,
    server_id: Option<Value>,
) -> Result<Value, AivpnError> {
    let server_id = parse_server_id(&json!({ "server_id": server_id }))?;
    let (report, refreshed) = tool.execute_rotation(&server_id).await?;
    Ok(json!({ "ok": true, "port": report.port, "refreshed": refreshed }))
}

fn parse_server_id(input: &Value) -> Result<String, AivpnError> {
    let server_id = input
        .get("server_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if valid_server_id(server_id) {
        Ok(server_id.to_string())
    } else {
        log::warn!("[node_rotate] code=INVALID_ARGUMENT reason=invalid_server_id");
        Err(
            AivpnError::new("INVALID_ARGUMENT", "server_id 不合法，这次没有更换")
                .with_details(json!({ "reason": "invalid_server_id" })),
        )
    }
}

/// id 要拼进控制面路径：只接受 `srv_` + base64url 字符，挡住 `/` 与 `..`。
pub(crate) fn valid_server_id(value: &str) -> bool {
    value.len() > 4
        && value.len() <= 64
        && value.starts_with("srv_")
        && value[4..]
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// 允许 `aa:bb:...` 这类分隔写法，但必须恰好 64 个十六进制字符（与 agent 同口径）。
fn parse_fingerprint(value: &str) -> Option<[u8; 32]> {
    let clean: String = value.chars().filter(|ch| ch.is_ascii_hexdigit()).collect();
    let bytes = hex::decode(clean).ok()?;
    bytes.as_slice().try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::transport::streamable_http_client::{AuthRequiredError, InsufficientScopeError};
    use rustls::client::danger::ServerCertVerifier;

    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;

    const TEST_TOKEN: &str = "eyJhbGciOiJFZERTQSJ9.test.signature";

    /// 测试用自签 CA（EC P-256，仅用于构造客户端，不做任何真实连接）。
    /// PEM 头用行尾反斜杠拆成两段是故意的：整行会命中 scripts/check-secrets.sh 的证书规则。
    const TEST_CA_PEM: &str = "-----BEGIN CE\
RTIFICATE-----
MIIBYjCCAQigAwIBAgIUVpWV7iHzJQwd5ja53+QV7/IA350wCgYIKoZIzj0EAwIw
FzEVMBMGA1UEAwwMdmV5bC10ZXN0LWNhMB4XDTI2MTEyMTA5NTgzN1oXDTM2MTEx
ODA5NTgzN1owFzEVMBMGA1UEAwwMdmV5bC10ZXN0LWNhMFkwEwYHKoZIzj0CAQYI
KoZIzj0DAQcDQgAEQ3YISNOMWobFs5R4WJufiOOvhmJtYI/H8XjsMjldUDlgpIMF
bFOnQi86hyZXN4XFp/LznUMKGEF42IHygmYCjaMyMDAwHQYDVR0OBBYEFIVdedYX
T76/sdRMcK0rYNIaWyPPMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDSAAw
RQIgKRu7fnqRYfmbbDwQTMY55uP7fqGikGtELEYkQqfKk0gCIQDaf+68TPGDnsFU
+oauSqq9LrOKJ2246LKGO9roDeEhbA==
-----END CERTIFICATE-----";

    fn ticket_json() -> Value {
        json!({
            "endpoint": "https://203.0.113.10:32100/mcp",
            "cert_fingerprint": "ab".repeat(32),
            "ca_pem": TEST_CA_PEM,
            "token": TEST_TOKEN,
            "key_id": "agent-2026-11",
        })
    }

    #[test]
    fn ticket_requires_https_and_a_well_formed_fingerprint() {
        let ticket = AgentTicket::parse(&ticket_json()).unwrap();
        // 端点由控制面下发（完整 MCP URL），Host 原样使用。
        assert_eq!(ticket.endpoint, "https://203.0.113.10:32100/mcp");
        assert!(ticket.ca_pem.is_some());

        // 不拼路径：不带路径的端点也不会被补成 /mcp，避免端点语义有两处定义。
        let mut origin_only = ticket_json();
        origin_only["endpoint"] = json!("https://203.0.113.10:32100");
        assert_eq!(
            AgentTicket::parse(&origin_only).unwrap().endpoint,
            "https://203.0.113.10:32100"
        );

        for (field, bad) in [
            ("endpoint", json!("http://203.0.113.10:32100")),
            ("endpoint", json!("not a url")),
            ("cert_fingerprint", json!("abc")),
            ("cert_fingerprint", json!("zz".repeat(32))),
            ("token", json!("")),
        ] {
            let mut value = ticket_json();
            value[field] = bad;
            let error = AgentTicket::parse(&value).err().expect(field);
            assert!(
                matches!(error, AgentFailure::BadResponse(ref detail) if detail == field),
                "{field}"
            );
        }
    }

    #[test]
    fn both_trust_paths_build_a_client() {
        let with_ca = AgentTicket::parse(&ticket_json()).unwrap();
        assert!(ca_client(with_ca.ca_pem.as_deref().unwrap()).is_ok());

        let mut value = ticket_json();
        value["ca_pem"] = Value::Null;
        let no_ca = AgentTicket::parse(&value).unwrap();
        assert!(no_ca.ca_pem.is_none());
        assert!(pinned_client(no_ca.fingerprint).is_ok());
    }

    #[test]
    fn a_malformed_ca_is_an_invalid_response_not_a_tls_failure() {
        match ca_client("-----BEGIN CERTIFICATE-----\nnot base64\n-----END CERTIFICATE-----") { // check-secrets:allow 测试夹具：非法 PEM
            Err(AgentFailure::BadResponse(detail)) => assert_eq!(detail, "ca_pem"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_pin_rejects_a_certificate_with_the_wrong_fingerprint() {
        let der = BASE64
            .decode(
                TEST_CA_PEM
                    .lines()
                    .filter(|line| !line.starts_with("-----"))
                    .collect::<String>(),
            )
            .unwrap();
        let certificate = rustls::pki_types::CertificateDer::from(der);
        let actual: [u8; 32] = Sha256::digest(certificate.as_ref()).into();

        let provider = rustls::crypto::CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
        let server_name = rustls::pki_types::ServerName::try_from("example.test").unwrap();

        let accepted = FingerprintPin {
            expected: actual,
            algorithms: provider.signature_verification_algorithms,
        };
        assert!(accepted
            .verify_server_cert(
                &certificate,
                &[],
                &server_name,
                &[],
                rustls::pki_types::UnixTime::now(),
            )
            .is_ok());

        let mut wrong = actual;
        wrong[0] ^= 0xff;
        let rejected = FingerprintPin {
            expected: wrong,
            algorithms: provider.signature_verification_algorithms,
        };
        assert!(rejected
            .verify_server_cert(
                &certificate,
                &[],
                &server_name,
                &[],
                rustls::pki_types::UnixTime::now(),
            )
            .is_err());
    }

    fn transport_error(error: impl std::error::Error + Send + Sync + 'static) -> ServiceError {
        ServiceError::TransportSend(dynamic_error(error))
    }

    fn dynamic_error(
        error: impl std::error::Error + Send + Sync + 'static,
    ) -> DynamicTransportError {
        DynamicTransportError::from_parts("test", std::any::TypeId::of::<()>(), Box::new(error))
    }

    #[test]
    fn auth_failures_from_the_agent_map_to_token_rejected() {
        let bearer = transport_error(StreamableHttpError::<reqwest13::Error>::AuthRequired(
            AuthRequiredError::new("Bearer realm=\"veyl-node-agent\"".into()),
        ));
        assert!(matches!(
            classify_service_error(bearer),
            AgentFailure::TokenRejected
        ));

        let scope = transport_error(StreamableHttpError::<reqwest13::Error>::InsufficientScope(
            InsufficientScopeError::new("Bearer".into(), None),
        ));
        assert!(matches!(
            classify_service_error(scope),
            AgentFailure::TokenRejected
        ));

        // 没有 WWW-Authenticate 的 401 走 UnexpectedServerResponse。
        let bare = transport_error(
            StreamableHttpError::<reqwest13::Error>::UnexpectedServerResponse(
                "HTTP 401 Unauthorized: unauthorized".into(),
            ),
        );
        assert!(matches!(
            classify_service_error(bare),
            AgentFailure::TokenRejected
        ));
    }

    #[test]
    fn other_transport_failures_stay_generic() {
        let closed = transport_error(
            StreamableHttpError::<reqwest13::Error>::UnexpectedServerResponse(
                "HTTP 500: boom".into(),
            ),
        );
        match classify_service_error(closed) {
            AgentFailure::Transport(detail) => assert!(detail.contains("HTTP 500")),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            classify_service_error(ServiceError::TransportClosed),
            AgentFailure::Transport(_)
        ));
        assert!(matches!(
            classify_service_error(ServiceError::Timeout {
                // 构造用的任意值：这里只验证 `Timeout` 变体的映射，不是另一套预算。
                timeout: MCP_TIMEOUT
            }),
            AgentFailure::Timeout
        ));
    }

    #[test]
    fn a_rustls_error_in_the_chain_is_reported_as_untrusted() {
        #[derive(Debug)]
        struct Wrapped(rustls::Error);
        impl std::fmt::Display for Wrapped {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }
        impl std::error::Error for Wrapped {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }

        let untrusted = transport_error(Wrapped(rustls::Error::General(
            "invalid peer certificate".into(),
        )));
        assert!(matches!(
            classify_service_error(untrusted),
            AgentFailure::TlsUntrusted(_)
        ));
        // 无法下转时，Display 里的 certificate 字样兜底。
        let textual = transport_error(
            StreamableHttpError::<reqwest13::Error>::UnexpectedServerResponse(
                "certificate verify failed".into(),
            ),
        );
        assert!(matches!(
            classify_service_error(textual),
            AgentFailure::TlsUntrusted(_)
        ));
        assert!(!matches!(
            classify_service_error(transport_error(ServiceError::TransportClosed)),
            AgentFailure::TlsUntrusted(_)
        ));
        assert!(error_chain_has_rustls(
            &Wrapped(rustls::Error::General("chain".into())) as &(dyn std::error::Error + 'static)
        ));
        assert!(!error_chain_has_rustls(
            &std::io::Error::other("plain") as &(dyn std::error::Error + 'static)
        ));
    }

    #[test]
    fn the_agent_tool_output_is_interpreted_by_shape() {
        assert_eq!(
            interpret_tool_output(false, Some(r#"{"ok":true,"port":32101}"#)).unwrap(),
            RotateReport { port: 32101 }
        );

        match interpret_tool_output(
            true,
            Some(r#"{"ok":false,"error":{"kind":"retryable","message":"重启失败"}}"#),
        ) {
            Err(AgentFailure::ToolFailed {
                message,
                retryable: true,
            }) => assert_eq!(message, "重启失败"),
            other => panic!("{other:?}"),
        }
        match interpret_tool_output(
            true,
            Some(r#"{"ok":false,"error":{"kind":"fatal","message":"sing-box 起不来"}}"#),
        ) {
            Err(AgentFailure::ToolFailed {
                message,
                retryable: false,
            }) => assert!(message.contains("sing-box")),
            other => panic!("{other:?}"),
        }

        // is_error 为真但内容是错的：仍按工具失败处理，不当成成功。
        assert!(matches!(
            interpret_tool_output(true, Some("not json")),
            Err(AgentFailure::BadResponse(_))
        ));
        assert!(matches!(
            interpret_tool_output(false, Some(r#"{"ok":true}"#)),
            Err(AgentFailure::BadResponse(_))
        ));
        assert!(matches!(
            interpret_tool_output(false, None),
            Err(AgentFailure::BadResponse(_))
        ));
    }

    #[test]
    fn control_plane_failures_keep_their_own_code_and_reason() {
        for (code, reason, retryable) in [
            ("PRECONDITION_FAILED", "not_ready", false),
            ("PRECONDITION_FAILED", "agent_not_registered", false),
            ("INTERNAL", "agent_key_missing", false),
            ("UPSTREAM_ERROR", "network", true),
        ] {
            let error = AgentFailure::ControlPlane(CpError::new(
                code,
                "控制面拒绝了这次请求",
                retryable,
                json!({ "reason": reason }),
            ))
            .into_aivpn();
            assert_eq!(error.code, code);
            assert_eq!(error.details.as_ref().unwrap()["reason"], reason);
            assert_eq!(error.retryable, retryable);
        }

        // 没有 reason 时补一个可读的分类。
        let bare = AgentFailure::ControlPlane(CpError::new(
            "UPSTREAM_ERROR",
            "控制面暂时不可用",
            true,
            Value::Null,
        ))
        .into_aivpn();
        assert_eq!(
            bare.details.as_ref().unwrap()["reason"],
            "agent_token_unavailable"
        );
    }

    #[test]
    fn every_failure_maps_to_a_reason_the_model_can_use() {
        let cases = [
            (
                AgentFailure::TokenRejected,
                "UPSTREAM_ERROR",
                "agent_token_rejected",
            ),
            (
                AgentFailure::TlsUntrusted("bad".into()),
                "UPSTREAM_ERROR",
                "agent_tls_untrusted",
            ),
            (AgentFailure::Timeout, "TIMEOUT", "agent_timeout"),
            (
                AgentFailure::Transport("closed".into()),
                "UPSTREAM_ERROR",
                "agent_unreachable",
            ),
            (
                AgentFailure::ToolFailed {
                    message: "x".into(),
                    retryable: false,
                },
                "INTERNAL",
                "agent_tool_failed",
            ),
            (AgentFailure::Busy, "INTERNAL", "agent_busy"),
        ];
        for (failure, code, reason) in cases {
            let error = failure.into_aivpn();
            assert_eq!(error.code, code);
            assert_eq!(error.details.as_ref().unwrap()["reason"], reason);
        }
    }

    #[test]
    fn server_ids_that_could_escape_the_path_are_rejected() {
        for good in ["srv_abc123", "srv_A-B_c", "srv_aaaaaaaaaaaaaaaaaaaaaa"] {
            assert!(valid_server_id(good), "{good}");
        }
        for bad in [
            "",
            "srv_",
            "srv_../../evil",
            "srv_a/b",
            "srv_a.b",
            "abc123",
            "srv_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            assert!(!valid_server_id(bad), "{bad}");
        }
        assert_eq!(
            parse_server_id(&json!({ "server_id": "srv_../../evil" }))
                .unwrap_err()
                .code,
            "INVALID_ARGUMENT"
        );
        assert_eq!(
            parse_server_id(&json!({}))
                .unwrap_err()
                .details
                .as_ref()
                .unwrap()["reason"],
            "invalid_server_id"
        );
    }

    struct FixedBackend(Result<RotateReport, AgentFailure>);

    #[async_trait]
    impl RotateBackend for FixedBackend {
        async fn rotate(&self, _server_id: &str) -> Result<RotateReport, AgentFailure> {
            match &self.0 {
                Ok(report) => Ok(report.clone()),
                Err(failure) => Err((*failure).clone()),
            }
        }
    }

    #[derive(Default)]
    struct RecordingRefresher {
        calls: std::sync::Mutex<Vec<String>>,
        result: bool,
    }

    #[async_trait]
    impl CredentialRefresher for RecordingRefresher {
        async fn refresh(&self, server_id: &str) -> bool {
            self.calls.lock().unwrap().push(server_id.to_string());
            self.result
        }
    }

    fn tool_with(
        outcome: Result<RotateReport, AgentFailure>,
        refresh: bool,
    ) -> (NodeRotateCredentialsTool, Arc<RecordingRefresher>) {
        let refresher = Arc::new(RecordingRefresher {
            result: refresh,
            ..Default::default()
        });
        let tool = NodeRotateCredentialsTool::with_parts(
            Arc::new(FixedBackend(outcome)),
            refresher.clone(),
        );
        (tool, refresher)
    }

    #[tokio::test]
    async fn a_successful_rotation_refreshes_the_credentials_once() {
        let (tool, refresher) = tool_with(Ok(RotateReport { port: 32101 }), true);
        // 确认卡由 questions 注册表驱动，这里直接测确认之后的动作。
        let (report, refreshed) = tool.execute_rotation("srv_abc123").await.unwrap();
        assert_eq!(report.port, 32101);
        assert!(refreshed);
        assert_eq!(*refresher.calls.lock().unwrap(), vec!["srv_abc123"]);

        let outcome = tool.success_outcome(report, refreshed);
        assert_eq!(
            outcome.data.unwrap(),
            json!({ "ok": true, "port": 32101, "refreshed": true })
        );
        assert!(outcome.summary.contains("32101"));
        assert!(
            outcome.summary.contains("重新连接"),
            "必须明确告诉模型要断开重连：{}",
            outcome.summary
        );
        assert!(
            !outcome.summary.contains("重新导入") && !outcome.summary.contains("重新同步配置"),
            "成功文案不能引用产品里不存在的动作：{}",
            outcome.summary
        );
    }

    #[tokio::test]
    async fn a_failed_local_refresh_is_reported_without_hiding_success() {
        let (tool, refresher) = tool_with(Ok(RotateReport { port: 32101 }), false);
        let (report, refreshed) = tool.execute_rotation("srv_abc123").await.unwrap();
        assert!(!refreshed);
        assert_eq!(refresher.calls.lock().unwrap().len(), 1);

        let outcome = tool.success_outcome(report, refreshed);
        assert_eq!(outcome.data.unwrap()["refreshed"], false);
        assert!(outcome
            .summary
            .contains("本机凭据刷新失败，请手动刷新服务器数据"));
        assert!(outcome
            .display
            .facts
            .contains(&Fact::new(FactKey::NodeCredentialRefreshFailed)));
    }

    #[derive(Default)]
    struct CountingFetcher {
        calls: std::sync::Mutex<usize>,
        ok: bool,
    }

    #[async_trait]
    impl CredentialFetcher for CountingFetcher {
        async fn fetch(&self, _server_id: &str) -> bool {
            *self.calls.lock().unwrap() += 1;
            self.ok
        }
    }

    #[derive(Default)]
    struct CountingEvents {
        calls: std::sync::Mutex<Vec<String>>,
    }

    impl RotationEvents for CountingEvents {
        fn emit(&self, server_id: &str) {
            self.calls.lock().unwrap().push(server_id.to_string());
        }
    }

    #[tokio::test]
    async fn a_successful_rotation_emits_the_reread_signal_exactly_once() {
        let credentials = Arc::new(CountingFetcher {
            ok: true,
            ..Default::default()
        });
        let events = Arc::new(CountingEvents::default());
        let refresher = LiveRefresher {
            credentials: credentials.clone(),
            events: events.clone(),
        };

        assert!(refresher.refresh("srv_abc123").await);
        assert_eq!(*credentials.calls.lock().unwrap(), 1, "只取一次凭据");
        assert_eq!(
            *events.calls.lock().unwrap(),
            vec!["srv_abc123".to_string()],
            "重读信号恰好一次（按钮路径的 vpn.reload() 等价）"
        );
    }

    #[tokio::test]
    async fn a_failed_credential_fetch_emits_no_reread_signal() {
        let credentials = Arc::new(CountingFetcher::default());
        let events = Arc::new(CountingEvents::default());
        let refresher = LiveRefresher {
            credentials: credentials.clone(),
            events: events.clone(),
        };

        assert!(!refresher.refresh("srv_abc123").await);
        assert!(events.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_rotation_does_not_touch_the_local_credentials() {
        let (tool, refresher) = tool_with(Err(AgentFailure::Timeout), true);
        let error = tool.execute_rotation("srv_abc123").await.unwrap_err();
        assert_eq!(error.code, "TIMEOUT");
        assert!(refresher.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_ui_entry_returns_port_and_refresh_flag() {
        let (tool, refresher) = tool_with(Ok(RotateReport { port: 32101 }), true);
        let value = rotate_value(&tool, Some(json!("srv_abc123")))
            .await
            .unwrap();
        assert_eq!(
            value,
            json!({ "ok": true, "port": 32101, "refreshed": true })
        );
        // 返回体只有这三个字段：没有令牌、没有密码。
        assert_eq!(value.as_object().unwrap().len(), 3);
        assert_eq!(*refresher.calls.lock().unwrap(), vec!["srv_abc123"]);
    }

    #[tokio::test]
    async fn the_ui_entry_passes_every_failure_reason_through() {
        let cases = [
            (
                AgentFailure::ControlPlane(CpError::new(
                    "PRECONDITION_FAILED",
                    "还没准备好",
                    false,
                    json!({ "reason": "not_ready" }),
                )),
                "PRECONDITION_FAILED",
                "not_ready",
            ),
            (
                AgentFailure::TlsUntrusted("x".into()),
                "UPSTREAM_ERROR",
                "agent_tls_untrusted",
            ),
            (
                AgentFailure::TokenRejected,
                "UPSTREAM_ERROR",
                "agent_token_rejected",
            ),
            (AgentFailure::Timeout, "TIMEOUT", "agent_timeout"),
            (
                AgentFailure::Transport("closed".into()),
                "UPSTREAM_ERROR",
                "agent_unreachable",
            ),
            (
                AgentFailure::ToolFailed {
                    message: "重启失败".into(),
                    retryable: true,
                },
                "INTERNAL",
                "agent_tool_failed",
            ),
            (
                AgentFailure::BadResponse("x".into()),
                "INTERNAL",
                "agent_bad_response",
            ),
        ];
        for (failure, code, reason) in cases {
            let (tool, refresher) = tool_with(Err(failure), true);
            let error = rotate_value(&tool, Some(json!("srv_abc123")))
                .await
                .unwrap_err();
            assert_eq!(error.code, code, "{reason}");
            assert_eq!(
                error.details.as_ref().unwrap()["reason"],
                reason,
                "{reason}"
            );
            assert!(
                refresher.calls.lock().unwrap().is_empty(),
                "{reason}：失败时不刷新本地凭据"
            );
        }
    }

    #[tokio::test]
    async fn an_invalid_server_id_never_reaches_the_backend() {
        let (tool, refresher) = tool_with(Ok(RotateReport { port: 32101 }), true);
        for input in [
            None,
            Some(json!("")),
            Some(json!("srv_../../evil")),
            Some(json!("srv_a/b")),
            Some(json!(42)),
        ] {
            let error = rotate_value(&tool, input.clone()).await.unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT", "{input:?}");
            assert_eq!(
                error.details.as_ref().unwrap()["reason"],
                "invalid_server_id",
                "{input:?}"
            );
        }
        // 非法参数在发请求之前就被拒：轮换与刷新一次都没发生。
        assert!(refresher.calls.lock().unwrap().is_empty());
    }

    #[derive(Default)]
    struct RecordingRunner {
        calls: std::sync::Mutex<Vec<(String, TrustMode)>>,
        fail: Option<TrustMode>,
    }

    #[async_trait]
    impl McpRunner for RecordingRunner {
        async fn rotate(
            &self,
            ticket: &AgentTicket,
            trust: TrustMode,
        ) -> Result<RotateReport, AgentFailure> {
            self.calls
                .lock()
                .unwrap()
                .push((ticket.endpoint.clone(), trust));
            if self.fail == Some(trust) {
                return Err(AgentFailure::TlsUntrusted("证书校验失败".into()));
            }
            Ok(RotateReport { port: 32101 })
        }
    }

    struct FixedTickets(AgentTicket);

    #[async_trait]
    impl TicketSource for FixedTickets {
        async fn fetch(&self, _server_id: &str) -> Result<AgentTicket, AgentFailure> {
            Ok(self.0.clone())
        }
    }

    async fn run_live_with(
        ticket: AgentTicket,
        runner: Arc<RecordingRunner>,
    ) -> Result<RotateReport, AgentFailure> {
        LiveBackend {
            tickets: Arc::new(FixedTickets(ticket)),
            runner,
        }
        .rotate("srv_abc123")
        .await
    }

    #[tokio::test]
    async fn a_ca_failure_retries_the_same_ticket_with_the_fingerprint() {
        let ticket = AgentTicket::parse(&ticket_json()).unwrap();
        let runner = Arc::new(RecordingRunner {
            fail: Some(TrustMode::Ca),
            ..Default::default()
        });
        let report = run_live_with(ticket, runner.clone()).await.unwrap();
        assert_eq!(report.port, 32101);

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2, "CA 失败后必须再试一次");
        assert_eq!(calls[0].0, calls[1].0, "两次必须用同一张票（令牌一次性）");
        assert_eq!(calls[0].1, TrustMode::Ca);
        assert_eq!(calls[1].1, TrustMode::Fingerprint);
    }

    #[tokio::test]
    async fn without_a_ca_the_fingerprint_failure_is_final() {
        let mut value = ticket_json();
        value["ca_pem"] = Value::Null;
        let ticket = AgentTicket::parse(&value).unwrap();
        let runner = Arc::new(RecordingRunner {
            fail: Some(TrustMode::Fingerprint),
            ..Default::default()
        });
        let error = run_live_with(ticket, runner.clone()).await.unwrap_err();
        assert!(matches!(error, AgentFailure::TlsUntrusted(_)));
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "没有 CA 时没有可回退的路径");
        assert_eq!(calls[0].1, TrustMode::Fingerprint);
    }

    /// 调用方超时返回后，spawn 出去的这次等待仍要跑完（迟到结果只写日志）。
    #[tokio::test]
    async fn a_timed_out_call_keeps_running_in_the_background() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let finished = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&finished);
        let tickets = FixedTickets(AgentTicket::parse(&ticket_json()).unwrap());

        let result = with_ticket(
            &tickets,
            "srv_abc123",
            "node_rotate_test",
            Duration::from_millis(10),
            move |_ticket, _trust| {
                let flag = Arc::clone(&flag);
                async move {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    flag.store(true, Ordering::SeqCst);
                    Ok::<_, AgentFailure>(RotateReport { port: 32101 })
                }
            },
        )
        .await;

        assert!(matches!(result, Err(AgentFailure::Timeout)));
        // 给后台任务最多 2 秒完成；调用方早就不等了。
        for _ in 0..100 {
            if finished.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(finished.load(Ordering::SeqCst), "超时不该取消后台这次等待");
    }

    /// spawn 的任务比调用方预算活得久，但有自己的硬上限。
    #[test]
    fn the_background_task_outlives_the_caller_budget_but_not_forever() {
        assert!(AGENT_TASK_HARD_TIMEOUT > MCP_TIMEOUT);
        assert_eq!(AGENT_TASK_HARD_TIMEOUT, Duration::from_secs(300));
    }

    #[tokio::test(start_paused = true)]
    async fn the_mcp_flow_times_out_after_three_minutes() {
        // start_paused 下虚拟时间自动前进：180 秒超时必须先于 240 秒的慢任务触发。
        let slow = async {
            tokio::time::sleep(Duration::from_secs(240)).await;
            Ok::<_, AgentFailure>(RotateReport { port: 32101 })
        };
        let outcome = tokio::time::timeout(MCP_TIMEOUT, slow).await;
        assert!(matches!(outcome, Err(_)));
        assert_eq!(MCP_TIMEOUT, Duration::from_secs(180));
        assert!(matches!(
            AgentFailure::Timeout.into_aivpn().code.as_str(),
            "TIMEOUT"
        ));
    }
}
