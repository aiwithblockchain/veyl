use std::sync::Arc;

use async_trait::async_trait;
use claurst_tools::{PermissionLevel, Tool, ToolContext, ToolResult};
use serde_json::{json, Value};

use super::display::{Fact, FactKey};
use super::envelope::{self, AivpnError, ToolOutcome};
use super::services::VpnToolServices;

pub struct JobGetTool {
    services: Arc<dyn VpnToolServices>,
}

fn state_text(state: &str) -> &str {
    match state {
        "queued" => "排队中",
        "running" => "进行中",
        "succeeded" => "已完成",
        "failed" => "失败",
        "cancelled" => "已取消",
        other => other,
    }
}

fn stage_text(stage: &str) -> &str {
    match stage {
        "queued" => "排队",
        "downloading" => "下载中",
        "verifying" => "校验中",
        "unpacking" => "解包中",
        "installing" => "安装中",
        "done" => "完成",
        "failed" => "失败",
        "cancelled" => "已取消",
        other => other,
    }
}

/// 模型只读 content：状态、阶段、进度、消息与发起方都要在这里说全，且不出现 job_id。
fn job_content(data: &Value) -> String {
    let state = data.get("state").and_then(Value::as_str).unwrap_or("unknown");
    let state_label = state_text(state);
    let mut content = format!("任务{state_label}");

    if let Some(stage) = data.get("stage").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        let mut detail = stage_text(stage).to_string();
        if state == "running" {
            if let Some(progress) = data.get("progress").and_then(Value::as_f64) {
                if progress > 0.0 {
                    detail.push_str(&format!("，进度 {}%", (progress * 100.0).round() as u64));
                }
            }
        }
        // 终态的阶段名常与状态同义（failed/failed、cancelled/cancelled），不重复一遍。
        if detail != state_label {
            content.push_str(&format!("（{detail}）"));
        }
    }

    let message = if state == "failed" {
        data.get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .or_else(|| data.get("message").and_then(Value::as_str))
    } else {
        data.get("message").and_then(Value::as_str)
    };
    if let Some(message) = message.filter(|message| !message.is_empty() && *message != state_label) {
        content.push_str(&format!("：{message}"));
    }
    content.push('。');

    match data.get("origin").and_then(Value::as_str) {
        Some("agent") => content.push_str("（由 AI 发起）"),
        Some("ui") => content.push_str("（由用户发起）"),
        _ => {}
    }
    content
}

impl JobGetTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for JobGetTool {
    fn name(&self) -> &str {
        "JobGet"
    }

    fn description(&self) -> &str {
        "查询长任务（后台组件升级、安装、诊断）的状态、进度与发起方（origin）。\n说「进度」和阶段白话名；不出现 job id、stage 字段名。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::ReadOnly
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": { "job_id": { "type": "string" } },
            "required": ["job_id"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        let Some(job_id) = input.get("job_id").and_then(Value::as_str) else {
            return envelope::finish(
                ctx,
                "JobGet",
                ToolOutcome::fail(AivpnError::new("INVALID_ARGUMENT", "缺少 job_id 参数")),
            );
        };

        let outcome = match self.services.job_get(job_id).await {
            Ok(data) => {
                let state = data
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string();
                let mut facts = vec![Fact::with_params(
                    FactKey::JobState,
                    json!({ "state": state }),
                )];
                if let Some(progress) = data.get("progress").and_then(Value::as_f64) {
                    facts.push(Fact::with_params(
                        FactKey::JobProgress,
                        json!({ "percent": (progress * 100.0).round() as u64 }),
                    ));
                }
                ToolOutcome::ok(job_content(&data), data).with_facts(facts)
            }
            Err(error) => ToolOutcome::fail(AivpnError::new("NOT_FOUND", error.to_string())),
        };
        envelope::finish(ctx, "JobGet", outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(state: &str, stage: &str, progress: f64, message: Option<&str>, origin: &str) -> Value {
        json!({
            "job_id": "job-secret-1",
            "state": state,
            "stage": stage,
            "progress": progress,
            "message": message,
            "origin": origin,
        })
    }

    /// 模型直接转述这一段：阶段、进度、消息、发起方都要在，job_id 不能出现。
    #[test]
    fn job_content_reads_like_a_sentence_the_model_can_repeat() {
        let content = job_content(&job(
            "running",
            "downloading",
            0.42,
            Some("正在下载更新"),
            "ui",
        ));
        assert_eq!(
            content,
            "任务进行中（下载中，进度 42%）：正在下载更新。（由用户发起）"
        );
        assert!(!content.contains("job-secret-1"), "{content}");
    }

    #[test]
    fn a_failed_job_prefers_the_error_message() {
        // 真实失败路径：state = failed、stage = failed（`runtime/updates.rs`）。
        let data = json!({
            "state": "failed",
            "stage": "failed",
            "progress": 1.0,
            "message": "旧的说明",
            "error": { "message": "校验没通过" },
            "origin": "agent",
        });
        let content = job_content(&data);
        assert!(content.contains("任务失败：校验没通过。（由 AI 发起）"), "{content}");
        assert!(!content.contains("旧的说明"), "{content}");
    }

    #[test]
    fn a_cancelled_job_reads_as_cancelled() {
        let content = job_content(&job("cancelled", "cancelled", 0.0, Some("已取消"), "ui"));
        assert_eq!(content, "任务已取消。（由用户发起）");
    }

    #[test]
    fn a_queued_job_has_no_progress_and_unknown_values_stay_raw() {
        let content = job_content(&job("queued", "queued", 0.0, None, "ui"));
        assert!(content.starts_with("任务排队中（排队）。"), "{content}");
        assert!(!content.contains("进度"), "{content}");
        let unknown = job_content(&job("paused", "paused", 0.5, None, ""));
        // 未知值原样保留；状态与阶段同义时不重复写括号。
        assert_eq!(unknown, "任务paused。");
        assert!(!unknown.contains("发起"), "{unknown}");
    }
}
