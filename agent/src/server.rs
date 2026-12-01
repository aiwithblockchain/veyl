//! MCP Streamable HTTP server behind tokio-rustls, with a bearer-token gate in
//! front of *every* request (including `initialize`) and three tools:
//! `rotate_credentials`, `upgrade_singbox` and the read-only `get_status`.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use hyper_util::service::TowerToHyperService;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, Content, ErrorData, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerInfo, Tool,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{RoleServer, ServerHandler};
use rustls::pki_types::CertificateDer;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;

use crate::auth::{AuthError, AuthState};
use crate::cert;
use crate::identity::Identity;
use crate::rotation::{RotateError, Rotator};
use crate::traffic::MeteringView;

/// Bound on the `active` re-announcement that runs before every tool call, so a
/// dead control plane cannot delay the call itself.
const REANNOUNCE_BUDGET: Duration = Duration::from_secs(5);

/// Where the desired state this process runs on came from (`get_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesiredOrigin {
    /// Fetched from the control plane (enrollment or the desired-state pull).
    Live,
    /// The control plane was unreachable or rejected the token; a persisted
    /// snapshot is in use.
    Snapshot,
    None,
}

impl Default for DesiredOrigin {
    fn default() -> Self {
        Self::None
    }
}

impl DesiredOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Snapshot => "snapshot",
            Self::None => "none",
        }
    }
}

/// What `get_status` reports about the startup desired state.
#[derive(Debug, Clone, Copy, Default)]
pub struct DesiredView {
    pub origin: DesiredOrigin,
    /// When the persisted snapshot was written (`StoredDesired.at_unix`).
    pub snapshot_at: Option<u64>,
}

/// Everything the tool handler can observe, plus what the demo asserts on.
pub struct ServerState {
    pub auth: Arc<AuthState>,
    /// Number of times the tool body actually ran (auth passed).
    pub executions: AtomicU64,
    /// Last tool result returned, for the demo to print.
    pub last_result: std::sync::Mutex<Option<Value>>,
    pub rotator: Arc<dyn Rotator>,
    /// Leaf/CA and the dynamic Host allow-list.
    pub identity: Arc<Identity>,
    /// The metering module's read-only view, supplied at construction. `None`
    /// means it was never attached (the dev `serve` command); `get_status`
    /// reports that as `metering_attached: false`, never as "healthy".
    metering: Option<Arc<dyn MeteringView>>,
    /// Startup-time answer to "which desired state are we running on".
    desired: DesiredView,
    /// Publishable view of the frozen rotation (port + time, never the
    /// password). Written by the rotation engine; read here without touching
    /// `AgentState`.
    rotation: crate::state::PendingRotationHandle,
}

impl ServerState {
    pub fn new(
        auth: Arc<AuthState>,
        rotator: Arc<dyn Rotator>,
        identity: Arc<Identity>,
        metering: Option<Arc<dyn MeteringView>>,
        desired: DesiredView,
        rotation: crate::state::PendingRotationHandle,
    ) -> Arc<Self> {
        Arc::new(Self {
            auth,
            executions: AtomicU64::new(0),
            last_result: std::sync::Mutex::new(None),
            rotator,
            identity,
            metering,
            desired,
            rotation,
        })
    }
}

#[derive(Clone)]
struct NodeAgentServer {
    state: Arc<ServerState>,
}

impl ServerHandler for NodeAgentServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("Veyl node agent: rotate_credentials, upgrade_singbox, get_status")
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let rotate_schema = json!({
            "type": "object",
            "properties": {
                "reason": { "type": "string", "enum": ["blocked", "user"] }
            }
        });
        // No arguments on purpose: a caller that could name a version, URL or
        // checksum could install anything on the node.
        let upgrade_schema = json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        });
        let status_schema = json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        });
        let tools = vec![
            Tool::new(
                "rotate_credentials",
                "Rotate this node's Shadowsocks port and password, then report the new values.",
                rotate_schema.as_object().cloned().unwrap_or_default(),
            ),
            Tool::new(
                "upgrade_singbox",
                "Install the sing-box version the control plane currently ships, then restart and self-check. Takes no arguments.",
                upgrade_schema.as_object().cloned().unwrap_or_default(),
            ),
            Tool::new(
                "get_status",
                "Read this agent's metering state and in-memory error table. Takes no arguments and changes nothing.",
                status_schema.as_object().cloned().unwrap_or_default(),
            ),
        ];
        Ok(ListToolsResult {
            meta: None,
            next_cursor: None,
            tools,
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.state.executions.fetch_add(1, Ordering::SeqCst);
        let name = request.name.as_ref();

        // A purely local read: no control-plane round trip, so it still answers
        // when the control plane is down, and it cannot be delayed by one.
        if name == "get_status" {
            let view = self.state.metering.as_deref();
            let pending_rotation = *self
                .state
                .rotation
                .read()
                .expect("rotation view poisoned");
            return Ok(self.success(status_payload_with_rotation(
                view,
                &self.state.identity,
                self.state.desired,
                pending_rotation,
            )));
        }

        // Heal an `active` report that never landed before doing anything else.
        // Bounded: a control plane that accepts the connection and never answers
        // must not eat the tool call's own budget.
        if tokio::time::timeout(REANNOUNCE_BUDGET, self.state.rotator.reannounce_active())
            .await
            .is_err()
        {
            tracing::warn!("active re-announce timed out; continuing with the tool call");
        }

        match name {
            "rotate_credentials" => {
                let reason = request
                    .arguments
                    .as_ref()
                    .and_then(|a| a.get("reason"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                match self.state.rotator.rotate(reason).await {
                    Ok(port) => {
                        let body = json!({ "ok": true, "port": port });
                        Ok(self.success(body))
                    }
                    Err(e) => {
                        if e.reason == Some("agent_busy") {
                            tracing::debug!(
                                tool = "rotate_credentials",
                                "another node operation is already running"
                            );
                        }
                        Ok(self.failure(&e))
                    }
                }
            }
            // `request.arguments` is deliberately ignored: the target comes from
            // the agent's own server token, never from the caller.
            "upgrade_singbox" => match self.state.rotator.upgrade_singbox().await {
                Ok(outcome) => {
                    let body = json!({
                        "installed": outcome.installed,
                        "target": outcome.target,
                        "upgraded": outcome.upgraded,
                    });
                    Ok(self.success(body))
                }
                Err(e) => Ok(self.failure(&e)),
            },
            other => Err(ErrorData::invalid_params(
                format!("unknown tool: {other}"),
                None,
            )),
        }
    }
}

impl NodeAgentServer {
    fn success(&self, body: Value) -> CallToolResult {
        *self.state.last_result.lock().expect("last_result poisoned") = Some(body.clone());
        CallToolResult::success(vec![Content::text(body.to_string())])
    }

    fn failure(&self, e: &RotateError) -> CallToolResult {
        let mut error = json!({
            "kind": e.kind,
            "message": e.public_message(),
        });
        // Only `agent_busy` carries one today; the desktop needs it to tell
        // "another operation is running" from any other retryable failure.
        if let Some(reason) = e.reason {
            error["reason"] = json!(reason);
        }
        let body = json!({ "ok": false, "error": error });
        *self.state.last_result.lock().expect("last_result poisoned") = Some(body.clone());
        CallToolResult::error(vec![Content::text(body.to_string())])
    }
}

/// Body of `get_status`. Takes the view directly so it can be exercised without
/// a live server (no auth, TLS or rotator).
///
/// `uptime_secs` is not optional: the health table is cleared by a restart, so
/// without it an empty table reads as "always healthy".
///
/// `cert` is null until the leaf came from the current root: a legacy
/// self-signed node must not advertise its own expiry (`agent-health.md` §3.3).
/// Test shorthand: the status body with nothing frozen.
#[cfg(test)]
fn status_payload(
    metering: Option<&dyn MeteringView>,
    identity: &Identity,
    desired: DesiredView,
) -> Value {
    status_payload_with_rotation(metering, identity, desired, None)
}

fn status_payload_with_rotation(
    metering: Option<&dyn MeteringView>,
    identity: &Identity,
    desired: DesiredView,
    pending_rotation: Option<crate::state::PendingRotationView>,
) -> Value {
    let metering_json = match metering.and_then(|view| view.status()) {
        Some(status) => json!({
            "counter_last": status.state.counter_last,
            "pending_bytes": status.state.pending_bytes,
            "seq": status.state.seq,
            "last_read_at": status.state.last_read_at,
            // "Not reported at all" is an incident too; without this only a
            // counter read can be judged.
            "last_ok_at": status.state.last_ok_at,
            "consecutive_read_failures": status.state.consecutive_read_failures,
            // false = restored from the state file because no read succeeded
            // since this process started; the numbers are the last known ones.
            "observed": status.observed,
            // Rebuilds reset the counter, so a rising `rebuilds` is a metering
            // hole that the health table (which stays green) cannot show.
            "rebuilds": status.rebuilds,
            "last_rebuild_at": status.last_rebuild_at,
            // Corrupt state files moved aside: their pending bytes are gone.
            "quarantines": status.quarantines,
            "last_quarantine_at": status.last_quarantine_at,
            "quarantine_lost_bytes": status.quarantine_lost_bytes,
        }),
        None => Value::Null,
    };
    let mut health = serde_json::Map::new();
    if let Some(view) = metering {
        for (key, entry) in view.health().entries() {
            health.insert(
                key.as_str().to_string(),
                json!({
                    "count": entry.count,
                    "last_at": entry.last_at,
                    "last_error": entry.last_error,
                    "last_ok_at": entry.last_ok_at,
                    // Process-lifetime evidence: a success clears `count` but
                    // these two say it once failed and when.
                    "total": entry.total,
                    "last_failure_at": entry.last_failure_at,
                }),
            );
        }
    }
    let cert_state = identity.cert_state();
    let cert = identity.cert_not_after().map(|not_after| {
        json!({
            "not_after": not_after,
            "renewal_failures": identity.renewal_failures(),
            "last_renewal_error": identity.last_renewal_error(),
        })
    });
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_secs": crate::uptime_secs(),
        // Absolute times are only meaningful next to the clock that produced
        // them; the ops platform must not have to guess the node's.
        "now": crate::auth::now_unix(),
        // Distinguishes "the module is not attached" (dev only) from "attached
        // but nothing read yet" (a cold node). Both have `metering: null`, and
        // without this flag the first would read as an all-green dashboard.
        "metering_attached": metering.is_some(),
        // Why the state file could not be read, when it could not. `null` after
        // any successful read or a fresh baseline.
        "metering_error": metering.and_then(|view| view.state_error()),
        "metering": metering_json,
        // current / legacy / broken: `cert: null` alone cannot say which.
        "cert_state": cert_state.as_str(),
        "cert": cert,
        // Why replacement failed must not depend on the `cert` block existing:
        // a legacy or broken node has no block, and migration failure is
        // exactly the case an operator needs to see.
        "cert_renewal_failures": identity.renewal_failures(),
        "cert_last_renewal_error": identity.last_renewal_error(),
        // Which desired state this process runs on, and when the fallback
        // snapshot was written. Both unconditional: "none" is an answer too.
        "desired_source": desired.origin.as_str(),
        "desired_at": desired.snapshot_at,
        // A rotation that is applied but not yet acknowledged. Port and time
        // only: the password never leaves the frozen report on disk.
        "pending_rotation": pending_rotation,
        "health": health,
    })
}

