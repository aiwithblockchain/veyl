//! 薄 Tauri command 层：只解析参数与转发错误，业务全部在 `veyl_client_core::service`。
//!
//! 与 iOS 的 `commands.rs` 同名同形；差异只在 import 路径（这里直接用共享 core）。

use std::sync::Arc;

use tauri::{Emitter, State};
use tauri_plugin_opener::OpenerExt;

use veyl_client_core::models::{NodeBrief, ProfileView, SpeedSnapshot, SpeedTestResult};
use veyl_client_core::service::{Service, ServiceError, SpeedEventSink};
use veyl_client_core::tunnel::{ConnectionEventSink, ConnectionSnapshot};

pub struct AppState {
    pub service: Arc<Service>,
}

/// 把状态机快照以 `connection-changed` 事件发给前端（Tauri 2 kebab-case 事件名）。
pub struct TauriConnectionEvents {
    pub app: tauri::AppHandle,
}

impl ConnectionEventSink for TauriConnectionEvents {
    fn emit(&self, snapshot: ConnectionSnapshot) {
        let _ = self.app.emit("connection-changed", snapshot);
    }
}

/// 测速快照以 `speeds-changed` 事件发给前端。
pub struct TauriSpeedEvents {
    pub app: tauri::AppHandle,
}

impl SpeedEventSink for TauriSpeedEvents {
    fn emit(&self, snapshot: SpeedSnapshot) {
        let _ = self.app.emit("speeds-changed", snapshot);
    }
}

#[tauri::command]
pub fn profiles_list(state: State<'_, AppState>) -> Result<Vec<ProfileView>, ServiceError> {
    Ok(state
        .service
        .list()?
        .into_iter()
        .map(ProfileView::from)
        .collect())
}

#[tauri::command]
pub fn profiles_active(state: State<'_, AppState>) -> Result<Option<String>, ServiceError> {
    state.service.active_id()
}

#[tauri::command]
pub fn profile_nodes(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<Vec<NodeBrief>, ServiceError> {
    state.service.profile_nodes(&profile_id)
}

#[tauri::command]
pub async fn profile_import_url(
    state: State<'_, AppState>,
    url: String,
) -> Result<ProfileView, ServiceError> {
    let service = state.service.clone();
    Ok(ProfileView::from(service.import_url(&url).await?))
}

#[tauri::command]
pub fn profile_select(state: State<'_, AppState>, id: String) -> Result<(), ServiceError> {
    state.service.set_active(&id)
}

#[tauri::command]
pub async fn profile_remove(state: State<'_, AppState>, id: String) -> Result<(), ServiceError> {
    let service = state.service.clone();
    service.remove(&id).await
}

#[tauri::command]
pub fn profile_rename(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<ProfileView, ServiceError> {
    Ok(ProfileView::from(state.service.rename(&id, &name)?))
}

#[tauri::command]
pub async fn profile_refresh(
    state: State<'_, AppState>,
    id: String,
) -> Result<ProfileView, ServiceError> {
    let service = state.service.clone();
    Ok(ProfileView::from(service.refresh(&id).await?))
}

#[tauri::command]
pub async fn connect(state: State<'_, AppState>, profile_id: String) -> Result<(), ServiceError> {
    let service = state.service.clone();
    service.connect(&profile_id).await.map(|_| ())
}

#[tauri::command]
pub async fn disconnect(state: State<'_, AppState>) -> Result<(), ServiceError> {
    let service = state.service.clone();
    service.disconnect().await.map(|_| ())
}

#[tauri::command]
pub async fn switch_node(
    state: State<'_, AppState>,
    profile_id: String,
    tag: String,
) -> Result<(), ServiceError> {
    let service = state.service.clone();
    service.switch_node(&profile_id, &tag).await
}

#[tauri::command]
pub async fn connection_status(
    state: State<'_, AppState>,
) -> Result<ConnectionSnapshot, ServiceError> {
    let service = state.service.clone();
    Ok(service.connection_status().await)
}

#[tauri::command]
pub async fn speed_test(
    state: State<'_, AppState>,
    profile_id: String,
    tags: Vec<String>,
) -> Result<Vec<SpeedTestResult>, ServiceError> {
    let service = state.service.clone();
    service.speed_test(&profile_id, tags).await
}

/// 测速快照：内存缓存优先，冷启动回退宿主落盘的上次结果；都没有返回空结果。
#[tauri::command]
pub async fn connection_speeds(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<SpeedSnapshot, ServiceError> {
    let service = state.service.clone();
    Ok(service.connection_speeds(&profile_id).await)
}

/// 通知权限状态：`{"status": "unsupported" | "granted" | "denied"}`；
/// 读取失败时前端落 `unknown`（本命令不返回它）。
#[tauri::command]
pub fn notification_permission(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    tauri_plugin_veyl_tunnel::debug_call(&app, "notificationPermission", ())
}

/// 打开系统里本 App 的通知设置页。
#[tauri::command]
pub fn open_notification_settings(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    tauri_plugin_veyl_tunnel::debug_call(&app, "openNotificationSettings", ())
}

/// 用系统浏览器打开隐私政策；商店要求 App 内能直接到达这份文档。
#[tauri::command]
pub fn open_privacy_policy(app: tauri::AppHandle) -> Result<(), String> {
    app.opener()
        .open_url(PRIVACY_POLICY_URL, None::<&str>)
        .map_err(|error| error.to_string())
}

const PRIVACY_POLICY_URL: &str = "https://veyl.dessage.org/legal/privacy.html";
