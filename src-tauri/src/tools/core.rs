use std::sync::Arc;

use async_trait::async_trait;
use claurst_tools::{PermissionLevel, Tool, ToolContext, ToolResult};
use serde_json::{json, Value};

use super::display::{Fact, FactKey};
use super::envelope::{self, AivpnError, ToolOutcome};
use super::services::VpnToolServices;

pub struct CoreListVersionsTool {
    services: Arc<dyn VpnToolServices>,
}

impl CoreListVersionsTool {
    pub fn new(services: Arc<dyn VpnToolServices>) -> Self {
        Self { services }
    }
}

#[async_trait]
impl Tool for CoreListVersionsTool {
    fn name(&self) -> &str {
        "CoreListVersions"
    }

    fn description(&self) -> &str {
        "列出已安装和可安装的后台组件版本。"
    }

    fn permission_level(&self) -> PermissionLevel {
        PermissionLevel::ReadOnly
    }

    fn input_schema(&self) -> Value {
        json!({ "type": "object", "properties": {}, "additionalProperties": false })
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> ToolResult {
        let outcome = match self.services.core_list_versions().await {
            Ok(data) => {
                let facts = version_facts(&data);
                ToolOutcome::ok(summarise_versions(&data), data).with_facts(facts)
            }
            Err(error) => ToolOutcome::fail(AivpnError::new("INTERNAL", error.to_string())),
        };
        envelope::finish(ctx, "CoreListVersions", outcome)
    }
}

fn version_facts(data: &Value) -> Vec<Fact> {
    let installed = data
        .get("installed")
        .and_then(Value::as_array)
        .map(|items| items.len())
        .unwrap_or(0);
    let mut facts = Vec::new();
    if let Some(active) = data
        .get("active_version")
        .and_then(Value::as_str)
        .filter(|active| !active.is_empty())
    {
        facts.push(Fact::with_params(
            FactKey::CoreActiveVersion,
            json!({ "version": active }),
        ));
    } else if installed > 0 {
        // 启动时会把随包版本记为 active；有安装记录却没有 active，就是没激活。
        facts.push(Fact::new(FactKey::CoreNoActive));
    }
    facts.push(Fact::with_params(
        FactKey::CoreInstalledCount,
        json!({ "count": installed }),
    ));
    if let Some(latest) = data
        .get("available")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("version"))
        .and_then(Value::as_str)
    {
        facts.push(Fact::with_params(
            FactKey::CoreLatestVersion,
            json!({ "version": latest }),
        ));
    }
    facts
}


/// 把版本清单渲染成模型可直接引用的形式。
/// 只写计数的话，模型连「现在用的是哪个版本」都不知道，诊断只能靠猜。
fn summarise_versions(data: &Value) -> String {
    let installed: Vec<&str> = data
        .get("installed")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("version").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();

    let available: Vec<(&str, &str)> = data
        .get("available")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let version = item.get("version").and_then(Value::as_str)?;
                    let channel = item
                        .get("channel")
                        .and_then(Value::as_str)
                        .unwrap_or("stable");
                    Some((version, channel))
                })
                .collect()
        })
        .unwrap_or_default();

    let mut lines = Vec::new();
    // 启动时会把随包版本记为 active；没有 active 时，有安装记录是「没激活」，没有安装记录是还在走随包。
    match data
        .get("active_version")
        .and_then(Value::as_str)
        .filter(|version| !version.is_empty())
    {
        Some(version) => lines.push(format!("当前生效：{version}")),
        None if installed.is_empty() => lines.push("当前生效：随包版本".to_string()),
        None => lines.push("当前生效：没有激活版本（使用随包版本）".to_string()),
    }
    if installed.is_empty() {
        lines.push("已安装：无".to_string());
    } else {
        lines.push(format!("已安装：{}", installed.join("、")));
    }

    if available.is_empty() {
        lines.push("可安装：无（内置清单里没有当前平台可用的版本）".to_string());
        if !installed.is_empty() {
            lines.push("已安装的版本可以直接用 VpnConnect 连接。".to_string());
        }
    } else {
        lines.push("可安装：".to_string());
        for (version, channel) in &available {
            lines.push(format!("- {version} ({channel})"));
        }
        // 升级只能在用户明确要求时发起：可以用 CoreUpgrade（会弹确认卡），
        // 也可以让用户到「设置 › 高级 › 更新与诊断 › 连接程序」手动操作。
        lines.push(
            "用户明确要求更新后台组件时，可用 CoreUpgrade（会先弹确认卡并等待用户选「升级」）；\
也可以提示用户到「设置 › 高级 › 更新与诊断 › 连接程序」手动操作。"
                .to_string(),
        );
    }

    lines.join("\n")
}