/// Number of `tools/call` messages in a JSON-RPC body. Batches are counted too,
/// so an array cannot smuggle a tool call past the jti gate. Non-JSON returns
/// `Err`, and the caller lets the MCP service produce the protocol error.
pub fn count_tool_calls(bytes: &[u8]) -> Result<usize, ()> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| ())?;
    let is_tool_call = |v: &Value| v.get("method").and_then(|m| m.as_str()) == Some("tools/call");
    Ok(match value {
        Value::Array(items) => items.iter().filter(|v| is_tool_call(v)).count(),
        Value::Object(obj) => usize::from(
            obj.get("method").and_then(|m| m.as_str()) == Some("tools/call"),
        ),
        _ => 0,
    })
}

fn reject_host() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "error": "host_not_allowed" })),
    )
        .into_response()
}

fn reject_batch() -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": "batch_tool_calls_rejected" })),
    )
        .into_response()
}

/// The ticket is valid but its key does not cover this tool (an ops ticket
/// asking for a write). 403, not 401: the credential is fine, the action is not.
fn reject_tool(tool: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "error": "forbidden", "reason": "tool_not_permitted", "tool": tool })),
    )
        .into_response()
}

fn reject(err: AuthError) -> Response {
    let body = Json(json!({
        "error": "unauthorized",
        "reason": err.code(),
    }));
    let mut resp = (StatusCode::UNAUTHORIZED, body).into_response();
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        "Bearer realm=\"veyl-node-agent\"".parse().unwrap(),
    );
    resp
}

/// Method and tool name of a JSON-RPC body, for request logging. Batches keep
/// every method; the tool is the first `params.name`.
fn jsonrpc_call_summary(bytes: &[u8]) -> (String, String) {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return ("<unparsed>".to_string(), String::new());
    };
    let method_of = |v: &Value| {
        v.get("method")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default()
    };
    let tool_of = |v: &Value| {
        v.get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default()
    };
    match value {
        Value::Array(items) => {
            let methods: Vec<String> = items.iter().map(method_of).filter(|m| !m.is_empty()).collect();
            let tool = items.iter().find_map(|v| {
                let t = tool_of(v);
                (!t.is_empty()).then_some(t)
            });
            (methods.join(","), tool.unwrap_or_default())
        }
        Value::Object(obj) => {
            let method = obj
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let tool = obj
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            (method, tool)
        }
        _ => (String::new(), String::new()),
    }
}

