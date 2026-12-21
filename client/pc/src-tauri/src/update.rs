//! 应用自动升级（最小实现）：启动静默检查 → 后台自动下载 → 界面提示安装/重启。
//!
//! 与主客户端的 update 模块不同，这里刻意不做断点续用、待安装标记与安装重试：
//! 下载中断就下次重新检查、重新下载；安装失败直接报错，由用户重试。
//!
//! 端点与公钥不在这里拼装，全部来自 `tauri.conf.json` 的 `plugins.updater`
//! （插件读取）。签名由插件在下载 / 安装时校验（minisign），本模块不重复实现。
//!
//! 下载进度的终结信号是 `status = ready`（`percent = 100`）：进度事件按
//! 100ms 节流，最后一帧可能被丢弃，前端不要等 progress 走到 100 才收尾。

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

/// 启动后多久发起第一次静默检查。
const STARTUP_DELAY: Duration = Duration::from_secs(10);
/// 下载进度事件节流：约 10 次/秒。
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

pub const EV_PROGRESS: &str = "app-update-progress";
pub const EV_READY: &str = "app-update-ready";
pub const EV_FAILED: &str = "app-update-failed";
pub const EV_RESTART_REQUIRED: &str = "app-update-restart-required";

const CODE_CHECK_FAILED: &str = "CHECK_FAILED";
const CODE_DOWNLOAD_FAILED: &str = "DOWNLOAD_FAILED";
const CODE_UPDATE_NOT_READY: &str = "UPDATE_NOT_READY";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Downloading,
    Ready,
    Installing,
    /// 安装已完成，但当前进程还是旧版本（macOS 不自动重启）。
    #[serde(rename = "restart_required")]
    RestartRequired,
    Error,
}

/// 前端契约：字段名 camelCase。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub status: Status,
    pub current_version: String,
    pub version: Option<String>,
    pub notes: Option<String>,
    /// 安装包大小（字节）。
    pub size: Option<u64>,
    /// 0–100：下载中及之后（ready / restart_required 为 100）；总大小未知时为 None。
    pub percent: Option<f64>,
    /// 仅手动检查失败时非空。
    pub error: Option<String>,
}

#[derive(Default)]
struct Inner {
    status: Status,
    version: Option<String>,
    notes: Option<String>,
    size: Option<u64>,
    percent: Option<f64>,
    error: Option<String>,
    /// 已下载的安装包与更新句柄，`install` 使用。
    bytes: Option<Vec<u8>>,
    update: Option<Update>,
}

/// 更新状态机。由 Tauri 托管（`Arc<UpdateManager>`），命令与后台任务共用。
pub struct UpdateManager {
    app: AppHandle,
    inner: Mutex<Inner>,
}

