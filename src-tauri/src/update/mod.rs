//! App 自动升级：启动静默检查 → 后台静默下载 → 提示重启。
//!
//! 设计：`docs/design/platform-runtime/design.md`「App 自动升级」。交互与 TweetPilot 不同：下载完成前
//! 完全静默，下载完成后才提示；用户点「稍后」时待安装标记留在磁盘，下次启动
//! 直接安装并重启。
//!
//! 端点**编译期定死**：release 只连 prod；打开 `dev-channel` feature 的构建连 dev。
//! 不读任何运行时环境变量——沿用 `control_plane/env.rs` 的硬约束。
//!
//! TODO(PM)：`src-tauri/tauri.conf.json` 的 `plugins.updater.pubkey` 目前是
//! `PLACEHOLDER_PUBKEY_PM_WILL_PROVIDE`（JSON 里不能写注释）。换成 `tauri signer
//! generate` 的公钥之前，下载与启动安装都会因验签失败被拒绝——这是预期行为。

pub mod commands;
mod store;

pub use commands::{app_update_check, app_update_install, app_update_status};
pub use store::PendingUpdate;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::claurst_session::events::{now, CONTRACT_VERSION};
use crate::lifecycle::Parts;

pub const PROD_ENDPOINT: &str = "https://veyl-api.dessage.org/v1/update/latest";
pub const DEV_ENDPOINT: &str = "https://veyl-dev-api.dessage.org/v1/update/latest";

const EV_PROGRESS: &str = "app-update-progress";
const EV_READY: &str = "app-update-ready";
const EV_FAILED: &str = "app-update-failed";

/// 启动后多久发起第一次检查（设计 §4.3）。
const STARTUP_DELAY: Duration = Duration::from_secs(10);
/// 进度事件节流：约 10 次/秒。
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// 连接超时。**不设总超时**：65–80 MB 的包在慢线路上要几分钟，reqwest 的总超时
/// 会把整个响应体算进去，直接把正常下载判死。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 单次读超时：连接建立后连续 30 秒没有任何数据才算挂死。
const READ_TIMEOUT: Duration = Duration::from_secs(30);

pub const CODE_CHECK_FAILED: &str = "CHECK_FAILED";
pub const CODE_DOWNLOAD_FAILED: &str = "DOWNLOAD_FAILED";
pub const CODE_SIGNATURE_INVALID: &str = "SIGNATURE_INVALID";
pub const CODE_INSTALL_FAILED: &str = "INSTALL_FAILED";
pub const CODE_UPDATE_NOT_READY: &str = "UPDATE_NOT_READY";

/// 端点只由编译期标志决定，任何环境变量都改不了。
pub fn update_endpoint(debug_build: bool, dev_channel: bool) -> &'static str {
    if debug_build || dev_channel {
        DEV_ENDPOINT
    } else {
        PROD_ENDPOINT
    }
}