/// Runs before the MCP service: verifies the token on every request, and
/// consumes the jti exactly when a `tools/call` is about to reach the handler.
async fn auth_gate(
    State(state): State<Arc<ServerState>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let started = std::time::Instant::now();
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    // rmcp's static Host check is disabled; this one follows the dynamic
    // allow-list (it can learn the public IP after startup).
    if !state.identity.host_allowed((!host.is_empty()).then_some(host.as_str())) {
        tracing::warn!(
            host = %host,
            method = "-",
            decision = "rejected",
            reason = "host_not_allowed",
            elapsed_ms = started.elapsed().as_millis(),
            "mcp request"
        );
        return reject_host();
    }

    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let Some(token) = token else {
        tracing::warn!(
            method = "-",
            decision = "rejected",
            reason = AuthError::Missing.code(),
            elapsed_ms = started.elapsed().as_millis(),
            "mcp request"
        );
        return reject(AuthError::Missing);
    };
    let verified = match state.auth.verify(token) {
        Ok(p) => p,
        Err(e) => {
            let reason = e.code();
            tracing::warn!(
                method = "-",
                decision = "rejected",
                reason,
                elapsed_ms = started.elapsed().as_millis(),
                "mcp request"
            );
            return reject(e);
        }
    };
    // What this ticket may do is decided by the key that verified it, never by
    // anything the caller sent.
    let capability = verified.capability;
    let payload = verified.payload;

    let (parts, body) = req.into_parts();
    let bytes: Bytes = match axum::body::to_bytes(body, 1 << 20).await {
        Ok(b) => b,
        Err(_) => {
            tracing::warn!(
                method = "-",
                decision = "rejected",
                reason = "unreadable_body",
                elapsed_ms = started.elapsed().as_millis(),
                "mcp request"
            );
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "unreadable request body" })),
            )
                .into_response();
        }
    };
    let (method, tool) = jsonrpc_call_summary(&bytes);
    let tool = if tool.is_empty() { "-".to_string() } else { tool };

    let tool_calls = count_tool_calls(&bytes).unwrap_or(0);
    if tool_calls > 1 {
        // One token authorizes at most one tool execution; a batch with several
        // tools/call would execute them all under a single jti.
        tracing::warn!(
            method = %method,
            tool = %tool,
            tool_calls,
            decision = "rejected",
            reason = "batch_tool_calls_rejected",
            elapsed_ms = started.elapsed().as_millis(),
            "mcp request"
        );
        return reject_batch();
    }
    if tool_calls == 1 {
        // An ops ticket is allowed to handshake like any client, but its keys'
        // allowlist stops at read-only tools. Refuse before consuming anything.
        if !capability.allows(&tool) {
            tracing::warn!(
                method = %method,
                tool = %tool,
                capability = capability.as_str(),
                decision = "rejected",
                reason = "tool_not_permitted",
                elapsed_ms = started.elapsed().as_millis(),
                "mcp request"
            );
            return reject_tool(&tool);
        }
        // Business tickets are single use; ops tickets are not (a replayed read
        // has no effect, and they live for an hour).
        if capability.consumes_jti() {
            if let Err(e) = state.auth.consume_jti(&payload) {
                let reason = e.code();
                tracing::warn!(
                    method = %method,
                    tool = %tool,
                    capability = capability.as_str(),
                    decision = "rejected",
                    reason,
                    elapsed_ms = started.elapsed().as_millis(),
                    "mcp request"
                );
                return reject(e);
            }
        }
    }

    let resp = next
        .run(Request::from_parts(parts, Body::from(bytes)))
        .await;
    tracing::info!(
        method = %method,
        tool = %tool,
        capability = capability.as_str(),
        decision = "allowed",
        status = resp.status().as_u16(),
        elapsed_ms = started.elapsed().as_millis(),
        "mcp request"
    );
    resp
}

/// 运维看板是浏览器直连节点，所以必须回 CORS。只放行这一个源：精确比较，
/// 不做前缀/正则；其他 Origin 一个头都不加（浏览器那边自然读不到响应）。
const ADMIN_ORIGIN: &str = "https://veyl-admin.ribencong.workers.dev";
const CORS_ALLOW_HEADERS: &str =
    "authorization, content-type, accept, mcp-protocol-version, mcp-session-id";

/// 最外层的 CORS。预检请求不带 Authorization，如果在 `auth_gate` 里处理就永远是 401，
/// 所以 OPTIONS 必须在这里直接答掉——这是整件事唯一的顺序要求。
///
/// 它只加头，不放宽任何鉴权：非 OPTIONS 的请求原样交给 `auth_gate`，
/// 没有票照样 401；允许源的 401 也会带 ACAO，浏览器才能把「没授权」读给页面。
async fn cors(req: Request<Body>, next: Next) -> Response {
    let allowed = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        == Some(ADMIN_ORIGIN);

    if allowed && req.method() == Method::OPTIONS {
        let mut res = Response::new(Body::empty());
        *res.status_mut() = StatusCode::NO_CONTENT;
        let headers = res.headers_mut();
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static(ADMIN_ORIGIN),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("POST, OPTIONS"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static(CORS_ALLOW_HEADERS),
        );
        headers.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static("600"),
        );
        headers.append(header::VARY, HeaderValue::from_static("Origin"));
        return res;
    }

    let mut res = next.run(req).await;
    // 响应随 Origin 变化（是否带 ACAO 由它决定），缓存必须按它分键。
    res.headers_mut()
        .append(header::VARY, HeaderValue::from_static("Origin"));
    if allowed {
        // 故意不发 Access-Control-Allow-Credentials：票走 Authorization 头，不用 cookie。
        res.headers_mut().insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static(ADMIN_ORIGIN),
        );
    }
    res
}

pub fn mcp_router(state: Arc<ServerState>) -> Router {
    let factory_state = state.clone();
    let config = StreamableHttpServerConfig::default()
        // Stateless + JSON: one POST per JSON-RPC message, no SSE, no session
        // bookkeeping. Host checks live in `auth_gate` instead.
        .with_stateful_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(None)
        .disable_allowed_hosts();
    let service: StreamableHttpService<NodeAgentServer, LocalSessionManager> =
        StreamableHttpService::new(
            move || {
                Ok(NodeAgentServer {
                    state: factory_state.clone(),
                })
            },
            Default::default(),
            config,
        );

    Router::new()
        .nest_service("/mcp", service)
        .layer(middleware::from_fn_with_state(state, auth_gate))
        // 后加的 layer 在外层：CORS 必须先于 auth_gate 看到请求，否则预检过不去。
        .layer(middleware::from_fn(cors))
}

pub async fn serve(
    listener: TcpListener,
    state: Arc<ServerState>,
    ct: CancellationToken,
) -> Result<()> {
    let mut acceptors = TlsAcceptorCache::new(state.identity.clone())?;
    let addr = listener.local_addr()?;
    let router = mcp_router(state);
    // One slot per served connection, so an unauthenticated flood of half-open
    // sockets cannot exhaust the process's FDs and restart it.
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut shed: u64 = 0;
    let mut accept_failures: u64 = 0;

    tracing::info!(addr = %addr, "TLS MCP server listening");
    loop {
        tokio::select! {
            _ = ct.cancelled() => break,
            accepted = listener.accept() => {
                let (tcp, peer) = match accepted {
                    Ok(pair) => pair,
                    Err(e) => {
                        accept_failures += 1;
                        // A sustained EMFILE retries every 100ms; unthrottled
                        // that is ten lines a second per failing accept.
                        if flood_log(accept_failures) {
                            tracing::warn!(
                                error = %e,
                                failures = accept_failures,
                                "accept failed; retrying"
                            );
                        }
                        tokio::time::sleep(accept_retry_delay(&e)).await;
                        continue;
                    }
                };
                // Never wait for a slot: a flood that fills the ceiling would
                // otherwise stall the accept loop itself.
                let Some(permit) = try_slot(&slots) else {
                    shed += 1;
                    if flood_log(shed) {
                        tracing::warn!(
                            %peer,
                            dropped = shed,
                            "connection shed: the connection limit is reached"
                        );
                    }
                    continue;
                };
                // The poll loop can re-sign the leaf (public IP discovered
                // later). Pick up the new certificate before the next
                // handshake instead of serving the old one until restart.
                let acceptor = match acceptors.acceptor() {
                    Ok(acceptor) => acceptor,
                    Err(e) => {
                        tracing::error!(error = %e, "failed to reload the TLS certificate");
                        continue;
                    }
                };
                let router = router.clone();
                tokio::spawn(async move {
                    // Holding the permit in the task releases the slot however
                    // this ends, a handshake timeout included.
                    let _permit = permit;
                    let handshake =
                        tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await;
                    match handshake {
                        Ok(Ok(stream)) => {
                            let io = TokioIo::new(stream);
                            let svc = TowerToHyperService::new(router);
                            if let Err(e) = auto::Builder::new(TokioExecutor::new())
                                .serve_connection_with_upgrades(io, svc)
                                .await
                            {
                                tracing::warn!(error = %e, "connection error");
                            }
                        }
                        Ok(Err(e)) => tracing::warn!(error = %e, "TLS accept error"),
                        Err(_) => tracing::warn!(
                            %peer,
                            "TLS handshake timed out; dropping the connection"
                        ),
                    }
                });
            }
        }
    }
    Ok(())
}

