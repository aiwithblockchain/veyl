//! `ConfigSetMode`：在线切换接管方式（`system_proxy` ↔ `tun`）。
//!
//! 结构性约束：这条命令会**短暂断开当前连接**，所以必须由 Host 弹确认卡；
//! 模型只能发起，不能传 `confirm`、也不能代答。卡走既有 `AskUserQuestion`
//! 阻塞通道，未连接时不弹卡。工具只在用户明确要求换接管方式时调用。

use std::sync::Arc;

use async_trait::async_trait;
use claurst_tools::{PermissionLevel, Tool, ToolContext, ToolResult, UserQuestionEvent};
use serde_json::{json, Value};

use super::display::{Changed, Fact, FactKey};
use super::envelope::{self, AivpnError, NextAction, ToolOutcome};
use super::helper_guide;
use super::services::{ServiceError, VpnToolServices};
use crate::agent::questions;
use crate::tools::policy;

const KIND: &str = "config_set_mode_confirm";
const CONFIRM_OPTION: &str = "切换";
const CANCEL_OPTION: &str = "取消";

/// 界面与文案用词（tools.md §4.49）：只说 `Tun 模式` / `Proxy 模式`。
fn mode_label(mode: &str) -> &'static str {
    match mode {
        "tun" => "Tun 模式",
        "system_proxy" => "Proxy 模式",
        _ => "未识别",
    }
}

fn service_error(error: anyhow::Error) -> AivpnError {
    if let Some(service) = error.downcast_ref::<ServiceError>() {
        let mut mapped = AivpnError::new(&service.code, service.message.clone());
        mapped.retryable = service.retryable;
        if let Some(details) = service.details.clone() {
            mapped = mapped.with_details(details);
        }
        return mapped;
    }
    let text = error.to_string();
    match text.split_once(": ") {
        Some((code, message))
            if !code.is_empty()
                && code
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c == '_') =>
        {
            AivpnError::new(code, message)
        }
        _ => AivpnError::new("INTERNAL", text),
    }
}

fn invalid(reason: &str, message: &str) -> AivpnError {
    AivpnError::new("INVALID_ARGUMENT", message).with_details(json!({ "reason": reason }))
}

/// 等待以取消 / 超时结束时，在原权限错误上说明「连接与库都没动」。
fn wait_ended_error(error: anyhow::Error, outcome: helper_guide::WaitOutcome) -> AivpnError {
    let mut mapped = service_error(error);
    push_sentence(
        &mut mapped.message,
        match outcome {
            helper_guide::WaitOutcome::Timeout => "等待授权超时，接管方式没有改动。",
            _ => "已取消等待授权，接管方式没有改动。",
        },
    );
    mapped
}

/// 服务层要求确认时带回的上下文（`details` 里）。
struct ConfirmationRequest {
    config_id: String,
    mode: String,
    previous_mode: String,
}

fn confirmation_request(error: &anyhow::Error) -> Option<ConfirmationRequest> {
    let service = error.downcast_ref::<ServiceError>()?;
    let details = service.details.as_ref()?;
    if details.get("reason").and_then(Value::as_str) != Some("confirmation_required") {
        return None;
    }
    Some(ConfirmationRequest {
        config_id: details.get("config_id").and_then(Value::as_str)?.to_string(),
        mode: details.get("mode").and_then(Value::as_str)?.to_string(),
        previous_mode: details
            .get("previous_mode")
            .and_then(Value::as_str)?
            .to_string(),
    })
}

pub struct ConfigSetModeTool {
    services: Arc<dyn VpnToolServices>,
}

impl ConfigSetModeTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for ConfigSetModeTool {
    fn name(&self) -> &str {
        "ConfigSetMode"
    }

