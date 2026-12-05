//! 未连接时的节点测速：临时起一个只带控制口的随包内核。
//!
//! 已连接时直接用现有内核（见 `commands::nodes_test`）；未连接时这里用当前配置的
//! `outbounds` 起一个最小 sing-box：mixed 入站绑回环、Clash API 随机端口，
//! 测完立刻杀掉。配置里含节点凭据，写在 `staging/`（0600），启动时该目录会被
//! 清空，进程退出/失败也会删掉它。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::{json, Value};

const READY_TIMEOUT: Duration = Duration::from_secs(8);
const READY_INTERVAL: Duration = Duration::from_millis(200);

pub struct ProbeKernel {
    child: Option<Child>,
    config_path: PathBuf,
    pub addr: String,
    pub secret: String,
}

impl ProbeKernel {
    pub async fn start(
        binary: &Path,
        work_dir: &Path,
        config: &Value,
        http: &reqwest::Client,
    ) -> Result<Self, String> {
        let mixed_port = free_port();
        let clash_port = free_port_except(mixed_port);
        let secret = random_secret();
        let runtime = probe_config(config, mixed_port, clash_port, &secret)?;

        crate::fsutil::ensure_private_dir(work_dir)
            .map_err(|error| format!("创建测速临时目录失败：{error}"))?;
        let config_path = work_dir.join(format!("probe-{}.json", random_hex()));
        crate::fsutil::write_json(&config_path, &runtime)
            .map_err(|error| format!("写测速配置失败：{error}"))?;

        let mut command = Command::new(binary);
        command
            .arg("run")
            .arg("-c")
            .arg(&config_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // 测速内核跑在用户会话里：不设 CREATE_NO_WINDOW 会闪一个控制台窗口。
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(veyl_tun::windows::CREATE_NO_WINDOW);
        }
        let child = command.spawn().map_err(|error| {
            let _ = crate::fsutil::remove_file_if_exists(&config_path);
            format!("启动测速内核失败（{}）：{error}", binary.display())
        })?;

        let addr = format!("127.0.0.1:{clash_port}");
        let mut probe = Self {
            child: Some(child),
            config_path,
            addr: addr.clone(),
            secret,
        };

        let deadline = std::time::Instant::now() + READY_TIMEOUT;
        loop {
            if let Some(child) = probe.child.as_mut() {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    probe.cleanup();
                    return Err("测速内核启动后立刻退出了".into());
                }
            }
            if version_ok(http, &addr, &probe.secret).await {
                return Ok(probe);
            }
            if std::time::Instant::now() >= deadline {
                probe.cleanup();
                return Err("测速内核 8 秒内没有就绪".into());
            }
            tokio::time::sleep(READY_INTERVAL).await;
        }
    }

    fn cleanup(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = crate::fsutil::remove_file_if_exists(&self.config_path);
    }
}

impl Drop for ProbeKernel {
    fn drop(&mut self) {
        self.cleanup();
    }
}

async fn version_ok(http: &reqwest::Client, addr: &str, secret: &str) -> bool {
    let Ok(response) = http
        .get(format!("http://{addr}/version"))
        .bearer_auth(secret)
        .timeout(Duration::from_secs(1))
        .send()
        .await
    else {
        return false;
    };
    response.status().is_success()
}

/// 从订阅配置里造一个只用于测速的最小运行时配置。
///
/// 保留 `outbounds`（节点与选择器原样）；路由只留 `final`，不引用规则集，
/// 避免测速时去下载远程规则。
pub fn probe_config(
    config: &Value,
    mixed_port: u16,
    clash_port: u16,
    secret: &str,
) -> Result<Value, String> {
    let outbounds = config
        .get("outbounds")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if outbounds.is_empty() {
        return Err("配置里没有 outbounds".into());
    }
    let final_tag = outbounds
        .iter()
        .find(|outbound| {
            outbound.get("type").and_then(Value::as_str) != Some("direct")
                && outbound.get("tag").and_then(Value::as_str).is_some()
        })
        .or_else(|| outbounds.first())
        .and_then(|outbound| outbound.get("tag").and_then(Value::as_str))
        .ok_or_else(|| "outbounds 里没有可用的 tag".to_string())?;

    let mut route = json!({ "final": final_tag });
    // outbound 上的 `domain_resolver` 指向 dns 里的 tag：把那一块丢掉会让内核
    // 直接报 "domain resolver not found" 起不来（真机用随包内核验过）。
    if let Some(resolver) = config
        .get("route")
        .and_then(|route| route.get("default_domain_resolver"))
    {
        route["default_domain_resolver"] = resolver.clone();
    }

    let mut probe = json!({
        "log": {"level": "warn", "timestamp": false},
        "inbounds": [{
            "type": "mixed",
            "tag": "probe-in",
            "listen": "127.0.0.1",
            "listen_port": mixed_port,
        }],
        "outbounds": outbounds,
        "route": route,
        "experimental": {
            "clash_api": {
                "external_controller": format!("127.0.0.1:{clash_port}"),
                "secret": secret,
            }
        },
    });
    // dns 只留 servers/final：规则常引用 rule_set，测速不去下载；
    // 而 servers 本身是 outbound 解析域名时要用的。
    if let Some(dns) = probe_dns(config) {
        probe["dns"] = dns;
    }
    Ok(probe)
}