impl UpdateManager {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            inner: Mutex::new(Inner::default()),
        }
    }

    /// 所有锁都走这里：即便某次 panic 毒化了锁，状态本身仍是完整的，
    /// 恢复内部值继续用，避免一次异常把更新流程永久卡死。
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn current_version(&self) -> String {
        self.app.package_info().version.to_string()
    }

    pub fn snapshot(&self) -> Snapshot {
        let inner = self.lock();
        Snapshot {
            status: inner.status,
            current_version: self.current_version(),
            version: inner.version.clone(),
            notes: inner.notes.clone(),
            size: inner.size,
            percent: inner.percent,
            error: inner.error.clone(),
        }
    }

    fn emit(&self, event: &str, payload: serde_json::Value) {
        if let Err(error) = self.app.emit(event, payload) {
            log::warn!("应用更新：emit {event} 失败：{error}");
        }
    }

    fn set_idle(&self) {
        let mut inner = self.lock();
        inner.status = Status::Idle;
        inner.error = None;
        clear_flow_fields(&mut inner);
    }

    /// 失败收敛：手动触发时停在 `error` 并把原因带进快照、发事件；
    /// 自动**下载**失败同样可见（`during_download`）；只有自动检查失败
    /// 保持静默——状态回 `idle`，只写日志，不发事件。
    fn fail(
        &self,
        code: &str,
        message: impl std::fmt::Display,
        manual: bool,
        during_download: bool,
    ) {
        let message = message.to_string();
        log::warn!("应用更新：{code}：{message}");
        let visible = failure_is_visible(manual, during_download);
        {
            let mut inner = self.lock();
            // 新旧两次检查的数据不能混在一起：失败时只保留状态与错误。
            clear_flow_fields(&mut inner);
            if visible {
                inner.status = Status::Error;
                inner.error = Some(message.clone());
            } else {
                inner.status = Status::Idle;
                inner.error = None;
            }
        }
        if visible {
            self.emit(EV_FAILED, failed_event(code, &message));
        }
    }

    /// 检查更新。已有流程在跑（检查 / 下载 / 就绪 / 安装 / 待重启）时不重复
    /// 发起，直接返回当前快照。发现新版本后在后台自动下载，本函数先返回。
    pub async fn check(self: &Arc<Self>, manual: bool) -> Snapshot {
        {
            let mut inner = self.lock();
            if check_blocked(inner.status) {
                // 先放锁再取快照：std 的 Mutex 不可重入。
                drop(inner);
                return self.snapshot();
            }
            inner.status = Status::Checking;
            inner.error = None;
            clear_flow_fields(&mut inner);
        }

        log::info!("应用更新：开始检查（manual={manual}）");
        let updater = match self.app.updater() {
            Ok(updater) => updater,
            Err(error) => {
                self.fail(CODE_CHECK_FAILED, error, manual, false);
                return self.snapshot();
            }
        };
        let found = match updater.check().await {
            Ok(found) => found,
            Err(error) => {
                self.fail(CODE_CHECK_FAILED, error, manual, false);
                return self.snapshot();
            }
        };
        let Some(update) = found else {
            log::info!("应用更新：已是最新版本");
            self.set_idle();
            return self.snapshot();
        };

        {
            let mut inner = self.lock();
            inner.status = Status::Downloading;
            inner.version = Some(update.version.clone());
            inner.notes = update.body.clone();
            inner.size = None;
            inner.percent = None;
            inner.error = None;
            inner.update = Some(update.clone());
        }
        log::info!("应用更新：发现新版本 {}", update.version);

        let manager = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            manager.download(update, manual).await;
        });
        self.snapshot()
    }

    /// 后台下载。完成后落包并发 `app-update-ready`；失败按 manual 收敛。
    async fn download(self: Arc<Self>, update: Update, manual: bool) {
        let manager = Arc::clone(&self);
        let mut received: u64 = 0;
        let mut last_emit: Option<Instant> = None;
        let on_chunk = move |chunk_len: usize, total: Option<u64>| {
            received += chunk_len as u64;
            if last_emit.is_some_and(|at| at.elapsed() < PROGRESS_INTERVAL) {
                return;
            }
            last_emit = Some(Instant::now());
            let percent = total.map(|total| percent_of(received, total));
            {
                let mut inner = manager.lock();
                inner.percent = percent;
                if let Some(total) = total {
                    inner.size = Some(total);
                }
            }
            manager.emit(EV_PROGRESS, progress_event(percent));
        };

        match update.download(on_chunk, || {}).await {
            Ok(bytes) => {
                let size = bytes.len() as u64;
                {
                    let mut inner = self.lock();
                    inner.status = Status::Ready;
                    inner.version = Some(update.version.clone());
                    inner.notes = update.body.clone();
                    inner.size = Some(size);
                    inner.percent = Some(100.0);
                    inner.error = None;
                    inner.bytes = Some(bytes);
                    inner.update = Some(update.clone());
                }
                log::info!("应用更新：{} 下载完成（{size} 字节）", update.version);
                self.emit(
                    EV_READY,
                    ready_event(&update.version, update.body.as_deref(), size),
                );
            }
            Err(error) => self.fail(CODE_DOWNLOAD_FAILED, error, manual, true),
        }
    }

    /// 用已下载的包安装。插件内部会先验签再调用安装器。
    ///
    /// Windows 上插件启动安装器（NSIS `/UPDATE`）后立即退出进程，正常路径
    /// 到不了返回；macOS 上插件替换完 `.app` 后直接返回 `Ok`，不会重启当前
    /// 进程，因此置 `restart_required` 并发事件，由界面提示用户手动重启。
    /// 安装失败保留已下载的包，状态退回 `ready`，用户可直接重试。
    pub async fn install(&self) -> Result<(), String> {
        let (update, bytes) = {
            let mut inner = self.lock();
            if !install_allowed(inner.status) {
                return Err(CODE_UPDATE_NOT_READY.to_string());
            }
            inner.status = Status::Installing;
            match (inner.update.clone(), inner.bytes.take()) {
                (Some(update), Some(bytes)) => (update, bytes),
                (update, bytes) => {
                    // `ready` 理应同时具备句柄与包；缺了按未就绪处理并还原状态。
                    inner.status = Status::Ready;
                    inner.update = update;
                    inner.bytes = bytes;
                    return Err(CODE_UPDATE_NOT_READY.to_string());
                }
            }
        };
        let version = update.version.clone();
        log::info!("应用更新：开始安装 {version}");
        // 放阻塞线程池：Windows 安装器启动后进程立即退出；macOS 可能弹管理员
        // 授权框并等待用户操作，不能占住异步运行时的工作线程。
        match tauri::async_runtime::spawn_blocking(move || {
            let result = update.install(&bytes).map_err(|error| error.to_string());
            (bytes, result)
        })
        .await
        {
            Ok((_bytes, Ok(()))) => {
                log::info!("应用更新：{version} 已安装，等待用户重启");
                self.mark_restart_required(&version);
                Ok(())
            }
            Ok((bytes, Err(message))) => {
                log::warn!("应用更新：安装失败：{message}");
                let mut inner = self.lock();
                inner.status = Status::Ready;
                inner.bytes = Some(bytes);
                Err(message)
            }
            Err(error) => {
                // 阻塞任务 panic（JoinError）：包随任务丢失，只能让用户重新检查下载。
                log::error!("应用更新：安装任务异常结束：{error}");
                let message = format!("安装任务异常结束：{error}");
                let mut inner = self.lock();
                // 与失败收敛原则一致：旧流程的句柄、包与展示字段一并清掉。
                clear_flow_fields(&mut inner);
                inner.status = Status::Error;
                inner.error = Some(message.clone());
                Err(message)
            }
        }
    }

    /// 包已装好、当前进程还是旧版本：保留版本号，清掉包缓存，发事件提示重启。
    fn mark_restart_required(&self, version: &str) {
        {
            let mut inner = self.lock();
            inner.status = Status::RestartRequired;
            inner.version = Some(version.to_string());
            inner.bytes = None;
            inner.update = None;
            inner.error = None;
        }
        self.emit(EV_RESTART_REQUIRED, restart_required_event(version));
    }
}

