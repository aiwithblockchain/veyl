//! 自动升级的磁盘持久化：安装包、待安装标记与上次安装失败的版本。
//!
//! 布局（`docs/design/platform-runtime/design.md`「App 自动升级」）：
//!
//! ```text
//! <app_data>/updates/update-<version>-<target>.bin
//! <app_data>/updates/pending.json
//! <app_data>/updates/failed.json
//! ```

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 待安装标记。
///
/// `attempts` 在**调用安装之前**加一并落盘，用于防止无限重启：进程在安装中途
/// 崩溃时，下次启动看到 `attempts >= 1` 就不再自动安装。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpdate {
    pub version: String,
    /// 安装包的绝对路径。
    pub file: String,
    pub size: u64,
    pub attempts: u32,
    /// Unix 毫秒。
    pub created_at: i64,
    /// 发布清单里的签名原文（base64）。安装前用它验签；缺失视为校验不过。
    #[serde(default)]
    pub signature: String,
}

pub fn updates_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("updates")
}

fn pending_path(updates_dir: &Path) -> PathBuf {
    updates_dir.join("pending.json")
}

fn failed_path(updates_dir: &Path) -> PathBuf {
    updates_dir.join("failed.json")
}

/// 上次安装失败的版本。自动检查看到同一版本就不再重复下载那 65–80 MB。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FailedUpdate {
    version: String,
    /// Unix 毫秒。
    at: i64,
}

/// 文件名里的版本与 target 只允许字母数字与 `.-_`：版本号来自远端清单，
/// 不能让它拼出目录穿越。
pub fn package_file_name(version: &str, target: &str) -> String {
    fn safe(raw: &str) -> String {
        raw.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    }
    format!("update-{}-{}.bin", safe(version), safe(target))
}

pub fn package_path(updates_dir: &Path, version: &str, target: &str) -> PathBuf {
    updates_dir.join(package_file_name(version, target))
}

/// 读待安装标记。文件不存在或解析失败都按「没有标记」处理（解析失败记一条 warn）。
pub fn read_pending(updates_dir: &Path) -> Option<PendingUpdate> {
    let text = fs::read_to_string(pending_path(updates_dir)).ok()?;
    match serde_json::from_str(&text) {
        Ok(marker) => Some(marker),
        Err(error) => {
            log::warn!("自动升级：pending.json 解析失败，按无标记处理：{error}");
            None
        }
    }
}

/// 写标记：先写临时文件再改名，避免进程中途退出留下半份 JSON。
pub fn write_pending(updates_dir: &Path, marker: &PendingUpdate) -> io::Result<()> {
    write_json(updates_dir, &pending_path(updates_dir), marker)
}

pub fn remove_pending(updates_dir: &Path) {
    let path = pending_path(updates_dir);
    if let Err(error) = fs::remove_file(&path) {
        if error.kind() != io::ErrorKind::NotFound {
            log::warn!("自动升级：删除 pending.json 失败：{error}");
        }
    }
}

/// 标记里的路径必须解析到 `updates_dir` 的**直接子文件**。
///
/// `pending.json` 在用户可写的目录里，版本号又来自远端清单；不校验的话，
/// 一个被改过的标记能让 `fs::read` / `remove_file` 碰到目录外的文件。
pub fn resolve_package(updates_dir: &Path, marker: &PendingUpdate) -> Option<PathBuf> {
    let path = PathBuf::from(&marker.file);
    if !path.is_absolute() {
        return None;
    }
    let dir = updates_dir.canonicalize().ok()?;
    let file = path.canonicalize().ok()?;
    (file.parent() == Some(dir.as_path())).then_some(file)
}

/// 删除标记与安装包。失败只记 warn：残留物不会阻止下次启动。
///
/// 安装包只在能解析回 `updates_dir` 时才删；标记本身永远删。
pub fn clear(updates_dir: &Path, marker: &PendingUpdate) {
    if let Some(file) = resolve_package(updates_dir, marker) {
        if let Err(error) = fs::remove_file(file) {
            if error.kind() != io::ErrorKind::NotFound {
                log::warn!("自动升级：删除安装包失败：{error}");
            }
        }
    }
    remove_pending(updates_dir);
}

/// 记录安装失败的版本：签名校验失败、安装报错、或重启后版本没变。
pub fn record_failed(updates_dir: &Path, version: &str) {
    let payload = FailedUpdate {
        version: version.to_string(),
        at: chrono::Utc::now().timestamp_millis(),
    };
    if let Err(error) = write_json(updates_dir, &failed_path(updates_dir), &payload) {
        log::warn!("自动升级：记录失败版本失败：{error}");
    }
}

pub fn failed_version(updates_dir: &Path) -> Option<String> {
    let text = fs::read_to_string(failed_path(updates_dir)).ok()?;
    serde_json::from_str::<FailedUpdate>(&text)
        .ok()
        .map(|failed| failed.version)
}

pub fn clear_failed(updates_dir: &Path) {
    let path = failed_path(updates_dir);
    if let Err(error) = fs::remove_file(&path) {
        if error.kind() != io::ErrorKind::NotFound {
            log::warn!("自动升级：删除失败版本记录失败：{error}");
        }
    }
}

