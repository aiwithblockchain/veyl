use std::sync::Arc;

use async_trait::async_trait;
use claurst_tools::{PermissionLevel, Tool, ToolContext, ToolResult};
use serde_json::{json, Value};

use super::display::{Changed, Fact, FactKey};
use super::envelope::{self, AivpnError, ToolOutcome};
use super::services::VpnToolServices;

const DEEPSEEK_KEY_URL: &str = "https://platform.deepseek.com/api_keys";

const DEEPSEEK_KEY_STEPS: [&str; 4] = [
    "打开 DeepSeek 开放平台并登录",
    "进入 API Keys 页面，创建一个新的 Key",
    "复制以 sk- 开头的字符串",
    "粘贴到 Veyl 的输入框发送，我会帮你存进系统钥匙串",
];

/// content 必须自带 url 与步骤正文：模型只读得到 content，`data` 只给 UI。
fn setup_content() -> String {
    let mut lines = vec![format!("打开 {DEEPSEEK_KEY_URL} 按这几步拿 Key：")];
    for (index, step) in DEEPSEEK_KEY_STEPS.iter().enumerate() {
        lines.push(format!("{}. {step}", index + 1));
    }
    lines.join("\n")
}

pub struct DeepseekSetupKeyTool;

#[async_trait]
impl Tool for DeepseekSetupKeyTool {
    fn name(&self) -> &str {
        "DeepseekSetupKey"
    }

    fn description(&self) -> &str {
        "给出创建 DeepSeek API Key 的步骤。不打开浏览器，也不要代为注册或索要账号信息。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::ReadOnly
    }

    fn input_schema(&self) -> Value {
        json!({ "type": "object", "properties": {}, "additionalProperties": false })
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> ToolResult {
        envelope::finish(
            ctx,
            "DeepseekSetupKey",
            ToolOutcome::ok(
                setup_content(),
                json!({
                    "url": DEEPSEEK_KEY_URL,
                    "steps": DEEPSEEK_KEY_STEPS,
                    "key_prefix": "sk-"
                }),
            ),
        )
    }
}

pub struct DeepseekSaveKeyTool {
    services: Arc<dyn VpnToolServices>,
}

impl DeepseekSaveKeyTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for DeepseekSaveKeyTool {
    fn name(&self) -> &str {
        "DeepseekSaveKey"
    }

    fn description(&self) -> &str {
        "把用户提供的 DeepSeek API Key 存进系统钥匙串，并尽量验证一次。\
         返回结果不含 Key。验证不通过时要如实告诉用户「Key 可能无效」或「已保存但未验证」。\n不复述密钥，不说保存路径。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::Write
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "key": {
                    "type": "string",
                    "minLength": 20,
                    "maxLength": 200,
                    "sensitive": true
                }
            },
            "required": ["key"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> ToolResult {
        let Some(key) = input.get("key").and_then(Value::as_str) else {
            return envelope::finish(
                ctx,
                "DeepseekSaveKey",
                ToolOutcome::fail(AivpnError::new("INVALID_ARGUMENT", "缺少 key 参数"))
                    .with_changed(Changed::None),
            );
        };
        if key.len() < 20 || !key.starts_with("sk-") {
            return envelope::finish(
                ctx,
                "DeepseekSaveKey",
                ToolOutcome::fail(AivpnError::new(
                    "INVALID_ARGUMENT",
                    "Key 格式看起来不对，应以 sk- 开头",
                ))
                .with_changed(Changed::None),
            );
        }

        let outcome = match self.services.save_deepseek_key(key).await {
            Ok(data) => {
                let validation = data
                    .get("validation")
                    .and_then(Value::as_str)
                    .unwrap_or("unverified");
                let summary = match validation {
                    "ok" => "Key 已保存到系统钥匙串，并验证可用。",
                    "invalid" => "Key 已保存，但验证失败：这个 Key 无效，请检查后重发。",
                    _ => "Key 已保存，但当前无法联网验证，稍后可以再试。",
                };
                // 验证结果给机器值；界面按 result 选「可用 / 失败 / 暂时无法完成」。
                let result = match validation {
                    "ok" => "ok",
                    "invalid" => "invalid",
                    _ => "unknown",
                };
                ToolOutcome::ok(summary, data).with_display(
                    vec![Fact::with_params(
                        FactKey::DeepseekVerify,
                        json!({ "result": result }),
                    )],
                    Changed::None,
                )
            }
            Err(error) => ToolOutcome::fail(AivpnError::new("INTERNAL", error.to_string()))
                .with_changed(Changed::Unknown),
        };
        envelope::finish(ctx, "DeepseekSaveKey", outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 模型只读 content：url 与每一步正文都必须直接在正文里。
    #[test]
    fn setup_content_includes_the_url_and_every_step() {
        let content = setup_content();
        assert!(content.starts_with(&format!("打开 {DEEPSEEK_KEY_URL}")), "{content}");
        for (index, step) in DEEPSEEK_KEY_STEPS.iter().enumerate() {
            assert!(
                content.contains(&format!("{}. {step}", index + 1)),
                "缺少第 {} 步：{content}",
                index + 1
            );
        }
    }
}
