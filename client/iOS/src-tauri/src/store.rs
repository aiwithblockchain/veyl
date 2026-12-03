//! 配置清单与配置文件的持久化。
//!
//! 布局（iOS 技术设计 §7）：
//! ```text
//! <data_dir>/profiles.json               # 元数据，绝不含 URL 或令牌
//! <data_dir>/profiles/<id>/profile.json  # 原始 sing-box JSON（重新装配的唯一来源）
//! ```
//!
//! - 所有变更走同一把锁（PC 评审 B1）。
//! - 先写 `profile.json`，再写 `profiles.json`；第二步失败回滚第一步与目录（B2）。
//! - [`Store::recover`] 清理孤儿目录与临时文件，修正失效的 `active_id`（B4）。
//! - `sync_error` 只能经 [`SyncFailure`] 写入，固定短语与状态码（B6）。
//!
//! 平台相关的数据保护/iCloud 备份排除由调用方处理；本层只接收一个 `data_dir`。

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::models::{Profile, SyncFailure, SyncState};

pub const PROFILES_DIR: &str = "profiles";
pub const LIST_FILE: &str = "profiles.json";
pub const RAW_FILE: &str = "profile.json";
const LIST_VERSION: u32 = 1;
const MAX_ID_LEN: usize = 64;

#[derive(Debug, Serialize, Deserialize)]
struct ProfilesFile {
    #[serde(default = "list_version")]
    version: u32,
    #[serde(default)]
    active_id: Option<String>,
    #[serde(default)]
    profiles: Vec<Profile>,
}

fn list_version() -> u32 {
    LIST_VERSION
}

impl Default for ProfilesFile {
    fn default() -> Self {
        Self {
            version: LIST_VERSION,
            active_id: None,
            profiles: Vec::new(),
        }
    }
}

