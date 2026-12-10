use std::sync::Arc;

use async_trait::async_trait;
use claurst_tools::{PermissionLevel, Tool, ToolContext, ToolResult};
use serde_json::{json, Value};

use super::display::{Changed, Fact, FactKey};
use super::envelope::{self, AivpnError, NextAction, ToolOutcome};
use super::helper_guide;
use super::services::{ServiceError, VpnToolServices};

pub struct VpnConnectTool {
    services: Arc<dyn VpnToolServices>,
}

impl VpnConnectTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for VpnConnectTool {
    fn name(&self) -> &str {
        "VpnConnect"
    }

    fn description(&self) -> &str {
        "连接当前配置并设置系统代理。\
         如果已经连着另一套配置，会先断开旧的再连新的，网络会短暂中断。\
         切换当前节点请用 NodeSwitch，不要用本工具。\
         不先选择时，连接会使用第一个节点并把它记为当前节点；要连刚探测过的特定节点，先用 NodeSwitch 选择。\
         state=running 即已连上；exit_ip 为 null 表示已连接但出口尚未测到，\
         不代表连接失败，可用 RuntimeStatus 再查。\n只说「已经连上了」；不提代理端口、入站、selector、路由表。失败时说明系统网络设置是否已恢复原样。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::Execute
    }

