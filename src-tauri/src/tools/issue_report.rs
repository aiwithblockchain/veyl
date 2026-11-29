use std::sync::Arc;

use async_trait::async_trait;
use claurst_tools::{PermissionLevel, Tool, ToolContext, ToolResult};
use serde_json::{json, Value};

use super::display::{Changed, DisplayAction, Fact, FactKey};
use super::envelope::{self, AivpnError, ToolOutcome};
use super::services::{ServiceError, VpnToolServices};

/// 卡片事实里的保存位置：折叠成 `~`；折叠不了就不显示这一行（绝不回退绝对路径）。
fn display_location(dir: &str) -> Option<String> {
    // `data.report_dir` 已经是折叠后的形式（`~/…` 或目录名），不要再折一次：
    // 对 `~/…` 再调 `fold_home` 既匹配不上绝对 home，也可能切在多字节字符中间。
    if dir.starts_with('~') || (!dir.contains('/') && !dir.contains('\\')) {
        Some(dir.to_string())
    } else {
        crate::reports::fold_home(dir)
    }
}

pub struct IssueReportTool {
    services: Arc<dyn VpnToolServices>,
}

/// 收集阶段的 content：模型看不到 `data`，报告目录、日志行号、检查项与域名范围都要写全。
fn collection_content(data: &Value) -> String {
    let dir = data
        .get("report_dir")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let materials = data.get("materials");
    let logs: Vec<&Value> = materials
        .and_then(|materials| materials.get("logs"))
        .and_then(Value::as_array)
        .map(|items| items.iter().collect())
        .unwrap_or_default();
    let checks: Vec<&Value> = materials
        .and_then(|materials| materials.get("checks"))
        .and_then(Value::as_array)
        .map(|items| items.iter().collect())
        .unwrap_or_default();
    let domains = materials
        .and_then(|materials| materials.get("domains_included"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut lines = vec![format!("报告目录：{dir}")];
    if logs.is_empty() {
        lines.push("没有可用的日志".to_string());
    } else {
        // 只给行号区间，不贴日志正文：第二阶段按 日志/<文件>:<行号> 引用。
        for log in &logs {
            let name = log.get("name").and_then(Value::as_str).unwrap_or("-");
            let start = log.get("start_line").and_then(Value::as_u64).unwrap_or(1);
            let count = log
                .get("lines")
                .and_then(Value::as_array)
                .map(|lines| lines.len() as u64)
                .unwrap_or(0);
            let total = log
                .get("total_lines")
                .and_then(Value::as_u64)
                .unwrap_or(count);
            let end = start.saturating_add(count.saturating_sub(1));
            if count == 0 {
                lines.push(format!("日志/{name}: 没有可用行（共 {total} 行）"));
            } else {
                lines.push(format!(
                    "日志/{name}: 第 {start}–{end} 行（共 {total} 行）"
                ));
            }
        }
    }

    let failed: Vec<&str> = checks
        .iter()
        .filter(|check| check.get("status").and_then(Value::as_str) == Some("failed"))
        .filter_map(|check| check.get("name").and_then(Value::as_str))
        .collect();
    if checks.is_empty() {
        lines.push("没有检查结果".to_string());
    } else if failed.is_empty() {
        lines.push(format!("检查项全部通过（共 {} 项）", checks.len()));
    } else {
        let shown: Vec<&str> = failed.iter().take(5).copied().collect();
        let mut names = shown.join("、");
        if failed.len() > 5 {
            names.push_str(&format!(" 等 {} 项", failed.len() - 5));
        }
        lines.push(format!(
            "检查项 {}/{} 未通过：{names}",
            failed.len(),
            checks.len()
        ));
    }

    lines.push(format!(
        "报告{}访问过的域名",
        if domains { "包含" } else { "不包含" }
    ));
    lines.join("\n")
}

impl IssueReportTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

fn service_error(error: anyhow::Error) -> AivpnError {
    if let Some(service) = error.downcast_ref::<ServiceError>() {
        let mut mapped = AivpnError::new(&service.code, &service.message);
        mapped.details = service.details.clone();
        return mapped;
    }
    AivpnError::new("INTERNAL", error.to_string())
}

#[async_trait]
impl Tool for IssueReportTool {
    fn name(&self) -> &str {
        "IssueReport"
    }

    fn description(&self) -> &str {
        "把当前现场整理成一份脱敏的问题报告，放在用户桌面上的文件夹里。\
两阶段：不带 report_markdown 是收集材料（返回脱敏摘要与日志行号）；\
带 report_markdown 是写入报告（只覆盖本会话目录里的 报告.md）。\
不改配置、不碰网络，只写这一个固定目录；没有、也不接受任何路径参数。\
日志行号用 materials.logs[].start_line + 下标引用，格式 日志/<文件名>:<行号>。\n\
写报告时第一句必须原样说出：「报告只保存在你的电脑上；生成时，脱敏后的日志会发给你配置的 AI 服务。要不要把它发出去，由你决定。」\
报告结构固定：# 问题报告 / ## 现象 / ## 环境 / ## 时间线 / ## 可疑点 / ## 下一步建议；\
每条可疑点至少引用一处 日志/<文件>:<行号> 或 现场.json:<字段>，没有证据的判断不写。"
    }

    fn permission_level(&self) -> PermissionLevel {
        // 会写盘：不能声明成只读，否则未来的只读快速通道会绕过检查。
        PermissionLevel::Write
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "log_lines": { "type": "integer", "minimum": 40, "maximum": 400, "default": 200 },
                "include_domains": {
                    "type": "boolean",
                    "description": "省略表示遵循用户的隐私设置；显式传 false 才是主动收窄。"
                },
                "report_markdown": { "type": "string", "maxLength": 131072 }
            },
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        let parsed = match crate::reports::parse_input(&input) {
            Ok(parsed) => parsed,
            Err(reason) => {
                let error = AivpnError::new(
                    "INVALID_ARGUMENT",
                    "这次调用的参数不对（没有路径、日志行数 40–400）。",
                )
                .with_details(json!({ "reason": reason }));
                return envelope::finish(ctx, "IssueReport", ToolOutcome::fail(error));
            }
        };

        let outcome = match self
            .services
            .issue_report(&ctx.session_id, parsed)
            .await
        {
            Ok(data) => {
                let written = data.get("phase").and_then(Value::as_str) == Some("written");
                let report_id = data
                    .get("report_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let dir = data
                    .get("report_dir")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let log_count = data
                    .get("files")
                    .and_then(Value::as_array)
                    .map(|files| {
                        files
                            .iter()
                            .filter(|file| {
                                file.get("name")
                                    .and_then(Value::as_str)
                                    .is_some_and(|name| name.starts_with("日志/"))
                                    && file.get("missing") != Some(&Value::Bool(true))
                            })
                            .count()
                    })
                    .unwrap_or(0);
                let mut outcome = ToolOutcome::ok(
                    if written {
                        "问题报告已生成。".to_string()
                    } else {
                        collection_content(&data)
                    },
                    data,
                )
                .with_display(
                    {
                        let mut facts = Vec::new();
                        if let Some(path) = display_location(&dir) {
                            facts.push(Fact::with_params(
                                FactKey::ReportLocation,
                                json!({ "path": path }),
                            ));
                        }
                        facts.push(Fact::with_params(
                            FactKey::ReportLogCount,
                            json!({ "count": log_count }),
                        ));
                        facts
                    },
                    Changed::None,
                );
                // 收集阶段也带动作：AI 写报告失败时，用户仍要能打开文件夹 / 发邮件。
                let _ = written;
                outcome.display.actions = vec![
                    DisplayAction::RevealReportDir {
                        report_id: report_id.clone(),
                    },
                    DisplayAction::ComposeReportMail { report_id },
                ];
                outcome
            }
            Err(error) => ToolOutcome::fail(service_error(error)),
        };
        envelope::finish(ctx, "IssueReport", outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_location_accepts_folded_and_bare_names() {
        assert_eq!(
            display_location("~/Desktop/Veyl 问题报告/2026-11-12-1530").as_deref(),
            Some("~/Desktop/Veyl 问题报告/2026-11-12-1530")
        );
        assert_eq!(
            display_location("2026-11-12-1530").as_deref(),
            Some("2026-11-12-1530")
        );
        // 不在主目录下的绝对路径：折叠不了就不显示，绝不再暴露绝对路径。
        assert!(display_location("/definitely/not/home/x").is_none());
    }

    fn collected_data() -> Value {
        json!({
            "report_id": "rpt-1",
            "report_dir": "~/Desktop/Veyl 问题报告/2026-11-29-1000",
            "phase": "collected",
            "files": [
                { "name": "日志/sing-box.log", "bytes": 10, "lines": 5,
                  "truncated": false, "missing": false }
            ],
            "materials": {
                "runtime": {},
                "checks": [
                    { "name": "app.process_alive", "status": "ok" },
                    { "name": "network.exit_ip", "status": "failed" },
                    { "name": "system.proxy_services", "status": "skipped" }
                ],
                "logs": [
                    { "name": "sing-box.log", "start_line": 10,
                      "lines": ["a", "b", "c", "d", "e"], "total_lines": 200 }
                ],
                "domains_included": false
            }
        })
    }

    /// 模型只读 content：第二阶段要写日志行号与检查项，都必须在收集阶段给出。
    #[test]
    fn collection_content_carries_the_facts_needed_for_the_report() {
        let content = collection_content(&collected_data());
        assert!(
            content.starts_with("报告目录：~/Desktop/Veyl 问题报告/2026-11-29-1000"),
            "{content}"
        );
        assert!(
            content.contains("日志/sing-box.log: 第 10–14 行（共 200 行）"),
            "{content}"
        );
        assert!(
            content.contains("检查项 1/3 未通过：network.exit_ip"),
            "{content}"
        );
        assert!(content.contains("报告不包含访问过的域名"), "{content}");
        assert!(!content.contains("\na\n"), "日志正文不能进 content：{content}");
    }

    #[test]
    fn collection_content_says_when_nothing_failed_and_no_logs() {
        let data = json!({
            "report_dir": "2026-11-29-1000",
            "materials": {
                "checks": [{ "name": "app.process_alive", "status": "ok" }],
                "logs": [],
                "domains_included": true
            }
        });
        let content = collection_content(&data);
        assert!(content.contains("没有可用的日志"), "{content}");
        assert!(content.contains("检查项全部通过（共 1 项）"), "{content}");
        assert!(content.contains("报告包含访问过的域名"), "{content}");
    }

    #[test]
    fn collection_content_handles_an_empty_log_and_no_checks() {
        let data = json!({
            "report_dir": "rpt",
            "materials": {
                "checks": [],
                "logs": [{ "name": "sing-box.log", "start_line": 1, "lines": [], "total_lines": 0 }],
                "domains_included": false
            }
        });
        let content = collection_content(&data);
        assert!(
            content.contains("日志/sing-box.log: 没有可用行（共 0 行）"),
            "{content}"
        );
        assert!(content.contains("没有检查结果"), "{content}");
    }

    #[test]
    fn collection_content_lists_at_most_five_failed_checks() {
        let checks: Vec<Value> = (0..7)
            .map(|index| json!({ "name": format!("check{index}"), "status": "failed" }))
            .collect();
        let data = json!({
            "report_dir": "rpt",
            "materials": { "checks": checks, "logs": [], "domains_included": false }
        });
        let content = collection_content(&data);
        assert!(
            content.contains("检查项 7/7 未通过：check0、check1、check2、check3、check4 等 2 项"),
            "{content}"
        );
    }
}
