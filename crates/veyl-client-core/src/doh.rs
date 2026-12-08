//! 订阅域名的 DNS-over-HTTPS 解析。
//!
//! 国内不少网络里系统解析不可用（路由器下发不响应的 DNS、私人 DNS 的 DoT 端口被掐），
//! `getaddrinfo` 会一直卡到连接超时，订阅请求根本发不出去。这里绕过系统解析：
//! 直接向阿里 DoH 的 JSON 接口要地址，再交给 reqwest 钉住。
//!
//! 只服务订阅域名：不接管全局 DNS。任何一步失败都返回 `None`，由调用方回落到
//! 系统解析——DoH 是去掉一个确定的单点，不是唯一通道。

use std::net::IpAddr;
use std::time::Duration;

use serde_json::Value;
use url::Url;

/// 阿里 DoH 的 JSON 接口。用 IP 直连，避免「解析 DoH 服务器自己」的死循环。
pub(crate) const ENDPOINT: &str = "https://223.5.5.5/resolve";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// 整段 DoH 解析（A 加可能的 AAAA）的上限。超了就回落系统解析，
/// 不能让一次查询把整轮拉取的时间吃光。
const TOTAL_BUDGET: Duration = Duration::from_secs(4);
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_ADDRESSES: usize = 4;

/// `budget` 是调用方整轮剩下的时间；这里再与 [`TOTAL_BUDGET`] 取小。
pub(crate) async fn resolve_with(
    endpoint: &str,
    host: &str,
    budget: Duration,
) -> Option<Vec<IpAddr>> {
    // IP 字面量不需要解析；空主机名直接放弃。
    if host.is_empty() || host.parse::<IpAddr>().is_ok() {
        return None;
    }

    let deadline = tokio::time::Instant::now() + budget.min(TOTAL_BUDGET);

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .ok()?;

    // A 查询失败就直接回落系统解析：再打一次 AAAA 只会把回落推迟到 4 秒。
    // 只有 A 成功但没有记录时，才值得再问 AAAA（纯 IPv6 的域名）。
    let mut addresses = query(&client, endpoint, host, "A", deadline).await?;
    if addresses.is_empty() {
        addresses = query(&client, endpoint, host, "AAAA", deadline)
            .await
            .unwrap_or_default();
    }
    addresses.truncate(MAX_ADDRESSES);
    if addresses.is_empty() {
        None
    } else {
        Some(addresses)
    }
}

async fn query(
    client: &reqwest::Client,
    endpoint: &str,
    host: &str,
    record: &str,
    deadline: tokio::time::Instant,
) -> Option<Vec<IpAddr>> {
    let timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
    if timeout.is_zero() {
        return None;
    }

    let mut url = Url::parse(endpoint).ok()?;
    url.query_pairs_mut()
        .append_pair("name", host)
        .append_pair("type", record);

    let response = client.get(url).timeout(timeout).send().await.ok()?;
    if response.status() != reqwest::StatusCode::OK {
        return None;
    }
    parse(&read_body(response).await?)
}

/// 响应体有上限：接口异常时不能把整个 body 读进内存。
async fn read_body(mut response: reqwest::Response) -> Option<String> {
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
                    return None;
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return None,
        }
    }
    String::from_utf8(body).ok()
}

