//! 手机端导出：确保账户级令牌 → 拼三种格式的远程配置 URL → 生成二维码。
//!
//! 令牌只在内存里经过一次：不写日志、不进事件、不落本地库（设计 §7.1 / §7.2）。
//! profile 的 origin 只取 [`super::env::current`]，本模块不为它写域名常量（§4.1）；
//! 下载页二维码用的是产品写死的公开链接，与 profile origin 无关。

use std::fmt;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

use super::env;
use super::error::CpError;

/// 路径字面量在 Rust 与 Worker 两侧各有一份（跨语言没有共享常量，§4.1）。
pub const PROFILE_PATH: &str = "/v1/mobile/profile";
const PROFILE_CLASH_PATH: &str = "/v1/mobile/profile/clash";
const PROFILE_SS_PATH: &str = "/v1/mobile/profile/ss";
const PROFILE_SHADOWROCKET_PATH: &str = "/v1/mobile/profile/shadowrocket";
const TOKEN_PATH: &str = "/v1/mobile/token";
const TOKEN_ROTATE_PATH: &str = "/v1/mobile/token/rotate";
const PROFILE_USERNAME: &str = "veyl";
const SCHEME_PREFIX: &str = "sing-box://import-remote-profile";
const PROFILE_LABEL: &str = "Veyl";
/// 160 CSS px 的 4 倍：高分屏下清晰，静区由 `qrcode` 的默认实现保留（§4.3）。
const QR_PIXELS: u32 = 640;
/// `mp_` + 32 字节 base64url（43 字符）的固定长度（§1.2）。
const TOKEN_LEN: usize = 46;
const TOKEN_TIMEOUT: Duration = Duration::from_secs(10);
const PROFILE_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// 下载页 URL 的固定映射：每个客户端按平台各给一条，命令只接受客户端 id。
///
/// iPhone 与 Android 的安装入口本来就不同，一个地址服务两边必然有一边是死路；
/// 电脑平台直接给官网下载页或稳定资产链接，不生成二维码。
/// 顺序就是界面顺序：每个 client 的平台顺序固定，桌面平台在前、手机平台在后。
pub const CLIENT_PLATFORM_URLS: [(&str, MobilePlatform, &str); 21] = [
    (
        "clashmi",
        MobilePlatform::Windows,
        "https://github.com/KaringX/clashmi/releases/latest",
    ),
    (
        "clashmi",
        MobilePlatform::MacOs,
        "https://github.com/KaringX/clashmi/releases/latest",
    ),
    (
        "clashmi",
        MobilePlatform::Linux,
        "https://github.com/KaringX/clashmi/releases/latest",
    ),
    (
        "clashmi",
        MobilePlatform::Ios,
        "https://apps.apple.com/us/app/clash-mi/id6744321968",
    ),
    (
        "clashmi",
        MobilePlatform::Android,
        "https://github.com/KaringX/clashmi/releases/latest",
    ),
    (
        "clashverge",
        MobilePlatform::Windows,
        "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
    ),
    (
        "clashverge",
        MobilePlatform::MacOs,
        "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
    ),
    (
        "clashverge",
        MobilePlatform::Linux,
        "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
    ),
    (
        "flclash",
        MobilePlatform::Windows,
        "https://github.com/concord-net/FlClash/releases/latest",
    ),
    (
        "flclash",
        MobilePlatform::MacOs,
        "https://github.com/concord-net/FlClash/releases/latest",
    ),
    (
        "flclash",
        MobilePlatform::Linux,
        "https://github.com/concord-net/FlClash/releases/latest",
    ),
    (
        "flclash",
        MobilePlatform::Android,
        "https://github.com/concord-net/FlClash/releases/latest",
    ),
    (
        "hiddify",
        MobilePlatform::Windows,
        "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Windows-Setup-x64.exe",
    ),
    (
        "hiddify",
        MobilePlatform::MacOs,
        "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-MacOS.dmg",
    ),
    (
        "hiddify",
        MobilePlatform::Linux,
        "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Linux-x64.AppImage",
    ),
    (
        "hiddify",
        MobilePlatform::Ios,
        "https://apps.apple.com/us/app/hiddify-proxy-vpn/id6596777532",
    ),
    (
        "hiddify",
        MobilePlatform::Android,
        "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Android-universal.apk",
    ),
    (
        "singbox",
        MobilePlatform::Ios,
        "https://apps.apple.com/app/sing-box-mt/id6785326793",
    ),
    (
        "singbox",
        MobilePlatform::Android,
        "https://github.com/SagerNet/sing-box/releases/latest",
    ),
    (
        "shadowrocket",
        MobilePlatform::Ios,
        "https://apps.apple.com/us/app/shadowrocket/id932747118",
    ),
    (
        "cmfa",
        MobilePlatform::Android,
        "https://github.com/MetaCubeX/ClashMetaForAndroid/releases/latest",
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MobilePlatform {
    Ios,
    Android,
    Windows,
    MacOs,
    Linux,
}

/// 单种导出格式（设计 §3.7.7）。`url` 含令牌，Debug 不得原样打印。
#[derive(Clone, PartialEq, Serialize)]
#[serde(tag = "format", rename_all = "lowercase")]
pub enum MobileExportFormat {
    SingBox {
        url: String,
        /// `sing-box://import-remote-profile?url=…#Veyl` 的二维码。
        qr_data_url: String,
    },
    Clash {
        url: String,
        /// 二维码内容就是该 URL 本身（V13 再判定去留）。
        qr_data_url: String,
    },
    Ss {
        url: String,
        /// 二维码内容就是该订阅 URL 本身（Shadowrocket 扫码导入）。
        qr_data_url: String,
    },
    /// Shadowrocket 专用配置：节点与国内直连规则在同一份文件里。
    Shadowrocket {
        url: String,
        /// 二维码内容就是该配置 URL 本身。
        qr_data_url: String,
    },
}

/// 手写 Debug：默认 derive 会把含令牌的 `url` 打进日志。
impl fmt::Debug for MobileExportFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (format, has_qr) = match self {
            Self::SingBox { qr_data_url, .. } => ("singbox", !qr_data_url.is_empty()),
            Self::Clash { qr_data_url, .. } => ("clash", !qr_data_url.is_empty()),
            Self::Ss { qr_data_url, .. } => ("ss", !qr_data_url.is_empty()),
            Self::Shadowrocket { qr_data_url, .. } => {
                ("shadowrocket", !qr_data_url.is_empty())
            }
        };
        f.debug_struct("MobileExportFormat")
            .field("format", &format)
            .field("url", &"<redacted>")
            .field("has_qr", &has_qr)
            .finish()
    }
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MobileExportData {
    Ok {
        formats: Vec<MobileExportFormat>,
        node_count: u32,
        created_at: i64,
        /// 站点 origin（不带尾斜杠），来自控制面环境的 `PUBLIC_SITE_URL`；
        /// 与 profile URL 所在的 API 主机无关。
        site_url: String,
    },
    LoginRequired,
    NoReadyServer,
}

impl fmt::Debug for MobileExportData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ok {
                formats,
                node_count,
                created_at,
                site_url,
            } => f
                .debug_struct("Ok")
                .field("formats", formats)
                .field("node_count", node_count)
                .field("created_at", created_at)
                .field("site_url", site_url)
                .finish(),
            Self::LoginRequired => f.write_str("LoginRequired"),
            Self::NoReadyServer => f.write_str("NoReadyServer"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MobileClientQr {
    pub platform: MobilePlatform,
    pub url: String,
    /// 手机平台是 `data:image/svg+xml;base64,…`；电脑平台不生成二维码，恒为 `null`。
    pub qr_data_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MobileClientsQr {
    pub platforms: Vec<MobileClientQr>,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    token: String,
    created_at: i64,
}

/// 导出配置文件时取回的 profile 文档（仅命令层使用，不向外序列化）。
pub enum MobileProfileDocument {
    Ok { json: String, node_count: u32 },
    LoginRequired,
    NoReadyServer,
}

pub async fn get() -> Result<MobileExportData, CpError> {
    export(false).await
}

/// 取账户 profile 的原始 JSON：与 `/v1/mobile/profile` 返回的内容完全一致。
///
/// 令牌只在内存里经过一次；不记 URL、不记令牌、不落本地库。
pub async fn profile_document() -> Result<MobileProfileDocument, CpError> {
    let logged_in = super::auth::account_state().logged_in;
    let node_count = ready_server_count();
    if !logged_in {
        return Ok(MobileProfileDocument::LoginRequired);
    }
    if node_count == 0 {
        return Ok(MobileProfileDocument::NoReadyServer);
    }

    let origin = ProfileOrigin::parse(&env::current().base_url)?;
    let token = match fetch_token(false).await {
        Ok(token) => token,
        Err(error) if is_login_required(&error) => {
            return Ok(MobileProfileDocument::LoginRequired)
        }
        Err(error) => return Err(error),
    };

    let endpoint = origin.endpoint(PROFILE_PATH)?;
    let http = super::client::http_client(PROFILE_TIMEOUT)?;
    let response = http
        .get(endpoint)
        .basic_auth(PROFILE_USERNAME, Some(&token.token))
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|error| {
            super::client::warn_transport("mobile", "GET", PROFILE_PATH, &error);
            CpError::network(error.is_timeout())
        })?;

    if let Some(length) = response.content_length() {
        if length as usize > MAX_RESPONSE_BYTES {
            return Err(CpError::invalid_response("控制面响应过大"));
        }
    }
    let status = response.status().as_u16();
    let bytes = response.bytes().await.map_err(|error| {
        super::client::warn_transport("mobile", "GET", PROFILE_PATH, &error);
        CpError::network(error.is_timeout())
    })?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(CpError::invalid_response("控制面响应过大"));
    }
    let body = String::from_utf8(bytes.to_vec())
        .map_err(|_| CpError::invalid_response("控制面响应不是 UTF-8"))?;
    log::debug!("手机端导出：配置文件响应 status={status}");
    if !(200..=299).contains(&status) {
        return Err(error_from_body(status, &body));
    }
    let parsed: Value = serde_json::from_str(&body)
        .map_err(|_| CpError::invalid_response("导出配置不是合法的 JSON"))?;
    if !parsed.is_object() || !parsed.get("outbounds").is_some_and(Value::is_array) {
        return Err(CpError::invalid_response("导出配置不是合法的 sing-box 配置"));
    }
    Ok(MobileProfileDocument::Ok { json: body, node_count })
}

pub async fn rotate() -> Result<MobileExportData, CpError> {
    export(true).await
}

/// 下载页二维码（仅 UI）：不登录、不调控制面、不涉及令牌。
///
/// 未知 id 直接报错，不静默回退到 sing-box——回退会把错误的客户端码展示给用户。
pub fn clients_qr(client: &str) -> Result<MobileClientsQr, CpError> {
    let entries: Vec<&(&str, MobilePlatform, &str)> = CLIENT_PLATFORM_URLS
        .iter()
        .filter(|(id, _, _)| *id == client)
        .collect();
    if entries.is_empty() {
        return Err(CpError::new(
            "INVALID_ARGUMENT",
            "client 只能是 clashmi、clashverge、flclash、hiddify、singbox、shadowrocket 或 cmfa",
            false,
            json!({ "reason": "unknown_client" }),
        ));
    }
    let platforms = entries
        .into_iter()
        .map(|(_, platform, url)| {
            let qr_data_url = match platform {
                MobilePlatform::Ios | MobilePlatform::Android => Some(qr_data_url(url)?),
                MobilePlatform::Windows | MobilePlatform::MacOs | MobilePlatform::Linux => None,
            };
            Ok(MobileClientQr {
                platform: *platform,
                url: (*url).to_string(),
                qr_data_url,
            })
        })
        .collect::<Result<Vec<_>, CpError>>()?;
    Ok(MobileClientsQr { platforms })
}

async fn export(rotate: bool) -> Result<MobileExportData, CpError> {
    let logged_in = super::auth::account_state().logged_in;
    let node_count = ready_server_count();
    if let Some(state) = gate(logged_in, node_count) {
        return Ok(state);
    }

    // 先校验 origin 再建令牌：地址不安全时不应该在控制面留下一条用不了的令牌。
    let origin = ProfileOrigin::parse(&env::current().base_url)?;
    let token = match fetch_token(rotate).await {
        Ok(token) => token,
        Err(error) if is_login_required(&error) => return Ok(MobileExportData::LoginRequired),
        Err(error) => return Err(error),
    };
    let formats = build_formats(&origin, &token.token)?;
    log::debug!("手机端导出：rotate={rotate} node_count={node_count}");
    Ok(MobileExportData::Ok {
        formats,
        node_count,
        created_at: token.created_at,
        site_url: env::site_url_for(env::current().env).to_string(),
    })
}

/// 三种格式共用一条令牌；URL 全部由 Host 拼，控制面只回令牌（§3.7.7 / §4.1）。
fn build_formats(origin: &ProfileOrigin, token: &str) -> Result<Vec<MobileExportFormat>, CpError> {
    let singbox_url = origin.profile_url(PROFILE_PATH, token)?;
    let clash_url = origin.profile_url(PROFILE_CLASH_PATH, token)?;
    let ss_url = origin.profile_url(PROFILE_SS_PATH, token)?;
    let shadowrocket_url = origin.profile_url(PROFILE_SHADOWROCKET_PATH, token)?;
    Ok(vec![
        MobileExportFormat::SingBox {
            qr_data_url: qr_data_url(&scheme_url(&singbox_url))?,
            url: singbox_url,
        },
        MobileExportFormat::Clash {
            qr_data_url: qr_data_url(&clash_url)?,
            url: clash_url,
        },
        MobileExportFormat::Ss {
            qr_data_url: qr_data_url(&ss_url)?,
            url: ss_url,
        },
        MobileExportFormat::Shadowrocket {
            qr_data_url: qr_data_url(&shadowrocket_url)?,
            url: shadowrocket_url,
        },
    ])
}

/// 门禁是预期状态，不是错误（契约 §7.21）。
fn gate(logged_in: bool, node_count: u32) -> Option<MobileExportData> {
    if !logged_in {
        return Some(MobileExportData::LoginRequired);
    }
    if node_count == 0 {
        return Some(MobileExportData::NoReadyServer);
    }
    None
}

/// 本地镜像里「节点已就绪」的自建服务器台数：`active` / `healthy` 且已关联本地节点。
///
/// 判定与左栏行的出现条件一致（§4.4）；只读本地库，不联网。
fn ready_server_count() -> u32 {
    let Some(store) = crate::store::global() else {
        return 0;
    };
    let conn = store.conn();
    conn.query_row(
        "SELECT COUNT(*) FROM my_servers
          WHERE state IN ('active', 'healthy') AND node_id IS NOT NULL",
        [],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count.clamp(0, i64::from(u32::MAX)) as u32)
    .unwrap_or(0)
}

async fn fetch_token(rotate: bool) -> Result<TokenResponse, CpError> {
    let path = if rotate {
        TOKEN_ROTATE_PATH
    } else {
        TOKEN_PATH
    };
    let raw = post_token(path).await?;
    let token = raw
        .get("token")
        .and_then(Value::as_str)
        .ok_or_else(|| CpError::invalid_response("导出令牌响应缺少 token"))?;
    if !valid_token(token) {
        return Err(token_corrupt());
    }
    let created_at = raw
        .get("created_at")
        .and_then(Value::as_i64)
        .ok_or_else(|| CpError::invalid_response("导出令牌响应缺少 created_at"))?;
    Ok(TokenResponse {
        token: token.to_string(),
        created_at,
    })
}

/// 两个令牌端点的 POST：Bearer + 401 单次刷新，与 `client::ControlPlane` 同口径。
///
/// 不复用 `ControlPlane::post`：共享错误映射会把 `INTERNAL` 的 reason 固定写成
/// `internal`，而这里必须保留控制面的原始 reason（`mobile_token_corrupt` 与
/// 可重试的配置缺失要分开）。路径与状态可记日志，令牌不进日志。
async fn post_token(path: &str) -> Result<Value, CpError> {
    let base_url = env::current().base_url;
    let http = super::client::http_client(TOKEN_TIMEOUT)?;
    let access = super::auth::ensure_access(&base_url, &http, None).await?;
    let (status, body) = send_token(&http, &base_url, path, &access).await?;
    let (status, body) = if status == 401 {
        log::debug!(
            "手机端导出：令牌端点收到 401，刷新后重试一次 path={}",
            super::client::log_path(path)
        );
        let refreshed = super::auth::ensure_access(&base_url, &http, Some(&access)).await?;
        send_token(&http, &base_url, path, &refreshed).await?
    } else {
        (status, body)
    };
    decode_token(path, status, &body)
}

async fn send_token(
    http: &reqwest::Client,
    base_url: &str,
    path: &str,
    access: &str,
) -> Result<(u16, String), CpError> {
    let response = http
        .post(format!("{}{}", base_url.trim_end_matches('/'), path))
        .bearer_auth(access)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|error| {
            super::client::warn_transport("mobile", "POST", path, &error);
            CpError::network(error.is_timeout())
        })?;
    if let Some(length) = response.content_length() {
        if length as usize > MAX_RESPONSE_BYTES {
            return Err(CpError::invalid_response("控制面响应过大"));
        }
    }
    let status = response.status().as_u16();
    let bytes = response.bytes().await.map_err(|error| {
        super::client::warn_transport("mobile", "POST", path, &error);
        CpError::network(error.is_timeout())
    })?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(CpError::invalid_response("控制面响应过大"));
    }
    let text = String::from_utf8(bytes.to_vec())
        .map_err(|_| CpError::invalid_response("控制面响应不是 UTF-8"))?;
    log::debug!(
        "手机端导出：令牌端点响应 path={} status={status}",
        super::client::log_path(path)
    );
    Ok((status, text))
}

