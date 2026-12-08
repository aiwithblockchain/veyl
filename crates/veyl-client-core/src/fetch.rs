//! 订阅拉取。
//!
//! 规则见 `docs/design/client-apps/design.md`「订阅拉取」：
//! Basic 认证、连接 10s / 总 20s、512 KiB 上限、**不跟随重定向**
//! （跟随会把 `Authorization` 带到别的主机）、按状态码给出确定的同步状态。
//!
//! 传输层失败（超时、连不上、连接中断）在同一轮里最多尝试 [`ATTEMPTS`] 次：
//! 移动网络和受干扰的线路上单次成功率可能只有一半，一次失败就放弃会让
//! 「同步超时」变成常态。401/403/429/5xx 是服务端给出的确定答复，不重试。
//!
//! 解析优先走 DoH（[`crate::doh`]）：系统解析在部分网络里会一直卡到连接超时，
//! 请求根本发不出去。DoH 拿到地址后钉给 reqwest，失败再回落系统解析；
//! 整轮（含 DoH）受 [`ROUND_BUDGET`] 约束，重试复用同一个地址，不会重复查询。
//!
//! 返回的是 [`FetchOutcome`] 而不是 `Result`：401/403/429 是「同步状态」，
//! 不是错误——调用方要据此保留旧配置并停止自动更新。失败原因只保留状态码与
//! 固定短语，**不回显服务端响应体**（PC 评审 B6）。

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use crate::doh;
use crate::models::{FetchOutcome, MAX_BODY_BYTES, SyncError};
use crate::subscription_url::SubscriptionUrl;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
/// 一轮拉取的总时限（含 DoH 与重试）：界面上「导入/刷新」不能无限转圈。
const ROUND_BUDGET: Duration = Duration::from_secs(30);
/// 单轮拉取的总尝试次数（含首次）。
const ATTEMPTS: usize = 3;
/// 第 n 次重试前等待 `RETRY_BACKOFF * n`，给 DNS 缓存和瞬时抖动一点恢复时间。
const RETRY_BACKOFF: Duration = Duration::from_millis(500);

/// 建一个只给订阅拉取用的客户端：不跟随重定向、不读环境代理、固定超时。
///
/// 保持私有——[`fetch_profile`] 自己持有它，调用方无法换成会跟随重定向的 client。
/// `pinned` 是 DoH 解析结果：命中时把主机名钉到这些地址，绕开系统解析。
fn client(
    user_agent: &str,
    url: &SubscriptionUrl,
    pinned: Option<&[IpAddr]>,
) -> Result<reqwest::Client, SyncError> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .user_agent(user_agent);

    if let Some(addresses) = pinned.filter(|list| !list.is_empty()) {
        let port = url.port_or_known_default().unwrap_or(443);
        let targets: Vec<SocketAddr> = addresses
            .iter()
            .map(|address| SocketAddr::new(*address, port))
            .collect();
        builder = builder.resolve_to_addrs(url.hostname(), &targets);
    }

    builder.build().map_err(|_| SyncError::Client)
}

/// 拉取 profile。网络客户端由本模块创建，重定向策略不会被调用方覆盖。
///
/// `user_agent` 由各端注入（形如 `<app>/<version>`），原样发出，不在这里拼版本。
/// 传输层失败会重试，客户端复用同一条连接池；每次尝试仍受
/// [`CONNECT_TIMEOUT`] / [`TOTAL_TIMEOUT`] 约束，整轮受 [`ROUND_BUDGET`] 约束。
pub async fn fetch_profile(url: &SubscriptionUrl, user_agent: &str) -> FetchOutcome {
    fetch_profile_with(url, user_agent, doh::ENDPOINT).await
}

