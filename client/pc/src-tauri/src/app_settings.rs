//! 应用级设置（当前只有「启动时自动连接」，FR-9）。
//!
//! 与配置分开存：`<data_dir>/settings.json`，0600 原子写。
//! 文件损坏时退回默认值并记一笔日志——设置读不出来不该挡住启动。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

pub const SETTINGS_FILE: &str = "settings.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    /// 启动时是否自动连接当前配置。默认关（FR-9）。
    #[serde(default)]
    pub auto_connect: bool,
}

pub struct SettingsStore {
    path: PathBuf,
    inner: Mutex<AppSettings>,
}

impl SettingsStore {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(SETTINGS_FILE);
        let inner = match crate::fsutil::read_json::<AppSettings>(&path) {
            Ok(Some(settings)) => settings,
            Ok(None) => AppSettings::default(),
            Err(error) => {
                log::warn!("设置文件读不了，使用默认值：{error}");
                AppSettings::default()
            }
        };
        Self {
            path,
            inner: Mutex::new(inner),
        }
    }

    pub fn auto_connect(&self) -> bool {
        self.inner.lock().unwrap().auto_connect
    }

    /// 先落盘再更新内存：写失败时界面看到的状态与磁盘一致。
    pub fn set_auto_connect(&self, enabled: bool) -> AppResult<()> {
        let mut guard = self.inner.lock().unwrap();
        let next = AppSettings {
            auto_connect: enabled,
        };
        crate::fsutil::write_json(&self.path, &next).map_err(|error| {
            AppError::internal(format!("设置保存失败：{error}"))
                .with_hint("检查应用数据目录的权限后重试。")
        })?;
        *guard = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_no_auto_connect() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(dir.path());
        assert!(!store.auto_connect());
    }

    #[test]
    fn auto_connect_round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(dir.path());
        store.set_auto_connect(true).unwrap();
        assert!(store.auto_connect());

        let reloaded = SettingsStore::load(dir.path());
        assert!(reloaded.auto_connect());

        store.set_auto_connect(false).unwrap();
        assert!(!SettingsStore::load(dir.path()).auto_connect());
    }

    #[test]
    fn a_corrupt_file_falls_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SETTINGS_FILE), b"{not json").unwrap();
        assert!(!SettingsStore::load(dir.path()).auto_connect());
    }
}