fn write_json<T: Serialize>(updates_dir: &Path, path: &Path, value: &T) -> io::Result<()> {
    fs::create_dir_all(updates_dir)?;
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    fs::write(&tmp, body)?;
    fs::rename(&tmp, path)
}

/// 没有待安装标记时清掉遗留的下载包（写文件与写标记之间崩溃会留下孤儿）。
/// 只删本模块命名的 `update-*.bin` 与 `*.bin.tmp`，不碰目录里的其他文件。
pub fn remove_orphan_packages(updates_dir: &Path) {
    let Ok(entries) = fs::read_dir(updates_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let orphan =
            name.starts_with("update-") && (name.ends_with(".bin") || name.ends_with(".bin.tmp"));
        if orphan {
            if let Err(error) = fs::remove_file(entry.path()) {
                log::warn!("自动升级：清理遗留安装包失败：{error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("veyl-update-{tag}-{:016x}", rand::random::<u64>()));
        fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    fn marker(version: &str) -> PendingUpdate {
        PendingUpdate {
            version: version.into(),
            file: "/tmp/update.bin".into(),
            size: 42,
            attempts: 1,
            created_at: 1_700_000_000_000,
            signature: "c2ln".into(),
        }
    }

    #[test]
    fn pending_round_trips_through_disk() {
        let dir = temp_dir("pending");
        let expected = marker("1.2.0");
        write_pending(&dir, &expected).expect("写标记");
        assert_eq!(read_pending(&dir), Some(expected));

        // 覆盖写也要原子替换旧文件。
        let mut next = marker("1.3.0");
        next.attempts = 2;
        write_pending(&dir, &next).expect("覆盖标记");
        assert_eq!(read_pending(&dir), Some(next));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_or_missing_pending_is_treated_as_absent() {
        let dir = temp_dir("corrupt");
        assert_eq!(read_pending(&dir), None, "没有文件就按无标记");
        fs::write(dir.join("pending.json"), b"{not json").expect("写坏文件");
        assert_eq!(read_pending(&dir), None, "坏 JSON 也按无标记");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn package_names_cannot_escape_the_updates_dir() {
        assert_eq!(
            package_file_name("1.2.0", "darwin-aarch64"),
            "update-1.2.0-darwin-aarch64.bin"
        );
        assert_eq!(
            package_file_name("../../1.2.0", "a/b"),
            "update-.._.._1.2.0-a_b.bin"
        );
        assert!(!package_file_name("../evil", "x").contains('/'));
    }

    #[test]
    fn orphan_cleanup_only_touches_its_own_files() {
        let dir = temp_dir("orphan");
        fs::write(dir.join("update-1.0.0-darwin-aarch64.bin"), b"x").unwrap();
        fs::write(dir.join("update-1.0.0-darwin-aarch64.bin.tmp"), b"x").unwrap();
        fs::write(dir.join("keep-me.bin"), b"x").unwrap();
        remove_orphan_packages(&dir);
        assert!(!dir.join("update-1.0.0-darwin-aarch64.bin").exists());
        assert!(!dir.join("update-1.0.0-darwin-aarch64.bin.tmp").exists());
        assert!(dir.join("keep-me.bin").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_removes_marker_and_package() {
        let dir = temp_dir("clear");
        let package = dir.join("update-1.2.0-x.bin");
        fs::write(&package, b"bytes").unwrap();
        let mut mark = marker("1.2.0");
        mark.file = package.to_string_lossy().into_owned();
        write_pending(&dir, &mark).unwrap();

        clear(&dir, &mark);
        assert!(!package.exists());
        assert!(!dir.join("pending.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn package_path_must_stay_inside_the_updates_dir() {
        let dir = temp_dir("resolve");
        let inside = dir.join("update-1.2.0-x.bin");
        fs::write(&inside, b"bytes").unwrap();
        let outside = dir.parent().unwrap().join("veyl-outside-package.bin");
        fs::write(&outside, b"bytes").unwrap();

        let mut mark = marker("1.2.0");
        mark.file = inside.to_string_lossy().into_owned();
        assert!(resolve_package(&dir, &mark).is_some());

        // 目录外的绝对路径、相对路径、子目录里的文件一律拒绝。
        mark.file = outside.to_string_lossy().into_owned();
        assert!(resolve_package(&dir, &mark).is_none());
        mark.file = "update-1.2.0-x.bin".into();
        assert!(resolve_package(&dir, &mark).is_none());
        fs::create_dir_all(dir.join("sub")).unwrap();
        let nested = dir.join("sub").join("update-1.2.0-x.bin");
        fs::write(&nested, b"bytes").unwrap();
        mark.file = nested.to_string_lossy().into_owned();
        assert!(resolve_package(&dir, &mark).is_none(), "只认直接子文件");

        // 非法标记不能删到目录外的文件。
        clear(&dir, &mark);
        assert!(outside.exists(), "目录外的文件不能被标记删掉");
        assert!(inside.exists(), "标记非法时也不该动合法包");
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_version_round_trips_and_clears() {
        let dir = temp_dir("failed");
        assert_eq!(failed_version(&dir), None);
        record_failed(&dir, "1.2.0");
        assert_eq!(failed_version(&dir).as_deref(), Some("1.2.0"));
        clear_failed(&dir);
        assert_eq!(failed_version(&dir), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