/// `doh_endpoint` 只为测试注入；正式路径走 [`fetch_profile`]。
async fn fetch_profile_with(
    url: &SubscriptionUrl,
    user_agent: &str,
    doh_endpoint: &str,
) -> FetchOutcome {
    // 预算从 DoH 之前开始算：解析也是这一轮的一部分，不能让它额外加时间。
    let deadline = tokio::time::Instant::now() + ROUND_BUDGET;
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    let pinned = doh::resolve_with(doh_endpoint, url.hostname(), remaining).await;
    let client = match client(user_agent, url, pinned.as_deref()) {
        Ok(client) => client,
        Err(error) => return FetchOutcome::Failed(error),
    };

    let mut attempt = 0;
    // 预算到点时的收尾要保住上一轮更具体的原因（连接被拒 vs 单纯超时）。
    let mut last: Option<FetchOutcome> = None;
    loop {
        attempt += 1;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return last.unwrap_or(FetchOutcome::Failed(SyncError::Timeout));
        }

        let outcome = fetch_once(&client, url, remaining.min(TOTAL_TIMEOUT)).await;
        if attempt >= ATTEMPTS || !retryable(&outcome) {
            return outcome;
        }

        let pause = RETRY_BACKOFF * attempt as u32;
        if deadline.saturating_duration_since(tokio::time::Instant::now()) <= pause {
            return outcome;
        }
        last = Some(outcome);
        tokio::time::sleep(pause).await;
    }
}

/// 请求根本没完成才值得重试；服务端已经表态（401/403/429/5xx、结构非法）时
/// 再打一次只会拖长失败反馈。
fn retryable(outcome: &FetchOutcome) -> bool {
    matches!(
        outcome,
        FetchOutcome::Failed(SyncError::Timeout | SyncError::Connect | SyncError::Network)
    )
}

async fn fetch_once(
    client: &reqwest::Client,
    url: &SubscriptionUrl,
    timeout: Duration,
) -> FetchOutcome {
    let response = match client
        .get(url.request_url())
        .basic_auth("veyl", Some(url.token()))
        .timeout(timeout)
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return FetchOutcome::Failed(classify_error(&error)),
    };

    let status = response.status().as_u16();
    match status {
        200 => {}
        401 => return FetchOutcome::Unauthorized,
        403 => return FetchOutcome::Forbidden,
        429 => {
            return FetchOutcome::RateLimited {
                retry_after: retry_after(&response),
            };
        }
        301 | 302 | 303 | 307 | 308 => {
            return FetchOutcome::Failed(SyncError::Redirect { status });
        }
        // 300/304 等不是「要求换地址」的重定向，按普通非预期状态处理。
        300..=399 => return FetchOutcome::Failed(SyncError::Http { status }),
        500..=599 => return FetchOutcome::Failed(SyncError::Server { status }),
        _ => return FetchOutcome::Failed(SyncError::Http { status }),
    }

    // Content-Length 先挡一道，避免为已知超限的响应分配缓冲。
    if let Some(length) = response.content_length() {
        if length > MAX_BODY_BYTES as u64 {
            return FetchOutcome::Failed(SyncError::TooLarge);
        }
    }

    match read_body_capped(response).await {
        Ok(body) => FetchOutcome::Ok(body),
        Err(error) => FetchOutcome::Failed(error),
    }
}

/// 返回服务端给的原始秒数，不做截断；调用方计算退避时要自行 clamp（例如上限 24h）。
fn retry_after(response: &reqwest::Response) -> Option<u64> {
    response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
}

/// 按实际收到的字节数截断，不信 `Content-Length`。
async fn read_body_capped(mut response: reqwest::Response) -> Result<String, SyncError> {
    let mut body: Vec<u8> = Vec::with_capacity(8 * 1024);
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
                    return Err(SyncError::TooLarge);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(error) => return Err(classify_error(&error)),
        }
    }
    String::from_utf8(body).map_err(|_| SyncError::NotText)
}

