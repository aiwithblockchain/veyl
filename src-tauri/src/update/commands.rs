//! 自动升级的 IPC 命令。契约：`docs/contracts/commands.md` §7.37。
//!
//! 「稍后」刻意没有后端命令：提示收起是纯前端状态，待安装标记本来就在磁盘上。

use std::sync::Arc;

use tauri::{AppHandle, Manager};

use super::{AppUpdateSnapshot, UpdateManager};

fn manager(app: &AppHandle) -> Arc<UpdateManager> {
    app.state::<Arc<UpdateManager>>().inner().clone()
}

#[tauri::command]
pub fn app_update_status(app: AppHandle) -> AppUpdateSnapshot {
    manager(&app).snapshot()
}

#[tauri::command]
pub async fn app_update_check(app: AppHandle, manual: bool) -> AppUpdateSnapshot {
    let manager = manager(&app);
    manager.check(manual).await
}

#[tauri::command]
pub async fn app_update_install(app: AppHandle) {
    let manager = manager(&app);
    manager.install().await
}