    fn description(&self) -> &str {
        "只在用户明确要求更换接管方式时调用（例如「让所有软件都走 VPN」「改回只让设了代理的软件走」）。\
         不得为了优化网络、不得在排障时顺手切换、不得在用户没提这件事时主动建议后自行执行。\
         会把接管方式在「Tun 模式」与「Proxy 模式」之间切换，可能短暂断开当前连接，Host 会弹确认卡。\
         切换会顺带应用这套配置其它待生效的改动（DNS、分流、节点集）。\n\
         说「Tun 模式」「Proxy 模式」；不出现 system_proxy。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::Execute
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "mode": { "type": "string", "enum": ["system_proxy", "tun"] }
            },
            "required": ["mode"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        let outcome = match self.run(input, ctx).await {
            Ok(outcome) => outcome,
            Err(error) => {
                let changed = error_changed(&error);
                let facts = error_facts(&error);
                let next = relink_action(&error);
                let summary = failure_summary(&error);
                let mut outcome = ToolOutcome::fail(error).with_display(facts, changed);
                outcome.summary = summary;
                if let Some(action) = next {
                    outcome = outcome.with_next(action);
                }
                outcome
            }
        };
        envelope::finish(ctx, "ConfigSetMode", outcome)
    }
}

impl ConfigSetModeTool {
    async fn run(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutcome, AivpnError> {
        let mode = parse_input(&input)?;
        // 权限等待绑定到这一轮请求：用户点 Stop 时由 `ai_cancel` 整轮收起。
        let scope = policy::current_request_id(&ctx.session_id);

        // 第一次不带确认：未连接时服务层直接执行，正在连（含启动窗口）时回
        // `confirmation_required`。门禁与「会不会断线」的判断都在服务层，工具不先查状态。
        match self
            .services
            .config_set_mode(None, &mode, false)
            .await
        {
            Ok(data) => Ok(self.success_outcome(&data)),
            Err(error) => {
                let Some(request) = confirmation_request(&error) else {
                    return Err(service_error(error));
                };
                self.ask_for_confirmation(ctx, &request).await?;
                let config_id = request.config_id.clone();
                let mode = request.mode.clone();
                match self
                    .services
                    .config_set_mode(Some(config_id.clone()), &mode, true)
                    .await
                {
                    Ok(data) => Ok(self.success_outcome(&data)),
                    // 权限类失败进入「发引导 → 等用户允许 → 重试一次」；
                    // 其它失败保留首次错误码，回滚结果由 details.restored 表达。
                    Err(error) => {
                        self.recover_helper_permission(error, &config_id, &mode, scope.as_deref())
                            .await
                    }
                }
            }
        }
    }

    async fn ask_for_confirmation(
        &self,
        ctx: &ToolContext,
        request: &ConfirmationRequest,
    ) -> Result<(), AivpnError> {
        let request_id = policy::current_request_id(&ctx.session_id).ok_or_else(|| {
            AivpnError::new("INTERNAL", "无法确定当前请求，接管方式没有切换")
        })?;

        let question = format!(
            "把接管方式从「{}」换成「{}」？会短暂断开当前连接，切换后自动重连。\n是否切换？",
            mode_label(&request.previous_mode),
            mode_label(&request.mode)
        );
        let details = json!({
            "config_id": request.config_id,
            "mode": request.mode,
            "previous_mode": request.previous_mode,
            "will_disconnect": true,
        });

        let (tx, rx) = tokio::sync::oneshot::channel();
        questions::register_with(
            &ctx.session_id,
            &request_id,
            UserQuestionEvent {
                question,
                options: Some(vec![CONFIRM_OPTION.to_string(), CANCEL_OPTION.to_string()]),
                reply_tx: tx,
            },
            Some(questions::QuestionExtras {
                kind: KIND,
                details,
                // 默认焦点必须是「取消」。
                default_index: 1,
                target_version: None,
                artifact_sha256: None,
            }),
        );

        // 确认等待不计入工具超时；questions 层 15 分钟后自动回空串。
        let answer = rx.await.unwrap_or_default();
        let approved = answer == CONFIRM_OPTION
            && questions::consume_mode_consent(
                &ctx.session_id,
                &request_id,
                &request.config_id,
                &request.mode,
            );
        if approved {
            return Ok(());
        }
        Err(AivpnError::new("CANCELLED", "用户取消了切换，接管方式没有改动")
            .with_details(json!({
                "config_id": request.config_id,
                "mode": request.mode,
                "previous_mode": request.previous_mode,
            })))
    }

    /// 权限类失败：发 `helper-guide-requested`（`source = "mode"`）并等待用户允许；
    /// 批准后以原参数重试一次。取消 / 超时返回原错误并说明「没有改动连接」；
    /// 非权限失败立即返回。`start` 返回过 None（检查时就绪）时直接重试。
    async fn recover_helper_permission(
        &self,
        error: anyhow::Error,
        config_id: &str,
        mode: &str,
        scope: Option<&str>,
    ) -> Result<ToolOutcome, AivpnError> {
        if !helper_guide::is_guideable(&error, self.services.as_ref()).await {
            return Err(service_error(error));
        }
        let readiness = helper_guide::ServicesReadiness(self.services.as_ref());
        let mut guide =
            helper_guide::start(helper_guide::Source::Mode, scope, &readiness).await;
        let waited = match guide.as_mut() {
            None => None,
            Some(guide) => Some(
                helper_guide::wait(guide, &readiness, helper_guide::WaitConfig::default()).await,
            ),
        };
        if let Some(outcome) = waited {
            if outcome != helper_guide::WaitOutcome::Approved {
                return Err(wait_ended_error(error, outcome));
            }
        }
        match self
            .services
            .config_set_mode(Some(config_id.to_string()), mode, true)
            .await
        {
            Ok(data) => Ok(self.success_outcome(&data)),
            Err(retry) => Err(service_error(retry)),
        }
    }

    fn success_outcome(&self, data: &Value) -> ToolOutcome {
        let mode = data.get("mode").and_then(Value::as_str).unwrap_or("");
        let label = mode_label(mode);
        let changed = data.get("changed").and_then(Value::as_bool).unwrap_or(false);
        let connected = data
            .get("connected")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mode_fact = mode_fact(mode);
        if !changed {
            let mut facts = Vec::new();
            facts.extend(mode_fact);
            return ToolOutcome::ok(format!("已经是「{label}」，没有改动。"), data.clone())
                .with_display(facts, Changed::None);
        }

        // 切换会重新生成 plan，顺带应用这套配置其它待生效的改动；文案不能承诺「只改了接管方式」。
        let summary = if connected {
            format!(
                "已切换到「{label}」，连接已恢复。切换会顺带应用这套配置其它待生效的改动（DNS、分流、节点集）。"
            )
        } else {
            format!("已换成「{label}」，下次连接生效。")
        };
        let mut facts = mode_fact;
        if connected {
            facts.push(Fact::with_params(
                FactKey::ConnectionState,
                json!({ "state": "restored" }),
            ));
        } else {
            facts.push(Fact::with_params(
                FactKey::ConnectionState,
                json!({ "state": "unchanged" }),
            ));
            facts.push(Fact::new(FactKey::EffectNextConnect));
        }
        ToolOutcome::ok(summary, data.clone()).with_display(facts, Changed::None)
    }
}

fn error_changed(error: &AivpnError) -> Changed {
    if error.code == "CANCELLED" {
        return Changed::None;
    }
    let restored = error
        .details
        .as_ref()
        .and_then(|details| details.get("restored"))
        .and_then(Value::as_bool);
    match restored {
        // 参数 / 前置条件类的拒绝根本没动过连接。
        None => Changed::None,
        Some(true) => Changed::Restored,
        Some(false) => Changed::Unknown,
    }
}

/// 失败正文：按回滚结果说清「回去了」还是「现在是断开」；可重试时给一句话。
fn failure_summary(error: &AivpnError) -> String {
    let mut text = error.message.clone();
    if let Some(details) = error.details.as_ref() {
        match details.get("restored").and_then(Value::as_bool) {
            Some(true) => {
                let previous = details
                    .get("previous_mode")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                push_sentence(
                    &mut text,
                    &format!("已回到原来的「{}」，连接已恢复。", mode_label(previous)),
                );
            }
            Some(false) => {
                // 回滚写成功但旧模式重启失败：库里已经是旧方式，不能还说「已改为新模式」。
                if details.get("changed").and_then(Value::as_bool) == Some(false) {
                    let previous = details
                        .get("previous_mode")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    push_sentence(
                        &mut text,
                        &format!(
                            "接管方式已回到「{}」，但连接没恢复，现在是断开状态。",
                            mode_label(previous)
                        ),
                    );
                } else {
                    let mode = details.get("mode").and_then(Value::as_str).unwrap_or("");
                    push_sentence(
                        &mut text,
                        &format!("当前是断开状态，接管方式已改为「{}」但未连上。", mode_label(mode)),
                    );
                }
            }
            None => {}
        }
    }
    if error.retryable {
        push_sentence(&mut text, "稍后可以重试一次。");
    }
    text
}

fn push_sentence(text: &mut String, sentence: &str) {
    if !text.is_empty() && !text.ends_with('。') {
        text.push('。');
    }
    text.push_str(sentence);
}

/// 失败后界面上的事实：最终方式与连接状态（回滚失败时尤其不能只说「失败」）。
fn error_facts(error: &AivpnError) -> Vec<Fact> {
    let Some(details) = error.details.as_ref() else {
        return Vec::new();
    };
    let restored = details.get("restored").and_then(Value::as_bool);
    let mode = details.get("mode").and_then(Value::as_str).unwrap_or("");
    let previous = details
        .get("previous_mode")
        .and_then(Value::as_str)
        .unwrap_or("");
    match restored {
        Some(true) => {
            let mut facts = mode_fact(previous);
            facts.push(Fact::with_params(
                FactKey::ConnectionState,
                json!({ "state": "restored" }),
            ));
            facts
        }
        Some(false) => {
            // 回滚写成功（changed=false）时库与界面都是旧方式；写失败才是新方式。
            let current = if details.get("changed").and_then(Value::as_bool) == Some(false) {
                previous
            } else {
                mode
            };
            let mut facts = mode_fact(current);
            facts.push(Fact::with_params(
                FactKey::ConnectionState,
                json!({ "state": "disconnected" }),
            ));
            facts
        }
        None => Vec::new(),
    }
}

/// `mode.current` 的枚举参数（契约值是 `tun` / `proxy`）。
fn mode_fact(mode: &str) -> Vec<Fact> {
    match mode {
        "tun" => vec![Fact::with_params(
            FactKey::ModeCurrent,
            json!({ "mode": "tun" }),
        )],
        "system_proxy" => vec![Fact::with_params(
            FactKey::ModeCurrent,
            json!({ "mode": "proxy" }),
        )],
        _ => Vec::new(),
    }
}

fn relink_action(error: &AivpnError) -> Option<NextAction> {
    let restored = error
        .details
        .as_ref()
        .and_then(|details| details.get("restored"))
        .and_then(Value::as_bool);
    if restored != Some(false) {
        return None;
    }
    Some(NextAction {
        label: "重新连接".to_string(),
        tool: "VpnConnect".to_string(),
        args: json!({}),
    })
}

fn parse_input(input: &Value) -> Result<String, AivpnError> {
    let Some(object) = input.as_object() else {
        return Err(invalid("invalid_payload", "参数必须是一个对象"));
    };
    // 没有 confirm：确认只能由 Host 的卡片完成（tools.md §4.49）。
    for key in object.keys() {
        if key != "mode" {
            return Err(invalid(
                "unknown_argument",
                &format!("不支持的参数 {key}；确认由界面卡片完成"),
            ));
        }
    }
    let mode = object
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("invalid_connect_mode", "缺少 mode"))?
        .to_string();
    if !matches!(mode.as_str(), "system_proxy" | "tun") {
        return Err(invalid("invalid_connect_mode", "只支持「Tun 模式」与「Proxy 模式」两种方式"));
    }
    Ok(mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_is_not_an_accepted_argument() {
        let error = parse_input(&json!({ "mode": "tun", "confirm": true })).unwrap_err();
        assert_eq!(error.code, "INVALID_ARGUMENT");
        assert_eq!(
            error.details.unwrap()["reason"],
            "unknown_argument"
        );
    }

    #[test]
    fn only_the_two_connection_modes_are_accepted() {
        for mode in ["vpn", "direct", ""] {
            let error = parse_input(&json!({ "mode": mode })).unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT", "{mode}");
        }
        assert_eq!(
            parse_input(&json!({ "mode": "tun" })).unwrap(),
            "tun".to_string()
        );
    }

    #[test]
    fn mode_labels_use_the_contract_words() {
        assert_eq!(mode_label("tun"), "Tun 模式");
        assert_eq!(mode_label("system_proxy"), "Proxy 模式");
        assert_eq!(mode_label("other"), "未识别");
    }

    #[test]
    fn a_cancelled_switch_reports_no_change() {
        let error = AivpnError::new("CANCELLED", "取消");
        assert_eq!(error_changed(&error), Changed::None);
    }

    /// 参数 / 前置条件错误没有动过连接：不能报 unknown。
    #[test]
    fn an_input_error_reports_no_change() {
        let error = AivpnError::new("PRECONDITION_FAILED", "缺少配置");
        assert_eq!(error_changed(&error), Changed::None);
    }

    /// 回滚成功说「回去了」，回滚失败说「现在是断开」；可重试时补一句。
    #[test]
    fn failure_content_explains_the_rollback_state() {
        let restored = AivpnError::new("PRECONDITION_FAILED", "重连失败").with_details(json!({
            "mode": "tun",
            "previous_mode": "system_proxy",
            "restored": true,
        }));
        assert_eq!(error_changed(&restored), Changed::Restored);
        let text = failure_summary(&restored);
        assert!(
            text.contains("已回到原来的「Proxy 模式」，连接已恢复。"),
            "{text}"
        );

        let mut stuck = AivpnError::new("PRECONDITION_FAILED", "重连失败").with_details(json!({
            "mode": "tun",
            "previous_mode": "system_proxy",
            "restored": false,
            "changed": true,
        }));
        stuck.retryable = true;
        assert_eq!(error_changed(&stuck), Changed::Unknown);
        let text = failure_summary(&stuck);
        assert!(
            text.contains("当前是断开状态，接管方式已改为「Tun 模式」但未连上。"),
            "{text}"
        );
        assert!(text.contains("稍后可以重试一次。"), "{text}");
    }

    /// 回滚写成功但旧模式重启失败：库与事实都是旧方式，正文不能说成新模式。
    #[test]
    fn a_failed_restart_after_rollback_reports_the_previous_mode() {
        let error = AivpnError::new("PRECONDITION_FAILED", "旧模式也起不来").with_details(json!({
            "mode": "tun",
            "previous_mode": "system_proxy",
            "restored": false,
            "changed": false,
            "connected": false,
        }));
        assert_eq!(error_changed(&error), Changed::Unknown);
        let text = failure_summary(&error);
        assert!(
            text.contains("接管方式已回到「Proxy 模式」，但连接没恢复，现在是断开状态。"),
            "{text}"
        );
        let facts = error_facts(&error);
        assert!(
            facts.contains(&Fact::with_params(
                FactKey::ModeCurrent,
                json!({ "mode": "proxy" })
            )),
            "{facts:?}"
        );
        assert!(
            !facts.contains(&Fact::with_params(
                FactKey::ModeCurrent,
                json!({ "mode": "tun" })
            )),
            "{facts:?}"
        );
    }

    /// 回滚写入失败（changed=true）：库是新方式，事实与正文都说新模式。
    #[test]
    fn a_failed_rollback_write_reports_the_new_mode() {
        let error = AivpnError::new("PRECONDITION_FAILED", "写不回去").with_details(json!({
            "mode": "tun",
            "previous_mode": "system_proxy",
            "restored": false,
            "changed": true,
        }));
        let facts = error_facts(&error);
        assert!(
            facts.contains(&Fact::with_params(
                FactKey::ModeCurrent,
                json!({ "mode": "tun" })
            )),
            "{facts:?}"
        );
    }

    #[test]
    fn a_failed_rollback_is_reported_as_unknown_not_restored() {
        let error = AivpnError::new("PRECONDITION_FAILED", "x").with_details(json!({
            "mode": "tun",
            "previous_mode": "system_proxy",
            "restored": false,
        }));
        assert_eq!(error_changed(&error), Changed::Unknown);
        assert_eq!(relink_action(&error).unwrap().tool, "VpnConnect");
        let facts = error_facts(&error);
        assert!(
            facts.contains(&Fact::with_params(
                FactKey::ModeCurrent,
                json!({ "mode": "tun" })
            )),
            "{facts:?}"
        );
        assert!(
            facts.contains(&Fact::with_params(
                FactKey::ConnectionState,
                json!({ "state": "disconnected" })
            )),
            "{facts:?}"
        );
    }
}
