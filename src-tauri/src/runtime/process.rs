use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};

use super::error::{IoContext, RuntimeError, RuntimeResult};
use super::fsutil;

#[derive(Debug, Clone)]
pub struct SpawnOptions {
    pub binary: PathBuf,
    pub config: PathBuf,
    pub work_dir: PathBuf,
    pub log_path: PathBuf,
}

/// 运行时日志超过这个大小就轮转。
pub(crate) const RUNTIME_LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;
/// 轮转时保留的末尾字节数。
pub(crate) const RUNTIME_LOG_KEEP_BYTES: u64 = 512 * 1024;

/// 日志太大就只留末尾。
///
/// **必须在 spawn 之前调用**：sing-box 运行中截断它正在写的文件会写坏内容。
/// 保留尾部而不是整体改名成 `.1`：连接失败时 `read_log_tail` 要读这个文件，
/// 轮转成空文件等于把失败原因丢了。
pub(crate) fn rotate_if_oversized(path: &Path) -> RuntimeResult<bool> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(false);
    };
    if meta.len() <= RUNTIME_LOG_MAX_BYTES {
        return Ok(false);
    }

    let mut file = std::fs::File::open(path).io_ctx(path)?;
    let start = meta.len().saturating_sub(RUNTIME_LOG_KEEP_BYTES);
    file.seek(SeekFrom::Start(start)).io_ctx(path)?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).io_ctx(path)?;
    // 从中间切进来的第一行可能是半截，丢掉。
    if start > 0 {
        if let Some(newline) = tail.iter().position(|byte| *byte == b'\n') {
            tail.drain(..=newline);
        }
    }

    std::fs::write(path, &tail).io_ctx(path)?;
    Ok(true)
}

pub async fn spawn(options: &SpawnOptions) -> RuntimeResult<Child> {
    if let Some(parent) = options.log_path.parent() {
        fsutil::ensure_dir(parent)?;
    }

    // 每次拉起新进程之前看一眼：sing-box 自己不会轮转，INFO 级别下
    // 正常浏览一天就是几十 MB。失败不阻塞连接——日志大一点总比连不上强。
    match rotate_if_oversized(&options.log_path) {
        Ok(true) => log::info!("运行时日志超过上限，已只保留末尾"),
        Ok(false) => {}
        Err(error) => log::warn!("运行时日志轮转失败，继续启动：{error}"),
    }

    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&options.log_path)
        .io_ctx(&options.log_path)?;
    let stderr = log.try_clone().io_ctx(&options.log_path)?;

    let mut command = Command::new(&options.binary);
    command
        .arg("run")
        .arg("-c")
        .arg(&options.config)
        .current_dir(&options.work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(stderr))
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW：GUI 进程拉起控制台程序时不弹窗。
        command.creation_flags(0x0800_0000);
    }

    let child = command.spawn().map_err(|e| {
        RuntimeError::Process(format!(
            "failed to spawn {}: {e}",
            options.binary.display()
        ))
    })?;

    // 应用退出兜底：挂进 KillOnJobClose 的作业对象——应用正常退出、崩溃、
    // 被任务管理器强杀，内核都由系统一并带走。失败就杀掉内核（fail-closed）：
    // 不留下没有 OS 兜底的常驻进程；元数据清扫与看门狗仍保留作纵深防御。
    #[cfg(windows)]
    let child = attach_kill_on_close_job(child, &options.binary).await?;

    Ok(child)
}

