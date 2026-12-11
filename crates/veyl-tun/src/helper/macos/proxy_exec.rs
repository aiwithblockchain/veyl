//! root 侧执行 App 传来的 `networksetup` 代理命令。
//!
//! App 在 XPC 消息的 `commands` 字段里放一批命令，每条是
//! `[verb, service, ...]`。这里先整批校验（任何一条不合规就整批拒绝、
//! 一条都不执行），再按顺序以 root 直接 spawn `/usr/sbin/networksetup`，
//! 参数直传、不经 shell。
//!
//! 只放行本产品会写的六个 `-set*proxy` / `-set*proxystate`；读操作
//! （`-get*proxy`、`-listallnetworkservices`）不进白名单——它们不需要提权，
//! 仍由 App 以普通用户完成。
//!
//! 执行器是注入的，单测不碰真实 networksetup。

use serde_json::Value;

/// 一批命令的条数上限：三个代理 × 全部网络服务也远低于这个数。
pub const MAX_COMMANDS: usize = 256;

const SET_PROXY_VERBS: &[&str] = &[
    "-setwebproxy",
    "-setsecurewebproxy",
    "-setsocksfirewallproxy",
];

const SET_STATE_VERBS: &[&str] = &[
    "-setwebproxystate",
    "-setsecurewebproxystate",
    "-setsocksfirewallproxystate",
];

/// 一批命令执行完的结果；校验失败时不会产生它（整批零执行）。
#[derive(Debug, PartialEq, Eq)]
pub struct ExecOutcome {
    pub ok: bool,
    /// 成功执行的条数；失败时是失败前已成功的条数。
    pub written: usize,
    /// 失败原因；成功时为 `None`。
    pub error: Option<String>,
}

/// 解析、校验并执行一批命令。
///
/// 返回 `Err` 表示整批不合规，此时 `run` 一次都不会被调用。返回 `Ok` 时
/// `ExecOutcome::ok == false` 表示执行中途失败：第一条失败即停，`written`
/// 是失败前成功的条数。
pub fn run<F>(raw: &[u8], run: &mut F) -> Result<ExecOutcome, String>
where
    F: FnMut(&[String]) -> Result<(), String>,
{
    let commands = prepare(raw)?;
    Ok(execute(&commands, run))
}

/// 解析并校验整批命令。返回 `Err` 时调用方不得执行任何一条。
pub fn prepare(raw: &[u8]) -> Result<Vec<Vec<String>>, String> {
    let value: Value =
        serde_json::from_slice(raw).map_err(|error| format!("commands 不是合法 JSON：{error}"))?;
    let commands = value
        .get("commands")
        .and_then(Value::as_array)
        .ok_or_else(|| "commands 必须是数组".to_string())?;
    if commands.len() > MAX_COMMANDS {
        return Err(format!(
            "命令条数 {} 超过上限 {MAX_COMMANDS}",
            commands.len()
        ));
    }
    commands
        .iter()
        .enumerate()
        .map(|(index, item)| validate_one(index, item))
        .collect()
}

fn validate_one(index: usize, item: &Value) -> Result<Vec<String>, String> {
    let items = item
        .as_array()
        .ok_or_else(|| format!("第 {index} 条不是数组"))?;
    let mut args = Vec::with_capacity(items.len());
    for item in items {
        let arg = item
            .as_str()
            .ok_or_else(|| format!("第 {index} 条含非字符串参数"))?;
        args.push(arg.to_string());
    }
    let Some(verb) = args.first() else {
        return Err(format!("第 {index} 条为空"));
    };
    if SET_PROXY_VERBS.contains(&verb.as_str()) {
        if args.len() != 4 {
            return Err(format!("第 {index} 条 {verb} 必须带 4 个参数"));
        }
        validate_service(index, &args[1])?;
        // server 允许空串：还原时用它清空地址。
        if has_control(&args[2]) {
            return Err(format!("第 {index} 条 server 含控制字符"));
        }
        args[3]
            .parse::<u16>()
            .map_err(|_| format!("第 {index} 条端口不是 0..=65535：{}", args[3]))?;
        Ok(args)
    } else if SET_STATE_VERBS.contains(&verb.as_str()) {
        if args.len() != 3 {
            return Err(format!("第 {index} 条 {verb} 必须带 3 个参数"));
        }
        validate_service(index, &args[1])?;
        if args[2] != "on" && args[2] != "off" {
            return Err(format!("第 {index} 条开关只能是 on/off：{}", args[2]));
        }
        Ok(args)
    } else {
        Err(format!("第 {index} 条不是允许的命令：{verb}"))
    }
}