fn probe_dns(config: &Value) -> Option<Value> {
    let dns = config.get("dns")?.as_object()?;
    let mut kept = serde_json::Map::new();
    for key in ["servers", "final"] {
        if let Some(value) = dns.get(key) {
            kept.insert(key.to_string(), value.clone());
        }
    }
    (!kept.is_empty()).then_some(Value::Object(kept))
}

fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .unwrap_or(0)
}

fn free_port_except(other: u16) -> u16 {
    for _ in 0..10 {
        let port = free_port();
        if port != 0 && port != other {
            return port;
        }
    }
    other.wrapping_add(1)
}

fn random_hex() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn random_secret() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..32)
        .map(|_| format!("{:x}", rng.gen_range(0..16u8)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        json!({
            "dns": {"servers": [{"tag": "d", "address": "1.1.1.1"}], "rules": [{"rule_set": ["x"], "server": "d"}]},
            "inbounds": [{"type": "tun", "tag": "tun-in", "address": ["172.20.0.1/30"]}],
            "outbounds": [
                {"type": "selector", "tag": "proxy", "outbounds": ["node-a"], "default": "node-a"},
                {"type": "shadowsocks", "tag": "node-a", "server": "a.example.com", "server_port": 443},
                {"type": "direct", "tag": "direct"}
            ],
            "route": {"final": "proxy", "rule_set": [{"type": "remote", "tag": "x", "url": "https://e.com/x"}]}
        })
    }

    #[test]
    fn the_probe_config_keeps_outbounds_and_drops_rules() {
        let probe = probe_config(&sample(), 20001, 20002, "s").unwrap();
        assert_eq!(probe["outbounds"], sample()["outbounds"]);
        assert_eq!(probe["inbounds"][0]["type"], "mixed");
        assert_eq!(probe["inbounds"][0]["listen_port"], 20001);
        assert_eq!(probe["route"], json!({"final": "proxy"}));
        // dns 只留 servers/final：outbound 的 domain_resolver 要用它，
        // 但规则引用 rule_set，测速不该去下载。
        assert_eq!(probe["dns"]["servers"], sample()["dns"]["servers"]);
        assert!(probe["dns"].get("rules").is_none(), "测速不需要 DNS 规则");
        assert!(probe["route"].get("rule_set").is_none(), "别去下载远程规则");
        assert_eq!(
            probe["experimental"]["clash_api"]["external_controller"],
            "127.0.0.1:20002"
        );
        assert_eq!(probe["experimental"]["clash_api"]["secret"], "s");
    }

    #[test]
    fn a_config_without_a_selector_uses_the_first_node_as_final() {
        let mut config = sample();
        config["outbounds"] = json!([
            {"type": "shadowsocks", "tag": "only", "server": "a", "server_port": 1},
            {"type": "direct", "tag": "direct"}
        ]);
        config["route"] = json!({});
        let probe = probe_config(&config, 1, 2, "s").unwrap();
        assert_eq!(probe["route"]["final"], "only");
    }

    /// outbound 上有 `domain_resolver` 时，它指向的 dns 必须留着，
    /// 否则随包内核直接报 "domain resolver not found" 起不来。
    #[test]
    fn the_domain_resolver_survives() {
        let mut config = sample();
        config["route"]["default_domain_resolver"] = json!("d");

        let probe = probe_config(&config, 1, 2, "s").unwrap();

        assert_eq!(probe["route"]["default_domain_resolver"], "d");
        assert_eq!(probe["dns"]["servers"], config["dns"]["servers"]);
        assert!(probe["dns"].get("rules").is_none());
    }

    #[test]
    fn empty_outbounds_are_rejected() {
        let error = probe_config(&json!({"outbounds": []}), 1, 2, "s").unwrap_err();
        assert!(error.contains("outbounds"));
    }
}
