//! 节点延迟与实时速率：都走 Clash 控制口。
//!
//! - 延迟：`GET /proxies/{tag}/delay`，由内核自己发一次真实请求，测的是节点这一跳；
//! - 速率：轮询 `GET /connections` 的累计字节，两次采样差值除以时间。
//!
//! 口径与主客户端一致（`src-tauri/src/runtime/health.rs`），便于对照。

use std::time::Duration;

use serde::Serialize;

const DELAY_URL: &str = "http://cp.cloudflare.com/generate_204";
const DELAY_PARAM_TIMEOUT_MS: u64 = 3000;
/// 比探测超时长：给内核留出返回错误体的时间。
const DELAY_REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(2);
/// 第一次探测失败后隔多久再试一次：刚连上时路由 / DNS 还在收尾。
const RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodeDelay {
    pub tag: String,
    /// 毫秒；失败时为 null。
    pub delay_ms: Option<u64>,
    /// 失败原因（超时 / 节点还没生效 / 控制口错误）；成功为 null。
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Traffic {
    /// 上行速率，字节/秒。
    pub up: u64,
    /// 下行速率，字节/秒。
    pub down: u64,
    /// 本次连接累计上行字节。
    pub up_total: u64,
    pub down_total: u64,
}

/// 测一个节点的延迟。`Err` 是给人看的原因。
pub async fn delay(
    http: &reqwest::Client,
    addr: &str,
    secret: &str,
    tag: &str,
) -> Result<u64, String> {
    let response = http
        .get(format!("http://{addr}/proxies/{tag}/delay"))
        .bearer_auth(secret)
        .query(&[
            ("timeout", DELAY_PARAM_TIMEOUT_MS.to_string()),
            ("url", DELAY_URL.to_string()),
        ])
        .timeout(DELAY_REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|error| format!("控制口请求失败：{error}"))?;

    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err("节点还没生效".into());
    }
    if !status.is_success() {
        let detail: String = body.chars().take(120).collect();
        return Err(format!("测速失败（HTTP {status}）：{detail}"));
    }
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|_| "测速响应不是 JSON".to_string())?;
    value
        .get("delay")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "测速响应缺少 delay".to_string())
}

/// 探一次延迟，失败隔一秒再试一次。
///
/// 刚连上时路由与 DNS 还在收尾，第一次探测失败很常见；两次都失败时保留
/// 第一次的原因（那个更能说明问题）。
pub async fn delay_with_retry(
    http: &reqwest::Client,
    addr: &str,
    secret: &str,
    tag: &str,
) -> Result<u64, String> {
    match delay(http, addr, secret, tag).await {
        Ok(delay) => Ok(delay),
        Err(first) => {
            tokio::time::sleep(RETRY_DELAY).await;
            delay(http, addr, secret, tag).await.map_err(|_| first)
        }
    }
}

/// 一次累计流量采样。缺字段（内核还没统计）返回 `None`，不要落成 0。
pub async fn connections(
    http: &reqwest::Client,
    addr: &str,
    secret: &str,
) -> Option<(u64, u64)> {
    let response = http
        .get(format!("http://{addr}/connections"))
        .bearer_auth(secret)
        .timeout(SAMPLE_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: serde_json::Value = response.text().await.ok().and_then(|text| {
        serde_json::from_str(&text).ok()
    })?;
    let up = body.get("uploadTotal").and_then(serde_json::Value::as_u64)?;
    let down = body
        .get("downloadTotal")
        .and_then(serde_json::Value::as_u64)?;
    Some((up, down))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// 极简 HTTP/1.1 假控制口：每个连接回一次固定响应。
    fn serve(response: String) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let _ = stream.write_all(response.as_bytes());
            }
        });
        addr
    }

    fn http(body: &str, status: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn a_delay_response_is_parsed() {
        let addr = serve(http("{\"delay\":42}", "200 OK"));
        let value = delay(&reqwest::Client::new(), &addr.to_string(), "s", "节点 A")
            .await
            .unwrap();
        assert_eq!(value, 42);
    }

    /// 按顺序回放响应；用完之后重复最后一个。
    fn serve_script(responses: Vec<String>) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut queue: std::collections::VecDeque<String> =
                responses.into_iter().collect();
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let response = if queue.len() > 1 {
                    queue.pop_front().unwrap_or_default()
                } else {
                    queue.front().cloned().unwrap_or_default()
                };
                let _ = stream.write_all(response.as_bytes());
            }
        });
        addr
    }

    /// 刚连上时第一次探测常失败：重试一次就能拿到数字。
    #[tokio::test]
    async fn a_failed_probe_is_retried_once() {
        let addr = serve_script(vec![
            http("timeout", "504 Gateway Timeout"),
            http("{\"delay\":7}", "200 OK"),
        ]);
        let value = delay_with_retry(&reqwest::Client::new(), &addr.to_string(), "s", "n")
            .await
            .unwrap();
        assert_eq!(value, 7);
    }

    #[tokio::test]
    async fn a_404_means_the_node_is_not_live_yet() {
        let addr = serve(http("", "404 Not Found"));
        let error = delay(&reqwest::Client::new(), &addr.to_string(), "s", "n")
            .await
            .unwrap_err();
        assert!(error.contains("还没生效"));
    }

    #[tokio::test]
    async fn a_failed_probe_reports_the_status() {
        let addr = serve(http("timeout", "504 Gateway Timeout"));
        let error = delay(&reqwest::Client::new(), &addr.to_string(), "s", "n")
            .await
            .unwrap_err();
        assert!(error.contains("504"));
    }

    #[tokio::test]
    async fn traffic_totals_are_read() {
        let addr = serve(http(
            "{\"uploadTotal\":120,\"downloadTotal\":340,\"connections\":[]}",
            "200 OK",
        ));
        let sample = connections(&reqwest::Client::new(), &addr.to_string(), "s")
            .await
            .unwrap();
        assert_eq!(sample, (120, 340));
    }

    #[tokio::test]
    async fn a_missing_field_is_not_zero() {
        let addr = serve(http("{\"uploadTotal\":120}", "200 OK"));
        assert!(connections(&reqwest::Client::new(), &addr.to_string(), "s")
            .await
            .is_none());
    }
}
