//! 把构建期事实注入编译：bundle id、Team、随包 runtime 与规则归档的哈希。
//!
//! 共享 crate 读不到依赖方 build script 的 `cargo:rustc-env`，所以这些值在本包
//! 里编好，再由 `tun_identity.rs` 组装成 `veyl_tun::identity::Identity`。
//!
//! 产物缺失不阻断编译（M1-A 的界面与导入不依赖它们），但会打 `cargo:warning`，
//! 并且连接时 helper 会以 `runtime_missing` / `rule_set_missing` 明确报错。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

const DEFAULT_TEAM_ID: &str = "2XYK8RBB6M";

/// build script 编译给**宿主**跑，所以不能用 `cfg!(target_os)`，要读 cargo 注入的
/// 目标平台。
fn target_is_windows() -> bool {
    env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
}

fn main() {
    let windows = target_is_windows();
    let runtime_binary = format!(
        "resources/runtime/{}",
        if windows { "sing-box.exe" } else { "sing-box" }
    );
    let config_file = match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => "tauri.macos.conf.json",
        Ok("windows") => "tauri.windows.conf.json",
        _ => "tauri.conf.json",
    };
    println!("cargo:rerun-if-changed={config_file}");
    println!("cargo:rerun-if-changed={runtime_binary}");
    println!("cargo:rerun-if-changed=resources/rules");
    println!("cargo:rerun-if-env-changed=VEYL_TEAM_ID");

    let identifier = read_identifier(config_file)
        .unwrap_or_else(|| panic!("{config_file} 里必须有一个顶层 identifier"));
    println!("cargo:rustc-env=VEYL_BUNDLE_IDENTIFIER={identifier}");

    let team_id = env::var("VEYL_TEAM_ID").unwrap_or_else(|_| DEFAULT_TEAM_ID.to_string());
    assert!(
        team_id.len() == 10 && team_id.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()),
        "VEYL_TEAM_ID 必须是 10 位大写字母或数字：{team_id}"
    );
    println!("cargo:rustc-env=VEYL_TEAM_ID={team_id}");

    let runtime_sha = match sha256_file(Path::new(&runtime_binary)) {
        Some(digest) => digest,
        None => {
            println!(
                "cargo:warning={runtime_binary} 不存在：这次构建没有随包运行时，TUN 连接会报 runtime_missing"
            );
            String::new()
        }
    };
    println!("cargo:rustc-env=VEYL_RUNTIME_SHA256={runtime_sha}");

    // Windows 的 TUN 还要随包 wintun.dll；其它平台没有这个概念，给空串。
    let wintun_sha = if windows {
        println!("cargo:rerun-if-changed=resources/runtime/wintun.dll");
        match sha256_file(Path::new("resources/runtime/wintun.dll")) {
            Some(digest) => digest,
            None => {
                println!(
                    "cargo:warning=resources/runtime/wintun.dll 不存在：Windows 上建 TUN 会报 runtime_missing"
                );
                String::new()
            }
        }
    } else {
        String::new()
    };
    println!("cargo:rustc-env=VEYL_WINTUN_SHA256={wintun_sha}");

    // Windows 的签名策略：服务按这两个值判断「对端是不是我们签名的客户端」。
    // **不设就是失败关闭**：发布构建里服务会拒绝包括自己客户端在内的所有连接。
    // 发布脚本注入它们；本地开发用 VEYL_WIN_ALLOW_UNSIGNED_DEV 显式放行（仅 debug）。
    for key in [
        "VEYL_WIN_PUBLISHER",
        "VEYL_WIN_CERT_THUMBPRINTS",
        "VEYL_WIN_ALLOW_UNSIGNED_DEV",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }

    let rules_sha = match newest_rules_archive() {
        Some(path) => sha256_file(&path).unwrap_or_default(),
        None => {
            println!(
                "cargo:warning=resources/rules/ 下没有 veyl-rules-*.tar.zst：订阅里的规则集会缺失，连接会报 rule_set_missing"
            );
            String::new()
        }
    };
    println!("cargo:rustc-env=VEYL_RULES_ARCHIVE_SHA256={rules_sha}");

    tauri_build::build();
}

fn read_identifier(path: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let end = quoted_end(bytes, i + 1)?;
                let is_key = depth == 1
                    && next_non_ws(bytes, end + 1).map_or(false, |pos| bytes[pos] == b':');
                if is_key && &text[i + 1..end] == "identifier" {
                    let colon = next_non_ws(bytes, end + 1)?;
                    let open = next_non_ws(bytes, colon + 1)?;
                    if bytes.get(open) != Some(&b'"') {
                        return None;
                    }
                    let value_end = quoted_end(bytes, open + 1)?;
                    return Some(text[open + 1..value_end].to_string());
                }
                i = end + 1;
            }
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn quoted_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some(i),
            _ => i += 1,
        }
    }
    None
}

fn next_non_ws(bytes: &[u8], mut i: usize) -> Option<usize> {
    while i < bytes.len() {
        if !bytes[i].is_ascii_whitespace() {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn newest_rules_archive() -> Option<PathBuf> {
    let dir = Path::new("resources/rules");
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let name = path.file_name()?.to_string_lossy().into_owned();
        if !(name.starts_with("veyl-rules-") && name.ends_with(".tar.zst")) {
            continue;
        }
        let modified = entry.metadata().ok()?.modified().ok()?;
        if newest.as_ref().map(|(time, _)| modified > *time).unwrap_or(true) {
            newest = Some((modified, path));
        }
    }
    newest.map(|(_, path)| path)
}

fn sha256_file(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let digest = Sha256::digest(&bytes);
    Some(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}
