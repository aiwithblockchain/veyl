//! 启动时检查应用位置：不在「应用程序」里运行时，用原生对话框引导一键移过去。
//!
//! 从 DMG 挂载卷或「下载」直接双击运行时，`/Applications` 之外无法走
//! SMAppService 注册后台组件；这里在启动早期就拦住，而不是等切 TUN 才报
//! `runtime_missing`。只涉及原生对话框，不新增 IPC 命令，前端不参与。

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// 沿可执行文件路径向上找最近的 `.app` 祖先。
///
/// `tauri dev` 的裸二进制（`target/debug/veyl`）没有 `.app` 祖先，返回 `None`。
pub fn find_app_bundle(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .find(|ancestor| {
            ancestor
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".app"))
        })
        .map(Path::to_path_buf)
}

/// 应用是否不在 `install_root` 里面（解析符号链接后按路径分量比较）。
///
/// 任何一边 canonicalize 失败都保守返回 `false`：异常路径不弹框。
pub fn needs_relocation_in(bundle: &Path, install_root: &Path) -> bool {
    let real_bundle = match std::fs::canonicalize(bundle) {
        Ok(path) => path,
        Err(error) => {
            log::warn!("应用位置检查：无法解析 {}：{error}", bundle.display());
            return false;
        }
    };
    let real_root = match std::fs::canonicalize(install_root) {
        Ok(path) => path,
        Err(error) => {
            log::warn!(
                "应用位置检查：无法解析安装目录 {}：{error}",
                install_root.display()
            );
            return false;
        }
    };
    !real_bundle.starts_with(real_root)
}

/// 把应用包移到 `install_root/<同名>.app`，返回目标路径。
///
/// 用 `/usr/bin/ditto` 复制（跨卷、保留签名与权限）；复制成功后尽量删掉原件，
/// 让它在可写卷上成为「移动」。只读卷（DMG 挂载卷）删不掉原件时忽略错误。
pub fn move_bundle(source: &Path, install_root: &Path) -> Result<PathBuf, String> {
    let name = source
        .file_name()
        .ok_or_else(|| format!("源路径没有名称：{}", source.display()))?;
    let target = install_root.join(name);

    // 已经在目标位置（同一份，或符号链接指向同一份）：直接成功，绝不能删目标。
    if let (Ok(source_real), Ok(target_real)) = (
        std::fs::canonicalize(source),
        std::fs::canonicalize(&target),
    ) {
        if source_real == target_real {
            return Ok(target);
        }
    }

    match std::fs::symlink_metadata(&target) {
        Ok(meta) => {
            if !meta.file_type().is_dir() {
                return Err(format!(
                    "目标位置已有同名文件而不是应用：{}",
                    target.display()
                ));
            }
            std::fs::remove_dir_all(&target).map_err(|error| format!("删除旧副本失败：{error}"))?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("检查目标位置失败：{error}")),
    }

    let output = Command::new("/usr/bin/ditto")
        .arg(source)
        .arg(&target)
        .output()
        .map_err(|error| format!("无法运行 ditto：{error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let summary = stderr.trim();
        return Err(if summary.is_empty() {
            format!("复制失败（{}）", output.status)
        } else {
            format!("复制失败：{summary}")
        });
    }

    if let Err(error) = std::fs::remove_dir_all(source) {
        log::debug!("移走旧位置失败（只读卷或无权删除，忽略）：{error}");
    }
    Ok(target)
}

/// 等当前进程退出后再用 `/usr/bin/open -n` 打开新副本。
///
/// 新副本若在旧进程退出前启动，会被单实例插件立刻退掉；脱离的 shell 避开这个竞态。
pub fn relaunch_after_exit(target: &Path, pid: u32) {
    let script =
        r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open -n "$2""#;
    let result = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("sh")
        .arg(pid.to_string())
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Err(error) = result {
        log::error!("重新打开新副本失败：{error}");
    }
}

#[cfg(target_os = "macos")]
use tauri::Manager;

#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
struct LocationTexts {
    title: &'static str,
    message: &'static str,
    primary: &'static str,
    secondary: &'static str,
    failure_title: &'static str,
    failure_before_error: &'static str,
    failure_after_error: &'static str,
    failure_open: &'static str,
}

#[cfg(target_os = "macos")]
fn texts_for(language: &str) -> LocationTexts {
    if language == "zh" {
        LocationTexts {
            title: "请把 Veyl 移到「应用程序」",
            message: "Veyl 正在其他位置运行。把它移到「应用程序」文件夹并从那里打开，「Tun 模式」才能正常使用。",
            primary: "移到「应用程序」并重新打开",
            secondary: "退出",
            failure_title: "没能移到「应用程序」",
            failure_before_error: "请手动把 Veyl 拖进「应用程序」文件夹，再从那里打开。\n（",
            failure_after_error: "）",
            failure_open: "打开「应用程序」",
        }
    } else {
        LocationTexts {
            title: "Move Veyl to Applications",
            message: "Veyl is running from another location. Move it to the Applications folder and open it from there so Tun mode can work.",
            primary: "Move to Applications & Reopen",
            secondary: "Quit",
            failure_title: "Couldn't move to Applications",
            failure_before_error: "Drag Veyl into the Applications folder manually, then open it from there.\n(",
            failure_after_error: ")",
            failure_open: "Open Applications",
        }
    }
}

/// 读当前界面语言；拿不到库时按中文。
#[cfg(target_os = "macos")]
fn current_language() -> &'static str {
    let Some(store) = crate::store::global() else {
        return "zh";
    };
    let selected = {
        let conn = store.conn();
        crate::store::settings::app_language(&conn)
    };
    crate::i18n::resolve(selected)
}

