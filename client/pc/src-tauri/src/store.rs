//! 配置清单与配置文件的持久化。
//!
//! 布局（技术设计 §6.3）：
//! ```text
//! <root>/profiles.json               # 元数据数组，绝不含 URL 或令牌
//! <root>/profiles/<id>/profile.json  # 原始 sing-box JSON（重新装配的唯一来源）
//! <root>/profiles/<id>/runtime.json  # 装配后的预览（M1-B 连接时重新装配）
//! <root>/profiles/<id>/source.sha256 # 文件导入的来源指纹（查重用，可缺）
//! ```
//!
//! 一切写入都是 0600 原子写。id 只允许 `[A-Za-z0-9-]`，避免被拼成路径穿越。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::fsutil;
use crate::models::Profile;

pub const PROFILE_LIST_FILE: &str = "profiles.json";
pub const RAW_FILE: &str = "profile.json";
pub const RUNTIME_FILE: &str = "runtime.json";
const SOURCE_HASH_FILE: &str = "source.sha256";
const PROFILES_DIR: &str = "profiles";
const LIST_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct ProfilesFile {
    #[serde(default = "list_version")]
    version: u32,
    /// 当前选中的配置。M1-B 连接时要用它，先在这里落盘。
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

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
    /// 清单是「读-改-写」，两个命令并发（选择 + 刷新）会互相覆盖；
    /// 写操作串行化，读操作不受影响（文件本身是原子写）。
    /// `Arc` 让 `Store` 可以克隆进阻塞线程（对账时把文件读取移出异步线程），
    /// 克隆共享同一把锁，串行化语义不变。
    lock: std::sync::Arc<Mutex<()>>,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> AppResult<Self> {
        let root = root.into();
        fsutil::ensure_private_dir(&root)?;
        fsutil::ensure_private_dir(&root.join(PROFILES_DIR))?;
        Ok(Self {
            root,
            lock: std::sync::Arc::new(Mutex::new(())),
        })
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn list_path(&self) -> PathBuf {
        self.root.join(PROFILE_LIST_FILE)
    }

    fn profile_dir(&self, id: &str) -> AppResult<PathBuf> {
        validate_id(id)?;
        Ok(self.root.join(PROFILES_DIR).join(id))
    }

    pub fn raw_path(&self, id: &str) -> AppResult<PathBuf> {
        Ok(self.profile_dir(id)?.join(RAW_FILE))
    }

    pub fn runtime_path(&self, id: &str) -> AppResult<PathBuf> {
        Ok(self.profile_dir(id)?.join(RUNTIME_FILE))
    }

    pub fn list(&self) -> AppResult<Vec<Profile>> {
        Ok(self.read_file()?.profiles)
    }

    pub fn active_id(&self) -> AppResult<Option<String>> {
        Ok(self.read_file()?.active_id)
    }

    pub fn set_active(&self, id: &str) -> AppResult<()> {
        let _guard = self.guard();
        let mut file = self.read_file()?;
        if !file.profiles.iter().any(|profile| profile.id == id) {
            return Err(AppError::not_found("这套配置已经不存在了")
                .with_hint("刷新列表后重新选择。"));
        }
        file.active_id = Some(id.to_string());
        self.write_file(&file)
    }

    pub fn get(&self, id: &str) -> AppResult<Option<Profile>> {
        Ok(self
            .read_file()?
            .profiles
            .into_iter()
            .find(|profile| profile.id == id))
    }

    /// 新增一条配置，用 `new_id` 生成的新 id 追加到末尾。
    ///
    /// 刻意没有「有则整体替换」那半截：整条覆盖会把导入期间用户在别处改的字段（名称、
    /// 接管方式、流量范围、当前节点）悄悄盖回导入那一刻的快照。id 撞车只可能是调用方
    /// 用了旧 id（重新导入一律走新 id），所以直接报错而不是覆盖。
    pub fn insert(&self, profile: &Profile) -> AppResult<()> {
        let _guard = self.guard();
        let mut file = self.read_file()?;
        if file.profiles.iter().any(|item| item.id == profile.id) {
            return Err(AppError::internal(format!("配置 {} 已经在清单里了", profile.id))
                .with_hint("这是程序内部错误，请反馈日志。"));
        }
        file.profiles.push(profile.clone());
        if file.active_id.is_none() {
            file.active_id = Some(profile.id.clone());
        }
        self.write_file(&file)
    }

    /// 整条覆盖，只给测试摆数据用——生产路径一律走 `insert` / `modify` / `commit_sync`。
    #[cfg(test)]
    pub fn upsert(&self, profile: &Profile) -> AppResult<()> {
        let _guard = self.guard();
        let mut file = self.read_file()?;
        match file.profiles.iter_mut().find(|item| item.id == profile.id) {
            Some(slot) => *slot = profile.clone(),
            None => file.profiles.push(profile.clone()),
        }
        if file.active_id.is_none() {
            file.active_id = Some(profile.id.clone());
        }
        self.write_file(&file)
    }

    /// 原子地修改一条已存在的配置。
    ///
    /// `f` 在清单锁内执行。`None` 表示这条配置已经被删掉——**不会再被写回来**；
    /// `Some(true)` 表示 `f` 真的改了字段并已落盘，调用方据此决定要不要通知界面。
    ///
    /// 「读快照 → 耗时操作 → 写回」必须走这里，不能拿旧快照整条覆盖：
    /// 那样会覆盖并发写入（刷新、改名），甚至把已删的配置写回来。
    pub fn modify(&self, id: &str, f: impl FnOnce(&mut Profile) -> bool) -> AppResult<Option<bool>> {
        let _guard = self.guard();
        let mut file = self.read_file()?;
        let Some(slot) = file.profiles.iter_mut().find(|profile| profile.id == id) else {
            return Ok(None);
        };
        if !f(slot) {
            return Ok(Some(false));
        }
        self.write_file(&file)?;
        Ok(Some(true))
    }

    /// 刷新收尾：确认这条还在，写 raw / runtime，再按 `f` 只更新同步字段。
    ///
    /// 三件事在同一段清单锁内完成。分开做的话，删除可以落在「判存在」与「写文件」
    /// 之间：目录被重新建出来，节点凭据又留在盘上，而这条配置已经没人认领了。
    /// 拉取最长 20 秒，这期间改名、换接管方式 / 流量范围都是并发写入；`f` 拿到的是
    /// 磁盘上的当前值，不会把旧快照盖回去。
    ///
    /// 契约：raw / runtime **无条件**覆盖（它们就是这次同步拿到的内容），清单只在 `f`
    /// 返回 `true` 时落盘。所以 `f` 改了字段就必须返回 `true`——返回 `false` 会留下
    /// 「盘上的 raw 换了、清单没换」的自相矛盾。
    ///
    /// 返回 `None` 表示这条已经被删了——一个文件都不写。
    pub fn commit_sync(
        &self,
        id: &str,
        raw_text: &str,
        runtime: Option<&serde_json::Value>,
        f: impl FnOnce(&mut Profile) -> bool,
    ) -> AppResult<Option<Profile>> {
        let _guard = self.guard();
        let mut file = self.read_file()?;
        let Some(slot) = file.profiles.iter_mut().find(|profile| profile.id == id) else {
            return Ok(None);
        };
        // 下面两个只写这条配置自己的文件，不碰清单锁，所以可以在锁内调用。
        self.write_raw(id, raw_text)?;
        match runtime {
            Some(runtime) => self.write_runtime(id, runtime)?,
            None => self.remove_runtime(id)?,
        }
        let changed = f(slot);
        let updated = slot.clone();
        if changed {
            self.write_file(&file)?;
        }
        Ok(Some(updated))
    }

    /// 删元数据、删目录（原文件与装配预览一起消失）。
    pub fn remove(&self, id: &str) -> AppResult<()> {
        let _guard = self.guard();
        let mut file = self.read_file()?;
        file.profiles.retain(|profile| profile.id != id);
        if file.active_id.as_deref() == Some(id) {
            // 界面把新加的排在最上面，这里就选最新的那条：删掉当前配置后高亮落在
            // 列表顶部。按数组顺序取第一条会落到最老的那一行（数组是加入顺序）。
            file.active_id = file
                .profiles
                .iter()
                .max_by_key(|profile| profile.created_at)
                .map(|profile| profile.id.clone());
        }
        self.write_file(&file)?;
        fsutil::remove_dir_if_exists(&self.profile_dir(id)?)?;
        Ok(())
    }

    fn read_file(&self) -> AppResult<ProfilesFile> {
        let file: Option<ProfilesFile> = fsutil::read_json(&self.list_path()).map_err(|error| {
            AppError::internal(format!("配置清单读不出来：{error}"))
                .with_hint("重试一次；仍然失败就检查应用数据目录。")
        })?;
        Ok(file.unwrap_or_default())
    }

    fn write_file(&self, file: &ProfilesFile) -> AppResult<()> {
        fsutil::write_json(&self.list_path(), file)?;
        Ok(())
    }

    pub fn prepare_dir(&self, id: &str) -> AppResult<()> {
        fsutil::ensure_private_dir(&self.profile_dir(id)?)?;
        Ok(())
    }

    pub fn write_raw(&self, id: &str, text: &str) -> AppResult<()> {
        self.prepare_dir(id)?;
        fsutil::write_private(&self.raw_path(id)?, text.as_bytes())?;
        Ok(())
    }

    pub fn read_raw(&self, id: &str) -> AppResult<Option<String>> {
        let path = self.raw_path(id)?;
        match std::fs::read_to_string(&path) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn write_runtime(&self, id: &str, value: &serde_json::Value) -> AppResult<()> {
        self.prepare_dir(id)?;
        fsutil::write_json(&self.runtime_path(id)?, value)?;
        Ok(())
    }

    pub fn remove_runtime(&self, id: &str) -> AppResult<()> {
        fsutil::remove_file_if_exists(&self.runtime_path(id)?)?;
        Ok(())
    }

    /// 记下文件导入的来源指纹，供下次导入同一份文件时先问一句。
    ///
    /// 单独一个文件，不塞进 `Profile`：只为一项比对能力不值得让
    /// `profiles.json` 换一版结构，而目录本身跟着配置走——删除配置时它一起消失。
    pub fn write_source_hash(&self, id: &str, hash: &str) -> AppResult<()> {
        self.prepare_dir(id)?;
        fsutil::write_private(&self.source_hash_path(id)?, hash.as_bytes())?;
        Ok(())
    }

    /// 读不到就当作没有：这是「提示重复」用的辅助信息，不该因为它读不出来
    /// 就让导入失败。
    pub fn source_hash(&self, id: &str) -> Option<String> {
        let text = std::fs::read_to_string(self.source_hash_path(id).ok()?).ok()?;
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }

    fn source_hash_path(&self, id: &str) -> AppResult<PathBuf> {
        Ok(self.profile_dir(id)?.join(SOURCE_HASH_FILE))
    }
}

fn validate_id(id: &str) -> AppResult<()> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');
    if ok {
        Ok(())
    } else {
        Err(AppError::invalid("配置标识不合法"))
    }
}

/// 原文件在应用数据目录里的相对位置。元数据里只存这一段：
/// 绝对路径会把家目录写进 `profiles.json`，而这段与 id 一起已经足够定位。
pub fn raw_relative_path(id: &str) -> String {
    format!("{PROFILES_DIR}/{id}/{RAW_FILE}")
}

/// 生成一个新的配置 id。
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{KernelCheck, ProfileSource, SyncState};

    fn profile(id: &str) -> Profile {
        Profile {
            id: id.to_string(),
            name: format!("配置 {id}"),
            source: ProfileSource::Subscription {
                host: "vpn.example.com".into(),
            },
            node_count: 2,
            last_synced_at: Some(1_763_000_000_000),
            sync_state: SyncState::Ok,
            sync_error: None,
            created_at: 1_763_000_000_000,
            kernel_check: KernelCheck::Passed,
            connect_mode: crate::models::ConnectMode::Tun,
            traffic_scope: crate::models::TrafficScope::Smart,
            current_node: None,
        }
    }

    /// 删掉当前配置后选中最新的一条：界面把新加的排在最上面，高亮该落在那里，
    /// 而不是落回最老的那一行（数组是加入顺序，最早的在最前）。
    #[test]
    fn removing_the_active_profile_selects_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();

        for (id, created) in [("a", 100_i64), ("b", 200), ("c", 300)] {
            let mut item = profile(id);
            item.created_at = created;
            store.upsert(&item).unwrap();
        }
        store.set_active("a").unwrap();

        store.remove("a").unwrap();
        assert_eq!(store.active_id().unwrap().as_deref(), Some("c"));
    }

    #[test]
    fn upsert_list_and_remove_round_trip() {        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();

        store.upsert(&profile("a")).unwrap();
        store.upsert(&profile("b")).unwrap();
        assert_eq!(store.list().unwrap().len(), 2);

        let mut updated = profile("a");
        updated.name = "改名了".into();
        store.upsert(&updated).unwrap();
        assert_eq!(store.get("a").unwrap().unwrap().name, "改名了");

        store.write_raw("a", "{\"outbounds\":[]}").unwrap();
        assert_eq!(store.read_raw("a").unwrap().unwrap(), "{\"outbounds\":[]}");

        store.remove("a").unwrap();
        assert!(store.get("a").unwrap().is_none());
        assert!(store.read_raw("a").unwrap().is_none());
        assert!(!store.raw_path("a").unwrap().parent().unwrap().exists());
    }

    /// 新增只能新增：id 撞车要报错，绝不能把已有那条整条盖掉。
    #[test]
    fn insert_refuses_an_id_that_already_exists() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();

        let mut existing = profile("a");
        existing.name = "原来的名字".into();
        store.insert(&existing).unwrap();

        let mut clash = profile("a");
        clash.name = "被覆盖的名字".into();
        let error = store.insert(&clash).unwrap_err();
        assert_eq!(error.code, "INTERNAL");
        assert_eq!(store.list().unwrap().len(), 1);
        assert_eq!(store.get("a").unwrap().unwrap().name, "原来的名字");

        store.insert(&profile("b")).unwrap();
        assert_eq!(store.list().unwrap().len(), 2);
    }

    /// 记住的节点要跟着配置一起落盘，重启后还能读回来。
    #[test]
    fn the_remembered_node_survives_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let mut item = profile("a");
        item.current_node = Some("node-b".into());
        store.upsert(&item).unwrap();

        let stored = store.get("a").unwrap().unwrap();
        assert_eq!(stored.current_node.as_deref(), Some("node-b"));

        assert_eq!(
            store
                .modify("a", |item| {
                    item.current_node = None;
                    true
                })
                .unwrap(),
            Some(true)
        );
        assert_eq!(store.get("a").unwrap().unwrap().current_node, None);
    }

    /// 「读快照、耗时操作、写回」只能改目标字段：不能覆盖并发写入，
    /// 也不能把已删的配置写回来。
    #[test]
    fn modify_only_touches_the_target_and_never_resurrects() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.upsert(&profile("a")).unwrap();

        // 模拟校验期间发生的改名：modify 只改 kernel_check，名字保住。
        let mut renamed = profile("a");
        renamed.name = "改名了".into();
        store.upsert(&renamed).unwrap();
        assert_eq!(
            store
                .modify("a", |item| {
                    item.kernel_check = KernelCheck::Unavailable;
                    true
                })
                .unwrap(),
            Some(true)
        );
        let stored = store.get("a").unwrap().unwrap();
        assert_eq!(stored.name, "改名了");
        assert_eq!(stored.kernel_check, KernelCheck::Unavailable);

        // 没改动就不落盘、不报变更。
        assert_eq!(store.modify("a", |_| false).unwrap(), Some(false));

        // 配置已删除：不新建、也不写回来。
        store.remove("a").unwrap();
        assert_eq!(
            store
                .modify("a", |item| {
                    item.kernel_check = KernelCheck::Passed;
                    true
                })
                .unwrap(),
            None
        );
        assert!(store.get("a").unwrap().is_none());
    }

    /// 刷新收尾只覆盖同步字段：拉取期间并发改过的字段以磁盘为准。
    #[test]
    fn commit_sync_only_overwrites_the_sync_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.upsert(&profile("a")).unwrap();

        // 「拉取」期间用户改了名，收尾不能把它盖回旧名字。
        let mut renamed = profile("a");
        renamed.name = "改名了".into();
        store.upsert(&renamed).unwrap();

        let runtime = serde_json::json!({ "outbounds": [] });
        let updated = store
            .commit_sync("a", "{\"outbounds\":[]}", Some(&runtime), |item| {
                item.node_count = 7;
                item.sync_state = SyncState::Ok;
                item.sync_error = None;
                true
            })
            .unwrap()
            .expect("这条还在");
        assert_eq!(updated.name, "改名了");
        assert_eq!(updated.node_count, 7);
        assert_eq!(store.get("a").unwrap().unwrap().node_count, 7);
        assert_eq!(store.read_raw("a").unwrap().unwrap(), "{\"outbounds\":[]}");
        assert!(store.runtime_path("a").unwrap().exists());
    }

    /// 收尾撞上删除：配置不回清单，目录也不重建——里面是节点凭据。
    #[test]
    fn commit_sync_never_revives_a_removed_profile() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.upsert(&profile("a")).unwrap();
        store.remove("a").unwrap();

        let runtime = serde_json::json!({ "outbounds": [] });
        assert!(store
            .commit_sync("a", "{\"outbounds\":[]}", Some(&runtime), |item| {
                item.node_count = 7;
                true
            })
            .unwrap()
            .is_none());
        assert!(store.list().unwrap().is_empty());
        assert!(!store.raw_path("a").unwrap().exists(), "不该重建配置目录");
        assert!(!store.runtime_path("a").unwrap().exists());
    }

    #[test]
    fn the_list_file_never_contains_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        store.upsert(&profile("a")).unwrap();
        let text = std::fs::read_to_string(store.list_path()).unwrap();
        assert!(!text.contains("mp_"), "{text}");
        assert!(!text.contains("https://"), "{text}");
    }

    #[test]
    fn rejects_ids_that_could_escape_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        assert!(store.raw_path("../escape").is_err());
        assert!(store.raw_path("a/b").is_err());
        assert!(store.raw_path("").is_err());
    }

    #[test]
    fn missing_list_file_is_an_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn runtime_preview_is_readable_json() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let value = serde_json::json!({"log": {"level": "warn"}});
        store.write_runtime("a", &value).unwrap();
        let text = std::fs::read_to_string(store.runtime_path("a").unwrap()).unwrap();
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back, value);
        store.remove_runtime("a").unwrap();
        assert!(!store.runtime_path("a").unwrap().exists());
    }
}