/// 把刚拉起的运行时挂进 KillOnJobClose 的作业对象。
///
/// 失败分两种：进程已经退出（没有孤儿）就原样交回调用方，走既有的
/// 「启动后立刻退出」诊断；还活着就杀掉内核并报错（fail-closed），不留下
/// 没有 OS 级兜底的常驻进程。`id()` 为 `None` 表示进程已在 spawn 后被回收，
/// 同样没有孤儿。
#[cfg(windows)]
async fn attach_kill_on_close_job(mut child: Child, binary: &Path) -> RuntimeResult<Child> {
    let Some(pid) = child.id() else {
        return Ok(child);
    };
    match veyl_tun::windows::job::assign_to_global(pid) {
        Ok(()) => Ok(child),
        Err(error) => {
            // 进程已退出但仍被 Child 句柄持有的时候，实测 Assign 会返回
            // ERROR_ACCESS_DENIED：这没有孤儿，不能当成挂 job 失败。
            if matches!(child.try_wait(), Ok(Some(_))) {
                return Ok(child);
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err(RuntimeError::Process(format!(
                "failed to guarantee {} dies with the app (kernel stopped): {error}",
                binary.display()
            )))
        }
    }
}

/// 先发 SIGTERM 等 `grace`，超时再强杀。
///
/// 2026-11-02 实测 sing-box 1.14.4：Clash API 没有 `POST /close`（返回 404），
/// 优雅停止只能靠信号；SIGTERM 实测 0.02s 内退出，退出码 0。
///
/// Windows 没有可靠的控制台信号通道，直接 TerminateProcess；优雅停止留到 TUN 阶段处理。
pub async fn terminate(child: &mut Child, grace: Duration) -> RuntimeResult<()> {
    #[cfg(unix)]
    {
        if let Some(pid) = child.id() {
            // 进程可能已经退出，ESRCH 无需处理。
            unsafe {
                libc::kill(pid as i32, libc::SIGTERM);
            }
        }
        if tokio::time::timeout(grace, child.wait()).await.is_ok() {
            return Ok(());
        }
    }

    #[cfg(not(unix))]
    {
        let _ = grace;
    }

    let _ = child.kill().await;
    let _ = child.wait().await;
    Ok(())
}

/// `None` 表示仍在运行。
pub fn try_exit(child: &mut Child) -> Option<String> {
    match child.try_wait() {
        Ok(Some(status)) => Some(format!("process exited with {status}")),
        Ok(None) => None,
        Err(e) => Some(format!("failed to query process state: {e}")),
    }
}


/// 进程是否还活着。`kill(pid, 0)` 不发送信号，只做存在性检查。
pub fn is_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = std::process::Command::new("tasklist");
        // CREATE_NO_WINDOW：GUI 进程拉起控制台程序时不弹窗。
        command.creation_flags(0x0800_0000);
        let output = command
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output();
        match output {
            Ok(output) => String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()),
            Err(_) => false,
        }
    }
}

/// 去掉 UTF-8 BOM 与首尾空白。Rust 的 `trim` 不把 BOM 当空白：PowerShell 5.1
/// 重定向 stdout 时可能带 BOM，不剥掉会让 argv[0] 从 `\u{feff}"C:\...` 开始，
/// 判据永远失配、回收静默跳过。
fn strip_bom(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}')
}