/// 启动挂钩：由 `lib.rs` 的 setup 调用一次（第二实例不会走到 setup）。
#[cfg(target_os = "macos")]
pub fn spawn_startup_check(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        // 等主窗口真正显示出来再弹框；最多等 30 秒（同启动代理恢复的重试）。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let shown = app
                .get_webview_window("main")
                .and_then(|window| window.is_visible().ok())
                .unwrap_or(false);
            if shown || std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }

        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                log::warn!("应用位置检查：读取当前可执行文件路径失败：{error}");
                return;
            }
        };
        let Some(bundle) = find_app_bundle(&exe) else {
            return;
        };
        let install_root = Path::new("/Applications");
        if !needs_relocation_in(&bundle, install_root) {
            return;
        }
        log::info!(
            "应用位置：{} 不在 {}，引导移到「应用程序」",
            bundle.display(),
            install_root.display()
        );
        show_move_dialog(app, bundle, install_root.to_path_buf());
    });
}

#[cfg(not(target_os = "macos"))]
pub fn spawn_startup_check(_app: tauri::AppHandle) {}

#[cfg(target_os = "macos")]
fn show_move_dialog(app: tauri::AppHandle, source: PathBuf, install_root: PathBuf) {
    use tauri_plugin_dialog::{
        DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
    };

    let texts = texts_for(current_language());
    let mut builder = app
        .dialog()
        .message(texts.message)
        .title(texts.title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            texts.primary.to_string(),
            texts.secondary.to_string(),
        ));
    if let Some(window) = app.get_webview_window("main") {
        builder = builder.parent(&window);
    }
    let dialog_app = app.clone();
    builder.show_with_result(move |result| {
        // OkCancelCustom 的第一个参数对应 Ok（macOS 默认按钮），第二个对应 Cancel。
        let chose_primary = matches!(
            &result,
            MessageDialogResult::Custom(label) if *label == texts.primary
        );
        if !chose_primary {
            std::process::exit(0);
        }
        match move_bundle(&source, &install_root) {
            Ok(target) => {
                log::info!("应用已移到 {}，退出后重新打开", target.display());
                relaunch_after_exit(&target, std::process::id());
                std::process::exit(0);
            }
            Err(error) => {
                log::warn!("移动应用到「应用程序」失败：{error}");
                show_failure_dialog(dialog_app, error, texts);
            }
        }
    });
}