/// Ceiling on simultaneously served connections. Far above real use (the
/// control plane opens a handful) and low enough that a flood costs at most
/// this many FDs instead of the process.
const MAX_CONNECTIONS: usize = 256;

/// A client that connects and then says nothing holds a slot; 10 seconds is
/// orders of magnitude longer than a real control-plane handshake and short
/// enough that a half-open flood cannot park slots for long.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Pause after a failed `accept`. EMFILE/ENFILE is exactly the flood this loop
/// must survive, and every other accept error is transient too, so none of
/// them may end the loop — returning Err would restart the process and drop
/// every live connection. Only `ct.cancelled()` breaks it (a separate arm).
fn accept_retry_delay(_error: &std::io::Error) -> Duration {
    Duration::from_millis(100)
}

/// Take a slot if one is free; `None` means this connection is shed.
fn try_slot(slots: &Arc<Semaphore>) -> Option<OwnedSemaphorePermit> {
    slots.clone().try_acquire_owned().ok()
}

/// Rate limit for flood warnings (shed connections, failed accepts): the first
/// occurrence and every 100th after it, so a storm produces a trickle of lines
/// instead of one per event. Each reason keeps its own counter.
fn flood_log(count: u64) -> bool {
    count == 1 || count.is_multiple_of(100)
}

/// Rebuilds the rustls acceptor when the identity's leaf fingerprint changes.
struct TlsAcceptorCache {
    identity: Arc<Identity>,
    cached: Option<(String, TlsAcceptor)>,
}

impl TlsAcceptorCache {
    fn new(identity: Arc<Identity>) -> Result<Self> {
        Ok(Self {
            identity,
            cached: None,
        })
    }

    fn acceptor(&mut self) -> Result<TlsAcceptor> {
        let fingerprint = self.identity.leaf_fingerprint();
        if let Some((cached_fp, acceptor)) = &self.cached {
            if *cached_fp == fingerprint {
                return Ok(acceptor.clone());
            }
        }
        let acceptor = build_acceptor(&self.identity)?;
        tracing::info!(fingerprint = %fingerprint, "serving the current TLS certificate");
        self.cached = Some((fingerprint, acceptor.clone()));
        Ok(acceptor)
    }
}

fn build_acceptor(identity: &Identity) -> Result<TlsAcceptor> {
    let certs = identity.certs().clone();
    let certs_der: Vec<CertificateDer<'static>> = cert::load_certs(&certs.leaf_cert)?;
    let key = cert::load_key(&certs.leaf_key)?;
    let tls = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs_der, key)
        .context("build rustls server config")?;
    Ok(TlsAcceptor::from(Arc::new(tls)))
}