/// 解析响应。`Some(vec![])` 表示「查询成功但没有记录」——要不要再问 AAAA
/// 由 [`resolve_with`] 决定；状态码非 0 或坏 JSON 才是 `None`。
fn parse(body: &str) -> Option<Vec<IpAddr>> {
    let value: Value = serde_json::from_str(body).ok()?;
    if value.get("Status").and_then(Value::as_u64) != Some(0) {
        return None;
    }

    // 域名存在但没有该类型的记录时，真实接口只给 `Authority`（SOA），没有 `Answer` 键。
    let Some(answers) = value.get("Answer").and_then(Value::as_array) else {
        return Some(Vec::new());
    };

    let mut addresses: Vec<IpAddr> = Vec::new();
    for answer in answers {
        let Some(kind) = answer.get("type").and_then(Value::as_u64) else {
            continue;
        };
        let Some(data) = answer.get("data").and_then(Value::as_str) else {
            continue;
        };
        if kind != 1 && kind != 28 {
            continue;
        }
        let Ok(address) = data.parse::<IpAddr>() else {
            continue;
        };
        if !addresses.contains(&address) && addresses.len() < MAX_ADDRESSES {
            addresses.push(address);
        }
    }

    Some(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn serve<F>(handler: F) -> std::net::SocketAddr
    where
        F: Fn(&str) -> Vec<u8> + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = Vec::new();
                let mut byte = [0u8; 1];
                while stream.read(&mut byte).is_ok() && byte[0] != 0 {
                    buffer.push(byte[0]);
                    if buffer.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let _ = stream.write_all(&handler(&String::from_utf8_lossy(&buffer)));
                let _ = stream.flush();
            }
        });
        addr
    }

    fn ok_json(body: &str) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        out.extend_from_slice(body.as_bytes());
        out
    }

    #[test]
    fn parses_a_records_through_the_cname_chain() {
        let body = r#"{"Status":0,"TC":false,"Question":{"name":"dev.example.com.","type":1},
            "Answer":[
              {"name":"dev.example.com.","TTL":319,"type":5,"data":"edge.pages.dev."},
              {"name":"edge.pages.dev.","TTL":127,"type":1,"data":"172.66.44.209"},
              {"name":"edge.pages.dev.","TTL":127,"type":1,"data":"172.66.47.47"},
              {"name":"edge.pages.dev.","TTL":127,"type":1,"data":"172.66.44.209"}
            ]}"#;
        let addresses = parse(body).expect("应当解析出地址");
        assert_eq!(
            addresses,
            vec![
                "172.66.44.209".parse::<IpAddr>().unwrap(),
                "172.66.47.47".parse::<IpAddr>().unwrap()
            ],
            "CNAME 行要跳过、重复地址要去重"
        );
    }

    #[test]
    fn parses_ipv6_records() {
        let body = r#"{"Status":0,"Answer":[{"type":28,"data":"2606:4700::6810:2cd1"}]}"#;
        assert_eq!(
            parse(body),
            Some(vec!["2606:4700::6810:2cd1".parse::<IpAddr>().unwrap()])
        );
    }

    #[test]
    fn rejects_error_statuses_and_garbage() {
        assert_eq!(parse(r#"{"Status":3,"Answer":[]}"#), None);
        assert_eq!(parse("not json"), None);
        // Status 必须是 0：缺字段（或形状不对）按失败处理，不猜。
        assert_eq!(
            parse(r#"{"Answer":[{"type":1,"data":"1.2.3.4"}]}"#),
            None
        );
        // 成功但没有记录不是错误：交给 resolve_with 决定是否问 AAAA。
        // 真实接口对「域名存在、没有该类型记录」只给 Authority（SOA），没有 Answer 键。
        assert_eq!(parse(r#"{"Status":0}"#), Some(vec![]));
        assert_eq!(
            parse(r#"{"Status":0,"Authority":[{"type":6,"data":"a.gtld-servers.net."}]}"#),
            Some(vec![])
        );
        assert_eq!(parse(r#"{"Status":0,"Answer":[]}"#), Some(vec![]));
    }

    /// A 查询没有结果时再问 AAAA；两次查询都打同一个假接口。
    /// A 的响应用的是真实形状：Status 0 + 只有 Authority，没有 Answer 键。
    #[tokio::test]
    async fn falls_back_to_aaaa_when_a_is_empty() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_clone = seen.clone();
        let addr = serve(move |request| {
            let request_line = request.lines().next().unwrap_or_default().to_string();
            seen_clone.lock().unwrap().push(request_line.clone());
            if request_line.contains("type=AAAA") {
                ok_json(r#"{"Status":0,"Answer":[{"type":28,"data":"2606:4700::1"}]}"#)
            } else {
                ok_json(r#"{"Status":0,"Authority":[{"type":6,"data":"a.gtld-servers.net."}]}"#)
            }
        });

        let endpoint = format!("http://127.0.0.1:{}/resolve", addr.port());
        let addresses = resolve_with(&endpoint, "dev.example.com", TOTAL_BUDGET).await;
        assert_eq!(
            addresses,
            Some(vec!["2606:4700::1".parse::<IpAddr>().unwrap()])
        );
        assert_eq!(seen.lock().unwrap().len(), 2, "应当先 A 后 AAAA");
    }

    /// A 查询本身失败就不再问 AAAA：多打一次只会把回落推迟到 4 秒。
    #[tokio::test]
    async fn stops_after_a_failed_query() {
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                // 接受后立刻断开：reqwest 看到的是传输层错误。
                if stream.is_ok() {
                    hits_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            }
        });

        let endpoint = format!("http://127.0.0.1:{}/resolve", addr.port());
        assert_eq!(
            resolve_with(&endpoint, "dev.example.com", TOTAL_BUDGET).await,
            None
        );
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "A 失败后不该再查 AAAA"
        );
    }

    /// 预算耗尽时一个请求都不发，交给调用方回落系统解析。
    #[tokio::test]
    async fn spends_no_request_when_the_budget_is_gone() {
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let addr = serve(move |_| {
            hits_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            ok_json(r#"{"Status":0,"Answer":[]}"#)
        });

        let endpoint = format!("http://127.0.0.1:{}/resolve", addr.port());
        assert_eq!(
            resolve_with(&endpoint, "dev.example.com", Duration::ZERO).await,
            None
        );
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn skips_ip_literals_without_queries() {
        assert_eq!(
            resolve_with("http://127.0.0.1:1/resolve", "127.0.0.1", TOTAL_BUDGET).await,
            None
        );
        assert_eq!(
            resolve_with("http://127.0.0.1:1/resolve", "2606:4700::1", TOTAL_BUDGET).await,
            None
        );
    }
}
