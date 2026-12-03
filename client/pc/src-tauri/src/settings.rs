//! 设置页后端：开机自启、启动时自动连接、关于信息（技术设计 §3.4）。
//!
//! 日志不在这里。应用自 2026-12-03 起不提供查看日志的界面——设置页的日志视图与
//! 连接失败处的「查看日志」入口都已去掉，日志只写盘。要看就直接开文件：macOS 的位置
//! 见 `docs/macos-verification.md` 开头那张表，Windows 的见
//! `docs/windows-verification.md` 的「记录」一节。
//!
//! 这里刻意不写章节号：这一轮交接里已经三次指向了不存在的东西（验收清单的行号、
//! 「开头那张表」、某个 § 号），共同点都是引用了**会整行增删的清单**里的位置。
//! 指向技术设计那种稳定规格的 § 编号照用无妨——那两个编号本身就是契约的一部分；
//! 脆的只是会随增删漂移的清单。所以指路到这类地方时用名字、不用号。

use serde::Serialize;
use tauri::{AppHandle, State};

use crate::error::{AppError, AppResult};
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct SettingsInfo {
    pub version: String,
    pub identifier: String,
    pub autostart: bool,
    /// 启动时自动连接当前配置（FR-9），默认关。
    pub auto_connect: bool,
    /// 特权助手状态：`enabled` / `requires_approval` / `not_registered` / …
    pub helper_status: &'static str,
    pub data_dir: String,
}

// ---------------------------------------------------------------------------
// 命令
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub fn settings_get(app: AppHandle, state: State<'_, AppState>) -> AppResult<SettingsInfo> {
    let autostart = crate::autostart::is_enabled(&app);
    Ok(SettingsInfo {
        version: app.package_info().version.to_string(),
        identifier: app.config().identifier.clone(),
        autostart,
        auto_connect: state.settings.auto_connect(),
        helper_status: state.inner().connection.helper_status().as_str(),
        data_dir: state.data_dir.to_string_lossy().into_owned(),
    })
}

#[tauri::command(async)]
pub fn settings_set_autostart(app: AppHandle, enabled: bool) -> AppResult<()> {
    crate::autostart::set_enabled(&app, enabled).map_err(|message| {
        AppError::new("AUTOSTART_FAILED", format!("没能修改开机自启：{message}"))
            .with_hint("到「系统设置 › 通用 › 登录项与扩展」里手动调整。")
    })?;
    log::info!("开机自启 -> {enabled}");
    Ok(())
}

/// 把用户送到能允许 helper 的「登录项与扩展」。
#[tauri::command(async)]
pub fn settings_open_login_items() {
    veyl_tun::privilege::open_login_items();
}

/// 启动时是否自动连接当前配置（FR-9）。
#[tauri::command(async)]
pub fn settings_set_auto_connect(state: State<'_, AppState>, enabled: bool) -> AppResult<()> {
    state.settings.set_auto_connect(enabled)?;
    log::info!("启动时自动连接 -> {enabled}");
    Ok(())
}
