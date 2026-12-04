//! 只读文件工具的路径白名单。
//!
//! claurst 的 `Read` / `Glob` / `Grep` 默认可以读任意路径。应用侧只允许它们读
//! 随包内容文档（`<data_dir>/prompts/<lang>` 与会话的 override 目录）和
//! 应用 / 代理日志目录；越界返回 `path_not_allowed`，不 panic，也不把文件内容带进错误。
//!
//! 同一组根目录也交给 `AivpnPermissionHandler`：`Grep` 的目录遍历会跟随符号链接，
//! 结果级权限检查必须按文件真实位置再判一次，否则白名单目录里的一条外部链接
//! 就能绕过入口校验。

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use async_trait::async_trait;
use claurst_tools::{PermissionLevel, Tool, ToolContext, ToolResult};
use serde_json::Value;

/// 给 claurst 内置只读工具加路径门的包装。
pub(crate) struct ReadOnlyPathTool {
    inner: Box<dyn Tool>,
    /// 入参里的路径字段：`Read` 用 `file_path`，`Glob` / `Grep` 用 `path`。
    path_field: &'static str,
    /// `Glob` 的 `pattern` 是拼在 `path` 后面的路径，要一起校验。
    pattern_is_path: bool,
    roots: Vec<PathBuf>,
    default_path: PathBuf,
}

impl ReadOnlyPathTool {
    pub(crate) fn new(
        inner: Box<dyn Tool>,
        path_field: &'static str,
        pattern_is_path: bool,
        roots: Vec<PathBuf>,
        default_path: PathBuf,
    ) -> Self {
        Self {
            inner,
            path_field,
            pattern_is_path,
            roots,
            default_path,
        }
    }

    /// 校验（必要时注入）入参里的路径。`working_dir` 与内层 `ctx.resolve_path` 同语义。
    fn gate_input(&self, input: &mut Value, working_dir: &Path) -> Result<(), String> {
        let Some(object) = input.as_object_mut() else {
            return Err("path_not_allowed: 入参必须是 JSON 对象".to_string());
        };
        let requested = object
            .get(self.path_field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let requested = match requested {
            Some(path) => path,
            // Read 的 file_path 是必填：交给内层报参数错误。
            None if self.path_field == "file_path" => return Ok(()),
            None => {
                let default = self.default_path.to_string_lossy().to_string();
                object.insert(self.path_field.to_string(), Value::String(default.clone()));
                default
            }
        };

        let resolved = resolve_input(working_dir, &requested);
        if !self.allows(&resolved) {
            return Err(self.rejection(&resolved));
        }
        // 内层对目录会报「是目录」，但那句文案可能引导去用已不存在的工具。
        if self.path_field == "file_path" && resolved.is_dir() {
            return Err(format!(
                "Read 只接受文件路径；{} 是目录，列出目录请用 Glob",
                resolved.display()
            ));
        }
        if self.pattern_is_path {
            if let Some(pattern) = object.get("pattern").and_then(Value::as_str) {
                // 绝对 pattern 或带 `..` 的 pattern 能把 base 拽出白名单；
                // 读文档与日志不需要这两种写法，直接拒绝。
                if Path::new(pattern).is_absolute()
                    || Path::new(pattern)
                        .components()
                        .any(|part| part == Component::ParentDir)
                {
                    return Err(self.rejection(&PathBuf::from(pattern)));
                }
                let joined = resolve_input(&resolved, pattern);
                if !self.allows(&joined) {
                    return Err(self.rejection(&joined));
                }
            }
        }
        Ok(())
    }

    fn rejection(&self, path: &Path) -> String {
        let roots = self
            .roots
            .iter()
            .map(|root| root.display().to_string())
            .collect::<Vec<_>>()
            .join("、");
        format!(
            "path_not_allowed: {} 不在允许读取的目录内。可读目录：{roots}",
            path.display()
        )
    }

    fn allows(&self, path: &Path) -> bool {
        is_allowed(&self.roots, path)
    }
}

/// 会话可读的根目录，以及与工具白名单同源的默认搜索目录。
///
/// helper / sing-box 日志含节点地址与连接目标，`IssueReport` 都要先脱敏才给模型；
/// 这里不开放，诊断走已脱敏的 `RuntimeLogs`。
pub(crate) fn readable_roots(lang: &str) -> (Vec<PathBuf>, PathBuf) {
    let released = super::prompts::released(lang);
    let data_dir = crate::runtime::default_app_data_dir();
    let override_dir = data_dir
        .join("prompts")
        .join("override")
        .join(&released.lang);
    let logs = super::LogDirs::detect();
    let mut roots = vec![released.dir.clone(), override_dir];
    for dir in [&logs.app, &logs.proxy] {
        if !roots.iter().any(|existing| existing == dir) {
            roots.push(dir.clone());
        }
    }
    let default_path = released.dir.clone();
    (roots, default_path)
}

/// 路径是否落在任一允许根目录内。符号链接按真实位置判定。
pub(crate) fn is_allowed(roots: &[PathBuf], path: &Path) -> bool {
    let candidate = canonical_or_lexical(path);
    roots.iter().any(|root| {
        let root = canonical_or_lexical(root);
        candidate == root || candidate.starts_with(&root)
    })
}

fn resolve_input(base: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

/// 尽量做真实解析：完整路径存在时 `canonicalize`（会跟随符号链接）；
/// 不存在时找最深的存在祖先规范化，再拼回剩余部分。最后按词法去重 `..`。
pub(crate) fn canonical_or_lexical(path: &Path) -> PathBuf {
    if let Ok(resolved) = path.canonicalize() {
        return resolved;
    }
    let normalized = normalize(path);
    let mut current = normalized.clone();
    let mut tail: Vec<OsString> = Vec::new();
    loop {
        if let Ok(mut resolved) = current.canonicalize() {
            for part in tail.iter().rev() {
                resolved.push(part);
            }
            return normalize(&resolved);
        }
        let Some(name) = current.file_name().map(|name| name.to_os_string()) else {
            return normalized;
        };
        tail.push(name);
        if !current.pop() {
            return normalized;
        }
    }
}

/// 词法规范化：去掉 `.`，消解 `..`，不触盘。
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component.as_os_str());
                }
            }
            Component::RootDir | Component::Prefix(_) => out.push(component.as_os_str()),
            Component::Normal(name) => out.push(name),
        }
    }
    out
}

