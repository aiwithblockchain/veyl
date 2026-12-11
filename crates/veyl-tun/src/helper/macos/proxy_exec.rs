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

use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

/// 一批命令的条数上限：三个代理 × 全部网络服务也远低于这个数。
pub const MAX_COMMANDS: usize = 256;

/// 单条 `networksetup` 的等待上限：命令本身是本地写，正常几十毫秒；
/// 卡住多半是系统态异常，杀掉比无限等好。
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(12);

/// 整批总预算：低于客户端等 `proxy_exec` 回复的 60 秒期限，
/// 超了主动失败，不把客户端拖到超时后还在改系统代理。
pub const BATCH_BUDGET: Duration = Duration::from_secs(45);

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

/// 所有代理命令批次串行执行。
///
/// 客户端等回复有超时，超时后可能重发一批；上一批若还在跑，两批的
/// `networksetup` 写同一组服务就会交错，先后顺序不再可靠。拿全局锁是
/// 为了「后一批必须等前一批真正结束」，不是性能考虑。
static PROXY_EXEC_LOCK: Mutex<()> = Mutex::new(());

pub fn with_lock<T>(run: impl FnOnce() -> T) -> T {
    let _guard = PROXY_EXEC_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    run()
}

/// 一批命令的执行预算。单测可以缩到毫秒级。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub per_command: Duration,
    pub batch: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_command: COMMAND_TIMEOUT,
            batch: BATCH_BUDGET,
        }
    }
}

/// 整批被拒的原因。
///
/// `message` 可以带细节（端口值、开关值），给 App 展示与排查；
/// `diagnostic()` 只给「第 N 条 + 类别」，写 helper 日志时用它——
/// 日志里不回显任何原始参数。
#[derive(Debug, PartialEq, Eq)]
pub struct PrepareError {
    pub index: Option<usize>,
    pub category: &'static str,
    pub message: String,
}

impl PrepareError {
    fn at(index: usize, category: &'static str, message: impl Into<String>) -> Self {
        Self {
            index: Some(index),
            category,
            message: message.into(),
        }
    }

    fn whole(category: &'static str, message: impl Into<String>) -> Self {
        Self {
            index: None,
            category,
            message: message.into(),
        }
    }

    pub fn diagnostic(&self) -> String {
        match self.index {
            Some(index) => format!("第 {index} 条 · {}", self.category),
            None => format!("整体 · {}", self.category),
        }
    }
}

/// 一批命令执行完的结果；校验失败时不会产生它（整批零执行）。
#[derive(Debug, PartialEq, Eq)]
pub struct ExecOutcome {
    pub ok: bool,
    /// 成功执行的条数；失败时是失败前已成功的条数。
    pub written: usize,
    /// 失败原因；成功时为 `None`。
    pub error: Option<String>,
    /// 停在哪个命令（verb）上；成功时为 `None`。日志只记它，不带服务名。
    pub failed_verb: Option<String>,
}

/// 解析、校验并执行一批命令。
///
/// 原始字节超上限时在反序列化之前就拒绝。返回 `Err` 表示整批不合规，
/// 此时 `run` 一次都不会被调用。返回 `Ok` 时 `ExecOutcome::ok == false`
/// 表示执行中途失败：第一条失败即停，`written` 是失败前成功的条数。
pub fn run<F>(raw: &[u8], run: &mut F) -> Result<ExecOutcome, PrepareError>
where
    F: FnMut(&[String], Duration) -> Result<(), String>,
{
    check_size(raw)?;
    let commands = prepare(raw)?;
    Ok(execute(&commands, run, Limits::default()))
}

fn check_size(raw: &[u8]) -> Result<(), PrepareError> {
    if raw.len() > crate::protocol::MAX_PROXY_EXEC_BYTES {
        return Err(PrepareError::whole("size", "commands 超过 512 KiB"));
    }
    Ok(())
}

