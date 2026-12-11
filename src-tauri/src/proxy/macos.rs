use super::macos_wire;
use super::{ApplyAttempt, PlatformProxy, Prompt};
use crate::runtime::{RuntimeError, RuntimeResult};

pub struct MacProxy;

impl PlatformProxy for MacProxy {
    fn platform(&self) -> &'static str {
        "macos"
    }

    fn capture(&self) -> RuntimeResult<serde_json::Value> {
        macos_wire::capture().map_err(RuntimeError::Proxy)
    }

    fn apply(&self, port: u16, prompt: Prompt) -> ApplyAttempt {
        // Ask：用户主动连接时，写系统代理被「需要管理员」拒绝就弹 macOS 授权框。
        let outcome = macos_wire::apply(port, prompt);
        ApplyAttempt {
            written: outcome.written,
            result: outcome.result.map_err(RuntimeError::Proxy),
        }
    }

    fn restore(&self, payload: &serde_json::Value, prompt: Prompt) -> RuntimeResult<()> {
        macos_wire::restore(payload, prompt).map_err(RuntimeError::Proxy)
    }

    fn current(&self) -> RuntimeResult<Option<String>> {
        macos_wire::current().map_err(RuntimeError::Proxy)
    }

    fn active_endpoints(&self) -> RuntimeResult<Vec<String>> {
        macos_wire::active_endpoints().map_err(RuntimeError::Proxy)
    }

    fn original_endpoint(&self, payload: &serde_json::Value) -> Option<String> {
        macos_wire::original_endpoint(payload)
    }
}

/// helper 路径执行器的失败分类。
///
/// `Timeout` 是**未知**，不是「不支持」：命令可能仍在 helper 里执行，
/// 调用方既不能改用直连路径重写（两批 networksetup 会交错），也不能据此
/// 判定 helper 不支持 `proxy_exec`——那只能由空批探测的 `bad_request` 判定。
#[allow(dead_code)] // 2c 由 MacProxy 接线后使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperExecError {
    /// 等回复超时：写了几条未知。
    Timeout,
    /// helper 明确失败或执行中途失败，条数由 helper 回包给出。
    Failed { written: usize, message: String },
}

/// helper 路径的批量执行器接口（2c 才注入真实 backend，本批不接线）。
///
/// `call` 收到序列化后的 `{"commands":[...]}` UTF-8 字节，返回 helper 实际
/// 执行成功的条数。超时按「整批可能都写了」保守上报，让调用方保留备份
/// 并走还原，而不是当成首次写入失败把备份作废。
#[allow(dead_code)] // 2c 由 MacProxy 接线后使用。
pub fn helper_batch_executor<F>(
    mut call: F,
) -> impl FnMut(&[Vec<String>]) -> macos_wire::BatchReply
where
    F: FnMut(&[u8]) -> Result<u32, HelperExecError>,
{
    move |commands| {
        let payload = serde_json::json!({ "commands": commands }).to_string();
        match call(payload.as_bytes()) {
            Ok(written) => macos_wire::BatchReply {
                ok: true,
                written: written as usize,
                error: None,
            },
            Err(HelperExecError::Timeout) => macos_wire::BatchReply {
                ok: false,
                written: commands.len(),
                error: Some(
                    "等待后台组件回复超时：命令可能仍在执行，请稍后刷新状态再操作".to_string(),
                ),
            },
            Err(HelperExecError::Failed { written, message }) => macos_wire::BatchReply {
                ok: false,
                written: written.min(commands.len()),
                error: Some(message),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands() -> Vec<Vec<String>> {
        vec![
            vec![
                "-setwebproxy".into(),
                "Wi-Fi".into(),
                "127.0.0.1".into(),
                "7890".into(),
            ],
            vec!["-setwebproxystate".into(), "Wi-Fi".into(), "on".into()],
        ]
    }

    #[test]
    fn a_successful_helper_batch_reports_the_written_count() {
        let mut seen = Vec::new();
        let mut exec = helper_batch_executor(|payload: &[u8]| {
            seen.push(payload.to_vec());
            Ok(2)
        });
        let reply = exec(&commands());
        assert_eq!(
            reply,
            macos_wire::BatchReply {
                ok: true,
                written: 2,
                error: None,
            }
        );
        // 执行器还持有 seen 的可变借用，读之前先析构。
        drop(exec);
        // 发给 helper 的必须是 {"commands":[...]}。
        let value: serde_json::Value = serde_json::from_slice(&seen[0]).unwrap();
        assert_eq!(value["commands"][1][0], "-setwebproxystate");
    }

    #[test]
    fn a_helper_failure_keeps_the_written_count_and_message() {
        let mut exec = helper_batch_executor(|_: &[u8]| {
            Err(HelperExecError::Failed {
                written: 1,
                message: "系统拒绝了代理设置参数".into(),
            })
        });
        let reply = exec(&commands());
        assert!(!reply.ok);
        assert_eq!(reply.written, 1);
        assert_eq!(reply.error.as_deref(), Some("系统拒绝了代理设置参数"));
    }

    #[test]
    fn a_helper_timeout_is_conservatively_reported_as_everything_written() {
        let mut exec = helper_batch_executor(|_: &[u8]| Err(HelperExecError::Timeout));
        let reply = exec(&commands());
        assert!(!reply.ok);
        // 超时不知道写了几条：按整批都写了上报，调用方保留备份并还原，
        // 绝不能当成「首写即失败」把备份作废。
        assert_eq!(reply.written, commands().len());
        assert!(reply.error.unwrap().contains("可能仍在执行"));
    }

    #[test]
    fn a_helper_failure_cannot_report_more_written_than_sent() {
        let mut exec = helper_batch_executor(|_: &[u8]| {
            Err(HelperExecError::Failed {
                written: 99,
                message: "boom".into(),
            })
        });
        assert_eq!(exec(&commands()).written, 2);
    }
}