    fn self_gates(&self) -> bool {
        true
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> ToolResult {
        // 权限等待绑定到这一轮请求：用户点 Stop 时由 `ai_cancel` 整轮收起。
        let scope = crate::tools::policy::current_request_id(&ctx.session_id);
        let outcome = match self.services.vpn_connect(None).await {
            Ok(data) => connect_success_outcome(data),
            Err(error) => self.connect_failure(error, scope.as_deref()).await,
        };
        envelope::finish(ctx, "VpnConnect", outcome)
    }
}

impl VpnConnectTool {
    /// 权限类失败（`tun_denied` / `helper_requires_approval` / 可引导的
    /// `helper_missing`）：发 `helper-guide-requested`（`source = "connect"`），
    /// 等用户允许；批准后重试一次。取消 / 超时返回原错误并说明「没有建立连接」；
    /// 其它失败立即返回。`start` 返回 None（检查时就绪）时直接重试。
    async fn connect_failure(&self, error: anyhow::Error, scope: Option<&str>) -> ToolOutcome {
        if !helper_guide::is_guideable(&error, self.services.as_ref()).await {
            return connect_failure_outcome(error);
        }
        let readiness = helper_guide::ServicesReadiness(self.services.as_ref());
        let mut guide =
            helper_guide::start(helper_guide::Source::Connect, scope, &readiness).await;
        let waited = match guide.as_mut() {
            None => None,
            Some(guide) => Some(
                helper_guide::wait(guide, &readiness, helper_guide::WaitConfig::default()).await,
            ),
        };
        if let Some(outcome) = waited {
            if outcome != helper_guide::WaitOutcome::Approved {
                return with_wait_note(connect_failure_outcome(error), outcome);
            }
        }
        match self.services.vpn_connect(None).await {
            Ok(data) => connect_success_outcome(data),
            Err(retry) => connect_failure_outcome(retry),
        }
    }
}

fn connect_success_outcome(data: Value) -> ToolOutcome {
    let summary = connect_summary(&data);
    let facts = connect_facts(&data);
    ToolOutcome::ok(summary, data)
        .with_display(facts, Changed::None)
        .with_next(NextAction {
            label: "断开连接".to_string(),
            tool: "VpnDisconnect".to_string(),
            args: json!({}),
        })
}

/// 等待以取消 / 超时结束时，补一句「连接没有发起」。
fn with_wait_note(mut outcome: ToolOutcome, waited: helper_guide::WaitOutcome) -> ToolOutcome {
    let note = match waited {
        helper_guide::WaitOutcome::Timeout => "等待授权超时，没有建立连接。",
        _ => "已取消等待授权，没有建立连接。",
    };
    if !outcome.summary.is_empty() && !outcome.summary.ends_with('。') {
        outcome.summary.push('。');
    }
    outcome.summary.push_str(note);
    outcome
}

/// 连接成功后的摘要：模型下一步就要向用户报「用的哪条线路、代理地址、出口 IP」。
/// 少给一样它就得再调一次 `RuntimeStatus`，首启的轮次预算经不起这么花。
fn connect_summary(data: &Value) -> String {
    // 判断模式只看 `mode`。以前用 `mixed_port` 是否为 null 猜 TUN，
    // 而 TUN 的 payload 里 mixed_port 恰好也是 null——猜对了纯属巧合。
    if data.get("mode").and_then(Value::as_str) == Some("tun") {
        return tun_summary(data);
    }

    let name = data
        .get("config_name")
        .and_then(Value::as_str)
        .unwrap_or("当前配置");
    let mut parts = vec![format!("已连接：配置「{name}」")];
    if let Some(node) = data.get("node_name").and_then(Value::as_str) {
        parts.push(format!("节点「{node}」"));
    }
    match data.get("mixed_port").and_then(Value::as_u64) {
        Some(port) => parts.push(format!("代理地址 127.0.0.1:{port}")),
        None => parts.push("本机代理端口未拿到".to_string()),
    }
    match data.get("exit_ip").and_then(Value::as_str) {
        Some(ip) => {
            parts.push(match data.get("latency_ms").and_then(Value::as_u64) {
                Some(ms) => format!("出口 IP {ip}（{ms}ms）"),
                None => format!("出口 IP {ip}"),
            });
        }
        None => parts.push("出口 IP 仍在探测中".to_string()),
    }
    format!("{}。", parts.join("，"))
}

/// 连接失败时按服务带回的信号选 changed：回滚了说「已恢复原样」，
/// 完全没动说「没有改动」，拿不到信号才说「不确定」。
fn connect_failure(error: &anyhow::Error) -> Changed {
    let signal = error
        .downcast_ref::<ServiceError>()
        .and_then(|service| service.details.as_ref())
        .and_then(|details| details.get("connect_changed"))
        .and_then(Value::as_str);
    match signal {
        Some("restored") => Changed::Restored,
        Some("none") => Changed::None,
        _ => Changed::Unknown,
    }
}

/// 连接失败时把 `ServiceError` 的 code / retryable / details 原样交给模型：
/// 全压成 `UPSTREAM_ERROR` 的话，「去批准助手」「先加节点」「组件不可用」就分不清了。
fn connect_failure_outcome(error: anyhow::Error) -> ToolOutcome {
    let changed = connect_failure(&error);
    let Some(service) = error.downcast_ref::<ServiceError>() else {
        return ToolOutcome::fail(
            AivpnError::new("INTERNAL", error.to_string())
                .with_details(json!({ "hint": "换一个同地区节点，或运行 DiagRun 诊断" })),
        )
        .with_display(Vec::new(), changed)
        .with_next(NextAction {
            label: "诊断一下".to_string(),
            tool: "DiagRun".to_string(),
            args: json!({}),
        });
    };
    let mut mapped = AivpnError::new(&service.code, &service.message);
    mapped.retryable = service.retryable;
    // 技术类错误（START_TIMEOUT / EXITED）常带 runtime_log_tail：保留原键，只补下一步。
    // 原因已知时给对应动作：系统代理、规则、凭据这几类换节点没有用。
    let reason = service
        .details
        .as_ref()
        .and_then(|details| details.get("reason"))
        .and_then(Value::as_str);
    let admin = service
        .details
        .as_ref()
        .and_then(|details| details.get("admin"))
        .and_then(Value::as_str);
    let hint = match reason {
        Some("proxy_apply_failed") => match admin {
            Some("cancelled") => "这次没有完成管理员授权，网络设置没有改，直接再试一次",
            Some("timeout") => "等待授权超时，网络设置没有改，直接再试一次",
            _ => "系统代理没设上：确认当前账户能修改网络设置（公司管理的电脑常被限制），再试一次",
        },
        Some("proxy_restore_failed") => match admin {
            // `details.admin` 由后端 A2 批次产出；旧 Host 没有该字段时保持通用句（与 disconnect 侧同源）。
            Some("cancelled") => {
                "这次没有完成管理员授权，网络设置没有恢复，连接没有完成，直接再试一次"
            }
            Some("timeout") => "等待授权超时，网络设置没有恢复，连接没有完成，直接再试一次",
            // 旧的 Host 不带 `admin`：保持原通用句，不改变既有行为。
            _ => "换一个同地区节点，或运行 DiagRun 诊断",
        },
        Some("node_credentials_missing") => {
            "这个节点在本机没有凭据：到设置里的节点刷新点「立即同步」，手动添加的节点重新添加一次"
        }
        Some("rules_not_ready") => "规则数据没准备好：重启 Veyl 再试",
        Some("runtime_dir_locked") => {
            "本机运行时文件被占用或没有访问权限，连接没有开始。重启电脑后再打开 Veyl；\
             仍不行就删除应用数据目录里的 runtime 文件夹，再重开 Veyl。"
        }
        _ => "换一个同地区节点，或运行 DiagRun 诊断",
    };
    let mut details = service.details.clone();
    match details.as_mut() {
        None => details = Some(json!({ "hint": hint })),
        Some(Value::Object(map)) if !map.contains_key("hint") => {
            map.insert("hint".to_string(), json!(hint));
        }
        _ => {}
    }
    mapped.details = details;
    let next = if reason == Some("node_credentials_missing") {
        NextAction {
            label: "刷新节点数据".to_string(),
            tool: "OpenSettings".to_string(),
            args: json!({ "section": "connection", "row": "connection.sync" }),
        }
    } else if service.code == "RUNTIME_NOT_INSTALLED" {
        NextAction {
            label: "检查后台组件版本".to_string(),
            tool: "OpenSettings".to_string(),
            args: json!({ "section": "advanced", "row": "advanced.core" }),
        }
    } else {
        NextAction {
            label: "诊断一下".to_string(),
            tool: "DiagRun".to_string(),
            args: json!({}),
        }
    };
    ToolOutcome::fail(mapped)
        .with_display(Vec::new(), changed)
        .with_next(next)
}

/// 卡片上的事实。TUN 是否接管确不确认，由模型正文说；这里只给确定的机器值。
fn connect_facts(data: &Value) -> Vec<Fact> {
    let mut facts = Vec::new();
    if let Some(name) = data.get("config_name").and_then(Value::as_str) {
        facts.push(Fact::with_params(
            FactKey::ConfigName,
            json!({ "name": name }),
        ));
    }
    if let Some(node) = data.get("node_name").and_then(Value::as_str) {
        facts.push(Fact::with_params(
            FactKey::NodeName,
            json!({ "name": node }),
        ));
    }
    if let Some(ip) = data.get("exit_ip").and_then(Value::as_str) {
        facts.push(Fact::with_params(
            FactKey::RuntimeExitIp,
            json!({ "ip": ip }),
        ));
    }
    facts
}

/// TUN 的摘要不能说假话：
/// - helper 的 start 只保证 sing-box 起来了，不等 TUN 设备与路由表；
/// - 设备存在只证明 utun 建好了，不证明流量被送了进去——「全部接管」还要
///   默认路由真的指到这个接口上；
/// - `proxy_selected` 只接管选定的服务，不能说「全部」；
/// - 没有证据时，只能说「还没确认接管」，出口 IP 单独也不能证明全量接管。
fn tun_summary(data: &Value) -> String {
    let name = data
        .get("config_name")
        .and_then(Value::as_str)
        .unwrap_or("当前配置");
    let mut parts = vec![format!("已启动 TUN：配置「{name}」")];
    if let Some(node) = data.get("node_name").and_then(Value::as_str) {
        parts.push(format!("节点「{node}」"));
    }

    let routing = data
        .get("routing_mode")
        .and_then(Value::as_str)
        .unwrap_or("");
    // 三态：true / false / 未采集（null 或键不存在）。
    // 未采集不能说成「设备没出现」——那是把「不知道」当成「没起来」。
    let device_up = data.get("tun_device_up").and_then(Value::as_bool);
    let default_route = data.get("tun_default_route").and_then(Value::as_bool);
    match device_up {
        None => parts.push(
            "当前平台未采集 TUN 设备状态，无法确认是否接管；不要告诉用户已经接管".to_string(),
        ),
        Some(false) => {
            parts.push("但还没确认接管（没看到 TUN 设备），不要告诉用户已经接管".to_string())
        }
        Some(true) if routing == "proxy_all" => match default_route {
            Some(true) => {
                parts.push("TUN 设备已就绪、默认路由已指过来，全部流量已接管".to_string())
            }
            Some(false) => parts.push(
                "TUN 设备已就绪，但默认路由还没指过来，接管尚未确认，\
                 不要告诉用户已经全部接管"
                    .to_string(),
            ),
            None => parts.push(
                "TUN 设备已就绪，但默认路由状态未采集，无法确认全部接管，\
                 不要告诉用户已经全部接管"
                    .to_string(),
            ),
        },
        Some(true) if routing == "direct" => {
            parts.push("TUN 设备已就绪，但当前分流模式是直连，流量没有走进 VPN".to_string())
        }
        Some(true) => parts.push("TUN 设备已就绪，按分流规则接管选定服务".to_string()),
    }

    match data.get("exit_ip").and_then(Value::as_str) {
        Some(ip) => parts.push(format!("出口 IP {ip}")),
        None => parts.push("出口尚未确认".to_string()),
    }
    format!("{}。", parts.join("，"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_proxy_connection_reports_address_ip_and_latency() {
        let text = connect_summary(&json!({
            "mode": "system_proxy",
            "config_name": "浏览器代理",
            "node_name": "meshflux69",
            "mixed_port": 63486,
            "exit_ip": "203.0.113.7",
            "latency_ms": 252,
        }));
        assert!(text.starts_with("已连接"), "{text}");
        assert!(text.contains("127.0.0.1:63486"), "{text}");
        assert!(text.contains("203.0.113.7"), "{text}");
        assert!(text.contains("252ms"), "{text}");
    }

    #[test]
    fn a_proxy_connection_without_exit_ip_stays_pending() {
        let text = connect_summary(&json!({
            "mode": "system_proxy",
            "config_name": "C",
            "mixed_port": 7890,
            "exit_ip": null,
        }));
        assert!(text.contains("仍在探测中"), "{text}");
    }

    /// helper 只等 sing-box 起来，不等 TUN 设备。没看到设备就不能说接管了。
    #[test]
    fn a_tun_start_without_a_device_never_claims_takeover() {
        let text = connect_summary(&json!({
            "mode": "tun",
            "config_name": "C",
            "routing_mode": "proxy_all",
            "mixed_port": null,
            "tun_device_up": false,
        }));
        assert!(text.contains("还没确认接管"), "{text}");
        assert!(!text.contains("全部"), "设备没起来不能声称任何接管：{text}");
        assert!(
            !text.starts_with("已连接"),
            "TUN 只能说「已启动」，不能说「已连接」：{text}"
        );
    }

    #[test]
    fn proxy_all_with_the_device_and_route_up_may_claim_full_takeover() {
        let text = connect_summary(&json!({
            "mode": "tun",
            "config_name": "C",
            "routing_mode": "proxy_all",
            "mixed_port": null,
            "tun_device_up": true,
            "tun_default_route": true,
        }));
        assert!(text.contains("全部流量已接管"), "{text}");
        assert!(text.contains("出口尚未确认"), "{text}");
    }

    /// 设备在、默认路由没指过来：流量可能还从物理网卡出去，不能说「全部」。
    #[test]
    fn a_device_without_the_default_route_is_not_full_takeover() {
        let text = connect_summary(&json!({
            "mode": "tun",
            "config_name": "C",
            "routing_mode": "proxy_all",
            "tun_device_up": true,
            "tun_default_route": false,
        }));
        assert!(!text.contains("全部流量已接管"), "{text}");
        assert!(text.contains("接管尚未确认"), "{text}");
    }

    /// 未采集（null）不是「设备没出现」：不能说设备没起来，更不能说已经接管。
    #[test]
    fn an_uncollected_device_state_is_not_reported_as_missing() {
        let text = connect_summary(&json!({
            "mode": "tun",
            "config_name": "C",
            "routing_mode": "proxy_all",
            "tun_device_up": null,
            "tun_default_route": null,
        }));
        assert!(text.contains("未采集"), "{text}");
        assert!(!text.contains("没看到 TUN 设备"), "{text}");
        assert!(text.contains("不要告诉用户已经接管"), "{text}");
    }

    /// 默认路由未采集时，也不能断言「还没指过来」。
    #[test]
    fn an_uncollected_default_route_is_not_a_negative_claim() {
        let text = connect_summary(&json!({
            "mode": "tun",
            "config_name": "C",
            "routing_mode": "proxy_all",
            "tun_device_up": true,
            "tun_default_route": null,
        }));
        assert!(text.contains("默认路由状态未采集"), "{text}");
        assert!(!text.contains("还没指过来"), "{text}");
        assert!(!text.contains("全部流量已接管"), "{text}");
    }

    /// 只接管选定服务时，「全部」这两个字一次都不能出现。
    #[test]
    fn proxy_selected_never_claims_all_traffic() {
        let text = connect_summary(&json!({
            "mode": "tun",
            "config_name": "C",
            "routing_mode": "proxy_selected",
            "mixed_port": null,
            "tun_device_up": true,
        }));
        assert!(!text.contains("全部"), "{text}");
        assert!(text.contains("按分流规则接管选定服务"), "{text}");
    }

    #[test]
    fn a_direct_routing_mode_does_not_pretend_traffic_goes_through_the_vpn() {
        let text = connect_summary(&json!({
            "mode": "tun",
            "config_name": "C",
            "routing_mode": "direct",
            "tun_device_up": true,
        }));
        assert!(text.contains("没有走进 VPN"), "{text}");
        assert!(!text.contains("全部流量已接管"), "{text}");
    }

    /// 服务确认回滚过 → restored；完全没动 → none；没信号才 unknown。
    #[test]
    fn a_connect_failure_uses_the_service_rollback_signal() {
        let with = |signal: Option<&str>| {
            let details = signal.map(|value| json!({ "connect_changed": value }));
            anyhow::Error::new(ServiceError {
                code: "RUNTIME_EXITED".to_string(),
                message: "启动失败".to_string(),
                retryable: false,
                details,
            })
        };

        assert_eq!(connect_failure(&with(Some("restored"))), Changed::Restored);
        assert_eq!(connect_failure(&with(Some("none"))), Changed::None);
        assert_eq!(connect_failure(&with(None)), Changed::Unknown);
        assert_eq!(
            connect_failure(&with(Some("unknown"))),
            Changed::Unknown
        );
    }

    /// 连接失败要把 ServiceError 的 code / details 原样带出去，别再压成 UPSTREAM_ERROR。
    #[test]
    fn a_connect_failure_keeps_the_service_code_and_details() {
        let error = anyhow::Error::new(ServiceError {
            code: "PRECONDITION_FAILED".to_string(),
            message: "先添加节点".to_string(),
            retryable: false,
            details: Some(json!({ "reason": "no_config" })),
        });
        let outcome = connect_failure_outcome(error);
        assert!(!outcome.ok);
        let reported = outcome.error.as_ref().unwrap();
        assert_eq!(reported.code, "PRECONDITION_FAILED");
        assert_eq!(reported.message, "先添加节点");
        assert!(!reported.retryable);
        assert_eq!(reported.details.as_ref().unwrap()["reason"], "no_config");
        assert_eq!(outcome.next_actions.len(), 1);
        assert_eq!(outcome.next_actions[0].tool, "DiagRun");
    }

    /// 权限类失败的引导改由 `helper-guide-requested` 事件打开：卡片上不再挂动作。
    /// 错误码、details 与下一步都不变。
    fn permission_failure(reason: &str) -> anyhow::Error {
        anyhow::Error::new(ServiceError {
            code: "PRECONDITION_FAILED".to_string(),
            message: "需要允许后台助手".to_string(),
            retryable: false,
            details: Some(json!({ "reason": reason })),
        })
    }

    #[test]
    fn permission_failures_carry_no_guide_action() {
        for reason in ["tun_denied", "helper_requires_approval", "helper_missing"] {
            let outcome = connect_failure_outcome(permission_failure(reason));
            assert!(outcome.display.actions.is_empty(), "{reason}");
            assert_eq!(outcome.next_actions[0].tool, "DiagRun", "{reason}");
        }
    }

    /// 等待以取消 / 超时结束时，摘要要说明「连接没有发起」。
    #[test]
    fn a_wait_that_ends_without_approval_adds_a_note() {
        let cancelled = with_wait_note(
            connect_failure_outcome(permission_failure("tun_denied")),
            helper_guide::WaitOutcome::Cancelled,
        );
        assert!(
            cancelled.summary.contains("已取消等待授权，没有建立连接。"),
            "{}",
            cancelled.summary
        );
        let timed_out = with_wait_note(
            connect_failure_outcome(permission_failure("tun_denied")),
            helper_guide::WaitOutcome::Timeout,
        );
        assert!(
            timed_out.summary.contains("等待授权超时，没有建立连接。"),
            "{}",
            timed_out.summary
        );
    }

    /// 运行时没装不是「诊断一下」能解决的：直接带到高级设置的后台组件行。
    #[test]
    fn a_missing_runtime_points_at_the_core_row() {
        let error = anyhow::Error::new(ServiceError {
            code: "RUNTIME_NOT_INSTALLED".to_string(),
            message: "后台组件不可用".to_string(),
            retryable: false,
            details: None,
        });
        let outcome = connect_failure_outcome(error);
        assert_eq!(
            outcome.error.as_ref().unwrap().code,
            "RUNTIME_NOT_INSTALLED"
        );
        assert_eq!(outcome.next_actions.len(), 1);
        assert_eq!(outcome.next_actions[0].tool, "OpenSettings");
        assert_eq!(outcome.next_actions[0].label, "检查后台组件版本");
        assert_eq!(outcome.next_actions[0].args["section"], "advanced");
        assert_eq!(outcome.next_actions[0].args["row"], "advanced.core");
    }

    /// 非结构化错误没有码可保留：报 INTERNAL，也要给出下一步。
    #[test]
    fn an_unstructured_connect_failure_stays_internal_with_a_hint() {
        let outcome = connect_failure_outcome(anyhow::anyhow!("boom"));
        let reported = outcome.error.as_ref().unwrap();
        assert_eq!(reported.code, "INTERNAL");
        assert_eq!(
            reported.details.as_ref().unwrap()["hint"],
            "换一个同地区节点，或运行 DiagRun 诊断"
        );
        assert_eq!(outcome.next_actions.len(), 1);
        assert_eq!(outcome.next_actions[0].tool, "DiagRun");
    }

    /// 带日志尾的 details 不能被 hint 顶掉：原键保留，只补 hint。
    #[test]
    fn technical_details_keep_their_keys_and_gain_a_hint() {
        let error = anyhow::Error::new(ServiceError {
            code: "RUNTIME_EXITED".to_string(),
            message: "后台组件退出".to_string(),
            retryable: false,
            details: Some(json!({ "runtime_log_tail": "panic: boom" })),
        });
        let outcome = connect_failure_outcome(error);
        let details = outcome.error.as_ref().unwrap().details.as_ref().unwrap();
        assert_eq!(details["runtime_log_tail"], "panic: boom");
        assert_eq!(details["hint"], "换一个同地区节点，或运行 DiagRun 诊断");
    }

    /// 原因可识别时 hint 指向真正有用的动作，而不是「换节点」。
    #[test]
    fn a_proxy_apply_failure_gets_a_permission_hint() {
        let error = anyhow::Error::new(ServiceError {
            code: "PRECONDITION_FAILED".to_string(),
            message: String::new(),
            retryable: false,
            details: Some(json!({ "reason": "proxy_apply_failed" })),
        });
        let outcome = connect_failure_outcome(error);
        let details = outcome.error.as_ref().unwrap().details.as_ref().unwrap();
        assert_eq!(details["reason"], "proxy_apply_failed");
        assert!(details["hint"].as_str().unwrap().contains("网络设置"));
        assert_eq!(
            details["hint"].as_str().unwrap(),
            "系统代理没设上：确认当前账户能修改网络设置（公司管理的电脑常被限制），再试一次"
        );
    }

    /// 用户自己取消 / 等超时：不能复述成「权限不足 / 换管理员账户」。
    #[test]
    fn a_cancelled_admin_prompt_is_not_a_permission_problem() {
        for (admin, expected) in [
            ("cancelled", "没有完成管理员授权"),
            ("timeout", "等待授权超时"),
        ] {
            let error = anyhow::Error::new(ServiceError {
                code: "PRECONDITION_FAILED".to_string(),
                message: String::new(),
                retryable: false,
                details: Some(json!({ "reason": "proxy_apply_failed", "admin": admin })),
            });
            let outcome = connect_failure_outcome(error);
            let details = outcome.error.as_ref().unwrap().details.as_ref().unwrap();
            assert_eq!(details["admin"], admin);
            let hint = details["hint"].as_str().unwrap();
            assert!(hint.contains(expected), "{admin}: {hint}");
            assert!(hint.contains("网络设置没有改"), "{admin}: {hint}");
            assert!(!hint.contains("管理员账户"), "{admin}: {hint}");
            assert!(!hint.contains("公司管理"), "{admin}: {hint}");
        }
    }

    /// 连接前撤残留失败也按 admin 分叉；无 admin 时保留原通用句。
    #[test]
    fn a_restore_failure_before_connect_uses_the_admin_hint_only_when_present() {
        let cancelled = anyhow::Error::new(ServiceError {
            code: "PRECONDITION_FAILED".to_string(),
            message: String::new(),
            retryable: false,
            details: Some(json!({ "reason": "proxy_restore_failed", "admin": "cancelled" })),
        });
        let outcome = connect_failure_outcome(cancelled);
        let details = outcome.error.as_ref().unwrap().details.as_ref().unwrap();
        let hint = details["hint"].as_str().unwrap();
        assert!(hint.contains("没有完成管理员授权"), "{hint}");
        assert!(hint.contains("连接没有完成"), "{hint}");
        assert!(!hint.contains("当前连接可能仍在运行"), "{hint}");
        assert!(!hint.contains("管理员账户"), "{hint}");
        assert!(!hint.contains("公司管理"), "{hint}");
        assert!(!hint.contains("换一个同地区节点"), "{hint}");

        let legacy = anyhow::Error::new(ServiceError {
            code: "PRECONDITION_FAILED".to_string(),
            message: String::new(),
            retryable: false,
            details: Some(json!({ "reason": "proxy_restore_failed" })),
        });
        let outcome = connect_failure_outcome(legacy);
        let details = outcome.error.as_ref().unwrap().details.as_ref().unwrap();
        assert_eq!(
            details["hint"].as_str().unwrap(),
            "换一个同地区节点，或运行 DiagRun 诊断"
        );
    }

    /// 凭据缺失不能让人「换节点」或「诊断」：下一步是去设置里刷新节点数据。
    #[test]
    fn missing_node_credentials_point_at_node_refresh() {
        let error = anyhow::Error::new(ServiceError {
            code: "PRECONDITION_FAILED".to_string(),
            message: String::new(),
            retryable: false,
            details: Some(json!({ "reason": "node_credentials_missing" })),
        });
        let outcome = connect_failure_outcome(error);
        let details = outcome.error.as_ref().unwrap().details.as_ref().unwrap();
        assert!(details["hint"].as_str().unwrap().contains("立即同步"));
        assert_eq!(outcome.next_actions[0].tool, "OpenSettings");
        assert_eq!(outcome.next_actions[0].label, "刷新节点数据");
        assert_eq!(outcome.next_actions[0].args["section"], "connection");
        assert_eq!(outcome.next_actions[0].args["row"], "connection.sync");
    }

    /// 运行时目录被占用：换节点没有用，hint 直接给重启 / 删 runtime 目录的自救办法。
    #[test]
    fn a_locked_runtime_dir_gets_self_help_instead_of_switching_nodes() {
        let error = anyhow::Error::new(ServiceError {
            code: "PRECONDITION_FAILED".to_string(),
            message: String::new(),
            retryable: false,
            details: Some(json!({ "reason": "runtime_dir_locked" })),
        });
        let outcome = connect_failure_outcome(error);
        let details = outcome.error.as_ref().unwrap().details.as_ref().unwrap();
        let hint = details["hint"].as_str().unwrap();
        assert!(hint.contains("重启电脑"), "{hint}");
        assert!(hint.contains("runtime"), "{hint}");
        assert!(!hint.contains("换一个同地区节点"), "{hint}");
        assert_eq!(outcome.next_actions[0].tool, "DiagRun");
    }

    /// 服务成功返回的是 `RuntimeStatus`：没有 `system_proxy_restored`，文案也不能依赖它。
    #[test]
    fn a_clean_disconnect_reports_direct_network() {
        let data = json!({ "state": "idle", "system_proxy_enabled": false });
        let outcome = disconnect_outcome(data.clone());
        assert!(outcome.ok);
        assert_eq!(outcome.summary, "已断开，网络恢复直连。");
        assert_eq!(outcome.data, Some(data));
        assert_eq!(outcome.display.changed, Changed::None);
        assert_eq!(
            outcome.display.facts,
            vec![Fact::with_params(
                FactKey::ConnectionState,
                json!({ "state": "restored" })
            )]
        );
    }

    /// 撤销系统代理失败时隧道可能还在跑：必须说「没能断开」，并给恢复动作。
    #[test]
    fn a_proxy_restore_failure_is_reported_with_a_repair_action() {
        let error = anyhow::Error::new(ServiceError {
            code: "PRECONDITION_FAILED".to_string(),
            message: "撤销系统代理失败".to_string(),
            retryable: false,
            details: Some(json!({ "reason": "proxy_restore_failed" })),
        });
        let outcome = disconnect_failure(error);
        assert!(!outcome.ok, "撤不掉系统代理不能算断开成功");
        assert_eq!(
            outcome.error.as_ref().unwrap().code,
            "PRECONDITION_FAILED"
        );
        assert!(
            outcome
                .summary
                .contains("没能断开：系统代理没有恢复，当前连接可能仍在运行"),
            "{}",
            outcome.summary
        );
        assert_eq!(outcome.display.changed, Changed::Unknown);
        assert_eq!(outcome.next_actions.len(), 1);
        assert_eq!(outcome.next_actions[0].tool, "NetRepair");
        assert_eq!(outcome.next_actions[0].args["action"], "restore_direct");
    }

    /// 撤销代理时用户取消 / 超时：仍要说网络没恢复，但不能引导换管理员账户。
    #[test]
    fn a_cancelled_restore_keeps_the_running_warning_without_permission_advice() {
        for (admin, expected) in [
            ("cancelled", "没有完成管理员授权"),
            ("timeout", "等待授权超时"),
        ] {
            let error = anyhow::Error::new(ServiceError {
                code: "PRECONDITION_FAILED".to_string(),
                message: String::new(),
                retryable: false,
                details: Some(json!({ "reason": "proxy_restore_failed", "admin": admin })),
            });
            let outcome = disconnect_failure(error);
            assert!(
                outcome.summary.contains("系统代理没有恢复"),
                "{}",
                outcome.summary
            );
            assert!(
                outcome.summary.contains("当前连接可能仍在运行"),
                "{}",
                outcome.summary
            );
            let details = outcome.error.as_ref().unwrap().details.as_ref().unwrap();
            assert_eq!(details["admin"], admin);
            let hint = details["hint"].as_str().unwrap();
            assert!(hint.contains(expected), "{admin}: {hint}");
            assert!(hint.contains("网络设置没有恢复"), "{admin}: {hint}");
            assert!(hint.contains("直接再试一次"), "{admin}: {hint}");
            assert!(!hint.contains("管理员账户"), "{admin}: {hint}");
            assert_eq!(outcome.next_actions[0].tool, "NetRepair");
            assert_eq!(outcome.next_actions[0].args["action"], "restore_direct");
        }
    }

    #[test]
    fn other_disconnect_errors_keep_the_service_code() {
        let error = anyhow::Error::new(ServiceError {
            code: "RUNTIME_BUSY".to_string(),
            message: "连接正在切换".to_string(),
            retryable: true,
            details: None,
        });
        let outcome = disconnect_failure(error);
        assert_eq!(outcome.error.as_ref().unwrap().code, "RUNTIME_BUSY");
        assert_eq!(outcome.summary, "连接正在切换");
        assert!(outcome.error.as_ref().unwrap().retryable);
        assert!(outcome.next_actions.is_empty());
    }
}

pub struct VpnDisconnectTool {
    services: Arc<dyn VpnToolServices>,
}

impl VpnDisconnectTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for VpnDisconnectTool {
    fn name(&self) -> &str {
        "VpnDisconnect"
    }

    fn description(&self) -> &str {
        "断开当前连接并恢复系统代理设置。已是未连接状态时为幂等成功。\n说「已经断开，网络恢复直连」。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::Write
    }

    fn input_schema(&self) -> Value {
        json!({ "type": "object", "properties": {}, "additionalProperties": false })
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> ToolResult {
        let outcome = match self.services.vpn_disconnect().await {
            Ok(data) => disconnect_outcome(data),
            Err(error) => disconnect_failure(error),
        };
        envelope::finish(ctx, "VpnDisconnect", outcome)
    }
}

/// 断开成功就是网络恢复直连；服务返回的 `RuntimeStatus` 原样透传给界面。
fn disconnect_outcome(data: Value) -> ToolOutcome {
    ToolOutcome::ok("已断开，网络恢复直连。", data).with_display(
        vec![Fact::with_params(
            FactKey::ConnectionState,
            json!({ "state": "restored" }),
        )],
        Changed::None,
    )
}

/// 撤销系统代理失败时**不能**说「已断开」：隧道可能还在跑，系统代理仍指着它。
fn disconnect_failure(error: anyhow::Error) -> ToolOutcome {
    let Some(service) = error.downcast_ref::<ServiceError>() else {
        return ToolOutcome::fail(AivpnError::new("INTERNAL", error.to_string()))
            .with_display(Vec::new(), Changed::Unknown);
    };
    let proxy_restore_failed = service
        .details
        .as_ref()
        .and_then(|details| details.get("reason"))
        .and_then(Value::as_str)
        == Some("proxy_restore_failed");
    if proxy_restore_failed {
        // `details.admin` 由后端 A2 批次产出；旧 Host 没有该字段时保持原文案，
        // 不要当死代码删掉（与 errorText.ts 的 proxyAdminFailure 注释同源）。
        let admin = service
            .details
            .as_ref()
            .and_then(|details| details.get("admin"))
            .and_then(Value::as_str);
        let mut mapped = AivpnError::new(
            &service.code,
            "没能断开：系统代理没有恢复，当前连接可能仍在运行",
        );
        mapped.retryable = service.retryable;
        let mut details = service.details.clone();
        let hint = match admin {
            Some("cancelled") => {
                Some("这次没有完成管理员授权，网络设置没有恢复，当前连接可能仍在运行，直接再试一次")
            }
            Some("timeout") => {
                Some("等待授权超时，网络设置没有恢复，当前连接可能仍在运行，直接再试一次")
            }
            _ => None,
        };
        if let (Some(hint), Some(Value::Object(map))) = (hint, details.as_mut()) {
            if !map.contains_key("hint") {
                map.insert("hint".to_string(), json!(hint));
            }
        }
        mapped.details = details;
        return ToolOutcome::fail(mapped)
            .with_display(Vec::new(), Changed::Unknown)
            .with_next(NextAction {
                label: "恢复网络".to_string(),
                tool: "NetRepair".to_string(),
                args: json!({ "action": "restore_direct" }),
            });
    }
    let mut mapped = AivpnError::new(&service.code, &service.message);
    mapped.retryable = service.retryable;
    mapped.details = service.details.clone();
    ToolOutcome::fail(mapped).with_display(Vec::new(), Changed::Unknown)
}
