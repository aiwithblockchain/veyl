//! macOS 系统代理：把 `macos_wire` 的读写包成 App 使用的后端。

use serde_json::Value;

use super::guard::GuardBackend;
use super::macos_wire;
use super::{ApplyAttempt, Prompt};

pub struct MacProxy;

/// helper 路径执行器的失败分类。
///
/// `Timeout` 是**未知**，不是「不支持」：命令可能仍在 helper 里执行，
/// 调用方既不能改用直连路径重写（两批 networksetup 会交错），也不能据此
/// 判定 helper 不支持 `proxy_exec`——那只能由空批探测的 `bad_request` 判定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperExecError {
    /// 等回复超时：写了几条未知。
    Timeout,
    /// helper 明确失败或执行中途失败，条数由调用方给的已写条数决定。
    Failed { written: usize, message: String },
}

/// helper 路径的批量执行器：把命令批序列化成 `{"commands":[...]}` 交给
/// `proxy_exec`，再把结果折成 `BatchReply`。
///
/// 超时按「整批可能都写了」保守上报，让调用方保留备份并走还原，而不是
/// 当成首次写入失败把备份作废。
pub(crate) fn helper_batch_executor<F>(mut call: F) -> impl FnMut(&[Vec<String>]) -> macos_wire::BatchReply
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

impl MacProxy {
    pub fn capture(&self) -> Result<Value, String> {
        macos_wire::capture()
    }

    pub fn apply(&self, port: u16, prompt: Prompt) -> ApplyAttempt {
        let outcome = macos_wire::apply(port, prompt);
        ApplyAttempt {
            written: outcome.written,
            result: outcome.result,
        }
    }

    pub fn restore(&self, payload: &Value, prompt: Prompt) -> Result<(), String> {
        macos_wire::restore(payload, prompt)
    }

    pub fn current(&self) -> Result<Option<String>, String> {
        macos_wire::current()
    }

    pub fn active_endpoints(&self) -> Result<Vec<String>, String> {
        macos_wire::active_endpoints()
    }

    pub fn original_endpoint(&self, payload: &Value) -> Option<String> {
        macos_wire::original_endpoint(payload)
    }

    pub fn clear_stale_endpoints(&self, prompt: Prompt) -> Result<usize, String> {
        macos_wire::clear_stale_endpoints(crate::proxy_ports::MIXED_PORT_RANGE, prompt)
    }
}

/// 看门狗二进制与 App 共用同一套判定；这里把 macos_wire 接进 `GuardBackend`。
/// 看门狗是 LaunchAgent，没有可见窗口，绝不弹授权框。
impl GuardBackend for MacProxy {
    fn current(&self) -> Result<Option<String>, String> {
        macos_wire::current()
    }

    fn endpoint_in_use(&self, endpoint: &str) -> Result<bool, String> {
        Ok(macos_wire::active_endpoints()?
            .iter()
            .any(|value| value == endpoint))
    }

    fn restore(&self, payload: &Value) -> Result<(), String> {
        macos_wire::restore(payload, Prompt::Never)
    }

    fn original_endpoint(&self, payload: &Value) -> Option<String> {
        macos_wire::original_endpoint(payload)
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
                "17890".into(),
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