/// 解析并校验整批命令。返回 `Err` 时调用方不得执行任何一条。
pub fn prepare(raw: &[u8]) -> Result<Vec<Vec<String>>, PrepareError> {
    check_size(raw)?;
    let value: Value = serde_json::from_slice(raw)
        .map_err(|error| PrepareError::whole("json", format!("commands 不是合法 JSON：{error}")))?;
    let commands = value
        .get("commands")
        .and_then(Value::as_array)
        .ok_or_else(|| PrepareError::whole("shape", "commands 必须是数组"))?;
    if commands.len() > MAX_COMMANDS {
        return Err(PrepareError::whole(
            "count",
            format!("命令条数 {} 超过上限 {MAX_COMMANDS}", commands.len()),
        ));
    }
    commands
        .iter()
        .enumerate()
        .map(|(index, item)| validate_one(index, item))
        .collect()
}

fn validate_one(index: usize, item: &Value) -> Result<Vec<String>, PrepareError> {
    let items = item
        .as_array()
        .ok_or_else(|| PrepareError::at(index, "shape", format!("第 {index} 条不是数组")))?;
    let mut args = Vec::with_capacity(items.len());
    for item in items {
        let arg = item
            .as_str()
            .ok_or_else(|| PrepareError::at(index, "shape", format!("第 {index} 条含非字符串参数")))?;
        args.push(arg.to_string());
    }
    let Some(verb) = args.first() else {
        return Err(PrepareError::at(index, "shape", format!("第 {index} 条为空")));
    };
    if SET_PROXY_VERBS.contains(&verb.as_str()) {
        if args.len() != 4 {
            return Err(PrepareError::at(
                index,
                "arity",
                format!("第 {index} 条 {verb} 必须带 4 个参数"),
            ));
        }
        validate_service(index, &args[1])?;
        // server 允许空串：还原时用它清空地址。
        if has_control(&args[2]) {
            return Err(PrepareError::at(
                index,
                "server",
                format!("第 {index} 条 server 含控制字符"),
            ));
        }
        args[3].parse::<u16>().map_err(|_| {
            PrepareError::at(
                index,
                "port",
                format!("第 {index} 条端口不是 0..=65535：{}", args[3]),
            )
        })?;
        Ok(args)
    } else if SET_STATE_VERBS.contains(&verb.as_str()) {
        if args.len() != 3 {
            return Err(PrepareError::at(
                index,
                "arity",
                format!("第 {index} 条 {verb} 必须带 3 个参数"),
            ));
        }
        validate_service(index, &args[1])?;
        if args[2] != "on" && args[2] != "off" {
            return Err(PrepareError::at(
                index,
                "state",
                format!("第 {index} 条开关只能是 on/off：{}", args[2]),
            ));
        }
        Ok(args)
    } else {
        Err(PrepareError::at(
            index,
            "verb",
            format!("第 {index} 条不是允许的命令：{verb}"),
        ))
    }
}

fn validate_service(index: usize, service: &str) -> Result<(), PrepareError> {
    if service.is_empty() {
        return Err(PrepareError::at(
            index,
            "service",
            format!("第 {index} 条服务名为空"),
        ));
    }
    if has_control(service) {
        return Err(PrepareError::at(
            index,
            "service",
            format!("第 {index} 条服务名含控制字符"),
        ));
    }
    Ok(())
}

fn has_control(value: &str) -> bool {
    value.chars().any(char::is_control)
}

/// 按顺序执行；第一条失败或整批预算用尽即停。`run` 收到完整参数（含 verb）
/// 与该条命令剩余的等待时限。
pub fn execute<F>(commands: &[Vec<String>], run: &mut F, limits: Limits) -> ExecOutcome
where
    F: FnMut(&[String], Duration) -> Result<(), String>,
{
    let mut clock = || Instant::now();
    execute_with(commands, run, limits, &mut clock)
}

/// 同 [`execute`]，但时钟可注入（单测用假时钟走到预算边界）。
pub fn execute_with<F>(
    commands: &[Vec<String>],
    run: &mut F,
    limits: Limits,
    clock: &mut dyn FnMut() -> Instant,
) -> ExecOutcome
where
    F: FnMut(&[String], Duration) -> Result<(), String>,
{
    let start = clock();
    let mut written = 0;
    for args in commands {
        let elapsed = clock().saturating_duration_since(start);
        if elapsed >= limits.batch {
            return ExecOutcome {
                ok: false,
                written,
                error: Some(format!(
                    "整批超过 {} 秒预算，已停止",
                    limits.batch.as_secs()
                )),
                failed_verb: args.first().cloned(),
            };
        }
        let timeout = limits.per_command.min(limits.batch - elapsed);
        match run(args, timeout) {
            Ok(()) => written += 1,
            Err(error) => {
                let verb = args.first().map(String::as_str).unwrap_or("");
                return ExecOutcome {
                    ok: false,
                    written,
                    error: Some(format!("{verb} 失败：{error}")),
                    failed_verb: Some(verb.to_string()),
                };
            }
        }
    }
    ExecOutcome {
        ok: true,
        written,
        error: None,
        failed_verb: None,
    }
}