pub struct Store {
    root: PathBuf,
    /// 清单是「读-改-写」：导入、刷新、删除、重命名、选择都走这把锁，避免彼此覆盖。
    lock: Mutex<()>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("配置标识不合法")]
    InvalidId,
    #[error("配置名称不能为空")]
    InvalidName,
    #[error("配置清单格式损坏")]
    CorruptList,
    #[error("配置清单读取失败：{0}")]
    ReadList(#[source] io::Error),
    #[error("配置清单写入失败：{0}")]
    WriteList(#[source] io::Error),
    #[error("配置文件写入失败：{0}")]
    WriteProfile(#[source] io::Error),
    #[error("配置目录操作失败：{0}")]
    Io(#[source] io::Error),
    #[error("这套配置已经不存在了")]
    NotFound,
    #[error("配置标识已经存在")]
    AlreadyExists,
    #[error("配置清单编码失败")]
    Encode(#[source] serde_json::Error),
}

/// [`Store::recover`] 的结果，供调用方决定是否提示或记日志。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    pub removed_dirs: usize,
    pub removed_temp_files: usize,
    pub dropped_profiles: usize,
    pub active_repaired: bool,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let root = root.into();
        ensure_private_dir(&root).map_err(StoreError::Io)?;
        ensure_private_dir(&root.join(PROFILES_DIR)).map_err(StoreError::Io)?;
        Ok(Self {
            root,
            lock: Mutex::new(()),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn raw_path(&self, id: &str) -> Result<PathBuf, StoreError> {
        Ok(self.profile_dir(id)?.join(RAW_FILE))
    }

    pub fn profile_dir(&self, id: &str) -> Result<PathBuf, StoreError> {
        validate_id(id)?;
        Ok(self.root.join(PROFILES_DIR).join(id))
    }

    fn list_path(&self) -> PathBuf {
        self.root.join(LIST_FILE)
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn list(&self) -> Result<Vec<Profile>, StoreError> {
        let _guard = self.guard();
        Ok(self.read_list()?.profiles)
    }

    pub fn active_id(&self) -> Result<Option<String>, StoreError> {
        let _guard = self.guard();
        Ok(self.read_list()?.active_id)
    }

    pub fn get(&self, id: &str) -> Result<Option<Profile>, StoreError> {
        validate_id(id)?;
        let _guard = self.guard();
        Ok(self
            .read_list()?
            .profiles
            .into_iter()
            .find(|profile| profile.id == id))
    }

    /// 保存一次成功导入。`profile.json` 先落盘，清单后落盘；清单失败时删掉刚建的目录。
    pub fn import(&self, mut profile: Profile, raw: &str) -> Result<Profile, StoreError> {
        validate_id(&profile.id)?;
        let _guard = self.guard();
        let mut file = self.read_list()?;
        if file.profiles.iter().any(|item| item.id == profile.id) {
            return Err(StoreError::AlreadyExists);
        }

        // 导入只发生在成功拉取之后；不让调用方把任意 sync_error 带进来。
        profile.sync_state = SyncState::Ok;
        profile.sync_error = None;

        let dir = self.profile_dir(&profile.id)?;
        if let Err(error) = self.write_raw_at(&dir, raw) {
            let _ = fs::remove_dir_all(&dir);
            return Err(StoreError::WriteProfile(error));
        }

        if file.active_id.is_none() {
            file.active_id = Some(profile.id.clone());
        }
        file.profiles.push(profile.clone());
        if let Err(error) = self.write_list(&file) {
            // B2：清单没写成，把刚建的配置目录一起撤掉，不能让半套配置留在盘上。
            let _ = fs::remove_dir_all(&dir);
            return Err(error);
        }
        Ok(profile)
    }

    /// 提交一次成功刷新。调用方先完成拉取，本方法只在锁内做存在性检查与写入。
    pub fn refresh(
        &self,
        id: &str,
        raw: &str,
        node_count: usize,
        synced_at: i64,
    ) -> Result<Profile, StoreError> {
        validate_id(id)?;
        let _guard = self.guard();
        let mut file = self.read_list()?;
        // B1：存在性检查与写入在同一把锁内，删除/重命名无法插进中间。
        let index = file
            .profiles
            .iter()
            .position(|item| item.id == id)
            .ok_or(StoreError::NotFound)?;

        let dir = self.profile_dir(id)?;
        let old_raw = read_optional(&dir.join(RAW_FILE)).map_err(StoreError::Io)?;
        self.write_raw_at(&dir, raw)
            .map_err(StoreError::WriteProfile)?;

        file.profiles[index].node_count = node_count;
        file.profiles[index].last_synced_at = Some(synced_at);
        file.profiles[index].sync_state = SyncState::Ok;
        file.profiles[index].sync_error = None;

        if let Err(error) = self.write_list(&file) {
            // B2：清单没写成，把正文恢复成刷新前的内容。
            match &old_raw {
                Some(old) => {
                    let _ = self.write_raw_at(&dir, old);
                }
                None => {
                    let _ = fs::remove_file(dir.join(RAW_FILE));
                }
            }
            return Err(error);
        }
        Ok(file.profiles[index].clone())
    }

    pub fn set_active(&self, id: &str) -> Result<(), StoreError> {
        validate_id(id)?;
        let _guard = self.guard();
        let mut file = self.read_list()?;
        if !file.profiles.iter().any(|item| item.id == id) {
            return Err(StoreError::NotFound);
        }
        file.active_id = Some(id.to_string());
        self.write_list(&file)
    }

    /// 清掉当前选择（连接失败回滚时用）。
    pub fn clear_active(&self) -> Result<(), StoreError> {
        let _guard = self.guard();
        let mut file = self.read_list()?;
        file.active_id = None;
        self.write_list(&file)
    }

    pub fn remove(&self, id: &str) -> Result<(), StoreError> {
        validate_id(id)?;
        let _guard = self.guard();
        let mut file = self.read_list()?;
        let before = file.profiles.len();
        file.profiles.retain(|item| item.id != id);
        if file.profiles.len() == before {
            return Err(StoreError::NotFound);
        }
        if file.active_id.as_deref() == Some(id) {
            file.active_id = newest_id(&file.profiles);
        }
        self.write_list(&file)?;
        // 目录删除失败不阻断：元数据已经删掉，残留目录由 recover() 下次启动回收（B4）。
        let _ = fs::remove_dir_all(self.profile_dir(id)?);
        Ok(())
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<Profile, StoreError> {
        validate_id(id)?;
        let name = name.trim();
        if name.is_empty() {
            return Err(StoreError::InvalidName);
        }
        let _guard = self.guard();
        let mut file = self.read_list()?;
        let profile = file
            .profiles
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or(StoreError::NotFound)?;
        profile.name = name.to_string();
        let updated = profile.clone();
        self.write_list(&file)?;
        Ok(updated)
    }

    /// 记录用户选过的节点；未连接时切换节点只改这里。
    pub fn set_selected_node(&self, id: &str, node: Option<&str>) -> Result<Profile, StoreError> {
        validate_id(id)?;
        let _guard = self.guard();
        let mut file = self.read_list()?;
        let profile = file
            .profiles
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or(StoreError::NotFound)?;
        profile.selected_node = node.map(str::to_string);
        let updated = profile.clone();
        self.write_list(&file)?;
        Ok(updated)
    }

    /// 记录一次失败的同步。只能传 [`SyncFailure`]，外部文本无法进入 `sync_error`（B6）。
    pub fn mark_sync(&self, id: &str, failure: SyncFailure) -> Result<Profile, StoreError> {
        validate_id(id)?;
        let _guard = self.guard();
        let mut file = self.read_list()?;
        let profile = file
            .profiles
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or(StoreError::NotFound)?;
        profile.sync_state = failure.state();
        profile.sync_error = Some(failure.message());
        let updated = profile.clone();
        self.write_list(&file)?;
        Ok(updated)
    }

    pub fn read_raw(&self, id: &str) -> Result<Option<String>, StoreError> {
        read_optional(&self.raw_path(id)?).map_err(StoreError::Io)
    }

    /// 启动时对账：清理无主目录、残留临时文件，丢弃正文缺失的条目，修正 `active_id`。
    ///
    /// 清单本身损坏时直接返回 [`StoreError::CorruptList`]，不删任何目录——
    /// 没有清单就无从判断谁是无主的。
    pub fn recover(&self) -> Result<RecoveryReport, StoreError> {
        let _guard = self.guard();
        let mut file = self.read_list()?;
        let mut report = RecoveryReport::default();
        let profiles_dir = self.root.join(PROFILES_DIR);
        let list_ids: HashSet<String> = file.profiles.iter().map(|item| item.id.clone()).collect();

        for entry in read_dir_entries(&self.root)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_temp_name(&name) && entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                fs::remove_file(entry.path()).map_err(StoreError::Io)?;
                report.removed_temp_files += 1;
            }
        }

        let mut present = HashSet::new();
        for entry in read_dir_entries(&profiles_dir)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                if validate_id(&name).is_err() || !list_ids.contains(&name) {
                    fs::remove_dir_all(&path).map_err(StoreError::Io)?;
                    report.removed_dirs += 1;
                    continue;
                }
                present.insert(name);
                report.removed_temp_files += remove_temps_in(&path)?;
            } else if is_temp_name(&name) {
                fs::remove_file(&path).map_err(StoreError::Io)?;
                report.removed_temp_files += 1;
            }
        }

        let before = file.profiles.len();
        let mut kept = Vec::with_capacity(file.profiles.len());
        let mut dropped_dirs = Vec::new();
        for profile in file.profiles.drain(..) {
            let dir = validate_id(&profile.id)
                .ok()
                .map(|()| profiles_dir.join(&profile.id));
            let usable = dir
                .as_ref()
                .is_some_and(|dir| present.contains(&profile.id) && dir.join(RAW_FILE).is_file());
            if usable {
                kept.push(profile);
            } else if let Some(dir) = dir {
                if dir.is_dir() {
                    dropped_dirs.push(dir);
                }
            }
        }
        file.profiles = kept;
        for dir in dropped_dirs {
            let _ = fs::remove_dir_all(dir);
        }
        report.dropped_profiles = before - file.profiles.len();

        let mut changed = report.dropped_profiles > 0;
        if let Some(active) = file.active_id.clone() {
            if !file.profiles.iter().any(|item| item.id == active) {
                file.active_id = newest_id(&file.profiles);
                report.active_repaired = true;
                changed = true;
            }
        }
        if changed {
            self.write_list(&file)?;
        }
        Ok(report)
    }

    fn read_list(&self) -> Result<ProfilesFile, StoreError> {
        match fs::read(self.list_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| StoreError::CorruptList),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(ProfilesFile::default()),
            Err(error) => Err(StoreError::ReadList(error)),
        }
    }

    fn write_list(&self, file: &ProfilesFile) -> Result<(), StoreError> {
        let snapshot = ProfilesFile {
            version: LIST_VERSION,
            active_id: file.active_id.clone(),
            profiles: file.profiles.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&snapshot).map_err(StoreError::Encode)?;
        write_private_atomic(&self.list_path(), &bytes).map_err(StoreError::WriteList)
    }

    fn write_raw_at(&self, dir: &Path, text: &str) -> io::Result<()> {
        ensure_private_dir(dir)?;
        write_private_atomic(&dir.join(RAW_FILE), text.as_bytes())
    }
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn validate_id(id: &str) -> Result<(), StoreError> {
    let valid = !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if valid {
        Ok(())
    } else {
        Err(StoreError::InvalidId)
    }
}

fn newest_id(profiles: &[Profile]) -> Option<String> {
    profiles
        .iter()
        .max_by_key(|profile| profile.created_at)
        .map(|profile| profile.id.clone())
}

fn read_optional(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_dir_entries(dir: &Path) -> Result<Vec<fs::DirEntry>, StoreError> {
    match fs::read_dir(dir) {
        Ok(entries) => entries
            .collect::<io::Result<Vec<_>>>()
            .map_err(StoreError::Io),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(StoreError::Io(error)),
    }
}

fn remove_temps_in(dir: &Path) -> Result<usize, StoreError> {
    let mut removed = 0;
    for entry in read_dir_entries(dir)? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_temp_name(&name) {
            fs::remove_file(entry.path()).map_err(StoreError::Io)?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// 本模块临时文件的命名：`.<文件名>.tmp-<uuid>`。
fn is_temp_name(name: &str) -> bool {
    name.starts_with('.') && name.contains(".tmp-")
}

fn ensure_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        Err(error) => Err(error),
    }
}

/// 0600 原子写：同目录临时文件 → fsync → rename。
fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent"))?;
    ensure_private_dir(parent)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let temp = parent.join(format!(".{name}.tmp-{}", uuid::Uuid::new_v4()));

    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();

    match result {
        Ok(()) => {
            sync_parent(parent);
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(error)
        }
    }
}

fn sync_parent(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = fs::File::open(dir) {
        let _ = handle.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{FetchOutcome, ProfileSource, SyncError, TrafficScope};
    use std::sync::Barrier;

    fn profile(id: &str, created_at: i64) -> Profile {
        Profile {
            id: id.to_string(),
            name: format!("配置 {id}"),
            source: ProfileSource::Subscription {
                host: "vpn.example.com".into(),
                secret_ref: id.to_string(),
            },
            node_count: 2,
            last_synced_at: Some(1_763_000_000_000),
            sync_state: SyncState::Ok,
            sync_error: None,
            created_at,
            selected_node: None,
            traffic_scope: TrafficScope::Smart,
        }
    }

    fn list_json(dir: &Path) -> serde_json::Value {
        serde_json::from_slice(&fs::read(dir.join(LIST_FILE)).unwrap()).unwrap()
    }

    fn temp_files(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let name = entry.file_name().to_string_lossy().into_owned();
                is_temp_name(&name).then_some(name)
            })
            .collect()
    }

    #[test]
    fn import_list_select_rename_remove_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();

        store
            .import(profile("a", 100), "{\"outbounds\":[]}")
            .unwrap();
        store.import(profile("b", 200), "{}").unwrap();
        assert_eq!(store.list().unwrap().len(), 2);
        // 第一条导入的配置成为当前配置。
        assert_eq!(store.active_id().unwrap().as_deref(), Some("a"));

        store.set_active("b").unwrap();
        assert_eq!(store.active_id().unwrap().as_deref(), Some("b"));

        let renamed = store.rename("a", "  改名了  ").unwrap();
        assert_eq!(renamed.name, "改名了");

        store.remove("b").unwrap();
        assert_eq!(store.active_id().unwrap().as_deref(), Some("a"));
        store.remove("a").unwrap();
        assert!(store.list().unwrap().is_empty());
        assert_eq!(store.active_id().unwrap(), None);

        let value = list_json(dir.path());
        assert_eq!(value["version"].as_u64(), Some(1));
        assert_eq!(value["active_id"], serde_json::Value::Null);
        assert!(value["profiles"].as_array().unwrap().is_empty());
    }

    #[test]
    fn refresh_replaces_body_and_clears_sync_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(profile("a", 100), "old").unwrap();
        store
            .mark_sync(
                "a",
                FetchOutcome::Failed(SyncError::Server { status: 503 })
                    .failure()
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(
            store.get("a").unwrap().unwrap().sync_state,
            SyncState::Failed
        );

        let updated = store.refresh("a", "new", 7, 999).unwrap();
        assert_eq!(updated.node_count, 7);
        assert_eq!(updated.last_synced_at, Some(999));
        assert_eq!(updated.sync_state, SyncState::Ok);
        assert_eq!(updated.sync_error, None);
        assert_eq!(store.read_raw("a").unwrap().as_deref(), Some("new"));
    }

    #[test]
    fn selected_node_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(profile("a", 100), "{}").unwrap();

        let updated = store.set_selected_node("a", Some("node-b")).unwrap();
        assert_eq!(updated.selected_node.as_deref(), Some("node-b"));
        assert_eq!(
            store.get("a").unwrap().unwrap().selected_node.as_deref(),
            Some("node-b")
        );

        store.set_selected_node("a", None).unwrap();
        assert_eq!(store.get("a").unwrap().unwrap().selected_node, None);
    }

    #[test]
    fn rejects_duplicate_and_unsafe_ids() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(profile("a", 100), "{}").unwrap();

        assert!(matches!(
            store.import(profile("a", 200), "{}"),
            Err(StoreError::AlreadyExists)
        ));
        assert!(matches!(
            store.raw_path("../escape"),
            Err(StoreError::InvalidId)
        ));
        assert!(matches!(store.raw_path("a/b"), Err(StoreError::InvalidId)));
        assert!(matches!(store.raw_path(""), Err(StoreError::InvalidId)));
        assert!(matches!(
            store.set_active("missing"),
            Err(StoreError::NotFound)
        ));
        assert!(matches!(
            store.rename("a", "   "),
            Err(StoreError::InvalidName)
        ));
    }

    #[test]
    fn missing_list_file_is_an_empty_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        assert!(store.list().unwrap().is_empty());
        assert_eq!(store.active_id().unwrap(), None);
    }

    #[test]
    fn the_list_file_never_contains_a_url_or_token() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(profile("a", 100), "{}").unwrap();

        let text = fs::read_to_string(dir.path().join(LIST_FILE)).unwrap();
        assert!(!text.contains("https://"), "{text}");
        assert!(!text.contains("mp_"), "{text}");
        assert!(text.contains("vpn.example.com"), "{text}");
    }

    #[test]
    fn recover_repairs_missing_active() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(profile("a", 100), "{}").unwrap();
        store.import(profile("b", 200), "{}").unwrap();

        let path = dir.path().join(LIST_FILE);
        let mut value = list_json(dir.path());
        value["active_id"] = serde_json::json!("missing");
        fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();

        let report = store.recover().unwrap();
        assert!(report.active_repaired);
        assert_eq!(store.active_id().unwrap().as_deref(), Some("b"));
    }

    #[test]
    fn recover_removes_orphan_dirs_and_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(profile("keep", 100), "{}").unwrap();

        let orphan = dir.path().join(PROFILES_DIR).join("orphan");
        fs::create_dir_all(&orphan).unwrap();
        fs::write(orphan.join(RAW_FILE), "{}").unwrap();
        let profile_temp = dir
            .path()
            .join(PROFILES_DIR)
            .join("keep")
            .join(".profile.json.tmp-x");
        fs::write(&profile_temp, "{}").unwrap();
        let root_temp = dir.path().join(".profiles.json.tmp-y");
        fs::write(&root_temp, "{}").unwrap();

        let report = store.recover().unwrap();
        assert_eq!(report.removed_dirs, 1);
        assert!(report.removed_temp_files >= 2);
        assert!(!orphan.exists());
        assert!(!profile_temp.exists());
        assert!(!root_temp.exists());
        assert!(store.get("keep").unwrap().is_some());
    }

    #[test]
    fn recover_drops_entries_with_a_missing_body() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(profile("keep", 100), "{}").unwrap();
        store.import(profile("broken", 200), "{}").unwrap();
        fs::remove_file(dir.path().join(PROFILES_DIR).join("broken").join(RAW_FILE)).unwrap();

        let report = store.recover().unwrap();
        assert_eq!(report.dropped_profiles, 1);
        assert!(store.get("broken").unwrap().is_none());
        assert!(!dir.path().join(PROFILES_DIR).join("broken").exists());
        assert!(store.get("keep").unwrap().is_some());
    }

    /// 清单损坏时不能凭猜测删目录。
    #[test]
    fn corrupt_list_is_not_cleaned_up_blindly() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        fs::write(dir.path().join(LIST_FILE), b"not json").unwrap();
        let orphan = dir.path().join(PROFILES_DIR).join("orphan");
        fs::create_dir_all(&orphan).unwrap();

        assert!(matches!(store.recover(), Err(StoreError::CorruptList)));
        assert!(orphan.exists());
    }

    #[test]
    fn sync_error_never_contains_sensitive_text() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(profile("a", 100), "{}").unwrap();

        let failure = FetchOutcome::Failed(SyncError::Server { status: 503 })
            .failure()
            .unwrap();
        store.mark_sync("a", failure).unwrap();

        let text = fs::read_to_string(dir.path().join(LIST_FILE)).unwrap();
        assert!(text.contains("HTTP 503"), "{text}");
        assert!(!text.contains("mp_"), "{text}");
        assert!(!text.contains("https://"), "{text}");
        assert!(!text.contains("upstream"), "{text}");

        store.mark_sync("a", SyncFailure::Unauthorized).unwrap();
        let stored = store.get("a").unwrap().unwrap();
        assert_eq!(stored.sync_state, SyncState::Unauthorized);

        store.refresh("a", "new", 1, 2).unwrap();
        let stored = store.get("a").unwrap().unwrap();
        assert_eq!(stored.sync_state, SyncState::Ok);
        assert_eq!(stored.sync_error, None);
    }

    /// B1：删除与刷新并发时，最终要么刷新先完成再被删，要么刷新看到不存在；
    /// 不允许刷新把已删条目写回清单或留下孤儿目录。
    #[test]
    fn concurrent_remove_and_refresh_never_resurrects() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();

        for round in 0..25i64 {
            store.import(profile("race", round), "old").unwrap();
            let barrier = Barrier::new(3);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    barrier.wait();
                    let _ = store.remove("race");
                });
                scope.spawn(|| {
                    barrier.wait();
                    let _ = store.refresh("race", "new", 1, round);
                });
                barrier.wait();
            });

            assert!(
                store.get("race").unwrap().is_none(),
                "round {round}: 已删配置被写回"
            );
            assert!(
                !dir.path().join(PROFILES_DIR).join("race").exists(),
                "round {round}: 留下了孤儿目录"
            );
        }
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// 返回原始权限；如果当前身份不受写权限限制（例如 root），返回 `None`。
    #[cfg(unix)]
    fn deny_writes(dir: &Path) -> Option<u32> {
        use std::os::unix::fs::PermissionsExt;
        let original = fs::metadata(dir).unwrap().permissions().mode() & 0o777;
        set_mode(dir, 0o500);
        let probe = dir.join(".write-probe");
        let denied = fs::write(&probe, b"x").is_err();
        let _ = fs::remove_file(&probe);
        if denied {
            Some(original)
        } else {
            set_mode(dir, original);
            None
        }
    }

    /// B2：清单写失败时，导入留下的新目录必须撤掉。
    #[cfg(unix)]
    #[test]
    fn import_rolls_back_when_the_list_write_fails() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let Some(original) = deny_writes(dir.path()) else {
            return;
        };

        let result = store.import(profile("b", 200), "{}");
        set_mode(dir.path(), original);

        assert!(
            matches!(result, Err(StoreError::WriteList(_))),
            "{result:?}"
        );
        assert!(!dir.path().join(PROFILES_DIR).join("b").exists());
        assert!(temp_files(dir.path()).is_empty());
        assert!(store.list().unwrap().is_empty());
    }

    /// B2：清单写失败时，刷新已经把正文换掉了也必须恢复旧正文。
    #[cfg(unix)]
    #[test]
    fn refresh_rolls_back_the_body_when_the_list_write_fails() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.import(profile("a", 100), "old").unwrap();

        let Some(original) = deny_writes(dir.path()) else {
            return;
        };
        let result = store.refresh("a", "new", 5, 999);
        set_mode(dir.path(), original);

        assert!(
            matches!(result, Err(StoreError::WriteList(_))),
            "{result:?}"
        );
        assert_eq!(store.read_raw("a").unwrap().as_deref(), Some("old"));
        let stored = store.get("a").unwrap().unwrap();
        assert_eq!(stored.node_count, 2);
        assert_eq!(stored.last_synced_at, Some(1_763_000_000_000));
    }
}