/// check 的并发守卫：已有流程在跑或已就绪 / 待重启时不再发起。
fn check_blocked(status: Status) -> bool {
    matches!(
        status,
        Status::Checking
            | Status::Downloading
            | Status::Ready
            | Status::Installing
            | Status::RestartRequired
    )
}

/// install 的守卫：只有 `ready` 允许安装。
fn install_allowed(status: Status) -> bool {
    status == Status::Ready
}

/// 失败是否要让界面看见（状态进 `error` 并发失败事件）。
///
/// - 手动检查 / 手动下载失败：可见——用户主动操作过，必须给出原因；
/// - 自动下载失败：可见——用户已经看到进度条，静默复位会让按钮直接回到
///   「检查更新」，看起来像「下载完成却没有安装入口」（2026-12-18 真机反馈）；
/// - 自动检查失败：静默——离线开机等场景不打扰，1 秒轮询会把界面带回 idle。
fn failure_is_visible(manual: bool, during_download: bool) -> bool {
    manual || during_download
}

/// 进入新一轮检查 / 失败收敛时清掉上一轮流程留下的字段：
/// 展示字段、进度与已下载缓存全部归零，状态与 error 由调用方设置。
fn clear_flow_fields(inner: &mut Inner) {
    inner.version = None;
    inner.notes = None;
    inner.size = None;
    inner.percent = None;
    inner.bytes = None;
    inner.update = None;
}

