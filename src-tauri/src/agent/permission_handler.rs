//! Claurst 权限层的裁决。
//!
//! **审批已移除**（2026-11-02 用户拍板）：不弹权限卡。
//! 这个 handler 仍然必须存在（`ToolContext` 要一个 `Arc<dyn PermissionHandler>`）。
//!
//! 裁决分两类：
//! - 没有 `path` 的请求一律 `Allow`：真正的风险控制在 Veyl 工具自己的参数校验与
//!   服务层前置检查里（例如「不能删活动配置」），审批不参与。
//! - 带 `path` 的请求只放行只读白名单内的路径（与 `Read` / `Glob` / `Grep` 的
//!   入口校验同源）。这一层挡的是**遍历阶段**的符号链接：`Grep` 的目录遍历会
//!   跟随链接，入口只校验 base，结果级检查必须按文件真实位置再判一次。

use std::path::{Path, PathBuf};

use claurst_core::permissions::{PermissionDecision, PermissionHandler, PermissionRequest};

use crate::claurst_session::readonly_paths::is_allowed;

pub struct AivpnPermissionHandler {
    /// 只读文件的允许根目录；由会话按语言解析后传入。
    allowed_roots: Vec<PathBuf>,
}

impl AivpnPermissionHandler {
    pub fn new(allowed_roots: Vec<PathBuf>) -> Self {
        Self { allowed_roots }
    }
}

impl PermissionHandler for AivpnPermissionHandler {
    fn check_permission(&self, request: &PermissionRequest) -> PermissionDecision {
        let Some(path) = request.path.as_deref() else {
            return PermissionDecision::Allow;
        };
        if is_allowed(&self.allowed_roots, Path::new(path)) {
            PermissionDecision::Allow
        } else {
            PermissionDecision::Deny
        }
    }

    fn request_permission(&self, request: &PermissionRequest) -> PermissionDecision {
        self.check_permission(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    fn request(path: Option<&Path>) -> PermissionRequest {
        PermissionRequest {
            tool_name: "VpnConnect".to_string(),
            description: "连接节点".to_string(),
            details: None,
            is_read_only: false,
            path: path.map(|path| path.display().to_string()),
            working_dir: None,
            allowed_roots: Vec::new(),
            context_description: None,
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "veyl-permission-handler-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn requests_without_a_path_are_allowed() {
        let handler = AivpnPermissionHandler::new(Vec::new());
        let request = request(None);
        assert!(matches!(
            handler.check_permission(&request),
            PermissionDecision::Allow
        ));
        assert!(matches!(
            handler.request_permission(&request),
            PermissionDecision::Allow
        ));
    }

    #[test]
    fn paths_under_an_allowed_root_are_allowed() {
        let root = temp_dir("allow");
        let prompt = root.join("prompts/zh");
        std::fs::create_dir_all(&prompt).unwrap();
        std::fs::write(prompt.join("product.md"), "x").unwrap();

        let handler = AivpnPermissionHandler::new(vec![prompt.clone()]);
        let inside = request(Some(&prompt.join("product.md")));
        assert!(matches!(
            handler.check_permission(&inside),
            PermissionDecision::Allow
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn paths_outside_every_root_are_denied() {
        let root = temp_dir("deny");
        let prompt = root.join("prompts/zh");
        std::fs::create_dir_all(&prompt).unwrap();
        let outside = root.join("secret.txt");
        std::fs::write(&outside, "secret").unwrap();

        let handler = AivpnPermissionHandler::new(vec![prompt.clone()]);
        let outside = request(Some(&outside));
        assert!(matches!(
            handler.check_permission(&outside),
            PermissionDecision::Deny
        ));
        // 从允许目录用 `..` 穿出去同样拒绝。
        let escape = request(Some(&prompt.join("../secret.txt")));
        assert!(matches!(
            handler.check_permission(&escape),
            PermissionDecision::Deny
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_that_point_outside_are_denied() {
        let root = temp_dir("symlink");
        let prompt = root.join("prompts/zh");
        let outside = root.join(".ssh");
        std::fs::create_dir_all(&prompt).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("id_ed25519"), "secret").unwrap();
        symlink(&outside, prompt.join("escape")).unwrap();

        let handler = AivpnPermissionHandler::new(vec![prompt.clone()]);
        // 入口路径看似在根目录内，真实位置在根目录外。
        let linked = request(Some(&prompt.join("escape/id_ed25519")));
        assert!(matches!(
            handler.check_permission(&linked),
            PermissionDecision::Deny
        ));
        let _ = std::fs::remove_dir_all(&root);
    }
}