fn endpoint() -> &'static str {
    update_endpoint(cfg!(debug_assertions), cfg!(feature = "dev-channel"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AppUpdateStatus {
    #[default]
    Idle,
    Checking,
    Downloading,
    Ready,
    Installing,
    Error,
}

/// 前端契约（`docs/contracts/commands.md` §7.37）。字段名 camelCase。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateSnapshot {
    pub status: AppUpdateStatus,
    pub current_version: String,
    pub version: Option<String>,
    pub notes: Option<String>,
    /// 字节。
    pub size: Option<u64>,
    /// 0–100，仅下载中；总大小未知时为 None。
    pub percent: Option<f64>,
    /// 仅手动检查失败时非空。
    pub error: Option<String>,
}

#[derive(Default)]
struct Inner {
    status: AppUpdateStatus,
    version: Option<String>,
    notes: Option<String>,
    size: Option<u64>,
    percent: Option<f64>,
    error: Option<String>,
    /// 本次进程内下载得到的安装器句柄；重启后为空，只能重新取清单。
    update: Option<Update>,
}

/// 自动升级的进程内状态。由 Tauri 托管，命令与后台任务共用同一份。
pub struct UpdateManager {
    app: AppHandle,
    data_dir: PathBuf,
    /// 安装完成后要按正常退出流程撤代理、停运行时，所以持有同一份 Parts。
    parts: Parts,
    inner: Mutex<Inner>,
}

impl UpdateManager {
    pub fn new(app: AppHandle, data_dir: PathBuf, parts: Parts) -> Arc<Self> {
        Arc::new(Self {
            app,
            data_dir,
            parts,
            inner: Mutex::new(Inner::default()),
        })
    }

    fn updates_dir(&self) -> PathBuf {
        store::updates_dir(&self.data_dir)
    }

    fn current_version(&self) -> String {
        self.app.package_info().version.to_string()
    }

    pub fn snapshot(&self) -> AppUpdateSnapshot {
        let inner = self.inner.lock();
        AppUpdateSnapshot {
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
            log::warn!("自动升级：emit {event} 失败：{error}");
        }
    }

    fn emit_failed(&self, code: &str, message: &str, manual: bool) {
        self.emit(
            EV_FAILED,
            json!({
                "contract_version": CONTRACT_VERSION,
                "code": code,
                "message": message,
                "manual": manual,
                "emitted_at": now(),
            }),
        );
    }

    /// 失败收敛：手动触发时状态停在 `error` 并把原因带进快照；静默失败回到 `idle`。
    fn fail(&self, code: &str, message: impl Into<String>, manual: bool) {
        let message = message.into();
        log::warn!("自动升级：{code}：{message}");
        self.emit_failed(code, &message, manual);
        let mut inner = self.inner.lock();
        inner.percent = None;
        inner.update = None;
        if manual {
            inner.status = AppUpdateStatus::Error;
            inner.error = Some(message);
        } else {
            inner.status = AppUpdateStatus::Idle;
            inner.error = None;
            inner.version = None;
            inner.notes = None;
            inner.size = None;
        }
    }

    fn fail_build(&self, manual: bool, error: impl std::fmt::Display) {
        self.fail(CODE_CHECK_FAILED, error.to_string(), manual);
    }

    fn set_idle(&self) {
        let mut inner = self.inner.lock();
        inner.status = AppUpdateStatus::Idle;
        inner.version = None;
        inner.notes = None;
        inner.size = None;
        inner.percent = None;
        inner.error = None;
        inner.update = None;
    }

    /// 退回 `ready` 并**重新发一次** `app-update-ready`。
    ///
    /// 前端点了「重启并更新」后本地就是 `installing`，只有这条事件能把它拉回
    /// 「已就绪」；只改内存会让提示条与圆点消失，直到下一次检查才回来。
    fn revert_ready(&self) {
        let (version, notes, size) = {
            let mut inner = self.inner.lock();
            inner.status = AppUpdateStatus::Ready;
            inner.percent = Some(100.0);
            inner.error = None;
            (inner.version.clone(), inner.notes.clone(), inner.size)
        };
        match (version, size) {
            (Some(version), Some(size)) => self.emit_ready(&version, notes.as_deref(), size),
            // `ready` 一定有版本与大小；缺了就不发假数据，让前端按 status 恢复。
            (Some(version), None) => {
                log::warn!("自动升级：{version} 缺 size，未重发 ready 事件")
            }
            (None, _) => log::warn!("自动升级：缺版本号，未重发 ready 事件"),
        }
    }

    /// 检查更新。`manual = true` 时失败原因进快照与事件；静默检查只写日志。
    pub async fn check(self: &Arc<Self>, manual: bool) -> AppUpdateSnapshot {
        {
            let mut inner = self.inner.lock();
            let busy = matches!(
                inner.status,
                // 已有下载 / 安装在进行，或已经就绪：不重复发起。
                AppUpdateStatus::Checking
                    | AppUpdateStatus::Downloading
                    | AppUpdateStatus::Ready
                    | AppUpdateStatus::Installing
            );
            if busy {
                drop(inner);
                return self.snapshot();
            }
            inner.status = AppUpdateStatus::Checking;
            inner.error = None;
        }

        log::info!("自动升级：开始检查（manual={manual}）");
        let updater = match build_updater(&self.app) {
            Ok(updater) => updater,
            Err(error) => {
                self.fail_build(manual, error);
                return self.snapshot();
            }
        };

        match updater.check().await {
            Ok(None) => {
                log::info!("自动升级：已是最新版本");
                self.set_idle();
                self.snapshot()
            }
            Ok(Some(update)) => {
                // 上一进程点过「稍后」：清单版本与磁盘上的包一致就直接复用，
                // 不重复下载。
                if self.reuse_pending(&update) {
                    return self.snapshot();
                }
                let dir = self.updates_dir();
                // 清单已经换了版本：磁盘上上一版留下的包与标记立刻作废，
                // 不留到下次无标记启动才清。
                if let Some(marker) = store::read_pending(&dir) {
                    if marker.version != update.version {
                        log::info!("自动升级：磁盘上的旧包 {} 已过期，删除", marker.version);
                        store::clear(&dir, &marker);
                    }
                }
                if manual {
                    // 用户显式重试：清掉上次安装失败的记录，允许重新下载同一版本。
                    store::clear_failed(&dir);
                } else if store::failed_version(&dir).as_deref() == Some(update.version.as_str()) {
                    log::warn!(
                        "自动升级：{} 上次安装失败，自动检查跳过（手动检查可重试）",
                        update.version
                    );
                    self.set_idle();
                    return self.snapshot();
                }
                {
                    let mut inner = self.inner.lock();
                    inner.status = AppUpdateStatus::Downloading;
                    inner.version = Some(update.version.clone());
                    inner.notes = update.body.clone();
                    inner.size = None;
                    // 总大小未知时保持 null，界面用不确定进度条（契约 §4.29）。
                    inner.percent = None;
                    inner.error = None;
                    inner.update = Some(update.clone());
                }
                log::info!("自动升级：发现新版本 {}", update.version);
                let manager = Arc::clone(self);
                tauri::async_runtime::spawn(async move {
                    manager.download(update, manual).await;
                });
                self.snapshot()
            }
            Err(error) => {
                self.fail_build(manual, error);
                self.snapshot()
            }
        }
    }

    /// 磁盘上已有同一版本的安装包且验签通过：直接进入就绪，不再下载。
    fn reuse_pending(&self, update: &Update) -> bool {
        let dir = self.updates_dir();
        let Some(marker) = store::read_pending(&dir) else {
            return false;
        };
        if marker.version != update.version {
            return false;
        }
        let Some(package) = store::resolve_package(&dir, &marker) else {
            return false;
        };
        let Ok(bytes) = fs::read(&package) else {
            return false;
        };
        if bytes.len() as u64 != marker.size || !self.verify_signature(&bytes, &marker.signature) {
            return false;
        }
        {
            let mut inner = self.inner.lock();
            inner.status = AppUpdateStatus::Ready;
            inner.version = Some(marker.version.clone());
            inner.notes = update.body.clone();
            inner.size = Some(marker.size);
            inner.percent = Some(100.0);
            inner.error = None;
            inner.update = Some(update.clone());
        }
        store::clear_failed(&dir);
        log::info!("自动升级：复用已下载的 {}，跳过下载", marker.version);
        self.emit_ready(&marker.version, update.body.as_deref(), marker.size);
        true
    }

    /// 后台静默下载。下载完成前不发任何「就绪」事件。
    async fn download(self: Arc<Self>, update: Update, manual: bool) {
        let downloaded = Arc::new(AtomicU64::new(0));
        let last_emit: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        let manager = Arc::clone(&self);
        let chunk_downloaded = Arc::clone(&downloaded);
        let chunk_last_emit = Arc::clone(&last_emit);
        let on_chunk = move |chunk_len: usize, total: Option<u64>| {
            let received =
                chunk_downloaded.fetch_add(chunk_len as u64, Ordering::Relaxed) + chunk_len as u64;
            {
                let mut last = chunk_last_emit.lock();
                let due = last.map_or(true, |at| at.elapsed() >= PROGRESS_INTERVAL);
                if !due {
                    return;
                }
                *last = Some(Instant::now());
            }
            let percent = total.map(|total| percent_of(received, total));
            {
                let mut inner = manager.inner.lock();
                // 没有 Content-Length 就保持 null，让界面显示不确定进度。
                inner.percent = percent;
                if let Some(total) = total {
                    inner.size = Some(total);
                }
            }
            manager.emit(
                EV_PROGRESS,
                json!({
                    "contract_version": CONTRACT_VERSION,
                    "percent": percent,
                    "downloaded": received,
                    "total": total,
                    "emitted_at": now(),
                }),
            );
        };

        match update.download(on_chunk, || {}).await {
            Ok(bytes) => self.finish_download(&update, bytes, manual),
            Err(error) => {
                let code = match &error {
                    tauri_plugin_updater::Error::Minisign(_)
                    | tauri_plugin_updater::Error::Base64(_)
                    | tauri_plugin_updater::Error::SignatureUtf8(_) => CODE_SIGNATURE_INVALID,
                    _ => CODE_DOWNLOAD_FAILED,
                };
                self.fail(code, error.to_string(), manual);
            }
        }
    }

    /// 落地安装包并写待安装标记，最后才发就绪事件。
    fn finish_download(&self, update: &Update, bytes: Vec<u8>, manual: bool) {
        let size = bytes.len() as u64;
        if let Err(error) = self.persist_package(update, &bytes) {
            self.fail(CODE_DOWNLOAD_FAILED, error, manual);
            return;
        }
        {
            let mut inner = self.inner.lock();
            inner.status = AppUpdateStatus::Ready;
            inner.size = Some(size);
            inner.percent = Some(100.0);
            inner.error = None;
        }
        store::clear_failed(&self.updates_dir());
        log::info!("自动升级：{} 已下载完成（{} 字节）", update.version, size);
        self.emit_ready(&update.version, update.body.as_deref(), size);
    }

    fn persist_package(&self, update: &Update, bytes: &[u8]) -> Result<(), String> {
        let dir = self.updates_dir();
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let target = tauri_plugin_updater::target().unwrap_or_else(|| "unknown".into());
        let path = store::package_path(&dir, &update.version, &target);
        let tmp = dir.join(format!(
            "{}.tmp",
            store::package_file_name(&update.version, &target)
        ));
        fs::write(&tmp, bytes).map_err(|error| error.to_string())?;
        fs::rename(&tmp, &path).map_err(|error| {
            let _ = fs::remove_file(&tmp);
            error.to_string()
        })?;
        let marker = PendingUpdate {
            version: update.version.clone(),
            file: path.to_string_lossy().into_owned(),
            size: bytes.len() as u64,
            attempts: 0,
            created_at: chrono::Utc::now().timestamp_millis(),
            signature: update.signature.clone(),
        };
        store::write_pending(&dir, &marker).map_err(|error| error.to_string())
    }

    fn emit_ready(&self, version: &str, notes: Option<&str>, size: u64) {
        self.emit(
            EV_READY,
            json!({
                "contract_version": CONTRACT_VERSION,
                "version": version,
                "notes": notes,
                "size": size,
                "emitted_at": now(),
            }),
        );
    }

    fn verify_signature(&self, bytes: &[u8], signature: &str) -> bool {
        match configured_pubkey(&self.app) {
            Some(pubkey) => verify_signature(bytes, signature, &pubkey),
            None => {
                log::warn!("自动升级：未配置可用的签名公钥，拒绝安装");
                false
            }
        }
    }

    /// 用户点「重启并更新」：验签 → 取安装器 → attempts + 1 落盘 → 安装 → 重启。
    ///
    /// 状态在同一个临界区里从 `ready` 切到 `installing`，连点两次也只有一次会执行。
    pub async fn install(self: &Arc<Self>) {
        {
            let mut inner = self.inner.lock();
            let status = inner.status;
            match status {
                AppUpdateStatus::Installing => return,
                AppUpdateStatus::Ready => inner.status = AppUpdateStatus::Installing,
                _ => {
                    drop(inner);
                    self.fail(CODE_UPDATE_NOT_READY, "更新还没有准备就绪", true);
                    return;
                }
            }
        }
        let dir = self.updates_dir();
        let Some(marker) = store::read_pending(&dir) else {
            self.fail(CODE_UPDATE_NOT_READY, "没有待安装的更新", true);
            return;
        };
        let Some(package) = store::resolve_package(&dir, &marker) else {
            store::remove_pending(&dir);
            self.fail(CODE_UPDATE_NOT_READY, "待安装标记指向非法路径", true);
            return;
        };
        let bytes = match fs::read(&package) {
            Ok(bytes) => bytes,
            Err(error) => {
                store::clear(&dir, &marker);
                self.fail(
                    CODE_UPDATE_NOT_READY,
                    format!("安装包读取失败：{error}"),
                    true,
                );
                return;
            }
        };
        if bytes.len() as u64 != marker.size {
            store::clear(&dir, &marker);
            self.fail(CODE_UPDATE_NOT_READY, "安装包大小与标记不一致", true);
            return;
        }
        // 签名校验失败必须拒绝安装，且立刻删标记与包（设计 §4.3.1）。
        if !self.verify_signature(&bytes, &marker.signature) {
            store::clear(&dir, &marker);
            store::record_failed(&dir, &marker.version);
            self.fail(CODE_SIGNATURE_INVALID, "安装包签名校验失败", true);
            return;
        }
        let update = match self.update_for(&marker).await {
            InstallLookup::Ready(update) => update,
            InstallLookup::Stale(reason) => {
                store::clear(&dir, &marker);
                self.fail(CODE_UPDATE_NOT_READY, reason, true);
                return;
            }
            InstallLookup::Transient(reason) => {
                // 先报失败原因，再回到 ready（会重发 app-update-ready），
                // 前端不能停在 installing。
                self.emit_failed(CODE_INSTALL_FAILED, &reason, true);
                self.revert_ready();
                return;
            }
        };
        if !self.bump_attempts(&dir, &marker) {
            self.emit_failed(CODE_INSTALL_FAILED, "写入待安装标记失败", true);
            self.revert_ready();
            return;
        }
        self.install_and_restart(&update, &bytes, &marker.version);
    }

    /// 取安装器句柄：本进程下载过就直接用；否则重新取一次清单（安装本身不走网络）。
    async fn update_for(&self, marker: &PendingUpdate) -> InstallLookup {
        // 先取出来再判：MutexGuard 不能跨 await（命令 future 必须 Send）。
        let cached = self.inner.lock().update.clone();
        if let Some(update) = cached {
            if update.version == marker.version {
                return InstallLookup::Ready(update);
            }
        }
        let updater = match build_updater(&self.app) {
            Ok(updater) => updater,
            Err(error) => return InstallLookup::Transient(error),
        };
        match updater.check().await {
            Ok(Some(update)) if update.version == marker.version => InstallLookup::Ready(update),
            Ok(Some(update)) => InstallLookup::Stale(format!("清单版本已变为 {}", update.version)),
            Ok(None) => InstallLookup::Stale("清单里已没有待安装的版本".into()),
            Err(error) => InstallLookup::Transient(format!("取更新清单失败：{error}")),
        }
    }

    /// attempts 必须在 install 之前加一并落盘：进程在安装中途崩溃也不会死循环。
    fn bump_attempts(&self, dir: &std::path::Path, marker: &PendingUpdate) -> bool {
        let next = PendingUpdate {
            attempts: marker.attempts.saturating_add(1),
            ..marker.clone()
        };
        if let Err(error) = store::write_pending(dir, &next) {
            log::error!("自动升级：写待安装标记失败：{error}");
            return false;
        }
        true
    }

    fn install_and_restart(self: &Arc<Self>, update: &Update, bytes: &[u8], version: &str) {
        log::info!("自动升级：开始安装 {version}");
        match update.install(bytes) {
            Ok(()) => {
                // 标记与安装包先留着：下次启动比对版本号，确认安装生效后再删
                // （设计 §4.3.1）。即使随后 `process::restart` 起不来、Tauri 直接
                // exit(0)，磁盘状态也一致：包在、attempts 已加一，下次启动会走到
                // 「已安装」或「上次未生效」的清理分支。
                log::info!("自动升级：安装完成，撤销网络后重启");
                let manager = Arc::clone(self);
                let on_cancelled: crate::lifecycle::CancelHook =
                    Arc::new(move || manager.restore_ready());
                crate::lifecycle::restart_for_update(&self.app, self.parts.clone(), on_cancelled);
            }
            Err(error) => {
                let dir = self.updates_dir();
                if let Some(marker) = store::read_pending(&dir) {
                    store::clear(&dir, &marker);
                }
                store::record_failed(&dir, version);
                self.fail(CODE_INSTALL_FAILED, error.to_string(), true);
            }
        }
    }

    /// 重启被用户取消或调度失败：退回 `ready`，不把界面卡在 `installing`。
    fn restore_ready(&self) {
        log::warn!("自动升级：重启未执行，状态退回 ready");
        self.revert_ready();
    }

    /// 启动时处理上一进程留下的标记；没有标记则 10 秒后静默检查一次。
    async fn run_startup(self: &Arc<Self>) {
        let dir = self.updates_dir();
        let Some(marker) = store::read_pending(&dir) else {
            store::remove_orphan_packages(&dir);
            self.check_after_startup_delay().await;
            return;
        };

        let current = self.current_version();
        let package = store::resolve_package(&dir, &marker);
        let file_ok = package
            .as_ref()
            .map(|path| {
                fs::metadata(path)
                    .map(|meta| meta.len() == marker.size)
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        match startup_action(&current, &marker, file_ok) {
            StartupAction::Cleanup {
                reason,
                record_failed,
            } => {
                log::info!("自动升级：清理待安装标记（{reason}）");
                if record_failed {
                    store::record_failed(&dir, &marker.version);
                }
                store::clear(&dir, &marker);
                self.set_idle();
            }
            StartupAction::RetryInstall => {
                self.startup_install(&marker).await;
            }
        }
        self.check_after_startup_delay().await;
    }

    async fn check_after_startup_delay(self: &Arc<Self>) {
        tokio::time::sleep(STARTUP_DELAY).await;
        let _ = self.check(false).await;
    }

    /// 启动时自动安装。清单只用来取安装器句柄；拿不到时保留标记，下次启动再试。
    async fn startup_install(self: &Arc<Self>, marker: &PendingUpdate) {
        let dir = self.updates_dir();
        {
            self.inner.lock().status = AppUpdateStatus::Installing;
        }
        let Some(package) = store::resolve_package(&dir, marker) else {
            log::warn!("自动升级：启动安装的标记路径非法，放弃");
            store::remove_pending(&dir);
            self.set_idle();
            return;
        };
        let bytes = match fs::read(&package) {
            Ok(bytes) => bytes,
            Err(error) => {
                log::warn!("自动升级：启动安装读包失败：{error}");
                store::clear(&dir, marker);
                self.set_idle();
                return;
            }
        };
        if bytes.len() as u64 != marker.size {
            log::warn!("自动升级：启动安装包大小不符，放弃");
            store::clear(&dir, marker);
            self.set_idle();
            return;
        }
        if !self.verify_signature(&bytes, &marker.signature) {
            log::warn!("自动升级：启动安装签名校验失败，放弃");
            store::clear(&dir, marker);
            store::record_failed(&dir, &marker.version);
            self.set_idle();
            return;
        }
        let update = match self.update_for(marker).await {
            InstallLookup::Ready(update) => update,
            InstallLookup::Stale(reason) => {
                log::info!("自动升级：旧包作废（{reason}），回到正常检查流程");
                store::clear(&dir, marker);
                self.set_idle();
                return;
            }
            InstallLookup::Transient(reason) => {
                // 网络问题不该丢掉已下载的包：保留标记，下次启动或手动检查再处理。
                log::warn!("自动升级：启动安装未执行：{reason}");
                self.set_idle();
                return;
            }
        };
        if !self.bump_attempts(&dir, marker) {
            self.set_idle();
            return;
        }
        self.install_and_restart(&update, &bytes, &marker.version);
    }
}

/// `update_for` 的结果：拿不到安装器时要区分「包过期」和「暂时拿不到」。
enum InstallLookup {
    Ready(Update),
    /// 清单不再提供这个版本：旧包作废，删掉标记与包。
    Stale(String),
    /// 网络 / 配置问题：标记与包都保留。
    Transient(String),
}

enum StartupAction {
    Cleanup {
        reason: &'static str,
        record_failed: bool,
    },
    RetryInstall,
}

/// 启动时的四种情况（设计 §4.3.1）：
/// 版本已经是标记版本 → 上次安装成功；`attempts >= 1` → 上次安装没生效，不再重试；
/// 包丢了或大小不对 → 删标记；其余 → 自动安装。
fn startup_action(current_version: &str, marker: &PendingUpdate, file_ok: bool) -> StartupAction {
    if current_version == marker.version {
        StartupAction::Cleanup {
            reason: "已安装",
            record_failed: false,
        }
    } else if marker.attempts >= 1 {
        StartupAction::Cleanup {
            reason: "上次安装未生效，不再自动重试",
            record_failed: true,
        }
    } else if !file_ok {
        StartupAction::Cleanup {
            reason: "安装包丢失或大小不符",
            record_failed: false,
        }
    } else {
        StartupAction::RetryInstall
    }
}

fn percent_of(downloaded: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    ((downloaded.min(total) as f64 / total as f64) * 100.0).floor()
}

fn build_updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    let endpoint: url::Url = endpoint()
        .parse()
        .map_err(|error| format!("端点解析失败：{error}"))?;
    app.updater_builder()
        .endpoints(vec![endpoint])
        .map_err(|error| error.to_string())?
        // 只限连接与单次读，不设总时长：整包 65–80 MB，总超时会把正常下载判死。
        .configure_client(|builder| {
            builder
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(READ_TIMEOUT)
        })
        .build()
        .map_err(|error| error.to_string())
}

fn configured_pubkey(app: &AppHandle) -> Option<String> {
    let raw = app.config().plugins.0.get("updater")?;
    let config: tauri_plugin_updater::Config = serde_json::from_value(raw.clone()).ok()?;
    let key = config.pubkey.trim().to_string();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

/// 与插件下载时的验签口径一致：配置里存的是 `.pub` / `.sig` 文件内容的 base64。
fn verify_signature(bytes: &[u8], signature: &str, pubkey: &str) -> bool {
    use base64::Engine;
    fn decode_base64_text(raw: &str) -> Option<String> {
        let decoded = base64::engine::general_purpose::STANDARD.decode(raw).ok()?;
        String::from_utf8(decoded).ok()
    }
    let Some(pubkey_text) = decode_base64_text(pubkey) else {
        return false;
    };
    let Ok(public_key) = minisign_verify::PublicKey::decode(&pubkey_text) else {
        return false;
    };
    let Some(signature_text) = decode_base64_text(signature) else {
        return false;
    };
    let Ok(signature) = minisign_verify::Signature::decode(&signature_text) else {
        return false;
    };
    public_key.verify(bytes, &signature, true).is_ok()
}

/// 启动挂钩：由 `lib.rs` 的 setup 调用一次。
pub fn spawn_startup(manager: &Arc<UpdateManager>) {
    let manager = Arc::clone(manager);
    tauri::async_runtime::spawn(async move {
        manager.run_startup().await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(version: &str, attempts: u32) -> PendingUpdate {
        PendingUpdate {
            version: version.into(),
            file: "/tmp/update.bin".into(),
            size: 1,
            attempts,
            created_at: 0,
            signature: String::new(),
        }
    }

    #[test]
    fn endpoint_is_fixed_by_compile_time_flags() {
        assert_eq!(
            update_endpoint(true, false),
            DEV_ENDPOINT,
            "debug 构建默认连 dev"
        );
        assert_eq!(
            update_endpoint(false, true),
            DEV_ENDPOINT,
            "dev-channel 连 dev"
        );
        assert_eq!(
            update_endpoint(false, false),
            PROD_ENDPOINT,
            "release 只连 prod"
        );
        // 自有域名，不允许出现 workers.dev。
        assert!(!PROD_ENDPOINT.contains("workers.dev"));
        assert!(PROD_ENDPOINT.starts_with("https://veyl-api.dessage.org/"));
        assert!(DEV_ENDPOINT.starts_with("https://veyl-dev-api.dessage.org/"));
    }

    #[test]
    fn snapshot_serializes_to_the_frozen_contract_shape() {
        let snapshot = AppUpdateSnapshot {
            status: AppUpdateStatus::Downloading,
            current_version: "1.1.0".into(),
            version: Some("1.2.0".into()),
            notes: None,
            size: Some(1024),
            percent: Some(42.0),
            error: None,
        };
        let value = serde_json::to_value(&snapshot).expect("序列化");
        assert_eq!(value["status"], "downloading");
        assert_eq!(value["currentVersion"], "1.1.0");
        assert_eq!(value["version"], "1.2.0");
        assert!(value["notes"].is_null());
        assert_eq!(value["size"].as_u64(), Some(1024));
        assert_eq!(value["percent"].as_f64(), Some(42.0));
        assert!(value["error"].is_null());
        for (status, expected) in [
            (AppUpdateStatus::Idle, "idle"),
            (AppUpdateStatus::Checking, "checking"),
            (AppUpdateStatus::Downloading, "downloading"),
            (AppUpdateStatus::Ready, "ready"),
            (AppUpdateStatus::Installing, "installing"),
            (AppUpdateStatus::Error, "error"),
        ] {
            assert_eq!(serde_json::to_value(status).unwrap(), expected);
        }
    }

    #[test]
    fn percent_is_clamped_and_handles_unknown_total() {
        assert_eq!(percent_of(0, 100), 0.0);
        assert_eq!(percent_of(50, 100), 50.0);
        assert_eq!(percent_of(120, 100), 100.0);
        assert_eq!(percent_of(10, 0), 0.0, "总大小未知不能除零");
    }

    #[test]
    fn startup_decision_follows_the_design_table() {
        assert!(matches!(
            startup_action("1.2.0", &marker("1.2.0", 1), true),
            StartupAction::Cleanup {
                record_failed: false,
                ..
            }
        ));
        assert!(matches!(
            startup_action("1.1.0", &marker("1.2.0", 1), true),
            StartupAction::Cleanup {
                record_failed: true,
                ..
            }
        ));
        assert!(matches!(
            startup_action("1.1.0", &marker("1.2.0", 0), false),
            StartupAction::Cleanup {
                record_failed: false,
                ..
            }
        ));
        assert!(matches!(
            startup_action("1.1.0", &marker("1.2.0", 0), true),
            StartupAction::RetryInstall
        ));
    }

    #[test]
    fn signature_verification_matches_the_plugin_convention() {
        use base64::Engine;
        let pubkey_text = "untrusted comment: minisign public key E7620F1842B4E81F\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        let signature_text = "untrusted comment: signature from minisign secret key\nRWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=\ntrusted comment: timestamp:1555779966\tfile:test\nQtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==";
        let pubkey = base64::engine::general_purpose::STANDARD.encode(pubkey_text);
        let signature = base64::engine::general_purpose::STANDARD.encode(signature_text);

        assert!(verify_signature(b"test", &signature, &pubkey));
        assert!(!verify_signature(b"Test", &signature, &pubkey));
        assert!(!verify_signature(b"test", "", &pubkey), "缺签名不能通过");
        assert!(
            !verify_signature(b"test", &signature, "PLACEHOLDER_PUBKEY_PM_WILL_PROVIDE"),
            "占位公钥不是合法 base64/公钥"
        );
    }
}