fn decode_token(path: &str, status: u16, body: &str) -> Result<Value, CpError> {
    if !(200..=299).contains(&status) {
        let error = error_from_body(status, body);
        log::warn!(
            "控制面请求失败 op=mobile method=POST path={} kind=status status={status} reason={} retryable={}",
            super::client::log_path(path),
            error.reason().unwrap_or("-"),
            error.retryable
        );
        return Err(error);
    }
    if body.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(body).map_err(|_| CpError::invalid_response("控制面响应格式不正确"))
}

/// `error::from_response` 会把 `INTERNAL` 的 reason 固定成 `internal`；
/// 令牌端点要区分「密文解不开」与可重试的配置缺失，这里把响应体里的
/// `details.reason` 原样放回。其它码由共享映射保留 reason，不需要再动。
fn error_from_body(status: u16, body: &str) -> CpError {
    let error = super::error::from_response(status, body);
    if error.code != "INTERNAL" {
        return error;
    }
    let reason = serde_json::from_str::<Value>(body).ok().and_then(|value| {
        value
            .get("details")
            .and_then(|details| details.get("reason"))
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    match reason {
        Some(reason) => error.with_reason(&reason),
        None => error,
    }
}

/// 控制面对匿名账户回 `PRECONDITION_FAILED / login_required`（§1.3）。
fn is_login_required(error: &CpError) -> bool {
    error.code == "PRECONDITION_FAILED" && error.reason() == Some("login_required")
}

/// 固定形态：`mp_` + 43 个 base64url 字符。形态不对就不拼进 URL。
fn valid_token(token: &str) -> bool {
    token.len() == TOKEN_LEN
        && token.starts_with("mp_")
        && token[3..]
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

struct ProfileOrigin {
    base: Url,
}

impl ProfileOrigin {
    /// 语法检查：必须 `https://`，host 不得是 `workers.dev` 或其子域（含尾点写法）（§4.1 / §7.4）。
    fn parse(base_url: &str) -> Result<Self, CpError> {
        let base = Url::parse(base_url.trim()).map_err(|_| insecure_origin())?;
        if base.scheme() != "https" {
            return Err(insecure_origin());
        }
        let host = match base.host_str() {
            Some(host) => host.trim_end_matches('.').to_ascii_lowercase(),
            None => return Err(insecure_origin()),
        };
        if host == "workers.dev" || host.ends_with(".workers.dev") {
            return Err(insecure_origin());
        }
        Ok(Self { base })
    }

    /// `https://veyl:<token>@<base 去掉末尾斜杠><profile_path>`。
    fn profile_url(&self, profile_path: &str, token: &str) -> Result<String, CpError> {
        let mut url = self.base.clone();
        let path = format!("{}{}", url.path().trim_end_matches('/'), profile_path);
        url.set_path(&path);
        url.set_query(None);
        url.set_fragment(None);
        url.set_username(PROFILE_USERNAME)
            .map_err(|_| insecure_origin())?;
        url.set_password(Some(token))
            .map_err(|_| insecure_origin())?;
        Ok(url.to_string())
    }

    /// 不带凭据的请求地址：凭据走 Authorization 头，不放进 URL。
    fn endpoint(&self, profile_path: &str) -> Result<String, CpError> {
        let mut url = self.base.clone();
        let path = format!("{}{}", url.path().trim_end_matches('/'), profile_path);
        url.set_path(&path);
        url.set_query(None);
        url.set_fragment(None);
        url.set_username("").map_err(|_| insecure_origin())?;
        url.set_password(None).map_err(|_| insecure_origin())?;
        Ok(url.to_string())
    }
}

/// 扫码内容：`sing-box://import-remote-profile?url=<整体 encode>#Veyl`（§4.2）。
///
/// 用 `form_urlencoded` 的序列化器，不手写转义：`@`、`:`、`&` 漏一个都会让
/// 客户端拿到截断的 URL。
fn scheme_url(profile_url: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("url", profile_url)
        .finish();
    format!("{SCHEME_PREFIX}?{query}#{PROFILE_LABEL}")
}

fn qr_data_url(payload: &str) -> Result<String, CpError> {
    let code = qrcode::QrCode::with_error_correction_level(payload.as_bytes(), qrcode::EcLevel::M)
        .map_err(|_| qr_failed())?;
    let svg = code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(QR_PIXELS, QR_PIXELS)
        .build();
    Ok(format!(
        "data:image/svg+xml;base64,{}",
        BASE64.encode(svg.as_bytes())
    ))
}

fn insecure_origin() -> CpError {
    CpError::new(
        "PRECONDITION_FAILED",
        "导出链接的服务器地址不安全",
        false,
        json!({ "reason": "insecure_profile_origin" }),
    )
}

fn qr_failed() -> CpError {
    CpError::new(
        "INTERNAL",
        "二维码暂时生成不了",
        false,
        json!({ "reason": "qr_encode_failed" }),
    )
}

fn token_corrupt() -> CpError {
    CpError::new(
        "INTERNAL",
        "导出令牌不可用，请重新生成",
        false,
        json!({ "reason": "mobile_token_corrupt" }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "mp_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    #[test]
    fn token_length_matches_the_contract() {
        assert_eq!(TOKEN.len(), TOKEN_LEN);
    }

    #[test]
    fn origin_accepts_https_without_workers_dev() {
        for base in [
            "https://veyl.dessage.org",
            "https://veyl.dessage.org/",
            "https://veyl-dev.dessage.org",
            "https://example.test/api",
        ] {
            assert!(ProfileOrigin::parse(base).is_ok(), "{base}");
        }
    }

    #[test]
    fn origin_rejects_http_and_workers_dev() {
        for base in [
            "http://veyl.dessage.org",
            "https://veyl.workers.dev",
            "https://veyl.workers.dev.",
            "https://veyl.workers.dev..",
            "https://veyl-control-plane.foo.workers.dev",
            "https://workers.dev",
            "https://workers.dev/",
            "https://WORKERS.DEV/",
            "https://x.Workers.Dev./",
            "http://example.test/",
            "",
            "not a url",
        ] {
            let error = ProfileOrigin::parse(base).err().expect(base);
            assert_eq!(error.code, "PRECONDITION_FAILED", "{base}");
            assert_eq!(error.reason(), Some("insecure_profile_origin"), "{base}");
        }
    }

    #[test]
    fn profile_url_puts_the_token_in_userinfo() {
        let origin = ProfileOrigin::parse("https://veyl.dessage.org/").unwrap();
        let url = origin.profile_url(PROFILE_PATH, TOKEN).unwrap();
        assert_eq!(
            url,
            format!("https://veyl:{TOKEN}@veyl.dessage.org/v1/mobile/profile")
        );

        let parsed = Url::parse(&url).unwrap();
        assert_eq!(parsed.username(), "veyl");
        assert_eq!(parsed.password(), Some(TOKEN));
        assert_eq!(parsed.path(), "/v1/mobile/profile");
        assert_eq!(parsed.query(), None);
    }

    #[test]
    fn profile_url_keeps_a_base_path_and_drops_a_trailing_slash() {
        let origin = ProfileOrigin::parse("https://example.test/api/").unwrap();
        for (path, expected) in [
            ("/v1/mobile/profile", "/api/v1/mobile/profile"),
            ("/v1/mobile/profile/clash", "/api/v1/mobile/profile/clash"),
            ("/v1/mobile/profile/ss", "/api/v1/mobile/profile/ss"),
        ] {
            let parsed = Url::parse(&origin.profile_url(path, TOKEN).unwrap()).unwrap();
            assert_eq!(parsed.path(), expected);
            assert_eq!(parsed.username(), "veyl");
            assert_eq!(parsed.password(), Some(TOKEN));
        }
    }

    #[test]
    fn endpoint_has_no_userinfo_and_keeps_the_base_path() {
        let origin = ProfileOrigin::parse("https://example.test/api/").unwrap();
        let url = origin.endpoint(PROFILE_PATH).unwrap();
        assert_eq!(url, "https://example.test/api/v1/mobile/profile");
        let parsed = Url::parse(&url).unwrap();
        assert_eq!(parsed.username(), "");
        assert_eq!(parsed.password(), None);
    }

    #[test]
    fn scheme_url_percent_encodes_the_whole_profile_url() {
        let profile = "https://veyl:mp_x@host.test/v1/mobile/profile?a=1&b=2#frag";
        let scheme = scheme_url(profile);
        assert!(
            scheme.starts_with("sing-box://import-remote-profile?url="),
            "{scheme}"
        );
        assert!(scheme.ends_with("#Veyl"), "{scheme}");
        // 整个 URL 作为一个 query 值：`:` `@` `&` `#` 都不能漏。
        for needle in ["%3A", "%2F", "%40", "%26", "%3D", "%23"] {
            assert!(scheme.contains(needle), "{needle} 未编码：{scheme}");
        }
        let query = scheme.split_once('?').unwrap().1.split('#').next().unwrap();
        let decoded: Vec<_> = url::form_urlencoded::parse(query.as_bytes()).collect();
        assert_eq!(decoded[0].0, "url");
        assert_eq!(decoded[0].1, profile);
    }

    #[test]
    fn gate_returns_the_three_contract_states() {
        assert_eq!(gate(false, 3), Some(MobileExportData::LoginRequired));
        assert_eq!(gate(true, 0), Some(MobileExportData::NoReadyServer));
        assert_eq!(gate(true, 2), None);
    }

    #[test]
    fn token_shape_is_pinned() {
        assert!(valid_token(TOKEN));
        for bad in [
            "",
            "mp_",
            "mp_short",
            "cp_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "mp_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA!",
            "mp_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ] {
            assert!(!valid_token(bad), "{bad:?}");
        }
    }

    #[test]
    fn internal_errors_keep_the_control_plane_reason() {
        let corrupt = error_from_body(
            500,
            r#"{"code":"INTERNAL","message":"令牌读取失败，请重新生成","retryable":false,"details":{"reason":"mobile_token_corrupt"}}"#,
        );
        assert_eq!(corrupt.code, "INTERNAL");
        assert_eq!(corrupt.reason(), Some("mobile_token_corrupt"));
        assert!(!corrupt.retryable);

        // 可重试的配置缺失不能被误报成「令牌损坏」。
        for reason in [
            "mobile_token_missing",
            "credential_key_missing",
            "mobile_key_missing",
        ] {
            let body = format!(
                r#"{{"code":"INTERNAL","message":"暂时不可用","retryable":true,"details":{{"reason":"{reason}"}}}}"#
            );
            let error = error_from_body(503, &body);
            assert_eq!(error.reason(), Some(reason), "{reason}");
            assert!(error.retryable, "{reason}");
        }

        // 响应体没有 reason 时保持共享映射的兜底。
        let bare = error_from_body(
            500,
            r#"{"code":"INTERNAL","message":"内部错误","retryable":false,"details":{}}"#,
        );
        assert_eq!(bare.reason(), Some("internal"));
    }

    #[test]
    fn non_internal_errors_pass_through_the_shared_mapping() {
        let limited = error_from_body(
            429,
            r#"{"code":"RATE_LIMITED","message":"稍后再试","retryable":true,"details":{"reason":"mobile_token_rate_limited"}}"#,
        );
        assert_eq!(limited.code, "RATE_LIMITED");
        assert_eq!(limited.reason(), Some("mobile_token_rate_limited"));
        assert!(limited.retryable);
    }

    #[test]
    fn login_required_from_the_control_plane_is_recognized() {
        assert!(is_login_required(&CpError::new(
            "PRECONDITION_FAILED",
            "需要登录",
            false,
            json!({ "reason": "login_required" }),
        )));
        assert!(!is_login_required(&CpError::new(
            "PRECONDITION_FAILED",
            "需要登录",
            false,
            json!({ "reason": "auth_required" }),
        )));
    }

    #[test]
    fn qr_is_an_svg_data_url() {
        let origin = ProfileOrigin::parse("https://veyl.dessage.org").unwrap();
        let url = origin.profile_url(PROFILE_PATH, TOKEN).unwrap();
        let data_url = qr_data_url(&scheme_url(&url)).unwrap();
        let encoded = data_url
            .strip_prefix("data:image/svg+xml;base64,")
            .expect("prefix");
        let svg = String::from_utf8(BASE64.decode(encoded).unwrap()).unwrap();
        assert!(svg.contains("<svg"), "{}", &svg[..svg.len().min(80)]);
        assert!(svg.contains("viewBox"), "静区与尺寸由 SVG 自身表达");
        assert!(!svg.contains(TOKEN), "二维码内容不能出现在 SVG 文本里");
    }

    #[test]
    fn clients_qr_gives_one_entry_per_platform() {
        const CLASHMI: &str = "https://github.com/KaringX/clashmi/releases/latest";
        const CLASH_VERGE: &str =
            "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest";
        const FLCLASH: &str = "https://github.com/concord-net/FlClash/releases/latest";
        // 客户端 → 期望的平台顺序与地址。顺序就是界面顺序。
        for (id, expected) in [
            (
                "clashmi",
                vec![
                    (MobilePlatform::Windows, CLASHMI),
                    (MobilePlatform::MacOs, CLASHMI),
                    (MobilePlatform::Linux, CLASHMI),
                    (
                        MobilePlatform::Ios,
                        "https://apps.apple.com/us/app/clash-mi/id6744321968",
                    ),
                    (MobilePlatform::Android, CLASHMI),
                ],
            ),
            (
                "clashverge",
                vec![
                    (MobilePlatform::Windows, CLASH_VERGE),
                    (MobilePlatform::MacOs, CLASH_VERGE),
                    (MobilePlatform::Linux, CLASH_VERGE),
                ],
            ),
            (
                "flclash",
                vec![
                    (MobilePlatform::Windows, FLCLASH),
                    (MobilePlatform::MacOs, FLCLASH),
                    (MobilePlatform::Linux, FLCLASH),
                    (MobilePlatform::Android, FLCLASH),
                ],
            ),
            (
                "hiddify",
                vec![
                    (
                        MobilePlatform::Windows,
                        "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Windows-Setup-x64.exe",
                    ),
                    (
                        MobilePlatform::MacOs,
                        "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-MacOS.dmg",
                    ),
                    (
                        MobilePlatform::Linux,
                        "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Linux-x64.AppImage",
                    ),
                    (
                        MobilePlatform::Ios,
                        "https://apps.apple.com/us/app/hiddify-proxy-vpn/id6596777532",
                    ),
                    (
                        MobilePlatform::Android,
                        "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Android-universal.apk",
                    ),
                ],
            ),
            (
                "singbox",
                vec![
                    (
                        MobilePlatform::Ios,
                        "https://apps.apple.com/app/sing-box-mt/id6785326793",
                    ),
                    (
                        MobilePlatform::Android,
                        "https://github.com/SagerNet/sing-box/releases/latest",
                    ),
                ],
            ),
            (
                "shadowrocket",
                vec![(
                    MobilePlatform::Ios,
                    "https://apps.apple.com/us/app/shadowrocket/id932747118",
                )],
            ),
            (
                "cmfa",
                vec![(
                    MobilePlatform::Android,
                    "https://github.com/MetaCubeX/ClashMetaForAndroid/releases/latest",
                )],
            ),
        ] {
            let data = clients_qr(id).unwrap();
            let actual: Vec<(MobilePlatform, &str)> = data
                .platforms
                .iter()
                .map(|entry| (entry.platform, entry.url.as_str()))
                .collect();
            assert_eq!(actual, expected, "{id}");

            for entry in &data.platforms {
                let key = format!("{id}/{:?}", entry.platform);
                let is_desktop = matches!(
                    entry.platform,
                    MobilePlatform::Windows | MobilePlatform::MacOs | MobilePlatform::Linux
                );
                if is_desktop {
                    assert_eq!(entry.qr_data_url, None, "{key} 电脑平台不生成二维码");
                    continue;
                }
                let qr = entry
                    .qr_data_url
                    .as_deref()
                    .unwrap_or_else(|| panic!("{key} 手机平台必须带二维码"));
                assert_eq!(
                    qr,
                    qr_data_url(&entry.url).unwrap(),
                    "{key} 的二维码内容必须是该地址"
                );
                let encoded = qr
                    .strip_prefix("data:image/svg+xml;base64,")
                    .expect("prefix");
                let svg = String::from_utf8(BASE64.decode(encoded).unwrap()).unwrap();
                assert!(svg.contains("<svg"), "{key} 解码后必须是 SVG");
                assert!(!qr.contains("mp_"), "{key} 不得含任何令牌");
            }
        }
    }

    #[test]
    fn unknown_client_is_rejected_instead_of_falling_back() {
        for id in ["", "clash", "sing-box", "SINGBOX", "stash", "Shadowrocket"] {
            let error = clients_qr(id).unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT", "{id:?}");
            assert_eq!(error.reason(), Some("unknown_client"), "{id:?}");
            for client in [
                "clashmi",
                "clashverge",
                "flclash",
                "hiddify",
                "singbox",
                "shadowrocket",
                "cmfa",
            ] {
                assert!(
                    error.message.contains(client),
                    "错误文案要列出 {client}：{}",
                    error.message
                );
            }
        }
    }

    #[test]
    fn clients_qr_serializes_as_the_contract_shape() {
        let value = serde_json::to_value(clients_qr("hiddify").unwrap()).unwrap();
        let object = value.as_object().unwrap();
        assert_eq!(object.len(), 1, "只有 platforms");
        let platforms = value["platforms"].as_array().unwrap();
        assert_eq!(platforms.len(), 5);
        let expected_platforms = ["windows", "macos", "linux", "ios", "android"];
        for (entry, platform) in platforms.iter().zip(expected_platforms) {
            assert_eq!(entry["platform"], platform);
            assert!(entry["url"].as_str().unwrap().starts_with("https://"));
            assert!(entry.as_object().unwrap().contains_key("qr_data_url"));
        }
        for entry in &platforms[..3] {
            assert!(
                entry["qr_data_url"].is_null(),
                "电脑平台的 qr_data_url 必须是 null：{entry}"
            );
        }
        for entry in &platforms[3..] {
            assert!(entry["qr_data_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/svg+xml;base64,"));
        }
    }

    fn built_formats() -> Vec<MobileExportFormat> {
        let origin = ProfileOrigin::parse("https://veyl.dessage.org").unwrap();
        build_formats(&origin, TOKEN).unwrap()
    }

    fn ok_data() -> MobileExportData {
        MobileExportData::Ok {
            formats: built_formats(),
            node_count: 2,
            created_at: 1_763_596_800_000,
            site_url: env::current().site_url,
        }
    }

    #[test]
    fn formats_use_their_own_paths_in_the_contract_order() {
        let formats = built_formats();
        assert_eq!(formats.len(), 4);
        let expected = [
            ("singbox", "/v1/mobile/profile"),
            ("clash", "/v1/mobile/profile/clash"),
            ("ss", "/v1/mobile/profile/ss"),
            ("shadowrocket", "/v1/mobile/profile/shadowrocket"),
        ];
        for (index, (format, path)) in expected.into_iter().enumerate() {
            let (actual, url) = match &formats[index] {
                MobileExportFormat::SingBox { url, .. } => ("singbox", url),
                MobileExportFormat::Clash { url, .. } => ("clash", url),
                MobileExportFormat::Ss { url, .. } => ("ss", url),
                MobileExportFormat::Shadowrocket { url, .. } => ("shadowrocket", url),
            };
            assert_eq!(actual, format);
            let parsed = Url::parse(url).unwrap();
            assert_eq!(parsed.host_str(), Some("veyl.dessage.org"), "{format}");
            assert_eq!(parsed.username(), "veyl", "{format}");
            assert_eq!(parsed.password(), Some(TOKEN), "{format}");
            assert_eq!(parsed.path(), path, "{format}");
        }
    }

    #[test]
    fn clash_and_ss_qr_encode_the_url_itself() {
        let formats = built_formats();
        match &formats[0] {
            MobileExportFormat::SingBox {
                url,
                qr_data_url: qr,
            } => {
                assert_eq!(qr, &qr_data_url(&scheme_url(url)).unwrap());
            }
            other => panic!("第一项必须是 singbox：{other:?}"),
        }
        match &formats[1] {
            MobileExportFormat::Clash {
                url,
                qr_data_url: qr,
            } => {
                assert_eq!(qr, &qr_data_url(url).unwrap(), "Clash 的码就是 URL 本身");
            }
            other => panic!("第二项必须是 clash：{other:?}"),
        }
        match &formats[2] {
            MobileExportFormat::Ss {
                url,
                qr_data_url: qr,
            } => {
                assert!(url.ends_with("/v1/mobile/profile/ss"));
                assert!(!qr.is_empty(), "ss 也要出二维码");
                assert_eq!(qr, &qr_data_url(url).unwrap(), "ss 的码就是订阅 URL 本身");
            }
            other => panic!("第三项必须是 ss：{other:?}"),
        }
        match &formats[3] {
            MobileExportFormat::Shadowrocket {
                url,
                qr_data_url: qr,
            } => {
                assert!(url.ends_with("/v1/mobile/profile/shadowrocket"));
                assert_eq!(qr, &qr_data_url(url).unwrap(), "Shadowrocket 的码就是配置 URL 本身");
            }
            other => panic!("第四项必须是 shadowrocket：{other:?}"),
        }
    }

    #[test]
    fn every_qr_svg_is_valid_and_free_of_the_token_text() {
        for format in built_formats() {
            let qr = match &format {
                MobileExportFormat::SingBox { qr_data_url, .. } => qr_data_url,
                MobileExportFormat::Clash { qr_data_url, .. } => qr_data_url,
                MobileExportFormat::Ss { qr_data_url, .. } => qr_data_url,
                MobileExportFormat::Shadowrocket { qr_data_url, .. } => qr_data_url,
            };
            let encoded = qr
                .strip_prefix("data:image/svg+xml;base64,")
                .expect("prefix");
            let svg = String::from_utf8(BASE64.decode(encoded).unwrap()).unwrap();
            assert!(svg.contains("<svg"), "{format:?}");
            assert!(!svg.contains(TOKEN), "{format:?}");
        }
    }

    #[test]
    fn the_token_only_appears_inside_the_four_urls() {
        let json = serde_json::to_string(&ok_data()).unwrap();
        assert_eq!(
            json.matches(TOKEN).count(),
            4,
            "序列化里只允许四个 url 各带一次令牌"
        );
        assert!(
            !format!("{:?}", ok_data()).contains(TOKEN),
            "Debug 输出不能打印令牌"
        );
        assert!(format!("{:?}", ok_data()).contains("<redacted>"));
    }

    /// 站点地址来自控制面环境，与 profile URL 所在的 API 主机无关。
    ///
    /// 这条测试钉住三件事：`site_url_for` 的 Prod/Dev 返回值分别对应生产 / dev 站点；
    /// `Resolved.site_url` 与它同源；序列化出的 `site_url` 不随 profile origin 变化。
    /// 它**不调用 `export()`**，因此不覆盖 export 里的取值调用行本身——要覆盖那一行
    /// 需要把 `Ok` 的组装抽成纯函数，本批不做。
    #[test]
    fn ok_site_url_is_independent_of_the_profile_host() {
        assert_eq!(
            env::site_url_for(env::ControlPlaneEnv::Prod),
            env::PROD_SITE_URL
        );
        assert_eq!(
            env::site_url_for(env::ControlPlaneEnv::Dev),
            env::DEV_SITE_URL
        );
        let site_url = env::site_url_for(env::current().env).to_string();
        let origin = ProfileOrigin::parse("https://api.example.test").unwrap();
        let data = MobileExportData::Ok {
            formats: build_formats(&origin, TOKEN).unwrap(),
            node_count: 1,
            created_at: 0,
            site_url: site_url.clone(),
        };
        let value = serde_json::to_value(&data).unwrap();
        assert_eq!(value["site_url"], site_url);
        assert_eq!(
            env::current().site_url,
            site_url,
            "Resolved 与 export 走同一个 site_url_for"
        );
        assert!(
            !value["site_url"]
                .as_str()
                .unwrap()
                .contains("example.test"),
            "站点地址不能跟着 profile 的 API 主机走"
        );
    }

    #[test]
    fn data_serializes_the_contract_shape() {
        let ok = serde_json::to_value(ok_data()).unwrap();
        assert_eq!(ok["state"], "ok");
        assert_eq!(ok["node_count"], 2);
        assert_eq!(ok["created_at"], 1_763_596_800_000_i64);
        assert_eq!(ok["site_url"], env::current().site_url);
        let formats = ok["formats"].as_array().unwrap();
        assert_eq!(formats.len(), 4);
        assert_eq!(formats[0]["format"], "singbox");
        assert_eq!(formats[1]["format"], "clash");
        assert_eq!(formats[2]["format"], "ss");
        assert_eq!(formats[3]["format"], "shadowrocket");
        assert!(formats[0]["qr_data_url"].is_string());
        assert!(formats[1]["qr_data_url"].is_string());
        assert!(formats[2]["qr_data_url"].is_string(), "ss 也要出二维码");
        assert!(
            formats[3]["qr_data_url"].is_string(),
            "shadowrocket 的码是配置 URL"
        );
        assert_eq!(
            serde_json::to_value(MobileExportData::LoginRequired).unwrap()["state"],
            "login_required"
        );
        assert_eq!(
            serde_json::to_value(MobileExportData::NoReadyServer).unwrap()["state"],
            "no_ready_server"
        );
    }
}