#[cfg(test)]
mod version_summary_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_empty_active_version_is_not_invented() {
        // 有安装记录却没有 active：说「未激活」，不编一个版本号。
        let facts = version_facts(&json!({
            "active_version": null,
            "installed": [{ "version": "1.14.4", "state": "installed" }],
            "available": []
        }));
        assert!(
            facts.contains(&Fact::new(FactKey::CoreNoActive)),
            "{facts:?}"
        );

        // 没有任何安装记录时保持省略，不写 null / 假版本。
        let facts = version_facts(&json!({
            "active_version": null,
            "installed": [],
            "available": []
        }));
        assert!(
            !facts
                .iter()
                .any(|fact| matches!(fact.key, FactKey::CoreActiveVersion | FactKey::CoreNoActive)),
            "{facts:?}"
        );
    }

    #[test]
    fn an_active_version_is_the_first_fact() {
        let facts = version_facts(&json!({
            "active_version": "1.14.4",
            "installed": [{ "version": "1.14.4", "state": "active" }],
            "available": [{ "version": "1.15.0" }]
        }));
        assert_eq!(
            facts[0],
            Fact::with_params(FactKey::CoreActiveVersion, json!({ "version": "1.14.4" }))
        );
    }

    #[test]
    fn lists_versions_instead_of_counting_them() {
        let data = json!({
            "active_version": null,
            "installed": [],
            "available": [
                { "version": "1.14.4", "channel": "stable" },
                { "version": "1.13.0", "channel": "stable" }
            ]
        });

        let text = summarise_versions(&data);
        assert!(text.starts_with("当前生效：随包版本\n"), "{text}");
        assert!(text.contains("已安装：无"), "{text}");
        assert!(text.contains("- 1.14.4 (stable)"), "{text}");
        assert!(text.contains("- 1.13.0 (stable)"), "{text}");
        // 升级只能在用户明确要求时发起，且必须经过确认卡。
        assert!(
            text.contains("设置 › 高级 › 更新与诊断 › 连接程序"),
            "{text}"
        );
        assert!(text.contains("CoreUpgrade"), "{text}");
        assert!(!text.contains("运行库"), "{text}");
        assert!(!text.contains("CoreInstall"), "{text}");
    }

    /// 生效版本要在正文第一行，模型只看 content 看不到 facts。
    #[test]
    fn the_active_version_leads_the_summary() {
        let text = summarise_versions(&json!({
            "active_version": "1.14.4",
            "installed": [{ "version": "1.14.4", "state": "active" }],
            "available": []
        }));
        assert!(text.starts_with("当前生效：1.14.4\n"), "{text}");
    }

    /// 没有 active 就是还在用随包版本，不编版本号。
    #[test]
    fn without_active_the_bundled_version_is_in_effect() {
        let text = summarise_versions(&json!({
            "active_version": null,
            "installed": [],
            "available": []
        }));
        assert!(text.starts_with("当前生效：随包版本\n"), "{text}");
    }

    /// 有安装记录却没有激活版本：正文说清是「没激活」，facts 也不能出现空版本号。
    #[test]
    fn installed_but_inactive_says_no_active_version() {
        let data = json!({
            "active_version": "",
            "installed": [{ "version": "1.14.4", "state": "installed" }],
            "available": []
        });
        let text = summarise_versions(&data);
        assert!(
            text.starts_with("当前生效：没有激活版本（使用随包版本）\n"),
            "{text}"
        );

        let facts = version_facts(&data);
        assert!(
            facts.iter().all(|fact| fact
                .params
                .as_ref()
                .and_then(|params| params.get("version"))
                != Some(&json!(""))),
            "facts 不能带空版本：{facts:?}"
        );
        assert!(
            !facts
                .iter()
                .any(|fact| fact.key == FactKey::CoreActiveVersion),
            "{facts:?}"
        );
        assert!(
            facts.contains(&Fact::new(FactKey::CoreNoActive)),
            "{facts:?}"
        );
    }

    #[test]
    fn shows_installed_versions_when_there_are_any() {
        let data = json!({
            "installed": [{ "version": "1.14.4", "state": "active" }],
            "available": [{ "version": "1.14.4", "channel": "stable" }]
        });
        let text = summarise_versions(&data);
        assert!(text.contains("已安装：1.14.4"), "{text}");
        assert!(
            text.contains("设置 › 高级 › 更新与诊断 › 连接程序"),
            "{text}"
        );
        assert!(!text.contains("运行库"), "{text}");
        assert!(!text.contains("CoreInstall"), "{text}");
    }

    #[test]
    fn an_empty_catalog_still_says_what_to_do_next() {
        let data = json!({
            "installed": [{ "version": "1.14.4", "state": "active" }],
            "available": []
        });
        let text = summarise_versions(&data);
        assert!(text.contains("可安装：无"), "{text}");
        assert!(text.contains("VpnConnect"), "{text}");
    }
}