#[cfg(target_os = "macos")]
fn show_failure_dialog(app: tauri::AppHandle, error: String, texts: LocationTexts) {
    use tauri_plugin_dialog::{
        DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
    };

    let message = format!(
        "{}{error}{}",
        texts.failure_before_error, texts.failure_after_error
    );
    let mut builder = app
        .dialog()
        .message(message)
        .title(texts.failure_title)
        .kind(MessageDialogKind::Error)
        .buttons(MessageDialogButtons::OkCancelCustom(
            texts.failure_open.to_string(),
            texts.secondary.to_string(),
        ));
    if let Some(window) = app.get_webview_window("main") {
        builder = builder.parent(&window);
    }
    builder.show_with_result(move |result| {
        let open_applications = matches!(
            &result,
            MessageDialogResult::Custom(label) if *label == texts.failure_open
        );
        if open_applications {
            let _ = Command::new("/usr/bin/open")
                .arg("/Applications")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
        std::process::exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("veyl-apploc-{tag}-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn find_app_bundle_returns_nearest_app_ancestor() {
        let exe = Path::new("/Applications/Veyl.app/Contents/MacOS/veyl");
        assert_eq!(
            find_app_bundle(exe),
            Some(PathBuf::from("/Applications/Veyl.app"))
        );

        let mounted = Path::new("/Volumes/Veyl 1.1.7/Veyl.app/Contents/MacOS/veyl");
        assert_eq!(
            find_app_bundle(mounted),
            Some(PathBuf::from("/Volumes/Veyl 1.1.7/Veyl.app"))
        );
    }

    #[test]
    fn find_app_bundle_returns_none_for_bare_binary() {
        assert_eq!(
            find_app_bundle(Path::new(
                "/Users/wesley/ai/veyl/src-tauri/target/debug/veyl"
            )),
            None
        );
        assert_eq!(find_app_bundle(Path::new("/Applications/not-an-app")), None);
    }

    #[test]
    fn needs_relocation_is_false_inside_install_root() {
        let root = temp_root("inside");
        let install = root.join("Applications");
        let bundle = install.join("Veyl.app");
        std::fs::create_dir_all(&bundle).unwrap();
        assert!(!needs_relocation_in(&bundle, &install));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn needs_relocation_is_true_outside_install_root() {
        let root = temp_root("outside");
        let install = root.join("Applications");
        std::fs::create_dir_all(&install).unwrap();
        let mounted = root.join("Volumes").join("Veyl").join("Veyl.app");
        let downloads = root.join("Downloads").join("Veyl.app");
        std::fs::create_dir_all(&mounted).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        assert!(needs_relocation_in(&mounted, &install));
        assert!(needs_relocation_in(&downloads, &install));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn needs_relocation_is_false_when_paths_cannot_be_resolved() {
        let root = temp_root("missing");
        let install = root.join("Applications");
        std::fs::create_dir_all(&install).unwrap();
        let missing = root.join("Volumes").join("Gone").join("Veyl.app");
        assert!(!needs_relocation_in(&missing, &install));
        assert!(!needs_relocation_in(
            &root.join("Veyl.app"),
            &root.join("no-such-root")
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn move_bundle_moves_into_install_root() {
        let root = temp_root("move");
        let source = root.join("Volumes").join("Veyl").join("Veyl.app");
        std::fs::create_dir_all(source.join("Contents")).unwrap();
        std::fs::write(source.join("marker.txt"), "new").unwrap();
        let install = root.join("Applications");
        std::fs::create_dir_all(&install).unwrap();

        let target = move_bundle(&source, &install).expect("移动应成功");
        assert_eq!(target, install.join("Veyl.app"));
        assert_eq!(
            std::fs::read_to_string(target.join("marker.txt")).unwrap(),
            "new"
        );
        assert!(!source.exists(), "可写卷上的原件应当被删掉");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn move_bundle_replaces_existing_target() {
        let root = temp_root("replace");
        let source = root.join("Volumes").join("Veyl").join("Veyl.app");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("marker.txt"), "new").unwrap();
        let install = root.join("Applications");
        let target = install.join("Veyl.app");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("stale.txt"), "old").unwrap();

        let moved = move_bundle(&source, &install).expect("替换应成功");
        assert_eq!(moved, target);
        assert_eq!(
            std::fs::read_to_string(target.join("marker.txt")).unwrap(),
            "new"
        );
        assert!(
            !target.join("stale.txt").exists(),
            "旧副本里的文件必须随替换消失"
        );
        assert!(!source.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn move_bundle_ignores_failed_source_removal_on_read_only_volume() {
        use std::os::unix::fs::PermissionsExt;

        let root = temp_root("readonly");
        let volume = root.join("Volumes").join("DMG");
        std::fs::create_dir_all(&volume).unwrap();
        let source = volume.join("Veyl.app");
        std::fs::create_dir_all(source.join("Contents")).unwrap();
        std::fs::write(source.join("marker.txt"), "new").unwrap();
        let install = root.join("Applications");
        std::fs::create_dir_all(&install).unwrap();
        // 只读卷：原件位于不能删除条目的父目录下，remove_dir_all 会失败。
        std::fs::set_permissions(&volume, std::fs::Permissions::from_mode(0o555)).unwrap();

        let result = move_bundle(&source, &install);
        // 先恢复权限再断言，失败时也能清理。
        let _ = std::fs::set_permissions(&volume, std::fs::Permissions::from_mode(0o755));

        let target = result.expect("删不掉原件不应让移动失败");
        assert_eq!(target, install.join("Veyl.app"));
        assert_eq!(
            std::fs::read_to_string(target.join("marker.txt")).unwrap(),
            "new"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn move_bundle_is_a_noop_when_already_in_place() {
        let root = temp_root("inplace");
        let install = root.join("Applications");
        let source = install.join("Veyl.app");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("marker.txt"), "keep").unwrap();

        let target = move_bundle(&source, &install).expect("已在目标位置应直接成功");
        assert_eq!(target, source);
        assert_eq!(
            std::fs::read_to_string(source.join("marker.txt")).unwrap(),
            "keep"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn move_bundle_refuses_a_non_directory_target() {
        let root = temp_root("badtarget");
        let source = root.join("Volumes").join("Veyl").join("Veyl.app");
        std::fs::create_dir_all(&source).unwrap();
        let install = root.join("Applications");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(install.join("Veyl.app"), "file").unwrap();

        assert!(move_bundle(&source, &install).is_err());
        assert!(source.exists(), "失败时不能动原件");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn location_texts_cover_both_languages() {
        let zh = texts_for("zh");
        assert_eq!(zh.title, "请把 Veyl 移到「应用程序」");
        assert!(
            zh.message.contains("「Tun 模式」"),
            "中文正文统一写「Tun 模式」"
        );
        assert_eq!(zh.primary, "移到「应用程序」并重新打开");
        assert_eq!(zh.secondary, "退出");
        assert_eq!(
            format!(
                "{}{}{}",
                zh.failure_before_error, "err", zh.failure_after_error
            ),
            "请手动把 Veyl 拖进「应用程序」文件夹，再从那里打开。\n（err）"
        );
        let en = texts_for("en");
        assert_eq!(en.title, "Move Veyl to Applications");
        assert!(en.message.contains("Tun mode"), "英文正文统一写 Tun mode");
        assert!(!en.message.contains("TUN mode"));
        assert_eq!(en.primary, "Move to Applications & Reopen");
        assert_eq!(en.secondary, "Quit");
        assert_eq!(
            format!(
                "{}{}{}",
                en.failure_before_error, "err", en.failure_after_error
            ),
            "Drag Veyl into the Applications folder manually, then open it from there.\n(err)"
        );
    }
}