fn validate_service(index: usize, service: &str) -> Result<(), String> {
    if service.is_empty() {
        return Err(format!("第 {index} 条服务名为空"));
    }
    if has_control(service) {
        return Err(format!("第 {index} 条服务名含控制字符"));
    }
    Ok(())
}

fn has_control(value: &str) -> bool {
    value.chars().any(char::is_control)
}

/// 按顺序执行；第一条失败即停。`run` 收到完整参数（含 verb）。
pub fn execute<F>(commands: &[Vec<String>], run: &mut F) -> ExecOutcome
where
    F: FnMut(&[String]) -> Result<(), String>,
{
    let mut written = 0;
    for args in commands {
        match run(args) {
            Ok(()) => written += 1,
            Err(error) => {
                let verb = args.first().map(String::as_str).unwrap_or("");
                return ExecOutcome {
                    ok: false,
                    written,
                    error: Some(format!("{verb} 失败：{error}")),
                };
            }
        }
    }
    ExecOutcome {
        ok: true,
        written,
        error: None,
    }
}

/// 真实执行器：直接 spawn `networksetup`，参数直传，不经 shell。
pub fn run_networksetup(args: &[String]) -> Result<(), String> {
    let output = std::process::Command::new("/usr/sbin/networksetup")
        .args(args)
        .output()
        .map_err(|error| format!("启动 networksetup 失败：{error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    if detail.is_empty() {
        Err(format!("networksetup 退出码 {:?}", output.status.code()))
    } else {
        Err(detail.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(commands: &[&[&str]]) -> String {
        serde_json::json!({ "commands": commands }).to_string()
    }

    /// 整批被拒时执行器必须一次都不被调用。
    fn assert_rejected(raw: &str) {
        let mut calls = 0;
        let mut run = |_: &[String]| -> Result<(), String> {
            calls += 1;
            Ok(())
        };
        let result = super::run(raw.as_bytes(), &mut run);
        assert!(result.is_err(), "应当拒绝：{raw}");
        assert_eq!(calls, 0, "整批不合规时不得执行任何命令：{raw}");
    }

    #[test]
    fn allowed_commands_run_in_order_and_count() {
        let raw = batch(&[
            &["-setwebproxy", "Wi-Fi", "127.0.0.1", "7890"],
            &["-setwebproxystate", "Wi-Fi", "on"],
            &["-setsecurewebproxy", "Wi-Fi", "", "0"],
        ]);
        let mut seen = Vec::new();
        let mut run = |args: &[String]| -> Result<(), String> {
            seen.push(args.to_vec());
            Ok(())
        };
        let outcome = super::run(raw.as_bytes(), &mut run).unwrap();
        assert!(outcome.ok);
        assert_eq!(outcome.written, 3);
        assert!(outcome.error.is_none());
        assert_eq!(
            seen,
            vec![
                vec!["-setwebproxy", "Wi-Fi", "127.0.0.1", "7890"],
                vec!["-setwebproxystate", "Wi-Fi", "on"],
                vec!["-setsecurewebproxy", "Wi-Fi", "", "0"],
            ]
        );
    }

    #[test]
    fn unknown_commands_are_rejected_without_running_anything() {
        for verb in [
            "-getwebproxy",
            "-listallnetworkservices",
            "-setairportnetwork",
            "/usr/sbin/networksetup",
        ] {
            let raw = batch(&[&[verb, "Wi-Fi", "127.0.0.1", "7890"]]);
            assert_rejected(&raw);
        }
    }

    #[test]
    fn any_invalid_entry_rejects_the_whole_batch() {
        let raw = batch(&[
            &["-setwebproxy", "Wi-Fi", "127.0.0.1", "7890"],
            &["-setwebproxy", "Wi-Fi", "127.0.0.1", "not-a-port"],
        ]);
        assert_rejected(&raw);
    }

    #[test]
    fn control_characters_reject_the_batch() {
        for commands in [
            vec!["-setwebproxy", "Wi\u{7}Fi", "127.0.0.1", "7890"],
            vec!["-setwebproxy", "Wi-Fi", "127.0.0.1\n", "7890"],
            vec!["-setwebproxystate", "Wi\u{1}Fi", "on"],
        ] {
            let raw = serde_json::json!({ "commands": [commands] }).to_string();
            assert_rejected(&raw);
        }
    }

    #[test]
    fn too_many_commands_reject_the_batch() {
        let commands: Vec<Vec<&str>> = (0..=MAX_COMMANDS)
            .map(|_| vec!["-setwebproxystate", "Wi-Fi", "off"])
            .collect();
        let raw = serde_json::json!({ "commands": commands }).to_string();
        let error = prepare(raw.as_bytes()).unwrap_err();
        assert!(error.contains("上限"), "{error}");
        assert_rejected(&raw);
    }

    #[test]
    fn ports_must_be_u16() {
        for port in ["65535", "0"] {
            let raw = batch(&[&["-setwebproxy", "Wi-Fi", "127.0.0.1", port]]);
            assert!(prepare(raw.as_bytes()).is_ok(), "{port} 应合法");
        }
        for port in ["abc", "-1", "65536", "7 890"] {
            let raw = batch(&[&["-setwebproxy", "Wi-Fi", "127.0.0.1", port]]);
            assert_rejected(&raw);
        }
    }

    #[test]
    fn state_values_and_arity_are_enforced() {
        let raw = batch(&[&["-setwebproxystate", "Wi-Fi", "yes"]]);
        assert_rejected(&raw);
        let raw = batch(&[&["-setwebproxystate", "Wi-Fi", "on", ""]]);
        assert_rejected(&raw);
        let raw = batch(&[&["-setwebproxy", "Wi-Fi", "127.0.0.1"]]);
        assert_rejected(&raw);
    }

    #[test]
    fn service_names_must_be_non_empty_but_servers_may_be_empty() {
        let raw = batch(&[&["-setwebproxy", "", "127.0.0.1", "7890"]]);
        assert!(prepare(raw.as_bytes()).is_err(), "服务名不能为空");
        let raw = batch(&[&["-setwebproxystate", "", "off"]]);
        assert!(prepare(raw.as_bytes()).is_err(), "服务名不能为空");
        let raw = batch(&[&["-setwebproxy", "Wi-Fi", "", "7890"]]);
        assert!(prepare(raw.as_bytes()).is_ok(), "清空地址时 server 可为空");
    }

    #[test]
    fn the_first_failure_stops_and_keeps_the_success_count() {
        let raw = batch(&[
            &["-setwebproxy", "Wi-Fi", "127.0.0.1", "7890"],
            &["-setwebproxystate", "Wi-Fi", "on"],
            &["-setsocksfirewallproxy", "Wi-Fi", "127.0.0.1", "7890"],
        ]);
        let mut calls = 0;
        let mut run = |args: &[String]| -> Result<(), String> {
            calls += 1;
            if args[0] == "-setwebproxystate" {
                Err("开关写入失败".to_string())
            } else {
                Ok(())
            }
        };
        let outcome = super::run(raw.as_bytes(), &mut run).unwrap();
        assert!(!outcome.ok);
        assert_eq!(outcome.written, 1);
        assert_eq!(calls, 2, "第一条失败后不得继续执行");
        let error = outcome.error.unwrap();
        assert!(error.contains("-setwebproxystate"), "{error}");
        assert!(error.contains("开关写入失败"), "{error}");
    }

    #[test]
    fn an_empty_list_succeeds_with_zero_written() {
        let raw = batch(&[]);
        let mut calls = 0;
        let mut run = |_: &[String]| -> Result<(), String> {
            calls += 1;
            Ok(())
        };
        let outcome = super::run(raw.as_bytes(), &mut run).unwrap();
        assert!(outcome.ok);
        assert_eq!(outcome.written, 0);
        assert_eq!(calls, 0);
    }

    #[test]
    fn malformed_json_is_rejected() {
        for raw in [&b"not json"[..], &b"{}"[..], &b"{\"commands\":1}"[..]] {
            assert!(prepare(raw).is_err(), "{:?} 应被拒绝", String::from_utf8_lossy(raw));
        }
    }
}