fn progress_event(percent: Option<f64>) -> serde_json::Value {
    json!({ "percent": percent })
}

fn ready_event(version: &str, notes: Option<&str>, size: u64) -> serde_json::Value {
    json!({ "version": version, "notes": notes, "size": size })
}

fn failed_event(code: &str, message: &str) -> serde_json::Value {
    json!({ "code": code, "message": message })
}

fn restart_required_event(version: &str) -> serde_json::Value {
    json!({ "version": version })
}

fn percent_of(received: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    ((received.min(total) as f64 / total as f64) * 100.0).floor()
}

fn manager_of(app: &AppHandle) -> Arc<UpdateManager> {
    app.state::<Arc<UpdateManager>>().inner().clone()
}

#[tauri::command]
pub fn app_update_status(app: AppHandle) -> Snapshot {
    manager_of(&app).snapshot()
}

#[tauri::command]
pub async fn app_update_check(app: AppHandle, manual: bool) -> Snapshot {
    manager_of(&app).check(manual).await
}

#[tauri::command]
pub async fn app_update_install(app: AppHandle) -> Result<(), String> {
    manager_of(&app).install().await
}

/// 启动挂钩：10 秒后跑一次静默检查（失败回 idle，只写日志）。
pub fn spawn_startup_check(manager: &Arc<UpdateManager>) {
    let manager = Arc::clone(manager);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(STARTUP_DELAY).await;
        let _ = manager.check(false).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_serializes_to_the_camel_case_contract() {
        let snapshot = Snapshot {
            status: Status::Downloading,
            current_version: "1.0.3".into(),
            version: Some("1.0.4".into()),
            notes: Some("修复若干问题".into()),
            size: Some(2048),
            percent: Some(12.5),
            error: None,
        };
        let value = serde_json::to_value(&snapshot).expect("序列化快照");
        assert_eq!(value["status"], "downloading");
        assert_eq!(value["currentVersion"], "1.0.3");
        assert_eq!(value["version"], "1.0.4");
        assert_eq!(value["notes"], "修复若干问题");
        assert_eq!(value["size"].as_u64(), Some(2048));
        assert_eq!(value["percent"].as_f64(), Some(12.5));
        assert!(value["error"].is_null());

        // 无更新 / 下载中（总大小未知）时空字段必须是 null，不是缺省。
        let idle = Snapshot {
            status: Status::Idle,
            current_version: "1.0.3".into(),
            version: None,
            notes: None,
            size: None,
            percent: None,
            error: None,
        };
        let value = serde_json::to_value(&idle).expect("序列化快照");
        assert!(value["version"].is_null());
        assert!(value["notes"].is_null());
        assert!(value["size"].is_null());
        assert!(value["percent"].is_null());
    }

    #[test]
    fn status_names_match_the_frontend_contract() {
        for (status, expected) in [
            (Status::Idle, "idle"),
            (Status::Checking, "checking"),
            (Status::Downloading, "downloading"),
            (Status::Ready, "ready"),
            (Status::Installing, "installing"),
            (Status::RestartRequired, "restart_required"),
            (Status::Error, "error"),
        ] {
            assert_eq!(serde_json::to_value(status).unwrap(), expected);
        }
    }

    #[test]
    fn event_names_are_the_frozen_contract() {
        assert_eq!(EV_PROGRESS, "app-update-progress");
        assert_eq!(EV_READY, "app-update-ready");
        assert_eq!(EV_FAILED, "app-update-failed");
        assert_eq!(EV_RESTART_REQUIRED, "app-update-restart-required");
    }

    #[test]
    fn event_payloads_match_the_contract_shape() {
        let progress = progress_event(Some(42.5));
        assert_eq!(progress["percent"].as_f64(), Some(42.5));
        let unknown_total = progress_event(None);
        let unknown_object = unknown_total.as_object().expect("进度负载是对象");
        assert!(unknown_object.contains_key("percent"), "percent 键必须存在");
        assert!(unknown_total["percent"].is_null(), "总大小未知时 percent 必须是 null");
        assert_eq!(unknown_object.len(), 1, "进度事件只有 percent 一个字段");

        let ready = ready_event("1.0.4", Some("修复若干问题"), 2048);
        assert_eq!(ready["version"], "1.0.4");
        assert_eq!(ready["notes"], "修复若干问题");
        assert_eq!(ready["size"].as_u64(), Some(2048));
        assert!(
            ready_event("1.0.4", None, 1)["notes"].is_null(),
            "无说明时 notes 必须是 null"
        );

        let failed = failed_event("DOWNLOAD_FAILED", "连接中断");
        assert_eq!(failed["code"], "DOWNLOAD_FAILED");
        assert_eq!(failed["message"], "连接中断");

        let restart = restart_required_event("1.0.4");
        assert_eq!(restart["version"], "1.0.4");
        assert_eq!(
            restart.as_object().map(|object| object.len()),
            Some(1),
            "重启事件只有 version 一个字段"
        );
    }

    #[test]
    fn clear_flow_fields_drops_stale_state_but_keeps_status() {
        let mut inner = Inner::default();
        inner.status = Status::Error;
        inner.error = Some("旧错误".into());
        inner.version = Some("0.9.9".into());
        inner.notes = Some("旧说明".into());
        inner.size = Some(1);
        inner.percent = Some(5.0);
        inner.bytes = Some(vec![1, 2, 3]);
        clear_flow_fields(&mut inner);
        assert_eq!(inner.status, Status::Error, "清理不动状态");
        assert_eq!(inner.error.as_deref(), Some("旧错误"), "清理不动 error");
        assert!(inner.version.is_none());
        assert!(inner.notes.is_none());
        assert!(inner.size.is_none());
        assert!(inner.percent.is_none());
        assert!(inner.bytes.is_none());
        assert!(inner.update.is_none());
    }

    #[test]
    fn check_is_blocked_while_a_flow_is_active() {
        assert!(!check_blocked(Status::Idle));
        assert!(!check_blocked(Status::Error), "失败后允许重试检查");
        for status in [
            Status::Checking,
            Status::Downloading,
            Status::Ready,
            Status::Installing,
            Status::RestartRequired,
        ] {
            assert!(check_blocked(status), "{status:?} 不应重复发起检查");
        }
    }

    #[test]
    fn automatic_download_failures_are_visible_but_automatic_checks_stay_silent() {
        assert!(failure_is_visible(true, false), "手动检查失败必须可见");
        assert!(failure_is_visible(true, true), "手动下载失败必须可见");
        assert!(
            failure_is_visible(false, true),
            "自动下载失败必须可见：静默复位会被误认为「下载完成却没有安装入口」"
        );
        assert!(
            !failure_is_visible(false, false),
            "自动检查失败保持静默：离线开机场景不打扰界面"
        );
    }

    #[test]
    fn install_is_only_allowed_when_ready() {
        assert!(install_allowed(Status::Ready));
        for status in [
            Status::Idle,
            Status::Checking,
            Status::Downloading,
            Status::Installing,
            Status::RestartRequired,
            Status::Error,
        ] {
            assert!(!install_allowed(status), "{status:?} 不允许安装");
        }
    }

    #[test]
    fn percent_handles_unknown_total() {
        assert_eq!(percent_of(0, 100), 0.0);
        assert_eq!(percent_of(50, 100), 50.0);
        assert_eq!(percent_of(120, 100), 100.0);
        assert_eq!(percent_of(10, 0), 0.0, "总大小未知不能除零");
    }
}
