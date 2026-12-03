//! 订阅拉取。
//!
//! 规则见 `client/docs/client-apps-technical.md` §6.2 与 `client/docs/ios-technical.md` §9：
//! Basic 认证、连接 10s / 总 20s、512 KiB 上限、**不跟随重定向**
//! （跟随会把 `Authorization` 带到别的主机）、按状态码给出确定的同步状态。
//!
//! 返回的是 [`FetchOutcome`] 而不是 `Result`：401/403/429 是「同步状态」，
//! 不是错误——调用方要据此保留旧配置并停止自动更新。失败原因只保留状态码与
//! 固定短语，**不回显服务端响应体**（PC 评审 B6）。

use std::time::Duration;

use crate::models::{FetchOutcome, MAX_BODY_BYTES, SyncError};
use crate::subscription_url::SubscriptionUrl;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(20);

/// 建一个只给订阅拉取用的客户端：不跟随重定向、不读环境代理、固定超时。
///
/// 保持私有——[`fetch_profile`] 自己持有它，调用方无法换成会跟随重定向的 client。
fn client(user_agent: &str) -> Result<reqwest::Client, SyncError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .user_agent(user_agent)
        .build()
        .map_err(|_| SyncError::Client)
}

/// 拉取 profile。网络客户端由本模块创建，重定向策略不会被调用方覆盖。
///
/// `user_agent` 由各端注入（例如 `veyl-ios/1.0.2`、`veyl-android/1.0.0`），
/// 原样发出，不在这里拼版本。
pub async fn fetch_profile(url: &SubscriptionUrl, user_agent: &str) -> FetchOutcome {
    let client = match client(user_agent) {
        Ok(client) => client,
        Err(error) => return FetchOutcome::Failed(error),
    };

    let response = match client
        .get(url.request_url())
        .basic_auth("veyl", Some(url.token()))
        .timeout(TOTAL_TIMEOUT)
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

        let user_agent = "veyl-ios/1.0.2";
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
}