/// 真实执行器：直接 spawn `networksetup`，参数直传，不经 shell；
/// 到点杀子进程，不让单条命令吃满整批预算。
///
/// 成功判定与 `macos_wire::invoke` 一致：退出码 0 **且** stdout（trim 后）
/// 不以 `** Error` 开头——networksetup 会把部分错误写进 stdout 并仍以 0 退出。
pub fn run_networksetup(args: &[String], timeout: Duration) -> Result<(), String> {
    run_program_with_timeout("/usr/sbin/networksetup", args, timeout)
}

/// networksetup 的失败判定：退出码非 0，或退出码 0 但把错误写在 stdout
/// （实测 `** Error ...` 形态）。只看退出码会把这类失败当成成功，
/// written 会多计、批次继续，违反首败即停。
fn command_failed(exit_success: bool, stdout: &str) -> bool {
    !exit_success || stdout.trim().starts_with("** Error")
}

/// 失败细节：优先 stderr，空则用 stdout（两者都 trim）。
fn command_detail(stderr: &str, stdout: &str) -> String {
    let stderr = stderr.trim();
    if stderr.is_empty() {
        stdout.trim().to_string()
    } else {
        stderr.to_string()
    }
}

fn run_program_with_timeout(
    program: &str,
    args: &[String],
    timeout: Duration,
) -> Result<(), String> {
    use std::io::Read;

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("启动 {program} 失败：{error}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut stdout = String::new();
                if let Some(mut pipe) = child.stdout.take() {
                    let _ = pipe.read_to_string(&mut stdout);
                }
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = pipe.read_to_string(&mut stderr);
                }
                if !command_failed(status.success(), &stdout) {
                    return Ok(());
                }
                let detail = command_detail(&stderr, &stdout);
                return Err(if detail.is_empty() {
                    format!("退出码 {:?}", status.code())
                } else {
                    detail
                });
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "执行超过等待时限（{} ms），已终止",
                        timeout.as_millis()
                    ));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(format!("等待 {program} 退出失败：{error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(commands: &[&[&str]]) -> String {
        serde_json::json!({ "commands": commands }).to_string()
    }

    /// 整批被拒时执行器必须一次都不被调用。
    fn assert_rejected(raw: &str) -> PrepareError {
        let mut calls = 0;
        let mut run = |_: &[String], _: Duration| -> Result<(), String> {
            calls += 1;
            Ok(())
        };
        let error = super::run(raw.as_bytes(), &mut run).unwrap_err();
        assert_eq!(calls, 0, "整批不合规时不得执行任何命令：{raw}");
        error
    }

    #[test]
    fn allowed_commands_run_in_order_and_count() {
        let raw = batch(&[
            &["-setwebproxy", "Wi-Fi", "127.0.0.1", "7890"],
            &["-setwebproxystate", "Wi-Fi", "on"],
            &["-setsecurewebproxy", "Wi-Fi", "", "0"],
        ]);
        let mut seen = Vec::new();
        let mut run = |args: &[String], _: Duration| -> Result<(), String> {
            seen.push(args.to_vec());
            Ok(())
        };
        let outcome = super::run(raw.as_bytes(), &mut run).unwrap();
        assert!(outcome.ok);
        assert_eq!(outcome.written, 3);
        assert!(outcome.error.is_none());
        assert!(outcome.failed_verb.is_none());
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
            let error = assert_rejected(&raw);
            assert_eq!(error.category, "verb");
        }
    }

    #[test]
    fn any_invalid_entry_rejects_the_whole_batch() {
        let raw = batch(&[
            &["-setwebproxy", "Wi-Fi", "127.0.0.1", "7890"],
            &["-setwebproxy", "Wi-Fi", "127.0.0.1", "not-a-port"],
        ]);
        let error = assert_rejected(&raw);
        assert_eq!(error.index, Some(1));
        assert_eq!(error.category, "port");
    }

    #[test]
    fn control_characters_reject_the_batch() {
        for (commands, category) in [
            (
                vec!["-setwebproxy", "Wi\u{7}Fi", "127.0.0.1", "7890"],
                "service",
            ),
            (
                vec!["-setwebproxy", "Wi-Fi", "127.0.0.1\n", "7890"],
                "server",
            ),
            (vec!["-setwebproxystate", "Wi\u{1}Fi", "on"], "service"),
        ] {
            let raw = serde_json::json!({ "commands": [commands] }).to_string();
            let error = assert_rejected(&raw);
            assert_eq!(error.category, category);
        }
    }

    #[test]
    fn too_many_commands_reject_the_batch() {
        let commands: Vec<Vec<&str>> = (0..=MAX_COMMANDS)
            .map(|_| vec!["-setwebproxystate", "Wi-Fi", "off"])
            .collect();
        let raw = serde_json::json!({ "commands": commands }).to_string();
        let error = prepare(raw.as_bytes()).unwrap_err();
        assert!(error.message.contains("上限"), "{}", error.message);
        assert_eq!(error.category, "count");
        assert_rejected(&raw);
    }

    #[test]
    fn oversized_requests_are_rejected_before_parsing() {
        // 内容故意不是 JSON：超限必须在反序列化之前就拒绝。
        let raw = vec![b'{'; crate::protocol::MAX_PROXY_EXEC_BYTES + 1];
        let mut calls = 0;
        let mut run = |_: &[String], _: Duration| -> Result<(), String> {
            calls += 1;
            Ok(())
        };
        let error = super::run(&raw, &mut run).unwrap_err();
        assert_eq!(error.category, "size");
        assert_eq!(error.message, "commands 超过 512 KiB");
        assert_eq!(calls, 0);
        assert!(prepare(&raw).is_err());
    }

    #[test]
    fn ports_must_be_u16() {
        for port in ["65535", "0"] {
            let raw = batch(&[&["-setwebproxy", "Wi-Fi", "127.0.0.1", port]]);
            assert!(prepare(raw.as_bytes()).is_ok(), "{port} 应合法");
        }
        for port in ["abc", "-1", "65536", "7 890"] {
            let raw = batch(&[&["-setwebproxy", "Wi-Fi", "127.0.0.1", port]]);
            let error = assert_rejected(&raw);
            assert_eq!(error.category, "port");
        }
    }

    #[test]
    fn state_values_and_arity_are_enforced() {
        let raw = batch(&[&["-setwebproxystate", "Wi-Fi", "yes"]]);
        assert_eq!(assert_rejected(&raw).category, "state");
        let raw = batch(&[&["-setwebproxystate", "Wi-Fi", "on", ""]]);
        assert_eq!(assert_rejected(&raw).category, "arity");
        let raw = batch(&[&["-setwebproxy", "Wi-Fi", "127.0.0.1"]]);
        assert_eq!(assert_rejected(&raw).category, "arity");
    }

    #[test]
    fn service_names_must_be_non_empty_but_servers_may_be_empty() {
        let raw = batch(&[&["-setwebproxy", "", "127.0.0.1", "7890"]]);
        assert_eq!(assert_rejected(&raw).category, "service");
        let raw = batch(&[&["-setwebproxystate", "", "off"]]);
        assert_eq!(assert_rejected(&raw).category, "service");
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
        let mut run = |args: &[String], _: Duration| -> Result<(), String> {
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
        assert_eq!(outcome.failed_verb.as_deref(), Some("-setwebproxystate"));
        let error = outcome.error.unwrap();
        assert!(error.contains("-setwebproxystate"), "{error}");
        assert!(error.contains("开关写入失败"), "{error}");
    }

    #[test]
    fn an_empty_list_succeeds_with_zero_written() {
        let raw = batch(&[]);
        let mut calls = 0;
        let mut run = |_: &[String], _: Duration| -> Result<(), String> {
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
        for (raw, category) in [
            (&b"not json"[..], "json"),
            (&b"{}"[..], "shape"),
            (&b"{\"commands\":1}"[..], "shape"),
        ] {
            let error = prepare(raw).unwrap_err();
            assert_eq!(error.category, category);
        }
    }

    #[test]
    fn rejections_never_echo_raw_values_in_diagnostics() {
        // message 给 App 可以带细节；diagnostic 只许「第 N 条 · 类别」。
        let raw = batch(&[&["-setwebproxy", "Wi-Fi", "127.0.0.1", "not-a-port"]]);
        let error = assert_rejected(&raw);
        assert!(error.message.contains("not-a-port"));
        assert_eq!(error.diagnostic(), "第 0 条 · port");

        let raw = batch(&[&["-setwebproxystate", "Wi-Fi", "yes"]]);
        let error = assert_rejected(&raw);
        assert!(error.message.contains("yes"));
        assert_eq!(error.diagnostic(), "第 0 条 · state");

        let raw = batch(&[&["-getwebproxy", "Wi-Fi", "127.0.0.1", "7890"]]);
        let error = assert_rejected(&raw);
        assert!(error.message.contains("-getwebproxy"));
        assert_eq!(error.diagnostic(), "第 0 条 · verb");

        let raw = batch(&[&["-setwebproxy", "Wi\u{7}Fi", "127.0.0.1", "7890"]]);
        let error = assert_rejected(&raw);
        assert!(!error.diagnostic().contains("Wi"));
        assert_eq!(error.diagnostic(), "第 0 条 · service");

        let raw = format!("{{\"commands\":{}}}", "x".repeat(4));
        let error = prepare(raw.as_bytes()).unwrap_err();
        assert_eq!(error.diagnostic(), "整体 · json");
    }

    #[test]
    fn a_timed_out_command_stops_the_batch() {
        let commands = vec![
            vec!["-setwebproxy".into(), "Wi-Fi".into(), "127.0.0.1".into(), "7890".into()],
            vec!["-setwebproxystate".into(), "Wi-Fi".into(), "on".into()],
            vec!["-setsocksfirewallproxy".into(), "Wi-Fi".into(), "127.0.0.1".into(), "7890".into()],
        ];
        let mut ran = 0;
        let mut run = |args: &[String], _: Duration| -> Result<(), String> {
            ran += 1;
            if args[0] == "-setwebproxystate" {
                Err("执行超过等待时限（12000 ms），已终止".to_string())
            } else {
                Ok(())
            }
        };
        let outcome = execute(&commands, &mut run, Limits::default());
        assert!(!outcome.ok);
        assert_eq!(outcome.written, 1);
        assert_eq!(ran, 2, "超时后不得继续执行");
        assert_eq!(outcome.failed_verb.as_deref(), Some("-setwebproxystate"));
        assert!(outcome.error.unwrap().contains("已终止"));
    }

    #[test]
    fn the_total_budget_stops_the_batch() {
        let commands = vec![
            vec!["-setwebproxystate".into(), "Wi-Fi".into(), "on".into()],
            vec!["-setwebproxystate".into(), "Wi-Fi".into(), "off".into()],
        ];
        let start = Instant::now();
        let mut calls = 0;
        let mut clock = move || {
            calls += 1;
            if calls <= 2 {
                start
            } else {
                start + Duration::from_secs(50)
            }
        };
        let mut ran = 0;
        let mut run = |_: &[String], _: Duration| -> Result<(), String> {
            ran += 1;
            Ok(())
        };
        let outcome = execute_with(&commands, &mut run, Limits::default(), &mut clock);
        assert!(!outcome.ok);
        assert_eq!(outcome.written, 1);
        assert_eq!(ran, 1, "预算用尽后不再执行");
        assert_eq!(outcome.failed_verb.as_deref(), Some("-setwebproxystate"));
        assert!(outcome.error.unwrap().contains("预算"));
    }

    #[test]
    fn each_command_gets_the_remaining_budget_as_its_timeout() {
        let commands = vec![
            vec!["-setwebproxystate".into(), "Wi-Fi".into(), "on".into()],
            vec!["-setwebproxystate".into(), "Wi-Fi".into(), "off".into()],
        ];
        let start = Instant::now();
        let mut calls = 0;
        let mut clock = move || {
            calls += 1;
            if calls <= 2 {
                start
            } else {
                start + Duration::from_secs(40)
            }
        };
        let limits = Limits::default();
        let mut timeouts = Vec::new();
        let mut run = |_: &[String], timeout: Duration| -> Result<(), String> {
            timeouts.push(timeout);
            Ok(())
        };
        let outcome = execute_with(&commands, &mut run, limits, &mut clock);
        assert!(outcome.ok);
        assert_eq!(timeouts[0], COMMAND_TIMEOUT);
        // 第二条只剩 5 秒预算，单条上限 12 秒要收缩到 5 秒。
        assert_eq!(timeouts[1], Duration::from_secs(5));
    }

    #[test]
    fn the_command_runner_kills_a_hung_child() {
        let start = Instant::now();
        let args = vec!["5".to_string()];
        let error =
            run_program_with_timeout("/bin/sleep", &args, Duration::from_millis(200)).unwrap_err();
        assert!(error.contains("已终止"), "{error}");
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "必须及时杀掉卡住的子进程"
        );
    }

    #[test]
    fn stdout_errors_fail_even_with_exit_zero() {
        assert!(command_failed(false, ""), "非零退出必须算失败");
        assert!(!command_failed(true, ""));
        assert!(!command_failed(true, "Proxy Server: 127.0.0.1"));
        assert!(
            command_failed(
                true,
                "** Error: The parameters for -setwebproxy are not valid.\n"
            ),
            "networksetup 会把错误写 stdout 并仍以 0 退出"
        );
        assert!(command_failed(true, "  \n** Error: boom"));
        // 失败细节优先 stderr，空则用 stdout。
        assert_eq!(command_detail("stderr 有内容", "stdout"), "stderr 有内容");
        assert_eq!(command_detail("  \n", "** Error: boom\n"), "** Error: boom");
    }

    #[test]
    fn a_stdout_error_with_exit_zero_stops_the_batch() {
        // 第一条用真实子进程成功，第二条构造「exit 0 + stdout 以 ** Error 开头」，
        // 第三条不得执行，written 停在 1。
        let commands = vec![
            vec![
                "-setwebproxy".into(),
                "Wi-Fi".into(),
                "127.0.0.1".into(),
                "7890".into(),
            ],
            vec!["-setwebproxystate".into(), "Wi-Fi".into(), "on".into()],
            vec!["-setwebproxystate".into(), "Wi-Fi".into(), "off".into()],
        ];
        let mut calls = 0;
        let mut run = |args: &[String], timeout: Duration| -> Result<(), String> {
            calls += 1;
            if calls == 1 {
                assert_eq!(args[0], "-setwebproxy");
                run_program_with_timeout("/usr/bin/true", &[], timeout)
            } else {
                run_program_with_timeout(
                    "/usr/bin/printf",
                    &["** Error: boom".to_string()],
                    timeout,
                )
            }
        };
        let outcome = execute(&commands, &mut run, Limits::default());
        assert!(!outcome.ok);
        assert_eq!(outcome.written, 1);
        assert_eq!(calls, 2, "stdout 报错的命令之后不得继续执行");
        assert_eq!(outcome.failed_verb.as_deref(), Some("-setwebproxystate"));
        let error = outcome.error.unwrap();
        assert!(error.contains("** Error: boom"), "{error}");
    }

    #[test]
    fn proxy_batches_are_serialized() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static INSIDE: AtomicUsize = AtomicUsize::new(0);
        static PEAK: AtomicUsize = AtomicUsize::new(0);

        fn work() {
            let now_inside = INSIDE.fetch_add(1, Ordering::SeqCst) + 1;
            PEAK.fetch_max(now_inside, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(50));
            INSIDE.fetch_sub(1, Ordering::SeqCst);
        }

        let first = std::thread::spawn(|| with_lock(work));
        let second = std::thread::spawn(|| with_lock(work));
        first.join().unwrap();
        second.join().unwrap();
        assert_eq!(PEAK.load(Ordering::SeqCst), 1, "两批代理命令不得并发");
    }
}