/// 网络错误的人话版本。**不带 URL**——`reqwest::Error` 的 Display 可能含完整地址。
fn classify_error(error: &reqwest::Error) -> SyncError {
    if error.is_timeout() {
        SyncError::Timeout
    } else if error.is_connect() {
        SyncError::Connect
    } else {
        SyncError::Network
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 测试固定 UA；各端实际值由 App 注入。
    const TEST_UA: &str = "veyl-test/0.0.0";

    fn token() -> String {
        format!("mp_{}", "a".repeat(43))
    }

    /// 一条连接内的一问一答；`handler(request) -> raw response bytes`。
    fn serve<F>(handler: F) -> std::net::SocketAddr
    where
        F: Fn(&str) -> Vec<u8> + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let request = read_request(&mut stream);
                let response = handler(&request);
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            }
        });
        addr
    }

    fn read_request(stream: &mut TcpStream) -> String {
        let mut buffer = Vec::new();
        let mut byte = [0u8; 1];
        while stream.read(&mut byte).is_ok() && byte[0] != 0 {
            buffer.push(byte[0]);
            if buffer.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&buffer).into_owned()
    }

    fn response(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status}\r\n");
        for (name, value) in headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str(&format!("Content-Length: {}\r\n", body.len()));
        out.push_str("Connection: close\r\n\r\n");
        let mut out = out.into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn url_for(addr: std::net::SocketAddr) -> SubscriptionUrl {
        let raw = format!(
            "http://veyl:{}@127.0.0.1:{}/v1/mobile/profile",
            token(),
            addr.port()
        );
        SubscriptionUrl::parse(&raw).unwrap()
    }

    async fn fetch(addr: std::net::SocketAddr) -> FetchOutcome {
        fetch_profile(&url_for(addr), TEST_UA).await
    }

    /// 传入的 UA 原样发出，不追加、不替换。
    #[tokio::test]
    async fn sends_the_given_user_agent_verbatim() {
        let seen = Arc::new(std::sync::Mutex::new(String::new()));
        let seen_clone = seen.clone();
        let addr = serve(move |request| {
            *seen_clone.lock().unwrap() = request.to_string();
            response("200 OK", &[], b"{}")
        });

        let user_agent = "veyl-app/1.0.2";
        match fetch_profile(&url_for(addr), user_agent).await {
            FetchOutcome::Ok(_) => {}
            other => panic!("期望 200，拿到 {other:?}"),
        }

        let request = seen.lock().unwrap().clone();
        assert!(
            request.contains(&format!("user-agent: {user_agent}")),
            "UA 不是原样发出：{request}"
        );
    }

    #[test]
    fn pins_the_contract_limits() {
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(10));
        assert_eq!(TOTAL_TIMEOUT, Duration::from_secs(20));
        assert_eq!(ROUND_BUDGET, Duration::from_secs(30));
        assert_eq!(ATTEMPTS, 3);
    }

    #[tokio::test]
    async fn sends_basic_auth_and_returns_the_body() {
        let expected = {
            use base64::Engine;
            use base64::engine::general_purpose::STANDARD;
            format!("Basic {}", STANDARD.encode(format!("veyl:{}", token())))
        };
        let seen = Arc::new(std::sync::Mutex::new(String::new()));
        let seen_clone = seen.clone();
        let addr = serve(move |request| {
            *seen_clone.lock().unwrap() = request.to_string();
            response(
                "200 OK",
                &[("Content-Type", "application/json")],
                b"{\"outbounds\":[]}",
            )
        });

        match fetch(addr).await {
            FetchOutcome::Ok(body) => assert_eq!(body, "{\"outbounds\":[]}"),
            other => panic!("期望 200，拿到 {other:?}"),
        }

        let request = seen.lock().unwrap().clone();
        let lowercase = format!("authorization: {expected}");
        let titlecase = format!("Authorization: {expected}");
        assert!(
            request.contains(&lowercase) || request.contains(&titlecase),
            "缺少 Basic 认证头：{request}"
        );
        // 请求行里不能出现令牌。
        let request_line = request.lines().next().unwrap_or_default();
        assert!(
            !request_line.contains(&token()),
            "令牌进了请求行：{request_line}"
        );
        assert!(
            !request_line.contains('@'),
            "请求行带了 userinfo：{request_line}"
        );
    }

    #[tokio::test]
    async fn maps_unauthorized() {
        let addr = serve(|_| response("401 Unauthorized", &[], b""));
        assert!(matches!(fetch(addr).await, FetchOutcome::Unauthorized));
    }

    #[tokio::test]
    async fn maps_forbidden() {
        let addr = serve(|_| response("403 Forbidden", &[], b""));
        assert!(matches!(fetch(addr).await, FetchOutcome::Forbidden));
    }

    #[tokio::test]
    async fn maps_rate_limit_with_retry_after() {
        let addr = serve(|_| response("429 Too Many Requests", &[("Retry-After", "2")], b""));
        match fetch(addr).await {
            FetchOutcome::RateLimited {
                retry_after: Some(seconds),
            } => assert_eq!(seconds, 2),
            other => panic!("期望 429，拿到 {other:?}"),
        }
    }

    /// 5xx 只报状态码；响应体（可能回显请求信息）不能进错误文案。
    #[tokio::test]
    async fn maps_server_errors_without_leaking_the_url_or_body() {
        let leak = format!("token={} host=127.0.0.1", token());
        let addr = serve(move |_| {
            response(
                "503 Service Unavailable",
                &[],
                format!("upstream down {leak}").as_bytes(),
            )
        });
        match fetch(addr).await {
            FetchOutcome::Failed(error) => {
                assert_eq!(error, SyncError::Server { status: 503 });
                let message = error.to_string();
                assert!(message.contains("503"), "{message}");
                assert!(!message.contains(&token()), "{message}");
                assert!(!message.contains("upstream down"), "{message}");
                assert!(!message.contains("127.0.0.1"), "{message}");
            }
            other => panic!("期望失败，拿到 {other:?}"),
        }
    }

    /// 301/302/303/307/308 不许跟随：跟随会把 Authorization 带到 Location 指向的主机。
    #[tokio::test]
    async fn does_not_follow_redirects() {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        let target_addr = target.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        std::thread::spawn(move || {
            for stream in target.incoming() {
                if stream.is_ok() {
                    hits_clone.fetch_add(1, Ordering::SeqCst);
                }
            }
        });

        let location = format!("http://127.0.0.1:{}/leak", target_addr.port());
        for (status, code) in [
            ("301 Moved Permanently", 301),
            ("302 Found", 302),
            ("303 See Other", 303),
            ("307 Temporary Redirect", 307),
            ("308 Permanent Redirect", 308),
        ] {
            let location = location.clone();
            let addr = serve(move |_| response(status, &[("Location", location.as_str())], b""));
            match fetch(addr).await {
                FetchOutcome::Failed(SyncError::Redirect { status }) => assert_eq!(status, code),
                other => panic!("{status}：期望拒绝，拿到 {other:?}"),
            }
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0, "居然跟随了重定向");
    }

    /// 300/304 不是要求换地址的重定向，按普通非预期状态处理。
    #[tokio::test]
    async fn maps_non_redirect_3xx_to_http_failure() {
        let addr = serve(|_| response("304 Not Modified", &[], b""));
        match fetch(addr).await {
            FetchOutcome::Failed(SyncError::Http { status: 304 }) => {}
            other => panic!("期望 HTTP 失败，拿到 {other:?}"),
        }
    }

    #[tokio::test]
    async fn accepts_exactly_the_limit() {
        let body = vec![b'a'; MAX_BODY_BYTES];
        let addr = serve(move |_| response("200 OK", &[], &body));
        match fetch(addr).await {
            FetchOutcome::Ok(returned) => assert_eq!(returned.len(), MAX_BODY_BYTES),
            other => panic!("期望通过，拿到 {other:?}"),
        }
    }

    /// 声明超限时直接拒绝，不读正文。
    #[tokio::test]
    async fn rejects_a_declared_oversized_body() {
        let addr = serve(|_| {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                MAX_BODY_BYTES + 1
            )
            .into_bytes()
        });
        match fetch(addr).await {
            FetchOutcome::Failed(SyncError::TooLarge) => {}
            other => panic!("期望拒绝，拿到 {other:?}"),
        }
    }

    /// 上限要看实际收了多少字节，而不是信 Content-Length。
    #[tokio::test]
    async fn rejects_an_endless_body() {
        let addr = serve(|_| {
            let mut out =
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                    .to_vec();
            let chunk = [b'a'; 8192];
            let header = format!("{:x}\r\n", chunk.len());
            for _ in 0..80 {
                out.extend_from_slice(header.as_bytes());
                out.extend_from_slice(&chunk);
                out.extend_from_slice(b"\r\n");
            }
            out.extend_from_slice(b"0\r\n\r\n");
            out
        });
        match fetch(addr).await {
            FetchOutcome::Failed(SyncError::TooLarge) => {}
            other => panic!("期望拒绝，拿到 {other:?}"),
        }
    }

    #[tokio::test]
    async fn rejects_a_non_utf8_body() {
        let addr = serve(|_| response("200 OK", &[], &[0xff, 0xfe]));
        match fetch(addr).await {
            FetchOutcome::Failed(SyncError::NotText) => {}
            other => panic!("期望拒绝，拿到 {other:?}"),
        }
    }

    #[tokio::test]
    async fn maps_connection_failures() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        match fetch(addr).await {
            FetchOutcome::Failed(SyncError::Connect) => {}
            other => panic!("期望连接失败，拿到 {other:?}"),
        }
    }

    /// 第一次连接被服务端直接断掉、第二次成功：传输层失败会重试。
    #[tokio::test]
    async fn retries_a_dropped_connection() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let attempt = hits_clone.fetch_add(1, Ordering::SeqCst);
                let _ = read_request(&mut stream);
                if attempt == 0 {
                    // 读完请求就断开：reqwest 看到的是「连接中断」。
                    continue;
                }
                let _ = stream.write_all(&response("200 OK", &[], b"{\"ok\":true}"));
                let _ = stream.flush();
            }
        });

        match fetch(addr).await {
            FetchOutcome::Ok(body) => assert_eq!(body, "{\"ok\":true}"),
            other => panic!("期望第二次成功，拿到 {other:?}"),
        }
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    /// 一直断：最多试 `ATTEMPTS` 次就放弃，不无限重试。
    #[tokio::test]
    async fn gives_up_after_the_attempt_limit() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                hits_clone.fetch_add(1, Ordering::SeqCst);
                let _ = read_request(&mut stream);
            }
        });

        match fetch(addr).await {
            FetchOutcome::Failed(SyncError::Network | SyncError::Connect) => {}
            other => panic!("期望传输层失败，拿到 {other:?}"),
        }
        assert_eq!(hits.load(Ordering::SeqCst), ATTEMPTS);
    }

    /// 401 是服务端的确定答复，不该重试。
    #[tokio::test]
    async fn does_not_retry_server_decisions() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let addr = serve(move |_| {
            hits_clone.fetch_add(1, Ordering::SeqCst);
            response("401 Unauthorized", &[], b"")
        });

        assert!(matches!(fetch(addr).await, FetchOutcome::Unauthorized));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    /// DoH 解析出的地址要真的用上：主机名是 `.invalid`（系统解析必然失败），
    /// 只有钉住才可能连到本地监听。连接一到就断开，TLS 必然失败，这里只数连接。
    #[tokio::test]
    async fn pins_the_doh_answer() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if let Ok(stream) = stream {
                    hits_clone.fetch_add(1, Ordering::SeqCst);
                    drop(stream);
                }
            }
        });
        let doh_server = serve(|_| {
            response(
                "200 OK",
                &[("Content-Type", "application/json")],
                b"{\"Status\":0,\"Answer\":[{\"type\":1,\"data\":\"127.0.0.1\"}]}",
            )
        });

        let raw = format!(
            "https://veyl:{}@veyl-test.invalid:{}/v1/mobile/profile",
            token(),
            addr.port()
        );
        let url = SubscriptionUrl::parse(&raw).unwrap();
        let endpoint = format!("http://127.0.0.1:{}/resolve", doh_server.port());

        let outcome = fetch_profile_with(&url, TEST_UA, &endpoint).await;
        assert!(
            matches!(outcome, FetchOutcome::Failed(_)),
            "明文端口上的 TLS 应当失败：{outcome:?}"
        );
        assert!(
            hits.load(Ordering::SeqCst) >= 1,
            "DoH 钉住的地址没有被使用"
        );
    }

    /// DoH 不可用（端点连不上）时回落系统解析，请求照常完成。
    #[tokio::test]
    async fn falls_back_to_system_resolution_when_doh_fails() {
        let profile = serve(|_| response("200 OK", &[], b"{\"ok\":true}"));
        let dead = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            drop(listener);
            addr
        };

        let raw = format!(
            "http://veyl:{}@localhost:{}/v1/mobile/profile",
            token(),
            profile.port()
        );
        let url = SubscriptionUrl::parse(&raw).unwrap();
        let endpoint = format!("http://127.0.0.1:{}/resolve", dead.port());

        match fetch_profile_with(&url, TEST_UA, &endpoint).await {
            FetchOutcome::Ok(body) => assert_eq!(body, "{\"ok\":true}"),
            other => panic!("期望回落系统解析后成功，拿到 {other:?}"),
        }
    }
}