pub async fn bind(addr: SocketAddr) -> Result<TcpListener> {
    TcpListener::bind(addr)
        .await
        .with_context(|| format!("bind {addr}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_for_status(name: &str) -> (std::path::PathBuf, Identity) {
        let dir = std::env::temp_dir().join(format!(
            "veyl-agent-status-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let identity = Identity::load(&dir, &[], None).unwrap();
        (dir, identity)
    }

    #[test]
    fn counts_tool_calls_in_single_and_batch_bodies() {
        assert_eq!(
            count_tool_calls(br#"{"jsonrpc":"2.0","id":1,"method":"tools/call"}"#).unwrap(),
            1
        );
        assert_eq!(
            count_tool_calls(br#"{"jsonrpc":"2.0","method":"tools/list"}"#).unwrap(),
            0
        );
        let batch = br#"[
            {"jsonrpc":"2.0","method":"tools/call"},
            {"jsonrpc":"2.0","method":"tools/call"}
        ]"#;
        assert_eq!(count_tool_calls(batch).unwrap(), 2);
        let mixed = br#"[
            {"jsonrpc":"2.0","method":"tools/call"},
            {"jsonrpc":"2.0","method":"initialize"}
        ]"#;
        assert_eq!(count_tool_calls(mixed).unwrap(), 1);
        assert_eq!(count_tool_calls(b"not json"), Err(()));
        assert_eq!(count_tool_calls(b"42").unwrap(), 0);
    }

    /// A rotator that counts calls: proves whether the write tool body ran.
    #[derive(Default)]
    struct CountingRotator {
        rotations: AtomicU64,
    }

    #[async_trait::async_trait]
    impl Rotator for CountingRotator {
        async fn rotate(&self, _reason: Option<String>) -> Result<u16, RotateError> {
            self.rotations.fetch_add(1, Ordering::SeqCst);
            Ok(30412)
        }

        async fn upgrade_singbox(&self) -> Result<crate::rotation::UpgradeOutcome, RotateError> {
            Ok(crate::rotation::UpgradeOutcome {
                installed: "0.0.0-test".into(),
                target: "0.0.0-test".into(),
                upgraded: false,
            })
        }

        async fn reannounce_active(&self) {}
    }

    fn tool_call_request(token: &str, tool: &str) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("host", "localhost")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(Body::from(format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{tool}","arguments":{{}}}}}}"#
            )))
            .unwrap()
    }

    fn ticket(signing: &ed25519_dalek::SigningKey, jti: &str, ttl: u64) -> String {
        crate::auth::mint_token(signing, "srv_1", jti, crate::auth::now_unix() + ttl)
    }

    fn preflight(origin: &str) -> Request<Body> {
        Request::builder()
            .method(Method::OPTIONS)
            .uri("/mcp")
            .header("host", "localhost")
            .header(header::ORIGIN, origin)
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", "authorization")
            .body(Body::empty())
            .unwrap()
    }

    fn list_request(token: Option<&str>, origin: &str) -> Request<Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header(header::ORIGIN, origin);
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        builder
            .body(Body::from(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            ))
            .unwrap()
    }

    fn cors_router(name: &str) -> (Router, ed25519_dalek::SigningKey) {
        let business = ed25519_dalek::SigningKey::generate(&mut rand_core::OsRng);
        let auth = AuthState::new(business.verifying_key(), "srv_1");
        let rotator = Arc::new(CountingRotator::default());
        let (_dir, identity) = identity_for_status(name);
        let state = ServerState::new(Arc::new(auth), rotator, Arc::new(identity), None, DesiredView::default(), Default::default());
        (mcp_router(state), business)
    }

    /// 预检请求不带 Authorization：它必须在 auth_gate 之前就被答掉。
    #[tokio::test]
    async fn preflight_from_the_admin_origin_is_answered_before_auth() {
        use tower::ServiceExt as _;
        let (router, _) = cors_router("cors-preflight");

        let resp = router.oneshot(preflight(ADMIN_ORIGIN)).await.unwrap();

        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let headers = resp.headers();
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], ADMIN_ORIGIN);
        let methods = headers[header::ACCESS_CONTROL_ALLOW_METHODS]
            .to_str()
            .unwrap();
        assert!(methods.contains("POST") && methods.contains("OPTIONS"));
        let allowed = headers[header::ACCESS_CONTROL_ALLOW_HEADERS]
            .to_str()
            .unwrap();
        for name in [
            "authorization",
            "content-type",
            "accept",
            "mcp-protocol-version",
            "mcp-session-id",
        ] {
            assert!(allowed.contains(name), "{name} 不在 Allow-Headers 里");
        }
        assert_eq!(headers[header::ACCESS_CONTROL_MAX_AGE], "600");
        assert!(headers[header::VARY].to_str().unwrap().contains("Origin"));
        // 票走 Authorization 头，不用 cookie，所以不开凭据。
        assert!(headers
            .get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
            .is_none());
    }

    #[tokio::test]
    async fn other_origins_get_no_cors_headers_and_no_preflight() {
        use tower::ServiceExt as _;
        let (router, business) = cors_router("cors-other");
        let evil = "https://evil.example";

        let pre = router.clone().oneshot(preflight(evil)).await.unwrap();
        assert_ne!(pre.status(), StatusCode::NO_CONTENT);
        assert!(pre
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none());

        // 正常请求即使带合法票也不给 ACAO——鉴权照常放行，浏览器自己拦读取。
        let token = ticket(&business, "o1", 60);
        let resp = router
            .oneshot(list_request(Some(&token), evil))
            .await
            .unwrap();
        assert_ne!(resp.status(), StatusCode::UNAUTHORIZED);
        assert!(resp
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none());
    }

    /// 精确匹配是这条安全边界本身：任何「长得像」的源都必须被拒。
    /// 这五条各挡一种实现走样——前缀匹配、放行 http、大小写不敏感、忽略端口、把 null 当空值。
    #[tokio::test]
    async fn lookalike_origins_get_nothing() {
        use tower::ServiceExt as _;
        let (router, business) = cors_router("cors-lookalike");
        let token = ticket(&business, "l1", 60);

        for origin in [
            "https://veyl-admin.ribencong.workers.dev.evil.example",
            "http://veyl-admin.ribencong.workers.dev",
            "https://VEYL-ADMIN.ribencong.workers.dev",
            "https://veyl-admin.ribencong.workers.dev:443",
            "null",
        ] {
            let pre = router.clone().oneshot(preflight(origin)).await.unwrap();
            assert_ne!(
                pre.status(),
                StatusCode::NO_CONTENT,
                "预检不该被放行：{origin}"
            );
            for name in [
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                header::ACCESS_CONTROL_ALLOW_METHODS,
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                header::ACCESS_CONTROL_MAX_AGE,
            ] {
                assert!(
                    pre.headers().get(&name).is_none(),
                    "{origin} 不该拿到 {name}"
                );
            }

            // 鉴权照常走：票合法就放行，但绝不给这个源任何 CORS 头。
            let res = router
                .clone()
                .oneshot(list_request(Some(&token), origin))
                .await
                .unwrap();
            assert_ne!(
                res.status(),
                StatusCode::UNAUTHORIZED,
                "{origin}：CORS 不该影响鉴权结果"
            );
            assert!(
                res.headers()
                    .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                    .is_none(),
                "{origin} 不该拿到 ACAO"
            );
        }
    }

    /// CORS 只加头，不放宽鉴权：没票仍然 401，只是允许源能读到这个 401。
    #[tokio::test]
    async fn the_admin_origin_gets_cors_headers_without_loosening_auth() {
        use tower::ServiceExt as _;
        let (router, business) = cors_router("cors-auth");

        let anonymous = router
            .clone()
            .oneshot(list_request(None, ADMIN_ORIGIN))
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            anonymous.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
            ADMIN_ORIGIN
        );
        assert!(anonymous
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
            .is_none());

        let token = ticket(&business, "a1", 60);
        let authorized = router
            .oneshot(list_request(Some(&token), ADMIN_ORIGIN))
            .await
            .unwrap();
        assert_ne!(authorized.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            authorized.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
            ADMIN_ORIGIN
        );
        assert!(authorized.headers()[header::VARY]
            .to_str()
            .unwrap()
            .contains("Origin"));
    }

    /// The gate is what these tests assert on; the MCP service behind it may
    /// reject a call that skipped `initialize`, which is fine.
    #[tokio::test]
    async fn the_auth_gate_splits_tools_by_the_key_that_signed_the_ticket() {
        use tower::ServiceExt as _;

        let business = ed25519_dalek::SigningKey::generate(&mut rand_core::OsRng);
        let ops = ed25519_dalek::SigningKey::generate(&mut rand_core::OsRng);
        let auth = AuthState::new(business.verifying_key(), "srv_1")
            .with_ops_key(Some(ops.verifying_key()));
        let rotator = Arc::new(CountingRotator::default());
        let (dir, identity) = identity_for_status("dual-key");
        let state = ServerState::new(Arc::new(auth), rotator.clone(), Arc::new(identity), None, DesiredView::default(), Default::default());
        let router = mcp_router(state);

        // A business ticket reaches the write tool.
        let resp = router
            .clone()
            .oneshot(tool_call_request(
                &ticket(&business, "b1", 60),
                "rotate_credentials",
            ))
            .await
            .unwrap();
        assert_ne!(resp.status(), StatusCode::UNAUTHORIZED);
        assert_ne!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(rotator.rotations.load(Ordering::SeqCst), 1);

        // The ops ticket is refused before the tool body runs.
        let resp = router
            .clone()
            .oneshot(tool_call_request(
                &ticket(&ops, "o1", 3600),
                "rotate_credentials",
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(rotator.rotations.load(Ordering::SeqCst), 1);
        let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["reason"], "tool_not_permitted");

        // The same ops ticket works repeatedly: its jti is never consumed.
        let token = ticket(&ops, "o1", 3600);
        let first = router
            .clone()
            .oneshot(tool_call_request(&token, "get_status"))
            .await
            .unwrap();
        assert_ne!(first.status(), StatusCode::UNAUTHORIZED);
        assert_ne!(first.status(), StatusCode::FORBIDDEN);
        let second = router
            .oneshot(tool_call_request(&token, "get_status"))
            .await
            .unwrap();
        assert_eq!(second.status(), first.status());
        assert_ne!(second.status(), StatusCode::UNAUTHORIZED);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn call_summary_reports_method_and_tool() {        let (method, tool) = jsonrpc_call_summary(
            br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"rotate_credentials","arguments":{}}}"#,
        );
        assert_eq!(method, "tools/call");
        assert_eq!(tool, "rotate_credentials");

        let (method, tool) =
            jsonrpc_call_summary(br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#);
        assert_eq!(method, "initialize");
        assert!(tool.is_empty());

        let (method, _) = jsonrpc_call_summary(br#"not json"#);
        assert_eq!(method, "<unparsed>");
    }

    #[derive(Debug)]
    struct CaptureCert(std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>);

    impl rustls::client::danger::ServerCertVerifier for CaptureCert {
        fn verify_server_cert(
            &self,
            end_entity: &rustls::pki_types::CertificateDer<'_>,
            _intermediates: &[rustls::pki_types::CertificateDer<'_>],
            _server_name: &rustls::pki_types::ServerName<'_>,
            _ocsp_response: &[u8],
            _now: rustls::pki_types::UnixTime,
        ) -> std::result::Result<
            rustls::client::danger::ServerCertVerified,
            rustls::Error,
        > {
            self.0.lock().unwrap().push(end_entity.as_ref().to_vec());
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            _message: &[u8],
            _cert: &rustls::pki_types::CertificateDer<'_>,
            _dss: &rustls::DigitallySignedStruct,
        ) -> std::result::Result<
            rustls::client::danger::HandshakeSignatureValid,
            rustls::Error,
        > {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }

        fn verify_tls13_signature(
            &self,
            _message: &[u8],
            _cert: &rustls::pki_types::CertificateDer<'_>,
            _dss: &rustls::DigitallySignedStruct,
        ) -> std::result::Result<
            rustls::client::danger::HandshakeSignatureValid,
            rustls::Error,
        > {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }

        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            rustls::crypto::ring::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    /// One TLS handshake through the cache's current acceptor; returns the
    /// SHA-256 of the certificate the client saw.
    async fn accept_once(cache: &mut TlsAcceptorCache) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = cache.acceptor().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let _ = acceptor.accept(tcp).await.unwrap();
        });

        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let config = rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(std::sync::Arc::new(CaptureCert(seen.clone())))
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(std::sync::Arc::new(config));
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let _tls = connector.connect(name, tcp).await.unwrap();
        server.await.unwrap();
        let der = seen.lock().unwrap().pop().expect("client saw a certificate");
        cert::sha256_hex(&der)
    }

    #[tokio::test]
    async fn a_replaced_leaf_is_served_on_the_next_connection() {
        crate::init_crypto_provider();
        let dir = std::env::temp_dir().join(format!(
            "veyl-agent-tls-reload-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // Dev certs stand in for a control-plane install.
        cert::ensure_dev_certs(&dir, &[]).unwrap();
        let identity = std::sync::Arc::new(Identity::load(&dir, &[], None).unwrap());
        let mut cache = TlsAcceptorCache::new(identity.clone()).unwrap();

        let before = accept_once(&mut cache).await;
        cert::generate_with_hosts(&dir, &["203.0.113.7".to_string()]).unwrap();
        identity.reload().unwrap();
        let after = accept_once(&mut cache).await;

        assert_ne!(before, after, "the replaced leaf must be used");
        assert_eq!(after, identity.leaf_fingerprint());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A fake control plane: signs the CSR with a throwaway CA, or fails on
    /// demand. No network, no clock dependence.
    struct CsrSigner {
        failing: std::sync::atomic::AtomicBool,
    }

    impl CsrSigner {
        fn ok() -> Self {
            Self {
                failing: std::sync::atomic::AtomicBool::new(false),
            }
        }

        fn failing() -> Self {
            Self {
                failing: std::sync::atomic::AtomicBool::new(true),
            }
        }
    }

    #[async_trait::async_trait]
    impl crate::agent::CertIssuer for CsrSigner {
        async fn request_cert(
            &self,
            _server_token: &str,
            csr_b64: &str,
        ) -> std::result::Result<crate::control::IssuedCert, crate::control::CertError> {
            if self.failing.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(crate::control::CertError::Transport(
                    "injected failure".to_string(),
                ));
            }
            use base64::Engine as _;
            let der = base64::engine::general_purpose::STANDARD
                .decode(csr_b64)
                .unwrap();
            let (cert_pem, ca_pem) = cert::dev_sign_csr(&der).unwrap();
            Ok(crate::control::IssuedCert {
                cert_pem,
                ca_pem,
                not_after: None,
            })
        }
    }

    fn tls_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "veyl-agent-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A loaded identity whose disk leaf is inside the 30-day renewal window,
    /// with memory still holding the fingerprint it loaded.
    fn renewing_identity(name: &str) -> (std::path::PathBuf, std::sync::Arc<Identity>) {
        crate::init_crypto_provider();
        let dir = tls_dir(name);
        cert::ensure_dev_certs(&dir, &[]).unwrap();
        let identity = std::sync::Arc::new(Identity::load(&dir, &[], None).unwrap());
        let req = cert::request_leaf(&identity.cert_hosts()).unwrap();
        let (cert_pem, ca_pem) = cert::dev_sign(&req).unwrap();
        let not_after = crate::auth::now_unix() as i64 + 29 * 86_400;
        cert::install_leaf(&dir, &req, &cert_pem, &ca_pem, Some(not_after)).unwrap();
        assert!(identity.needs_new_cert(), "the leaf is inside the window");
        (dir, identity)
    }

    #[tokio::test]
    async fn a_renewal_round_installs_and_serves_the_new_leaf() {
        let (dir, identity) = renewing_identity("tls-renew-roundtrip");
        let old = identity.leaf_fingerprint();
        let mut cache = TlsAcceptorCache::new(identity.clone()).unwrap();

        assert!(crate::agent::ensure_leaf(&identity, &CsrSigner::ok(), "agt_test").await);

        assert!(!identity.needs_new_cert());
        assert_ne!(identity.leaf_fingerprint(), old);
        assert_eq!(identity.renewal_failures(), 0);
        assert_eq!(
            accept_once(&mut cache).await,
            identity.leaf_fingerprint(),
            "the client sees the new leaf"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_failed_renewal_keeps_serving_and_recovers() {
        let (dir, identity) = renewing_identity("tls-renew-recovery");
        let mut cache = TlsAcceptorCache::new(identity.clone()).unwrap();
        let served = accept_once(&mut cache).await;

        let error = crate::agent::issue_leaf(&identity, &CsrSigner::failing(), "agt_test")
            .await
            .unwrap_err();
        assert!(error.1.contains("injected failure"), "{error:?}");
        assert_eq!(identity.renewal_failures(), 1);
        assert!(identity.last_renewal_error().is_some());
        assert!(identity.servable(), "the leaf already on disk still serves");
        assert_eq!(
            accept_once(&mut cache).await,
            served,
            "a failed renewal must not disturb the served leaf"
        );

        assert!(crate::agent::ensure_leaf(&identity, &CsrSigner::ok(), "agt_test").await);
        assert_eq!(identity.renewal_failures(), 0);
        assert_eq!(identity.last_renewal_error(), None);
        assert_ne!(accept_once(&mut cache).await, served);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn syncing_the_leaf_from_disk_changes_what_handshakes_see() {
        crate::init_crypto_provider();
        let dir = tls_dir("tls-sync-bridge");
        cert::ensure_dev_certs(&dir, &[]).unwrap();
        let identity = std::sync::Arc::new(Identity::load(&dir, &[], None).unwrap());
        let mut cache = TlsAcceptorCache::new(identity.clone()).unwrap();
        let before = accept_once(&mut cache).await;

        // The install lands on disk; the reload that should follow it failed.
        let req = cert::request_leaf(&identity.cert_hosts()).unwrap();
        let (cert_pem, ca_pem) = cert::dev_sign(&req).unwrap();
        cert::install_leaf(&dir, &req, &cert_pem, &ca_pem, None).unwrap();
        assert_eq!(
            accept_once(&mut cache).await,
            before,
            "the cache is keyed on memory, not the disk"
        );

        assert!(identity.sync_from_disk().unwrap());
        let after = accept_once(&mut cache).await;
        assert_ne!(after, before, "self-healing changes what is served");
        assert_eq!(after, identity.leaf_fingerprint());
        std::fs::remove_dir_all(&dir).ok();
    }

    fn permissive_client() -> (
        tokio_rustls::TlsConnector,
        std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    ) {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let config = rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(std::sync::Arc::new(CaptureCert(seen.clone())))
            .with_no_client_auth();
        (
            tokio_rustls::TlsConnector::from(std::sync::Arc::new(config)),
            seen,
        )
    }

    #[tokio::test]
    async fn replacing_the_leaf_does_not_disturb_an_established_connection() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        crate::init_crypto_provider();
        let dir = tls_dir("tls-live-connection");
        cert::ensure_dev_certs(&dir, &[]).unwrap();
        let identity = std::sync::Arc::new(Identity::load(&dir, &[], None).unwrap());
        let mut cache = TlsAcceptorCache::new(identity.clone()).unwrap();

        // One server that completes the handshake once and then echoes bytes
        // for as long as the connection stays up.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = cache.acceptor().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut tls = acceptor.accept(tcp).await.unwrap();
            loop {
                let mut buf = [0u8; 1];
                if tls.read_exact(&mut buf).await.is_err() {
                    break;
                }
                if tls.write_all(&buf).await.is_err() {
                    break;
                }
            }
        });

        let (connector, _seen) = permissive_client();
        let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut live = connector.connect(name, tcp).await.unwrap();
        live.write_all(b"a").await.unwrap();
        let mut echo = [0u8; 1];
        live.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, b"a", "the connection is established");

        // A replacement leaf lands while the session above stays open.
        let req = cert::request_leaf(&identity.cert_hosts()).unwrap();
        let (cert_pem, ca_pem) = cert::dev_sign(&req).unwrap();
        cert::install_leaf(&dir, &req, &cert_pem, &ca_pem, None).unwrap();
        identity.reload().unwrap();

        live.write_all(b"b").await.unwrap();
        live.read_exact(&mut echo).await.unwrap();
        assert_eq!(
            &echo, b"b",
            "a leaf swap must not tear down live connections"
        );

        // The next connection is handed the new leaf.
        assert_eq!(accept_once(&mut cache).await, identity.leaf_fingerprint());

        drop(live);
        let _ = server.await;
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn get_status_reports_metering_and_the_health_table() {
        use crate::config::TrafficConfig;
        use crate::control::{ControlApi, ControlError, DesiredState, ReportRequest, TrafficAck};
        use crate::test_support::FakeHost;
        use crate::traffic::{MeteringView, TrafficMeter};
        use async_trait::async_trait;

        struct SilentControl;

        #[async_trait]
        impl ControlApi for SilentControl {
            async fn report(&self, _body: &ReportRequest) -> Result<(), ControlError> {
                Ok(())
            }

            async fn desired_state(&self) -> Result<DesiredState, ControlError> {
                Err(ControlError::Transport("not used in this test".into()))
            }

            async fn traffic(
                &self,
                _seq: u64,
                _delta_bytes: u64,
            ) -> Result<TrafficAck, ControlError> {
                Ok(TrafficAck::default())
            }
        }

        let host = Arc::new(FakeHost::new());
        host.set_command_output(
            "ip",
            0,
            "default via 10.0.0.1 dev ens3 proto dhcp src 10.0.0.5 metric 100\n",
            "",
        );
        host.queue_command_outputs(
            "nft",
            &[
                (1, "", "Operation not permitted"),
                // The table exists, so the read is `Broken`, not `Missing`.
                (
                    0,
                    r#"{"nftables":[{"metainfo":{"version":"1.0.9"}},{"table":{"family":"inet","name":"veyl_meter"}}]}"#,
                    "",
                ),
                (
                    0,
                    r#"{"nftables":[{"metainfo":{"version":"1.0.9"}},{"rule":{"family":"inet","table":"veyl_meter","chain":"out","expr":[{"match":{"op":"==","left":{"meta":{"key":"oifname"}},"right":"ens3"}},{"counter":{"packets":7,"bytes":4096}}]}}]}"#,
                    "",
                ),
            ],
        );

        let meter = Arc::new(TrafficMeter::new(
            host.clone(),
            Arc::new(SilentControl),
            std::env::temp_dir().join(format!("veyl-agent-status-{}.json", std::process::id())),
            TrafficConfig::default(),
            Arc::new(crate::health::Health::new()),
        ));
        let view: Arc<dyn MeteringView> = meter.clone();
        let (status_dir, identity) = identity_for_status("metering");

        // A cold node whose very first read fails has no state to report, but
        // the failure itself must be visible.
        meter.tick(1_000).await;
        let body = status_payload(Some(view.as_ref()), &identity, DesiredView::default());
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(body["metering_attached"], true);
        assert!(
            body["uptime_secs"].as_u64().is_some(),
            "the table is cleared by a restart; uptime says how long it covers"
        );
        assert!(body["metering"].is_null(), "nothing was read yet");
        assert_eq!(body["health"]["nft_read"]["count"], 1);
        assert_eq!(body["health"]["nft_read"]["total"], 1);
        assert_eq!(body["health"]["nft_read"]["last_failure_at"], 1_000);
        assert_eq!(body["health"]["nft_read"]["last_at"], 1_000);
        assert!(body["health"]["nft_read"]["last_error"]
            .as_str()
            .unwrap()
            .contains("Operation not permitted"));
        assert_eq!(
            body["health"]["report"]["count"], 0,
            "a wired key is reported with count 0 when it has not failed"
        );
        assert_eq!(
            body["health"]["singbox_apply"]["count"], 0,
            "singbox_apply is wired, reported at zero until an apply fails"
        );

        // The next window reads fine: the metering block appears and the run of
        // failures is cleared.
        meter.tick(1_030).await;
        let body = status_payload(Some(view.as_ref()), &identity, DesiredView::default());
        assert_eq!(body["metering"]["counter_last"], 4_096);
        assert_eq!(body["metering"]["pending_bytes"], 0);
        assert!(body["metering"]["seq"].as_u64().is_some());
        assert_eq!(body["metering"]["last_read_at"], 1_030);
        assert_eq!(body["metering"]["last_ok_at"], 1_030);
        assert_eq!(body["metering"]["observed"], true);
        assert_eq!(body["metering"]["consecutive_read_failures"], 0);
        // No rebuild happened in this run; the counters are present at zero so
        // a rising value is unambiguous.
        assert_eq!(body["metering"]["rebuilds"], 0);
        assert_eq!(body["metering"]["last_rebuild_at"], 0);
        assert_eq!(body["metering"]["quarantines"], 0);
        assert_eq!(body["metering"]["last_quarantine_at"], 0);
        assert_eq!(body["metering"]["quarantine_lost_bytes"], 0);
        assert!(
            body["metering_error"].is_null(),
            "a readable state file reports no error"
        );
        // The recovery clears the failure evidence for that key.
        assert_eq!(body["health"]["nft_read"]["count"], 0);
        assert_eq!(body["health"]["nft_read"]["last_at"], 0);
        assert_eq!(body["health"]["nft_read"]["last_error"], "");
        assert_eq!(body["health"]["nft_read"]["last_ok_at"], 1_030);
        assert_eq!(
            body["health"]["nft_read"]["total"], 1,
            "the total survives the recovery"
        );
        assert_eq!(body["health"]["nft_read"]["last_failure_at"], 1_000);
        assert_eq!(
            body["health"]["report"]["total"], 0,
            "a key that never failed reports zero"
        );
        assert_eq!(body["health"]["report"]["last_failure_at"], 0);
        // Both state-file rows are wired, so both are present even at zero.
        assert_eq!(body["health"]["state_read"]["count"], 0);
        assert_eq!(body["health"]["state_read"]["total"], 0);
        assert_eq!(body["health"]["state_write"]["count"], 0);
        assert_eq!(body["health"]["state_write"]["total"], 0);
        std::fs::remove_dir_all(&status_dir).ok();
    }

    #[test]
    fn get_status_distinguishes_an_unattached_meter() {
        let (dir, identity) = identity_for_status("unattached");
        let body = status_payload(None, &identity, DesiredView::default());
        assert_eq!(body["metering_attached"], false);
        assert!(body["metering"].is_null());
        assert_eq!(
            body["health"],
            json!({}),
            "no module means no health claims"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_status_reports_cert_state_after_the_root_signed_the_leaf() {
        let (dir, _) = identity_for_status("cert");
        cert::ensure_dev_certs(&dir, &[]).unwrap();
        let identity = Identity::load(&dir, &[], None).unwrap();

        let body = status_payload(None, &identity, DesiredView::default());
        assert_eq!(body["cert_state"], "current");
        let not_after = body["cert"]["not_after"]
            .as_i64()
            .expect("a signed leaf has an expiry");
        assert!(not_after > 0);
        assert_eq!(body["cert"]["renewal_failures"], 0);
        assert!(body["cert"]["last_renewal_error"].is_null());

        identity.record_renewal_failure("control plane unreachable");
        let body = status_payload(None, &identity, DesiredView::default());
        assert_eq!(body["cert"]["renewal_failures"], 1);
        assert_eq!(
            body["cert"]["last_renewal_error"],
            "control plane unreachable"
        );

        identity.record_renewal_success();
        let body = status_payload(None, &identity, DesiredView::default());
        assert_eq!(body["cert"]["renewal_failures"], 0);
        assert!(body["cert"]["last_renewal_error"].is_null());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_status_reports_where_the_desired_state_came_from() {
        let (dir, identity) = identity_for_status("desired-view");
        let body = status_payload(
            None,
            &identity,
            DesiredView {
                origin: DesiredOrigin::Snapshot,
                snapshot_at: Some(1_795_000_000),
            },
        );
        assert_eq!(body["desired_source"], "snapshot");
        assert_eq!(body["desired_at"], 1_795_000_000);

        let none = status_payload(None, &identity, DesiredView::default());
        assert_eq!(none["desired_source"], "none");
        assert!(
            none["desired_at"].is_null(),
            "no snapshot means no timestamp"
        );

        // Even when a snapshot is in use, a missing write time stays null.
        let undated = status_payload(
            None,
            &identity,
            DesiredView {
                origin: DesiredOrigin::Snapshot,
                snapshot_at: None,
            },
        );
        assert_eq!(undated["desired_source"], "snapshot");
        assert!(undated["desired_at"].is_null());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_status_reports_a_frozen_rotation_without_its_password() {
        let (dir, identity) = identity_for_status("pending-rotation");
        let none = status_payload(None, &identity, DesiredView::default());
        assert!(none["pending_rotation"].is_null(), "nothing frozen");

        let body = status_payload_with_rotation(
            None,
            &identity,
            DesiredView::default(),
            Some(crate::state::PendingRotationView {
                port: 30_512,
                at_unix: 1_795_000_123,
            }),
        );
        let pending = &body["pending_rotation"];
        assert_eq!(pending["port"], 30_512);
        assert_eq!(pending["at_unix"], 1_795_000_123);
        let mut keys: Vec<&str> = pending
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        assert_eq!(keys, vec!["at_unix", "port"], "no password may appear");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_node_without_a_current_marker_reports_no_cert_block() {
        let (dir, _) = identity_for_status("no-marker");
        cert::ensure_dev_certs(&dir, &[]).unwrap();

        // A marker from another root is not this node's certificate.
        std::fs::write(
            cert::paths(&dir).leaf_meta,
            r#"{"root_fingerprint":"nope","not_after":1955000000}"#,
        )
        .unwrap();
        let identity = Identity::load(&dir, &[], None).unwrap();
        assert!(
            status_payload(None, &identity, DesiredView::default())["cert"].is_null(),
            "an expiry from an unknown root must not be advertised"
        );
        assert_eq!(status_payload(None, &identity, DesiredView::default())["cert_state"], "stale");

        std::fs::remove_file(cert::paths(&dir).leaf_meta).unwrap();
        assert!(
            status_payload(None, &identity, DesiredView::default())["cert"].is_null(),
            "a node without a current marker has no cert block"
        );
        assert_eq!(status_payload(None, &identity, DesiredView::default())["cert_state"], "stale");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn renewal_failures_are_visible_without_a_cert_block() {
        let (dir, _) = identity_for_status("top-level-renewal");
        cert::ensure_dev_certs(&dir, &[]).unwrap();
        // A broken pair advertises no expiry, so `cert` is null from the start.
        std::fs::remove_file(cert::paths(&dir).leaf_key).unwrap();
        let identity = Identity::load(&dir, &[], None).unwrap();
        assert_eq!(status_payload(None, &identity, DesiredView::default())["cert_state"], "broken");

        let body = status_payload(None, &identity, DesiredView::default());
        assert!(body["cert"].is_null());
        assert_eq!(body["cert_renewal_failures"], 0);
        assert!(body["cert_last_renewal_error"].is_null());

        identity.record_renewal_failure("install the issued certificate: disk full");
        let body = status_payload(None, &identity, DesiredView::default());
        assert!(
            body["cert"].is_null(),
            "a broken pair still advertises no expiry"
        );
        assert_eq!(body["cert_renewal_failures"], 1);
        assert_eq!(
            body["cert_last_renewal_error"],
            "install the issued certificate: disk full"
        );

        identity.record_renewal_success();
        let body = status_payload(None, &identity, DesiredView::default());
        assert_eq!(body["cert_renewal_failures"], 0);
        assert!(body["cert_last_renewal_error"].is_null());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_status_reports_an_unreadable_state_file() {
        struct FailingStateView;

        impl crate::traffic::MeteringView for FailingStateView {
            fn status(&self) -> Option<crate::traffic::MeteringStatus> {
                None
            }

            fn health(&self) -> Arc<crate::health::Health> {
                Arc::new(crate::health::Health::new())
            }

            fn state_error(&self) -> Option<String> {
                Some("read failed: permission denied".into())
            }
        }

        let (dir, identity) = identity_for_status("metering-error");
        let body = status_payload(Some(&FailingStateView), &identity, DesiredView::default());
        assert_eq!(body["metering_error"], "read failed: permission denied");
        assert!(
            body["metering"].is_null(),
            "there are no trusted numbers while the file is unreadable"
        );
        assert_eq!(body["metering_attached"], true);

        // Not attached: the field is null, not an error string.
        let body = status_payload(None, &identity, DesiredView::default());
        assert!(body["metering_error"].is_null());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_status_carries_the_node_clock() {
        let (dir, _) = identity_for_status("clock");
        let identity = Identity::load(&dir, &[], None).unwrap();
        let before = crate::auth::now_unix();
        let body = status_payload(None, &identity, DesiredView::default());
        let after = crate::auth::now_unix();

        let now = body["now"].as_u64().expect("now is always present");
        assert!(
            now >= before && now <= after,
            "absolute times must come with the clock that produced them"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn accept_failures_are_retried_after_a_short_pause() {
        // EMFILE arrives when the FD table is exhausted — the flood the loop
        // must survive — and it gets the same retry as anything else: an accept
        // error must never end `serve`.
        let exhausted = std::io::Error::from_raw_os_error(24);
        assert_eq!(accept_retry_delay(&exhausted), Duration::from_millis(100));
        let other = std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "boom");
        assert_eq!(accept_retry_delay(&other), Duration::from_millis(100));
    }

    #[test]
    fn a_full_connection_table_sheds_without_waiting() {
        let slots = Arc::new(Semaphore::new(1));
        let held = try_slot(&slots).expect("the first slot is free");
        assert!(
            try_slot(&slots).is_none(),
            "the second connection is shed, not queued"
        );
        drop(held);
        assert!(
            try_slot(&slots).is_some(),
            "the slot returns when the first task ends"
        );
    }

    #[test]
    fn shed_warnings_are_rate_limited() {
        assert!(flood_log(1));
        assert!(!flood_log(2));
        assert!(!flood_log(99));
        assert!(flood_log(100));
        assert!(!flood_log(101));
    }

    #[test]
    fn accept_failure_warnings_use_the_same_rate_limit() {
        assert!(flood_log(1));
        assert!(!flood_log(2));
        assert!(!flood_log(99));
        assert!(flood_log(100));
        assert!(!flood_log(199));
        assert!(flood_log(200));
    }
}