#[async_trait]
impl Tool for ReadOnlyPathTool {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn permission_level(&self) -> PermissionLevel {
        self.inner.permission_level()
    }

    fn self_gates(&self) -> bool {
        self.inner.self_gates()
    }

    fn advanced(&self) -> bool {
        self.inner.advanced()
    }

    fn input_schema(&self) -> Value {
        let mut schema = self.inner.input_schema();
        if let Some(field) = schema
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .and_then(|properties| properties.get_mut(self.path_field))
            .and_then(Value::as_object_mut)
        {
            let hint = match self.path_field {
                "file_path" => "Absolute path. Only the app's prompts and logs directories are readable.",
                _ => "Directory to search in. Defaults to the bundled content docs directory; only the app's prompts and logs directories are readable.",
            };
            field.insert("description".to_string(), Value::String(hint.to_string()));
        }
        schema
    }

    async fn execute(&self, mut input: Value, ctx: &ToolContext) -> ToolResult {
        if let Err(message) = self.gate_input(&mut input, &ctx.working_dir) {
            return ToolResult::error(message);
        }
        self.inner.execute(input, ctx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    struct DummyTool;

    #[async_trait]
    impl Tool for DummyTool {
        fn name(&self) -> &str {
            "Dummy"
        }

        fn description(&self) -> &str {
            "dummy"
        }

        fn permission_level(&self) -> PermissionLevel {
            PermissionLevel::ReadOnly
        }

        fn input_schema(&self) -> Value {
            json!({ "type": "object", "properties": {} })
        }

        async fn execute(&self, _input: Value, _ctx: &ToolContext) -> ToolResult {
            ToolResult::success("ok")
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("veyl-readonly-paths-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tool(path_field: &'static str, roots: Vec<PathBuf>, default: PathBuf) -> ReadOnlyPathTool {
        ReadOnlyPathTool::new(
            Box::new(DummyTool),
            path_field,
            path_field == "path",
            roots,
            default,
        )
    }

    #[test]
    fn allows_reads_under_prompt_and_log_roots() {
        let root = temp_dir("allow");
        let prompt = root.join("prompts/zh");
        let logs = root.join("logs");
        std::fs::create_dir_all(&prompt).unwrap();
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(prompt.join("product.md"), "x").unwrap();
        std::fs::write(logs.join("app.log"), "x").unwrap();

        let read = tool(
            "file_path",
            vec![prompt.clone(), logs.clone()],
            prompt.clone(),
        );
        let mut input = json!({ "file_path": prompt.join("product.md").to_string_lossy() });
        assert!(read.gate_input(&mut input, &root).is_ok());

        let mut input = json!({ "file_path": logs.join("app.log").to_string_lossy() });
        assert!(read.gate_input(&mut input, &root).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_outside_paths_and_parent_traversal() {
        let root = temp_dir("reject");
        let prompt = root.join("prompts/zh");
        std::fs::create_dir_all(&prompt).unwrap();
        let outside = root.join("outside.txt");
        std::fs::write(&outside, "secret").unwrap();

        let read = tool("file_path", vec![prompt.clone()], prompt.clone());
        // 绝对路径在白名单外。
        let mut input = json!({ "file_path": outside.to_string_lossy() });
        let error = read.gate_input(&mut input, &root).unwrap_err();
        assert!(error.contains("path_not_allowed"), "{error}");

        // 从允许目录用 `..` 穿出去。
        let mut input = json!({
            "file_path": prompt.join("../outside.txt").to_string_lossy()
        });
        let error = read.gate_input(&mut input, &root).unwrap_err();
        assert!(error.contains("path_not_allowed"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_pointing_outside() {
        let root = temp_dir("symlink");
        let prompt = root.join("prompts/zh");
        let outside = root.join("outside.txt");
        std::fs::create_dir_all(&prompt).unwrap();
        std::fs::write(&outside, "secret").unwrap();
        symlink(&outside, prompt.join("escape.md")).unwrap();

        let read = tool("file_path", vec![prompt.clone()], prompt.clone());
        let mut input = json!({ "file_path": prompt.join("escape.md").to_string_lossy() });
        let error = read.gate_input(&mut input, &root).unwrap_err();
        assert!(error.contains("path_not_allowed"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_search_path_defaults_to_the_prompt_root() {
        let root = temp_dir("default");
        let prompt = root.join("prompts/zh");
        std::fs::create_dir_all(&prompt).unwrap();

        let glob = tool("path", vec![prompt.clone()], prompt.clone());
        let mut input = json!({ "pattern": "*.md" });
        glob.gate_input(&mut input, &root).unwrap();
        assert_eq!(
            input["path"].as_str().unwrap(),
            prompt.to_string_lossy(),
            "Glob/Grep 未给 path 时应注入 prompt 根目录"
        );

        let grep = tool("path", vec![prompt.clone()], prompt.clone());
        let mut input = json!({ "pattern": "needle" });
        grep.gate_input(&mut input, &root).unwrap();
        assert_eq!(input["path"].as_str().unwrap(), prompt.to_string_lossy());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn glob_patterns_cannot_escape_the_root() {
        let root = temp_dir("pattern");
        let prompt = root.join("prompts/zh");
        std::fs::create_dir_all(&prompt).unwrap();

        let glob = tool("path", vec![prompt.clone()], prompt.clone());
        let mut input = json!({
            "pattern": "../outside*",
            "path": prompt.to_string_lossy()
        });
        let error = glob.gate_input(&mut input, &root).unwrap_err();
        assert!(error.contains("path_not_allowed"), "{error}");

        let mut input = json!({
            "pattern": "/etc/*",
            "path": prompt.to_string_lossy()
        });
        let error = glob.gate_input(&mut input, &root).unwrap_err();
        assert!(error.contains("path_not_allowed"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_read_without_a_path_is_left_to_the_inner_tool() {
        let root = temp_dir("missing");
        let prompt = root.join("prompts/zh");
        std::fs::create_dir_all(&prompt).unwrap();

        let read = tool("file_path", vec![prompt.clone()], prompt.clone());
        let mut input = json!({});
        read.gate_input(&mut input, &root).unwrap();
        assert!(input.get("file_path").is_none(), "不应替 Read 编造路径");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_read_on_a_directory_points_at_glob() {
        let root = temp_dir("directory");
        let prompt = root.join("prompts/zh");
        std::fs::create_dir_all(&prompt).unwrap();

        let read = tool("file_path", vec![prompt.clone()], prompt.clone());
        let mut input = json!({ "file_path": prompt.to_string_lossy() });
        let error = read.gate_input(&mut input, &root).unwrap_err();
        assert!(error.contains("Glob"), "{error}");
        assert!(!error.contains("Bash"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn real_context(working_dir: PathBuf, roots: Vec<PathBuf>) -> claurst_tools::ToolContext {
        use claurst_core::file_history::FileHistory;
        use claurst_core::{CostTracker, PermissionMode};
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;

        claurst_tools::ToolContext {
            working_dir,
            permission_mode: PermissionMode::BypassPermissions,
            permission_handler: Arc::new(
                crate::agent::permission_handler::AivpnPermissionHandler::new(roots),
            ),
            cost_tracker: CostTracker::with_model("test"),
            session_id: "readonly-paths-test".to_string(),
            file_history: Arc::new(parking_lot::Mutex::new(FileHistory::new())),
            current_turn: Arc::new(AtomicUsize::new(0)),
            non_interactive: true,
            mcp_manager: None,
            config: Default::default(),
            managed_agent_config: None,
            completion_notifier: None,
            pending_permissions: None,
            permission_manager: None,
            user_question_tx: None,
            cancel_token: tokio_util::sync::CancellationToken::new(),
            batch_rejection: Default::default(),
        }
    }

    #[tokio::test]
    async fn real_grep_defaults_to_the_docs_and_treats_dots_as_a_regex() {
        let root = temp_dir("grep-real");
        let docs = root.join("prompts/zh");
        let sessions = root.join("sessions");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(docs.join("product.md"), "aXYb needle\n").unwrap();

        let ctx = real_context(sessions, vec![docs.clone()]);
        let grep = ReadOnlyPathTool::new(
            Box::new(claurst_tools::GrepTool),
            "path",
            false,
            vec![docs.clone()],
            docs.clone(),
        );

        // 未给 path：落到内容文档目录。
        let result = grep.execute(json!({ "pattern": "needle" }), &ctx).await;
        assert!(!result.is_error, "{}", result.content);
        assert!(result.content.contains("product.md"), "{}", result.content);

        // 正则里的 `..` 是通配符，不是路径穿越，必须放行。
        let result = grep
            .execute(json!({ "pattern": "a..b", "output_mode": "content" }), &ctx)
            .await;
        assert!(!result.is_error, "{}", result.content);
        assert!(result.content.contains("aXYb"), "{}", result.content);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn grep_walk_cannot_follow_a_symlink_out_of_the_root() {
        let root = temp_dir("grep-symlink");
        let docs = root.join("prompts/zh");
        let sessions = root.join("sessions");
        let outside = root.join("outside");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(docs.join("product.md"), "needle\n").unwrap();
        std::fs::write(outside.join("secret.txt"), "needle\n").unwrap();
        symlink(&outside, docs.join("escape")).unwrap();

        let ctx = real_context(sessions, vec![docs.clone()]);
        let grep = ReadOnlyPathTool::new(
            Box::new(claurst_tools::GrepTool),
            "path",
            false,
            vec![docs.clone()],
            docs.clone(),
        );

        let result = grep.execute(json!({ "pattern": "needle" }), &ctx).await;
        assert!(
            result.is_error,
            "遍历到根目录外的符号链接应被结果级校验拒绝：{}",
            result.content
        );
        assert!(
            result.content.contains("Permission denied"),
            "{}",
            result.content
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