/// 取进程命令行，用于确认「这个 pid 还是我们的 sing-box」。
pub fn command_line(pid: u32) -> Option<String> {
    #[cfg(unix)]
    {
        let output = std::process::Command::new("ps")
            .args(["-ww", "-o", "command=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!text.is_empty()).then_some(text)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        // 1) PowerShell CIM：唯一能同时拿到 exe 与配置路径的来源，回收判据靠它。
        //    CREATE_NO_WINDOW：GUI 进程拉起控制台程序时不弹窗。显式指定 UTF-8
        //    输出，用户名带中文时路径才不会乱码。
        let mut powershell = std::process::Command::new("powershell");
        powershell.creation_flags(0x0800_0000);
        let script = format!(
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8; \
             (Get-CimInstance Win32_Process -Filter \"ProcessId={pid}\").CommandLine"
        );
        powershell.args(["-NoProfile", "-NonInteractive", "-Command", script.as_str()]);
        if let Ok(output) = powershell.output() {
            if output.status.success() {
                let text = strip_bom(&String::from_utf8_lossy(&output.stdout)).to_string();
                if !text.is_empty() && !text.eq_ignore_ascii_case("null") {
                    return Some(text);
                }
            }
        }

        // 2) wmic：老系统或 PowerShell 被策略禁用时的退路。
        let mut wmic = std::process::Command::new("wmic");
        wmic.creation_flags(0x0800_0000);
        let filter = format!("ProcessId={pid}");
        wmic.args([
            "process",
            "where",
            filter.as_str(),
            "get",
            "CommandLine",
            "/value",
        ]);
        if let Ok(output) = wmic.output() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for line in stdout.lines() {
                let line = strip_bom(line);
                if let Some(value) = line.strip_prefix("CommandLine=") {
                    let value = value.trim();
                    if !value.is_empty() {
                        return Some(value.to_string());
                    }
                }
            }
        }

        // 两条路都失败：保持原行为，跳过回收。不按镜像名冒险——用户机器上
        // 可能装着别的 sing-box 客户端，误杀比留一个孤儿严重得多。
        log::warn!(
            "Windows 无法取得 pid={pid} 的完整命令行（PowerShell 与 wmic 均失败），本次启动跳过遗留进程回收"
        );
        None
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = pid;
        None
    }
}

/// 命令行是否就是我们自己启动的运行时（回收判据，跨平台纯函数）。
///
/// 三条同时成立才认：
/// 1. argv[0]（exe 路径）与记录的 `binary` 相同——规范化后大小写不敏感比较；
/// 2. 记录里的 `config` 落在 `data_dir` 之下；
/// 3. 命令行里确实带着这份配置——规范化后按「带边界的子串」比较。
///
/// 不能按空白切 token：macOS 的 `ps` 把参数用空格连起来、不加引号，
/// `Application Support` 这类带空格的路径会被切成两段。
///
/// **绝不按镜像名判断**：`sing-box.exe` 这个名字用户机器上可能还有别的客户端。
/// Windows 的 exe 位于 `<data_dir>/runtime/<version>/sing-box.exe`，
/// `%ProgramData%` 下服务那份不在判据内。任何一条拿不到结论都按「不是」处理。
pub fn matches_owned_runtime(
    command_line: &str,
    binary: &str,
    config: &str,
    data_dir: &str,
) -> bool {
    let command_line = strip_bom(command_line);
    let expected = normalize_path(binary);
    let recorded_config = normalize_path(config);
    let root = normalize_path(data_dir);
    if expected.is_empty() || recorded_config.is_empty() || root.is_empty() {
        return false;
    }
    if recorded_config != root && !recorded_config.starts_with(&format!("{root}/")) {
        return false;
    }

    let Some(exe) = argv0(command_line, binary) else {
        return false;
    };
    if normalize_path(&exe) != expected {
        return false;
    }

    // 记录里存的是 spawn 时的原样路径；canonicalize 可能把 `/var` 解析成
    // `/private/var`，而 `ps` 里仍是原样。两种形态都试。
    command_line_mentions(command_line, &recorded_config)
        || command_line_mentions(command_line, &lexically_normalize(config))
}

/// 命令行里是否出现 `needle`，且两侧都有 token 边界。
///
/// `ps` 不加引号、按空格连参数，不能切 token 再比；直接找子串，但必须落在
/// 参数边界上，避免 `config.json.bak` 或更长的兄弟路径被误认。
fn command_line_mentions(command_line: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let haystack = normalize_command_line(command_line);
    for (pos, _) in haystack.match_indices(needle) {
        let after = pos + needle.len();
        if starts_token(&haystack, pos) && ends_token(&haystack, after) {
            return true;
        }
    }
    false
}

/// 前一个字符是开头 / 空白 / 引号 / `=`；或者 needle 丢了根斜杠时，
/// 前一个字符是 `/` 且这个 `/` 本身在 token 开头（`-c "C:/...`、`-c /Users/...`）。
fn starts_token(haystack: &str, pos: usize) -> bool {
    let mut before = haystack[..pos].chars().rev();
    let Some(prev) = before.next() else {
        return true;
    };
    if prev.is_whitespace() || matches!(prev, '"' | '\'' | '=') {
        return true;
    }
    if prev == '/' {
        return match before.next() {
            None => true,
            Some(before) => before.is_whitespace() || matches!(before, '"' | '\'' | '='),
        };
    }
    false
}

/// 后一个字符是结尾 / 空白 / 引号 / `=`。
fn ends_token(haystack: &str, pos: usize) -> bool {
    match haystack[pos..].chars().next() {
        None => true,
        Some(after) => after.is_whitespace() || matches!(after, '"' | '\'' | '='),
    }
}

/// 命令行的比较用规范化：去掉所有 BOM、`\` 换 `/`、剥 `\\?\` 前缀、转小写。
/// 与 `normalize_path` 同口径，但不 canonicalize（命令行不是单一路径）。
fn normalize_command_line(command_line: &str) -> String {
    let mut text = command_line.replace('\u{feff}', "").replace('\\', "/");
    if let Some(rest) = text.strip_prefix("//?/UNC/") {
        text = format!("//{rest}");
    } else if let Some(rest) = text.strip_prefix("//?/") {
        text = rest.to_string();
    }
    text.to_lowercase()
}

/// 取 argv[0]。Windows 的 CIM 结果带引号；macOS 的 `ps` 不带引号，
/// 路径里的空格只能靠「与记录里的 binary 前缀一致」切出来。
fn argv0(command_line: &str, binary: &str) -> Option<String> {
    let line = command_line.trim();
    if let Some(rest) = line.strip_prefix('"') {
        return rest.find('"').map(|end| rest[..end].to_string());
    }
    // ps 输出不转义：路径可以有空格。先按记录原样做前缀比对（仅 ASCII 大小写）。
    if let Some(prefix) = line.get(..binary.len()) {
        if prefix.eq_ignore_ascii_case(binary) {
            let rest = &line[binary.len()..];
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                return Some(prefix.to_string());
            }
        }
    }
    line.split_whitespace().next().map(str::to_string)
}

/// 路径比较用的规范化：能 canonicalize 就用真实路径；拿不到就退化为文本处理。
fn normalize_path(path: &str) -> String {
    let trimmed = strip_bom(path).trim_matches('"');
    let resolved = std::fs::canonicalize(trimmed)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| trimmed.to_string());
    lexically_normalize(&resolved)
}

/// 文本层面的路径规范化：统一分隔符、去掉 `\\?\` / `\\?\UNC\` 前缀、
/// 折叠 `.` / `..`，最后转小写——Windows 路径不区分大小写。
fn lexically_normalize(path: &str) -> String {
    let mut text = path.replace('\\', "/");
    if let Some(rest) = text.strip_prefix("//?/UNC/") {
        text = format!("//{rest}");
    } else if let Some(rest) = text.strip_prefix("//?/") {
        text = rest.to_string();
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/").to_lowercase()
}

/// 按 pid 优雅终止：SIGTERM → 等 `grace` → SIGKILL。返回是否确实已经退出。
pub async fn terminate_pid(pid: u32, grace: Duration) -> bool {    #[cfg(unix)]
    {
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
        let deadline = std::time::Instant::now() + grace;
        while std::time::Instant::now() < deadline {
            if !is_alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        !is_alive(pid)
    }
    #[cfg(not(unix))]
    {
        let _ = grace;
        let mut command = std::process::Command::new("taskkill");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW：GUI 进程拉起控制台程序时不弹窗。
            command.creation_flags(0x0800_0000);
        }
        let _ = command
            .args(["/PID", &pid.to_string(), "/F"])
            .output();
        !is_alive(pid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_log(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "veyl-runtime-log-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("runtime-1.14.4.log")
    }

    #[test]
    fn a_small_runtime_log_is_left_alone() {
        let path = temp_log("small");
        std::fs::write(&path, "FATAL something\n").unwrap();
        assert!(!rotate_if_oversized(&path).unwrap());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "FATAL something\n"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_missing_runtime_log_is_not_an_error() {
        let path = temp_log("missing");
        assert!(!rotate_if_oversized(&path).unwrap());
    }

    /// 超过上限只保留末尾：连接失败时 `read_log_tail` 还要靠它读原因，
    /// 轮转成空文件等于把失败原因丢了。
    #[test]
    fn an_oversized_runtime_log_keeps_only_its_tail() {
        let path = temp_log("oversized");
        let mut text = String::new();
        for index in 0..400_000 {
            text.push_str(&format!("line {index} padding\n"));
        }
        std::fs::write(&path, &text).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > RUNTIME_LOG_MAX_BYTES);

        assert!(rotate_if_oversized(&path).unwrap());

        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            (after.len() as u64) <= RUNTIME_LOG_KEEP_BYTES,
            "轮转后还有 {} 字节",
            after.len()
        );
        assert!(after.contains("line 399999"), "必须保留最后一行：{}", &after[..160.min(after.len())]);
        assert!(!after.contains("line 0 padding"), "开头应该被丢掉");
        assert!(
            after.starts_with("line "),
            "从中间切进来的半截行要丢掉：{}",
            &after[..40.min(after.len())]
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn owned_runtime_match_requires_our_exe_and_a_config_under_the_data_dir() {
        let data_dir = "/Users/x/Library/Application Support/veyl";
        let binary = format!("{data_dir}/runtime/1.14.4/sing-box");
        let config = format!("{data_dir}/runtime/config.json");

        assert!(matches_owned_runtime(
            &format!("{binary} run -c {config}"),
            &binary,
            &config,
            data_dir
        ));

        // 命令行里含 sing-box，但不是我们启动的那个进程。
        assert!(!matches_owned_runtime(
            "tail -f sing-box.log",
            &binary,
            &config,
            data_dir
        ));
        assert!(!matches_owned_runtime(
            "vim /tmp/sing-box.conf",
            &binary,
            &config,
            data_dir
        ));

        // 只按镜像名调用：argv[0] 不是完整 exe 路径，绝不认。
        assert!(!matches_owned_runtime(
            &format!("sing-box run -c {config}"),
            &binary,
            &config,
            data_dir
        ));

        // 同一个目录、但 exe 不是我们那份。
        assert!(!matches_owned_runtime(
            &format!("{data_dir}/runtime/1.14.4/sing-box-other run -c {config}"),
            &binary,
            &config,
            data_dir
        ));

        // 记录里的配置不在 data_dir 下（例如别的 sing-box 客户端）。
        assert!(!matches_owned_runtime(
            &format!("{binary} run -c /tmp/other.json"),
            &binary,
            "/tmp/other.json",
            data_dir
        ));
        // 记录的配置在 data_dir 下，但命令行里带的是另一份。
        assert!(!matches_owned_runtime(
            &format!("{binary} run -c {data_dir}x/config.json"),
            &binary,
            &config,
            data_dir
        ));
        // 更长的相邻文件名不算：token 边界必须对上。
        assert!(!matches_owned_runtime(
            &format!("{binary} run -c {config}.bak"),
            &binary,
            &config,
            data_dir
        ));

        assert!(!matches_owned_runtime("", &binary, &config, data_dir));
    }

    /// Windows：CIM 给的是带引号、反斜杠的真实命令行；大小写不敏感。
    /// exe 必须正好是 `<data_dir>/runtime/<version>/sing-box.exe`。
    #[test]
    fn windows_command_lines_match_case_insensitively() {
        let data_dir = r"C:\Users\Alice\.veyl";
        let binary = r"C:\Users\Alice\.veyl\runtime\1.14.4\sing-box.exe";
        let config = r"C:\Users\Alice\.veyl\runtime\config.json";

        // CIM 原样：带引号、用户名大小写与记录不同。
        let line = r#""C:\Users\alice\.veyl\runtime\1.14.4\sing-box.exe" run -c "C:\Users\Alice\.veyl\runtime\config.json""#;
        assert!(matches_owned_runtime(line, binary, config, data_dir));

        // 未加引号（路径没有空格）也认。
        let line = r"C:\Users\Alice\.veyl\runtime\1.14.4\sing-box.exe run -c C:\Users\Alice\.veyl\runtime\config.json";
        assert!(matches_owned_runtime(line, binary, config, data_dir));

        // 别的 sing-box 客户端（%ProgramData% 下服务那份）：exe 不同，不认。
        let line =
            r#""C:\ProgramData\Veyl\sing-box.exe" run -c "C:\ProgramData\Veyl\config.json""#;
        assert!(!matches_owned_runtime(
            line,
            binary,
            r"C:\ProgramData\Veyl\config.json",
            data_dir
        ));

        // exe 是我们那份，但配置在 data_dir 之外。
        let line = r#""C:\Users\Alice\.veyl\runtime\1.14.4\sing-box.exe" run -c "C:\Temp\config.json""#;
        assert!(!matches_owned_runtime(
            line,
            binary,
            r"C:\Temp\config.json",
            data_dir
        ));

        // 命令行里没有这份配置：不认。
        let line = r#""C:\Users\Alice\.veyl\runtime\1.14.4\sing-box.exe" run"#;
        assert!(!matches_owned_runtime(line, binary, config, data_dir));
    }

    /// PowerShell 5.1 重定向 stdout 可能带 UTF-8 BOM（`trim` 去不掉）：
    /// 剥掉后仍要能匹配，否则回收会静默跳过。
    #[test]
    fn a_byte_order_mark_does_not_break_the_match() {
        let data_dir = r"C:\Users\Alice\.veyl";
        let binary = r"C:\Users\Alice\.veyl\runtime\1.14.4\sing-box.exe";
        let config = r"C:\Users\Alice\.veyl\runtime\config.json";

        let line = format!("\u{feff}\"{binary}\" run -c \"{config}\"");
        assert!(matches_owned_runtime(&line, binary, config, data_dir));

        // BOM 出现在配置/路径字符串里也不影响规范化比较。
        let line = format!("\"{binary}\" run -c \"\u{feff}{config}\"");
        assert!(matches_owned_runtime(&line, binary, config, data_dir));
    }

    #[tokio::test]
    async fn terminates_a_long_running_child() {
        #[cfg(unix)]
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        #[cfg(windows)]
        let mut child = Command::new("cmd").args(["/C", "ping -n 30 127.0.0.1"]).spawn().unwrap();

        assert!(try_exit(&mut child).is_none());
        terminate(&mut child, Duration::from_secs(2)).await.unwrap();
        assert!(try_exit(&mut child).is_some());
    }
}
