//! 常驻与生命周期：托盘、窗口隐藏、退出确认与有序退出。
//!
//! 托盘三态用不同形状区分（圆环 / 实心圆 / 三角），不能只靠颜色。
//! 退出流程严格按序：撤系统代理并校验 → 停运行时 → 删明文配置 → 退出。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::atomic::AtomicI32;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures::FutureExt;
use serde_json::json;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_dialog::{
    DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};
use tokio::sync::oneshot;

use crate::claurst_session::events::{EV_QUIT_DISMISSED, EV_QUIT_REQUESTED};
use crate::proxy::ProxyController;
use crate::runtime::health::DataPlaneProbe;
use crate::runtime::{
    HealthSnapshot, RuntimeEvent, RuntimeHealthChangedPayload, RuntimeManager, RuntimeState,
    CONTRACT_VERSION, DEFAULT_DATA_PLANE_PROBE, EVENT_CONTRACT_VERSION,
};
use crate::tun::session::{TunSession, TunState};

const TRAY_ID: &str = "veyl-tray";
const MAIN_WINDOW: &str = "main";

static QUITTING: AtomicBool = AtomicBool::new(false);
static EXIT_PROMPT_OPEN: AtomicBool = AtomicBool::new(false);

/// 前端至少调过一次命令，说明页面与事件监听已经跑起来。
static FRONTEND_ALIVE: AtomicBool = AtomicBool::new(false);

/// 应用内退出确认的等待上限。
const QUIT_DECISION_TIMEOUT: Duration = Duration::from_secs(30);

/// 用户在退出确认里的选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitDecision {
    Background,
    Quit,
}

impl QuitDecision {
    pub fn parse(action: &str) -> Option<Self> {
        match action {
            "background" => Some(Self::Background),
            "quit" => Some(Self::Quit),
            _ => None,
        }
    }
}

/// 一次应用内确认的等待结果。
#[derive(Debug, PartialEq, Eq)]
pub enum PromptResult {
    Decision(QuitDecision),
    TimedOut,
    Closed,
}

/// 一次只允许有一个退出确认在等；第二次决策、重复打开都按忽略处理。
#[derive(Default)]
pub struct QuitPrompt {
    sender: std::sync::Mutex<Option<oneshot::Sender<QuitDecision>>>,
}

impl QuitPrompt {
    pub fn open(&self) -> Option<oneshot::Receiver<QuitDecision>> {
        let (sender, receiver) = oneshot::channel();
        let mut slot = self
            .sender
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_some() {
            return None;
        }
        *slot = Some(sender);
        Some(receiver)
    }

    /// 只有第一次决策生效；没有等待、已超时或已被回退路径取走时返回 false。
    pub fn decide(&self, decision: QuitDecision) -> bool {
        let sender = self
            .sender
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        match sender {
            Some(sender) => sender.send(decision).is_ok(),
            None => false,
        }
    }

    /// 放弃这次等待（回落到原生弹窗时用），迟到的决策一并作废。
    pub fn close(&self) {
        self.sender
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
    }

    pub fn is_open(&self) -> bool {
        self.sender
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }
}

static QUIT_PROMPT: OnceLock<QuitPrompt> = OnceLock::new();

fn quit_prompt() -> &'static QuitPrompt {
    QUIT_PROMPT.get_or_init(QuitPrompt::default)
}

/// 前端命令分发处调用：页面已经能收发事件。
pub fn note_frontend_alive() {
    FRONTEND_ALIVE.store(true, Ordering::Relaxed);
}

fn frontend_ready() -> bool {
    FRONTEND_ALIVE.load(Ordering::Relaxed)
}

/// 应用内确认需要页面已经能收发事件，且主窗口还在。
fn can_use_in_app_prompt(frontend_alive: bool, has_main_window: bool) -> bool {
    frontend_alive && has_main_window
}

/// 处理 `quit_decision`：返回是否被接受；第二次调用与非法取值都不改状态。
pub fn resolve_quit_decision(action: &str) -> Option<bool> {
    let decision = QuitDecision::parse(action)?;
    Some(quit_prompt().decide(decision))
}

/// 退出请求的来源，决定是否需要先问一次（`docs/design/config-connection/design.md`「恢复、重置与退出」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitRoute {
    /// 应用菜单「退出 Veyl」/ Cmd+Q：用户主动要离开窗口，任何时候都问一次。
    Menu,
    /// 系统注销 / 关机触发的 `ExitRequested`：系统已在收尾，问只会卡住关机。
    System,
    /// 托盘菜单「退出」：意图明确，直接退出。
    Tray,
}

impl QuitRoute {
    /// 只有菜单 / Cmd+Q 需要确认。**与连接状态无关**：系统注销与托盘都视为
    /// 用户已经明确说了「退出」。
    fn asks_before_quitting(self) -> bool {
        matches!(self, QuitRoute::Menu)
    }
}

async fn wait_decision(
    receiver: oneshot::Receiver<QuitDecision>,
    timeout: Duration,
) -> PromptResult {
    match tokio::time::timeout(timeout, receiver).await {
        Err(_) => PromptResult::TimedOut,
        Ok(Ok(decision)) => PromptResult::Decision(decision),
        // 发送端被回退路径取走：那次回退会接管后续动作。
        Ok(Err(_)) => PromptResult::Closed,
    }
}

/// 等待结果里哪些路径需要通知前端收起弹窗：只有超时。
/// 回落原生与 panic 在各自调用点直接发；正常决策与回落已发的 `Closed` 不重复发。
fn should_emit_quit_dismissed(result: &PromptResult) -> bool {
    matches!(result, PromptResult::TimedOut)
}

/// 本次应用内确认没有经过用户决策就结束了（超时、回落原生、panic）。
fn emit_quit_dismissed<R: Runtime>(app: &AppHandle<R>) {
    let payload = json!({
        "contract_version": EVENT_CONTRACT_VERSION,
        "emitted_at": crate::claurst_session::events::now(),
    });
    if let Err(error) = app.emit(EV_QUIT_DISMISSED, payload) {
        log::warn!("quit-dismissed 发送失败：{error}");
    }
}

/// 信号处理器的 self-pipe 写端；`-1` = 未安装。
#[cfg(unix)]
static SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

/// 信号处理器里唯一允许做的事：往 self-pipe 写一个字节（async-signal-safe）。
#[cfg(unix)]
extern "C" fn forward_signal(_signal: libc::c_int) {
    let fd = SIGNAL_WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = 1u8;
        unsafe {
            libc::write(fd, &byte as *const u8 as *const libc::c_void, 1);
        }
    }
}

/// 安装 SIGTERM / SIGINT / SIGHUP 的进程内兜底。
///
/// 处理器只写 self-pipe；独立的清理线程按启动恢复同一套判定还原一次，
/// 硬超时 2 秒后 `_exit(0)`。**不在 panic hook 里做还原**（见设计稿 §5）。
pub fn install_signal_cleanup(proxy: Arc<ProxyController>) {
    #[cfg(unix)]
    {
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            log::error!(
                "信号清理：创建 self-pipe 失败：{}",
                std::io::Error::last_os_error()
            );
            return;
        }
        let (read_fd, write_fd) = (fds[0], fds[1]);
        unsafe {
            let flags = libc::fcntl(write_fd, libc::F_GETFL);
            if flags >= 0 {
                libc::fcntl(write_fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
        SIGNAL_WRITE_FD.store(write_fd, Ordering::SeqCst);

        let handler = forward_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        unsafe {
            libc::signal(libc::SIGTERM, handler);
            libc::signal(libc::SIGINT, handler);
            libc::signal(libc::SIGHUP, handler);
        }

        std::thread::spawn(move || {
            let mut byte = 0u8;
            loop {
                let read = unsafe {
                    libc::read(read_fd, &mut byte as *mut u8 as *mut libc::c_void, 1)
                };
                if read < 0 {
                    let error = std::io::Error::last_os_error();
                    if error.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    log::error!("信号清理：读 self-pipe 失败：{error}");
                    return;
                }
                if read != 1 {
                    return;
                }
                break;
            }

            // 信号到了就当作正在退出：2 秒硬超时窗口里不能再让启动恢复
            // 弹授权框，那边的等待循环看到标记就会放弃。
            proxy.note_shutdown();

            // 硬超时：清理线程卡在 networksetup 或数据库锁上时也必须退出。
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_secs(2));
                log::error!("信号清理超时（2 秒），强制退出");
                unsafe { libc::_exit(0) };
            });

            match proxy.recover_on_signal(crate::proxy::Prompt::Never) {
                Ok(Some(report)) => log::warn!("信号清理已完成：{:?}", report.status),
                Ok(None) => log::info!("信号清理：没有需要恢复的代理"),
                Err(error) => log::error!("信号清理失败（交给下次启动）：{error}"),
            }
            unsafe { libc::_exit(0) };
        });
    }
    #[cfg(not(unix))]
    {
        let _ = proxy;
    }
}

#[derive(Clone)]
pub struct Parts {
    pub proxy: Arc<ProxyController>,
    pub manager: Arc<RuntimeManager>,
    pub config_dir: PathBuf,
    /// TUN 的 sing-box 是特权助手的子进程，`manager.stop()` 碰不到它。
    pub tun: Arc<crate::tun::session::TunSession>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayState {
    Idle,
    Connected,
    Error,
}

/// 应用是否正在退出。连接入口据此拒绝新请求（§4.6 第 1 步）。
pub fn is_quitting() -> bool {
    QUITTING.load(Ordering::SeqCst)
}

/// `true` = 拦下并进入确认流程；`false` = 放行。
///
/// **不要用 `code` 判断来源**：实测 macOS Cmd+Q 也可能带 `Some(0)`。
/// 只认我们自己的 `QUITTING`：`app.exit(0)` 之前已置位，二次触发正好放行。
pub fn should_intercept_exit(quitting: bool, _code: Option<i32>) -> bool {
    !quitting
}

pub fn show_main_window<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "macos")]
    {
        // 隐藏时切到 Accessory 的，这里切回 Regular，Dock 图标与焦点才回来。
        if let Err(error) = app.set_activation_policy(tauri::ActivationPolicy::Regular) {
            log::warn!("恢复 Dock 图标失败：{error}");
        }
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn hide_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.hide();
    }
    #[cfg(target_os = "macos")]
    {
        // 允许降级：若 Accessory 策略导致窗口无法恢复，删掉这一段即保留 Dock 图标。
        if let Err(error) = app.set_activation_policy(tauri::ActivationPolicy::Accessory) {
            log::warn!("切换为菜单栏模式失败：{error}");
        }
    }
}

/// 建托盘。失败只记日志，绝不阻止应用启动（§4.9）。
pub fn setup_tray<R: Runtime>(app: &AppHandle<R>, parts: Parts) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "tray-show", "显示 Veyl", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "tray-quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;

    let quit_parts = parts.clone();
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(tray_icon(TrayState::Idle))
        .icon_as_template(cfg!(target_os = "macos"))
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "tray-show" => show_main_window(app),
            "tray-quit" => request_quit(app, quit_parts.clone(), QuitRoute::Tray),
            _ => {}
        })
        .build(app)?;

    spawn_tray_state_loop(app.clone(), parts.manager, parts.tun);
    Ok(())
}

/// 托盘状态的兜底轮询间隔。
///
/// 2.20.0 起 TUN 的状态变化也并进 manager 的同一条广播（`RuntimeManager::publish_state`），
/// 托盘与主界面订阅的是同一条流，不会再一个说断开、一个说连着。**事件是主线**：
/// 收到 `runtime-state-changed` 就立刻重算。这一拍只兜底——事件丢失、或 App 重启
/// 接手已有 TUN 时，一两秒内也能算对。
const TRAY_RECHECK_INTERVAL: Duration = Duration::from_secs(2);

/// 单次外部调用的等待上限：读运行时状态、等 TUN 探测结果、把图标画到主线程。
///
/// 超时只保持上一个图标并记日志。任何一次调用都不允许把整条循环拖住：托盘安静地
/// 停在一个旧状态上、日志里又什么都没有，是这件事最难查的地方。
const TRAY_STATUS_TIMEOUT: Duration = Duration::from_secs(1);

fn spawn_tray_state_loop<R: Runtime>(
    app: AppHandle<R>,
    manager: Arc<RuntimeManager>,
    tun: Arc<TunSession>,
) {
    tauri::async_runtime::spawn(async move {
        // 循环里任何一次 panic 都会让任务静默消失、托盘从此不动且不留痕迹。
        // 兜住它并留下一条 error：宁可少更新一次，也不能查不出原因。
        let flow = std::panic::AssertUnwindSafe(tray_state_loop(app, manager, tun));
        if flow.catch_unwind().await.is_err() {
            log::error!("托盘状态循环因 panic 退出，图标将停住不再更新");
        }
    });
}

async fn tray_state_loop<R: Runtime>(
    app: AppHandle<R>,
    manager: Arc<RuntimeManager>,
    tun: Arc<TunSession>,
) {
    let mut events = manager.subscribe();
    // 「循环到底有没有跑」的唯一判据，用 info：不设 RUST_LOG 时也看得见。
    log::info!("托盘状态循环启动 id={TRAY_ID}");

    let (probe_tx, mut probe_rx) = tokio::sync::mpsc::channel::<bool>(1);
    let mut current: Option<TrayState> = None;
    // 两个来源各自「最近一次已知值」；读不到时保持旧值，不拿默认值去猜。
    let mut manager_state = match tokio::time::timeout(TRAY_STATUS_TIMEOUT, manager.status()).await
    {
        Ok(status) => Some(status.state),
        Err(_) => {
            log::warn!("托盘：启动读运行时状态超过 {TRAY_STATUS_TIMEOUT:?}，先按未连接画");
            None
        }
    };
    // 启动先算一次：App 重启接手已有 TUN 时，第一帧就该是对的，不能先闪一下盾牌。
    // 探测本身仍在阻塞线程池里跑，这里只等 1 秒；等的期间不阻塞任何异步工作线程。
    kick_tun_probe(&tun, &probe_tx);
    let mut probing = true;
    let mut probe_started: Option<tokio::time::Instant>;
    let mut tun_running_known =
        match tokio::time::timeout(TRAY_STATUS_TIMEOUT, probe_rx.recv()).await {
            Ok(Some(running)) => {
                probing = false;
                probe_started = None;
                Some(running)
            }
            _ => {
                log::warn!("托盘：启动 TUN 探测超过 {TRAY_STATUS_TIMEOUT:?} 未返回，先按未连接画");
                probe_started = None;
                None
            }
        };
    // 广播关了不等于该停止画图标：兜底轮询还得继续，否则图标永远停在最后一个状态上。
    let mut events_alive = true;
    let mut probe_wanted = false;
    // 启动那一轮刚算过，兜底从下一个间隔开始，不立刻再读一遍。
    let mut next_fallback = tokio::time::Instant::now() + TRAY_RECHECK_INTERVAL;

    apply_tray_state(&app, &mut current, manager_state, tun_running_known).await;

    loop {
        tokio::select! {
            event = events.recv(), if events_alive => {
                match event {
                    Ok(RuntimeEvent::StateChanged(payload)) => {
                        log::debug!(
                            "托盘：收到状态事件 {} {:?} → {:?}",
                            payload.event,
                            payload.from,
                            payload.to
                        );
                        manager_state = Some(payload.to);
                        probe_wanted = true;
                    }
                    Ok(RuntimeEvent::HealthChanged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        log::warn!("托盘：漏掉 {skipped} 条事件，改为直接读状态");
                        probe_wanted = true;
                        next_fallback = tokio::time::Instant::now();
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        log::warn!("托盘：运行时事件流已关闭，只剩兜底轮询");
                        events_alive = false;
                        next_fallback = tokio::time::Instant::now();
                    }
                }
            }
            Some(running) = probe_rx.recv(), if probing => {
                probing = false;
                probe_started = None;
                // 只有值变了才留痕：这条每拍都打会把 debug 日志淹掉。
                if tun_running_known != Some(running) {
                    log::debug!("托盘：TUN running {tun_running_known:?} → {running}");
                }
                tun_running_known = Some(running);
            }
            _ = tokio::time::sleep_until(
                probe_started
                    .map(|at| at + TRAY_STATUS_TIMEOUT)
                    .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(3600))
            ), if probe_started.is_some() => {
                // 只提醒一次。阻塞调用取消不了，结果回来时照常由上面的分支收下。
                log::warn!(
                    "托盘：TUN 状态探测超过 {TRAY_STATUS_TIMEOUT:?} 仍未返回，先保持上一个图标"
                );
                probe_started = None;
            }
            _ = tokio::time::sleep_until(next_fallback) => {
                next_fallback = tokio::time::Instant::now() + TRAY_RECHECK_INTERVAL;
                match tokio::time::timeout(TRAY_STATUS_TIMEOUT, manager.status()).await {
                    Ok(status) => manager_state = Some(status.state),
                    Err(_) => log::warn!(
                        "托盘：读运行时状态超过 {TRAY_STATUS_TIMEOUT:?}，保持上一个图标"
                    ),
                }
                // 兜底这一拍也要探 TUN：helper 被外部杀掉、sing-box 自己崩溃都不经过
                // services 层，没有状态事件，这一拍是「隧道自己死掉」唯一能被发现的路径。
                probe_wanted = true;
            }
        }

        apply_tray_state(&app, &mut current, manager_state, tun_running_known).await;

        // 事件本身不告诉我们 TUN 在不在跑（那是另一条进程路径），状态可能变了
        // 就补一次权威探测；在飞时不重复起。
        if probe_wanted && !probing {
            probe_wanted = false;
            probing = true;
            probe_started = Some(tokio::time::Instant::now());
            kick_tun_probe(&tun, &probe_tx);
        }
    }
}

/// 起一次 TUN 探测，结果走 channel 回来。
///
/// `TunSession::status()` 是同步调用，缓存过期时会做一次最长 10 秒的特权助手探测：
/// 必须放阻塞线程池，绝不在异步工作线程上直接跑。同一时刻只允许一个在飞，
/// 否则每次超时都再起一个，迟早堆满阻塞线程池。
fn kick_tun_probe(tun: &Arc<TunSession>, tx: &tokio::sync::mpsc::Sender<bool>) {
    let probe_tun = Arc::clone(tun);
    let tx = tx.clone();
    tokio::task::spawn_blocking(move || {
        let _ = tx.blocking_send(tun_running(&probe_tun));
    });
}

/// 合成并画托盘。两个来源都是「最近一次已知值」：状态没变时什么都不做。
///
/// manager 侧一次都没读到过（`None`）不直接放弃：TUN 的 sing-box 本来就不归 manager 管，
/// TUN 明确在跑时托盘必须能独立点亮，否则 manager 一旦卡住，托盘就再也点不亮。
async fn apply_tray_state<R: Runtime>(
    app: &AppHandle<R>,
    current: &mut Option<TrayState>,
    manager_state: Option<RuntimeState>,
    tun_running_known: Option<bool>,
) {
    let next = match (manager_state, tun_running_known) {
        (Some(manager_state), _) => {
            combined_tray_state(manager_state, tun_running_known.unwrap_or(false))
        }
        (None, Some(true)) => TrayState::Connected,
        // manager 与 TUN 都不知道：不猜，保持现状。
        (None, _) => return,
    };
    if *current == Some(next) {
        return;
    }
    // 进入 Connected 那一跳用 info：真机验收时要能直接 grep 到，不必为看托盘开 debug。
    if next == TrayState::Connected {
        log::info!(
            "托盘状态变化 {:?} → {next:?}（来源 manager={manager_state:?} tun_running={tun_running_known:?}）",
            *current
        );
    } else {
        log::debug!(
            "托盘状态变化 {:?} → {next:?}（来源 manager={manager_state:?} tun_running={tun_running_known:?}）",
            *current
        );
    }
    *current = Some(next);
    update_tray_icon(app.clone(), next).await;
}

fn tun_running(tun: &TunSession) -> bool {
    matches!(tun.status(), TunState::Running { .. })
}

/// TUN 数据面探测间隔（契约 `runtime.md` §2.3.1：10s 一次、5s 超时）。
const TUN_DATA_PLANE_INTERVAL: Duration = Duration::from_secs(10);

/// `runtime.md` §7：同一秒内的健康变化只发一次。归因补发同样受这条约束。
const HEALTH_EVENT_DEBOUNCE: Duration = Duration::from_secs(1);

/// 驱动 TUN 的数据面探测。
///
/// 代理模式由 `RuntimeManager::supervise` 自己的 10s 循环探；TUN 的 sing-box
/// 是 helper 的子进程、不归 manager 管，那条循环覆盖不到它。没有这条循环，
/// `health.data_plane` 在 TUN 下只能写死 `true`——正是「连上了但打不开网页，
/// 界面仍显示已连接」的来源。
///
/// 判据：**经 TUN 出网的普通请求**（不设代理，由系统路由接管），不是某个
/// 具体站点是否可达；也不看用户有没有流量——没流量不等于不通。
pub fn spawn_tun_data_plane_loop(tun: Arc<TunSession>) {
    let probe = match DataPlaneProbe::direct(DEFAULT_DATA_PLANE_PROBE) {
        Ok(probe) => probe,
        Err(error) => {
            log::error!("TUN 数据面探测无法启动：{error}");
            return;
        }
    };

    tauri::async_runtime::spawn(async move {
        let mut identity: Option<String> = None;
        let mut schedule = ProbeSchedule::new(Instant::now());
        let mut last_emit: Option<Instant> = None;
        loop {
            // 与托盘轮询同频；`tun.status()` 自带 5s 缓存，这一跳很便宜。
            tokio::time::sleep(TRAY_RECHECK_INTERVAL).await;

            let current = tun.running_identity();
            if current != identity {
                // 新连接（含 App 崩溃后接手）：去抖从零开始，第一轮探测放 10s 后，
                // 头 10 秒按契约保持乐观。
                identity = current;
                tun.begin_data_plane();
                schedule.reset(Instant::now());
                last_emit = None;
                if identity.is_none() {
                    continue;
                }
            }

            if identity.is_none() || !schedule.due(Instant::now()) {
                continue;
            }

            let ok = probe.ok().await;
            // 去抖在 session 里：单次失败不改值，连续两次才置 false。
            tun.record_data_plane(ok);
            // 先按原节拍发健康事件，节点归因不拖慢界面。
            emit_tun_health(&tun);
            last_emit = Some(Instant::now());
            // 数据面已判定失败时，在同一个 10 秒节拍里额外测一次当前节点。
            // 结论只存会话状态（三态），本批不推导、不切节点、不上界面。
            if tun.should_probe_node() {
                let outcome = probe_current_node(&tun).await;
                // 探测最长 6 秒，期间可能热切节点；`record_node_reachability_for`
                // 按 node id 丢弃迟到结论，快照保持热切时清好的 null，
                // 最迟下一拍（≤10s）由新节点探测覆盖。
                let changed = record_probe_outcome(&tun, outcome);
                if should_reemit_health(changed, last_emit, Instant::now()) {
                    emit_tun_health(&tun);
                    last_emit = Some(Instant::now());
                }
            }
        }
    });
}

/// 归因补发的门槛：结论有变化，且距上一拍事件 ≥ 1s（`runtime.md` §7 去抖）。
/// 不足 1s 就不发——下一拍的基线事件会带上新值，最迟 10s 到。
fn should_reemit_health(changed: bool, last_emit: Option<Instant>, now: Instant) -> bool {
    if !changed {
        return false;
    }
    match last_emit {
        Some(at) => now.saturating_duration_since(at) >= HEALTH_EVENT_DEBOUNCE,
        None => true,
    }
}

/// 把一次节点探测结果写进会话状态；探测不可执行时显式写 `None`，
/// 不能留着上一轮的结论。返回结论是否变化。
fn record_probe_outcome(tun: &TunSession, outcome: Option<(String, Option<bool>)>) -> bool {
    match outcome {
        Some((node_id, reachable)) => tun.record_node_reachability_for(&node_id, reachable),
        None => tun.record_node_reachability(None),
    }
}

/// 数据面探测节拍：10 秒一次，连接身份变化时重置。抽成纯结构是为了单测
/// 「不越过 10 秒节拍」，不必启动 tauri 运行时。
struct ProbeSchedule {
    next: Instant,
}

impl ProbeSchedule {
    fn new(now: Instant) -> Self {
        Self {
            next: now + TUN_DATA_PLANE_INTERVAL,
        }
    }

    fn reset(&mut self, now: Instant) {
        self.next = now + TUN_DATA_PLANE_INTERVAL;
    }

    /// 到点返回 true，并把下一次排到 `now + 10s`；不到点返回 false。
    fn due(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        self.next = now + TUN_DATA_PLANE_INTERVAL;
        true
    }
}

/// 数据面失败时测一次**当前节点**。口径与批量测速一致：
/// Clash `/proxies/node-<id>/delay`，禁止裸 TCP（仓库唯一认可口径）。
///
/// 返回三态：`Some(true)` 可达、`Some(false)` 不可达、`None` 未知——
/// 没有节点 id / 没有 Clash 凭据 / 节点不在本次运行配置里（`ProxyNotFound`）
/// 都算未知，不把「没测到」冒充「节点挂了」。
async fn probe_current_node(tun: &TunSession) -> Option<(String, Option<bool>)> {
    let node_id = tun.current_node_id()?;
    let clash = tun.clash_api()?;
    let tag = format!("node-{node_id}");
    let result = crate::tools::services::clash_delay(&clash.addr, &clash.secret, &tag).await;
    Some((node_id, classify_node_probe(result)))
}

/// Clash delay 的三态映射：成功=可达；节点侧探测失败（HTTP 错误、节点超时）
/// =不可达；Clash API 本身不可用或节点不在运行配置里=未知——后者都不能
/// 冒充「节点挂了」。
fn classify_node_probe(result: Result<u64, crate::runtime::health::DelayError>) -> Option<bool> {
    match result {
        Ok(_) => Some(true),
        Err(crate::runtime::health::DelayError::ProxyNotFound)
        | Err(crate::runtime::health::DelayError::ApiUnavailable(_)) => None,
        Err(_) => Some(false),
    }
}

/// 每次探测后发一条 `runtime-health-changed`，与代理模式同频同形状。
///
/// TUN 下 `clash_api` / `exit_ip` / `node_latency` 都不适用，如实给 `false` / `null`，
/// 让消费方按契约 §2.3.1 的「各模式适用表」读。
fn emit_tun_health(tun: &TunSession) {
    if !tun_running(tun) {
        return;
    }
    let (data_plane, checked_at) = tun.data_plane_health();
    let payload = RuntimeHealthChangedPayload {
        contract_version: EVENT_CONTRACT_VERSION,
        health: HealthSnapshot {
            contract_version: CONTRACT_VERSION,
            process: true,
            clash_api: false,
            data_plane,
            node_reachable: tun.node_reachability(),
            exit_ip: None,
            // 这个计数按控制面口径统计；TUN 不查控制面，恒为 0。
            consecutive_failures: 0,
            checked_at,
        },
        traffic: None,
        connections: None,
        latency_ms: None,
        node_latency_ms: None,
        emitted_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    };
    if let Ok(value) = serde_json::to_value(payload) {
        crate::agent::app_handle::emit(
            crate::claurst_session::events::EV_RUNTIME_HEALTH_CHANGED,
            value,
        );
    }
}

/// manager 与 TUN 两条路径合成托盘状态。
///
/// **TUN Running 优先报已连接**：它的 sing-box 不经过 manager，manager 那边永远
/// 停在 Idle，只看 manager 就会「连上了但图标未连接」。TUN 只有 Stopped / Running
/// 两种，没有独立的失败态，所以不会抢走 manager 的 Error 语义。
fn combined_tray_state(manager: RuntimeState, tun_running: bool) -> TrayState {
    if tun_running {
        return TrayState::Connected;
    }
    state_to_tray(manager)
}

fn state_to_tray(state: RuntimeState) -> TrayState {
    match state {
        RuntimeState::Running | RuntimeState::Degraded => TrayState::Connected,
        RuntimeState::Failed => TrayState::Error,
        _ => TrayState::Idle,
    }
}

/// macOS 用 32×32 template（黑 + alpha），剪影分别是盾 / 勾 / 三角。
#[cfg(target_os = "macos")]
fn tray_icon(state: TrayState) -> Image<'static> {
    let bytes: &'static [u8] = match state {
        TrayState::Idle => include_bytes!("../icons/tray-idle-mac.png").as_slice(),
        TrayState::Connected => include_bytes!("../icons/tray-connected-mac.png").as_slice(),
        TrayState::Error => include_bytes!("../icons/tray-error-mac.png").as_slice(),
    };
    Image::from_bytes(bytes).expect("内置托盘图标必须是合法 PNG")
}

/// Windows（及 Linux 兜底）用彩色图；32px 供高 DPI 缩放，16/20/24 也在仓库里。
#[cfg(not(target_os = "macos"))]
fn tray_icon(state: TrayState) -> Image<'static> {
    let bytes: &'static [u8] = match state {
        TrayState::Idle => include_bytes!("../icons/tray-idle-win-32.png").as_slice(),
        TrayState::Connected => include_bytes!("../icons/tray-connected-win-32.png").as_slice(),
        TrayState::Error => include_bytes!("../icons/tray-error-win-32.png").as_slice(),
    };
    Image::from_bytes(bytes).expect("内置托盘图标必须是合法 PNG")
}

/// 画图标。
///
/// Tauri 的 `set_icon_with_as_template` 内部把闭包丢给主线程并**一直等到它执行完**，
/// 主线程一忙（弹窗、长任务），调用线程就停在那里。所以放到阻塞线程池并加超时：
/// 拖住的是那一个线程，不是整条状态循环。
async fn update_tray_icon<R: Runtime>(app: AppHandle<R>, state: TrayState) {
    let painting = tokio::task::spawn_blocking(move || set_tray_icon(&app, state));
    match tokio::time::timeout(TRAY_STATUS_TIMEOUT, painting).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => log::warn!("托盘：更新图标的线程异常结束：{error}"),
        Err(_) => log::warn!(
            "托盘：更新图标超过 {TRAY_STATUS_TIMEOUT:?} 未完成（主线程可能被占用），状态={state:?}"
        ),
    }
}

fn set_tray_icon<R: Runtime>(app: &AppHandle<R>, state: TrayState) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        // 以前这里静默什么都不做：托盘不动时根本看不出是「拿不到句柄」。
        log::warn!("托盘句柄缺失 id={TRAY_ID}，{state:?} 没能画上去");
        return;
    };
    // 原子设置图标与 template：单独 set_icon 会丢掉 template，macOS 下会显示成黑块或闪烁。
    match tray.set_icon_with_as_template(Some(tray_icon(state)), cfg!(target_os = "macos")) {
        Ok(()) => log::debug!("托盘图标已更新 {state:?}"),
        Err(error) => log::warn!("更新托盘图标失败 {state:?}：{error}"),
    }
}

/// 应用菜单「退出 Veyl」/ Cmd+Q：用户主动退出，**无论是否已连接**都弹一次。
pub fn on_menu_quit<R: Runtime>(app: &AppHandle<R>, parts: Parts) {
    request_quit(app, parts, QuitRoute::Menu);
}

/// 系统注销 / 关机触发的 `RunEvent::ExitRequested`：有连接才问，没连接直接退出。
pub fn on_exit_requested<R: Runtime>(app: &AppHandle<R>, parts: Parts) {
    log::info!(
        "ExitRequested 收到，quitting={}",
        QUITTING.load(Ordering::SeqCst)
    );
    request_quit(app, parts, QuitRoute::System);
}

/// 只有菜单 / Cmd+Q 会先弹确认；系统注销与托盘「退出」直接走退出流程。
///
/// `Menu` 一律发 `quit-requested` 等前端弹窗，30 秒没有决策按后台运行处理；
/// 前端不在或事件发不出去时回落到原生确认框。确认不依赖连接状态，也就不在
/// 异步任务里读 manager 快照。对话框继续用异步 `show_with_result`，
/// **不要改回 `blocking_show`**——主线程一旦被阻塞，`run_on_main_thread` 永远回不来。
pub fn request_quit<R: Runtime>(app: &AppHandle<R>, parts: Parts, route: QuitRoute) {
    if QUITTING.load(Ordering::SeqCst) || EXIT_PROMPT_OPEN.swap(true, Ordering::SeqCst) {
        return;
    }
    log::info!("开始退出流程 route={route:?}");
    if !route.asks_before_quitting() {
        start_shutdown(app.clone(), parts, None);
        return;
    }

    let app = app.clone();
    let recovery_app = app.clone();
    tauri::async_runtime::spawn(async move {
        let flow = std::panic::AssertUnwindSafe(async move {
            show_main_window(&app);
            ask_exit_in_app(app, parts).await;
        });
        if flow.catch_unwind().await.is_err() {
            // 弹窗都失败时不能把进程留在「QUITTING 但没退出」的状态。
            log::error!("退出确认流程 panic，保持后台运行");
            QUITTING.store(false, Ordering::SeqCst);
            EXIT_PROMPT_OPEN.store(false, Ordering::SeqCst);
            quit_prompt().close();
            emit_quit_dismissed(&recovery_app);
            hide_main_window(&recovery_app);
        }
    });
}

/// 菜单退出的确认：优先应用内弹窗，前端不可用时回落原生弹窗。
async fn ask_exit_in_app<R: Runtime>(app: AppHandle<R>, parts: Parts) {
    let receiver = match quit_prompt().open() {
        Some(receiver) => receiver,
        // 已有一次确认在等：保留那一次，不重复发事件。
        None => return,
    };

    if !can_use_in_app_prompt(
        frontend_ready(),
        app.get_webview_window(MAIN_WINDOW).is_some(),
    ) {
        log::warn!("前端未就绪或没有主窗口，回落到原生退出确认");
        quit_prompt().close();
        emit_quit_dismissed(&app);
        fall_back_to_native(app, parts);
        return;
    }

    let payload = json!({
        "contract_version": EVENT_CONTRACT_VERSION,
        "emitted_at": crate::claurst_session::events::now(),
    });
    if let Err(error) = app.emit(EV_QUIT_REQUESTED, payload) {
        log::warn!("quit-requested 发送失败，回落到原生退出确认：{error}");
        quit_prompt().close();
        emit_quit_dismissed(&app);
        fall_back_to_native(app, parts);
        return;
    }

    let result = wait_decision(receiver, QUIT_DECISION_TIMEOUT).await;
    if should_emit_quit_dismissed(&result) {
        emit_quit_dismissed(&app);
    }
    match result {
        PromptResult::Decision(decision) => apply_quit_decision(app, parts, decision),
        PromptResult::TimedOut => {
            log::info!(
                "退出确认 {} 秒没有决策，按后台运行处理",
                QUIT_DECISION_TIMEOUT.as_secs()
            );
            // 清掉已无人接收的等待，否则下一次 Cmd+Q 会打不开新的确认。
            quit_prompt().close();
            apply_quit_decision(app, parts, QuitDecision::Background);
        }
        PromptResult::Closed => {}
    }
}

fn fall_back_to_native<R: Runtime>(app: AppHandle<R>, parts: Parts) {
    let dialog_app = app.clone();
    ask_exit(&dialog_app, move |choice| {
        let decision = match choice {
            ExitChoice::Background => QuitDecision::Background,
            ExitChoice::Quit => QuitDecision::Quit,
        };
        apply_quit_decision(app, parts, decision);
    });
}

fn apply_quit_decision<R: Runtime>(app: AppHandle<R>, parts: Parts, decision: QuitDecision) {
    match decision {
        QuitDecision::Background => {
            EXIT_PROMPT_OPEN.store(false, Ordering::SeqCst);
            hide_main_window(&app);
        }
        QuitDecision::Quit => start_shutdown(app, parts, None),
    }
}

enum ExitChoice {
    Background,
    Quit,
}

/// 异步弹确认框；回调里决定后台运行还是走退出流程。
fn ask_exit<R: Runtime>(
    app: &AppHandle<R>,
    on_choice: impl FnOnce(ExitChoice) + Send + 'static,
) {
    // 窗口隐藏时要先把应用带到前台，否则对话框可能没有焦点。
    show_main_window(app);
    let mut builder = app
        .dialog()
        .message(
            "想让连接保持，请选择「后台运行」；App 会留在后台，后台组件继续工作。\n选择「退出」会先断开连接并恢复网络，后台组件随后自动退出。",
        )
        .title("退出 Veyl")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "后台运行".into(),
            "退出".into(),
        ));
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        builder = builder.parent(&window);
    }
    builder.show_with_result(move |result| {
        let choice = match result {
            MessageDialogResult::Custom(label) if label == "退出" => ExitChoice::Quit,
            _ => ExitChoice::Background,
        };
        on_choice(choice);
    });
}

/// 退出流程的终点：正常退出，还是装完更新后重启。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExitIntent {
    Quit,
    Restart,
}

/// 升级重启被取消或调度失败时的回调，让自动升级退回 `ready`。
pub type CancelHook = Arc<dyn Fn() + Send + Sync>;

/// 进入退出流程（§4.6 第 1 步：从这里开始拒绝新连接）。
fn start_shutdown<R: Runtime>(
    app: AppHandle<R>,
    parts: Parts,
    applied: Option<crate::proxy::ProxyEndpoint>,
) {
    start_shutdown_with(app, parts, applied, ExitIntent::Quit, None);
}

/// 自动升级：按正常退出流程撤代理、停运行时，成功后在**主线程**重启进程。
///
/// **不要**从后台线程调 `AppHandle::restart()`：Tauri 2.x 在非主线程会先置内部
/// 的 `restart_on_exit` 再请求退出，而本应用的事件循环会拦下所有
/// `ExitRequested`（`should_intercept_exit` 只放行自己的 QUITTING），于是重启永远
/// 不会发生，调用线程永久挂起；`restart_on_exit` 又是私有字段，置位后还会让之后
/// 每次退出都变成重启。主线程调用走的是 `cleanup_before_exit` + `process::restart`，
/// 不经过 `ExitRequested`，这也是唯一可靠的路径。
pub fn restart_for_update<R: Runtime>(app: &AppHandle<R>, parts: Parts, on_cancelled: CancelHook) {
    if QUITTING.load(Ordering::SeqCst) {
        // 已经在走退出（或另一次重启）：交给那一轮，这里只把升级状态放开。
        log::warn!("自动升级：退出流程已在运行，不重复进入");
        on_cancelled();
        return;
    }
    // 退出确认还开着就关掉：用户已经点了「重启并更新」。
    quit_prompt().close();
    EXIT_PROMPT_OPEN.store(false, Ordering::SeqCst);
    // 前端靠这条事件收起确认框，否则它会一直留到重启。
    emit_quit_dismissed(app);
    start_shutdown_with(
        app.clone(),
        parts,
        None,
        ExitIntent::Restart,
        Some(on_cancelled),
    );
}

fn start_shutdown_with<R: Runtime>(
    app: AppHandle<R>,
    parts: Parts,
    applied: Option<crate::proxy::ProxyEndpoint>,
    intent: ExitIntent,
    on_cancelled: Option<CancelHook>,
) {
    QUITTING.store(true, Ordering::SeqCst);
    log::info!("进入退出流程（{intent:?}）：撤代理 → 停运行时 → 清明文配置");
    // 停运行时与 networksetup 都是同步调用，放到阻塞线程里跑，不占用事件循环。
    tauri::async_runtime::spawn_blocking(move || {
        let cancel_on_panic = on_cancelled.clone();
        let panic_app = app.clone();
        let panic_parts = parts.clone();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_shutdown(app, parts, applied, intent, on_cancelled);
        }));
        if result.is_err() {
            // 绝不带着已经撤了一半的代理直接退出；留后台，让用户可以重试或恢复网络。
            log::error!("退出流程 panic，已中止退出并恢复后台运行");
            QUITTING.store(false, Ordering::SeqCst);
            EXIT_PROMPT_OPEN.store(false, Ordering::SeqCst);
            if let Some(hook) = cancel_on_panic {
                hook();
            }
            recover_after_cancelled_exit(&panic_parts);
            hide_main_window(&panic_app);
        }
    });
}

fn run_shutdown<R: Runtime>(
    app: AppHandle<R>,
    parts: Parts,
    mut applied: Option<crate::proxy::ProxyEndpoint>,
    intent: ExitIntent,
    on_cancelled: Option<CancelHook>,
) {
    match perform_shutdown(&parts, &mut applied) {
        Ok(()) => finish_shutdown(&app, &parts, intent, on_cancelled),
        Err(reason) => {
            log::warn!("退出已中止：{reason}");
            let dialog_app = app.clone();
            let retry_hook = on_cancelled.clone();
            ask_proxy_failure(&app, &reason, move |choice| match choice {
                ForceChoice::Retry => {
                    start_shutdown_with(dialog_app, parts, applied, intent, retry_hook)
                }
                ForceChoice::Force => {
                    force_cleanup(&parts);
                    finish_shutdown(&dialog_app, &parts, intent, on_cancelled);
                }
                ForceChoice::Cancel => {
                    // 用户选择留下继续用，退出流程作废。
                    QUITTING.store(false, Ordering::SeqCst);
                    EXIT_PROMPT_OPEN.store(false, Ordering::SeqCst);
                    if let Some(hook) = on_cancelled {
                        hook();
                    }
                    // 对账也挪进兜底函数统一做：撤代理可能已经成功但校验失败，
                    // 不能沿用退出前的开关状态。
                    recover_after_cancelled_exit(&parts);
                    hide_main_window(&dialog_app);
                }
            });
        }
    }
}

/// 清理成功后的终点。退出走 `app.exit(0)`；升级重启必须回到主线程，
/// 原因见 `restart_for_update`。
fn finish_shutdown<R: Runtime>(
    app: &AppHandle<R>,
    parts: &Parts,
    intent: ExitIntent,
    on_cancelled: Option<CancelHook>,
) {
    match intent {
        ExitIntent::Quit => app.exit(0),
        ExitIntent::Restart => {
            let restart_app = app.clone();
            if let Err(error) = app.run_on_main_thread(move || restart_app.restart()) {
                log::error!("自动升级：调度主线程重启失败：{error}");
                QUITTING.store(false, Ordering::SeqCst);
                EXIT_PROMPT_OPEN.store(false, Ordering::SeqCst);
                if let Some(hook) = on_cancelled {
                    hook();
                }
                recover_after_cancelled_exit(parts);
            }
        }
    }
}

enum ForceChoice {
    Retry,
    Force,
    Cancel,
}

fn ask_proxy_failure<R: Runtime>(
    app: &AppHandle<R>,
    reason: &str,
    on_choice: impl FnOnce(ForceChoice) + Send + 'static,
) {
    show_main_window(app);
    let mut builder = app
        .dialog()
        .message(format!(
            "网络尚未恢复，退出会导致断网。\n\n{reason}\n\n请重试；只有确认可以断网时才选择「强制退出」。"
        ))
        .title("网络尚未恢复")
        .kind(MessageDialogKind::Error)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "重试".into(),
            "强制退出".into(),
        ));
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        builder = builder.parent(&window);
    }
    builder.show_with_result(move |result| {
        let choice = match result {
            MessageDialogResult::Custom(label) if label == "强制退出" => ForceChoice::Force,
            MessageDialogResult::Custom(label) if label == "重试" => ForceChoice::Retry,
            _ => ForceChoice::Cancel,
        };
        on_choice(choice);
    });
}

/// 退出时对系统代理做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShutdownProxyAction {
    /// 启动恢复已 settle：用 `Ask` 撤销一次，并校验端点。
    Restore,
    /// 等满上限仍未 settle：跳过撤销，残留备份交给看门狗与下次启动。
    Skip,
}

/// 只有「等满上限仍未 settle」（大概率正卡在 osascript 里）才跳过撤销：
/// 此时再调 disable 要么并发失败、要么再弹一个授权框，失败还会把退出变成
/// 错误弹窗。其余情况（含启动恢复被退出标记劝退后已 settle）一次还原掉。
fn shutdown_proxy_action(still_pending: bool) -> ShutdownProxyAction {
    if still_pending {
        ShutdownProxyAction::Skip
    } else {
        ShutdownProxyAction::Restore
    }
}

/// 退出作废后的收尾（用户取消 / 重启调度失败 / 退出流程 panic）：
/// 清退出标记，必要时在后台补一次代理恢复，并按真实系统代理刷新 manager 开关。
///
/// 触发条件：启动恢复已 settle，且 `applied_endpoint()` 仍为 `Some`
/// （表里还有我们写的备份）。结果：spawn_blocking 里先确认运行时仍是 `Idle`、
/// 退出没有被重新发起，再按启动恢复同一套判定 `recover_on_startup(Prompt::Never)`
/// 还原一次，成败只记日志；随后无论成败都重新对账一次。
/// 没有备份、启动恢复仍在途、或运行时已非 Idle（用户可能刚手动连接）时
/// 不做恢复，所以不会和用户主动发起的连接抢系统代理。
///
/// 这里有意用 `Never`、不弹管理员授权框：走到这一步说明用户刚取消过退出，
/// 或者刚在撤销代理的授权框上点了取消——立刻再弹框是新的打扰，也让「取消」
/// 变得不安全。需要提权才能还原时按现有路径失败，备份保留，交给下次启动的
/// Never→Ask 重试。
fn recover_after_cancelled_exit(parts: &Parts) {
    parts.proxy.clear_shutdown();
    // 在途启动恢复自己会收尾，它持有的是同一个备份；这里再起一次恢复
    // 会和它并发写，谁先谁后都不安全。
    if !parts.proxy.startup_recovery_is_settled() {
        log::info!("退出已取消：启动恢复仍在进行，交给它自己收尾，不再并发恢复");
        return;
    }
    let has_backup = match parts.proxy.applied_endpoint() {
        Ok(None) => false,
        Ok(Some(_)) => true,
        Err(error) => {
            log::warn!("退出已取消：读取代理备份失败，跳过兜底恢复：{error}");
            return;
        }
    };
    let proxy = Arc::clone(&parts.proxy);
    let manager = Arc::clone(&parts.manager);
    tauri::async_runtime::spawn_blocking(move || {
        let state = tauri::async_runtime::block_on(manager.status()).state;
        if state != crate::runtime::RuntimeState::Idle {
            log::info!("退出已取消：运行时非空闲（{state:?}），跳过代理兜底恢复");
            return;
        }
        // 用户取消后立刻又点了退出：第二轮退出会用 Ask 撤代理，
        // 这里再恢复会与它并发抢同一个系统代理。
        if proxy.shutdown_requested() {
            log::info!("退出已取消：用户已重新发起退出，放弃代理兜底恢复");
            return;
        }
        if has_backup {
            match proxy.recover_on_startup(crate::proxy::Prompt::Never) {
                Ok(Some(report)) => log::warn!(
                    "退出已取消：兜底恢复代理 {:?}，端点 {}，当前 {:?}",
                    report.status,
                    report.endpoint,
                    report.current
                ),
                Ok(None) => log::info!("退出已取消：兜底恢复时代理备份已不在"),
                Err(error) => log::warn!("退出已取消：兜底恢复代理失败：{error}"),
            }
        }
        // 恢复成功会清掉备份、失败会保留：两种情况下都按真实系统代理
        // 刷新一次，否则界面上的「系统代理已开启」会失真。
        reconcile_manager_proxy_flag(&proxy, &manager);
    });
}

/// 按真实系统代理状态刷新 manager 的「系统代理已开启」。
fn reconcile_manager_proxy_flag(proxy: &ProxyController, manager: &RuntimeManager) {
    let proxy_on = proxy.current_endpoint().ok().flatten().is_some();
    tauri::async_runtime::block_on(manager.set_system_proxy_enabled(proxy_on));
}

/// §4.6：撤代理并校验 → 停运行时 → 删明文配置。
///
/// `applied` 跨重试保留：disable 成功后备份会被清掉，重试时仍要拿它做校验。
///
/// 退出总时长上限 ≈ stop_probe + 停 TUN 10s + 等启动恢复 settle 10s
/// + disable（`Ask` 时最长 120s 授权），不是整体 10 秒。
fn perform_shutdown(
    parts: &Parts,
    applied: &mut Option<crate::proxy::ProxyEndpoint>,
) -> Result<(), String> {
    // 退出意图先置位：启动恢复线程据此立即放弃等窗口、不再弹管理员授权框。
    parts.proxy.note_shutdown();
    // 探针运行时是测速临时进程，先停掉，不参与连接状态。
    tauri::async_runtime::block_on(parts.manager.stop_probe());
    // 先停 TUN：它的 sing-box 由 helper 持有，退出后 App 的租约也会断，
    // 但等 5 秒兜底太慢，用户点「退出」就应当立刻断开。
    // 失败只记日志、继续退出——契约 §7.8.3 不允许清理失败卡住退出。
    if let Err(error) = parts
        .tun
        .stop_with_deadline(std::time::Duration::from_secs(10))
    {
        log::warn!("退出时停止 TUN 失败（继续退出）：{}", error.message);
    } else {
        log::info!("TUN 已停止");
    }

    if applied.is_none() {
        *applied = parts
            .proxy
            .applied_endpoint()
            .map_err(|error| format!("读取代理备份失败：{error}"))?;
    }

    // 启动恢复可能正弹管理员授权框：先有界地等它结束（最多 10 秒），
    // 避免两个 osascript 并发写系统代理。超时只 warn，退出不能被卡死。
    let pending_at_entry = !parts.proxy.startup_recovery_is_settled();
    let still_pending = pending_at_entry
        && !tauri::async_runtime::block_on(
            parts
                .proxy
                .wait_startup_recovery_settled(std::time::Duration::from_secs(10)),
        );
    match shutdown_proxy_action(still_pending) {
        ShutdownProxyAction::Restore => {
            parts
                .proxy
                .disable(crate::proxy::Prompt::Ask)
                .map_err(|error| format!("撤销系统代理失败：{error}"))?;
            log::info!("系统代理已撤销");

            // 只校验我们写进去的那个端点：用户本来就可能自建本地代理，不能一律拦截。
            if let Some(endpoint) = applied.as_ref() {
                let still = parts
                    .proxy
                    .endpoint_in_use(endpoint)
                    .map_err(|error| format!("校验系统代理失败：{error}"))?;
                if !still.is_empty() {
                    return Err(format!(
                        "{endpoint} 仍被这些网络服务使用：{}",
                        still.join("、")
                    ));
                }
            }
        }
        ShutdownProxyAction::Skip => {
            // 此时调的 disable 会和卡住的那次抢授权或直接失败，失败又把退出卡成
            // 错误弹窗。备份还在，看门狗与下次启动的恢复会接住。
            log::warn!("启动代理恢复仍在进行，跳过退出时的代理撤销，交给看门狗与下次启动");
        }
    }

    if let Err(error) = tauri::async_runtime::block_on(parts.manager.stop()) {
        log::warn!("退出时停止运行时失败（启动回收会兜底）：{error}");
    } else {
        log::info!("运行时已停止");
    }
    crate::config::remove_all_profile_configs(&parts.config_dir);
    log::info!("退出清理完成");
    Ok(())
}

/// 强制退出：跳过代理校验，但仍尽力停运行时、清明文配置。
fn force_cleanup(parts: &Parts) {
    // 强制退出不再等待任何恢复：先置退出标记，恢复线程立即收尾。
    parts.proxy.note_shutdown();
    tauri::async_runtime::block_on(parts.manager.stop_probe());
    if let Err(error) = parts
        .tun
        .stop_with_deadline(std::time::Duration::from_secs(10))
    {
        log::warn!("强制退出时停止 TUN 失败：{}", error.message);
    }
    if let Err(error) = parts.proxy.disable(crate::proxy::Prompt::Never) {
        log::warn!("强制退出时撤销系统代理失败：{error}");
    }
    if let Err(error) = tauri::async_runtime::block_on(parts.manager.stop()) {
        log::warn!("强制退出时停止运行时失败：{error}");
    }
    crate::config::remove_all_profile_configs(&parts.config_dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shutdown_restores_the_proxy_only_once_the_recovery_settled() {
        // 启动恢复已被退出标记劝退、仍在 10 秒内 settle：Ask 一次还原。
        assert_eq!(
            shutdown_proxy_action(false),
            ShutdownProxyAction::Restore,
            "已 settle 时必须撤代理并校验端点"
        );
        // 等满 10 秒仍未 settle（大概率在 osascript 里）：跳过，不能卡住退出。
        assert_eq!(shutdown_proxy_action(true), ShutdownProxyAction::Skip);
    }

    /// 数据面探测不得越过 10 秒节拍：9.999s 不触发，10s 整触发。
    #[test]
    fn the_data_plane_probe_schedule_never_fires_inside_ten_seconds() {
        let start = Instant::now();
        let mut schedule = ProbeSchedule::new(start);

        assert!(
            !schedule.due(start + Duration::from_millis(9_999)),
            "9.999s 还不能触发"
        );
        assert!(schedule.due(start + TUN_DATA_PLANE_INTERVAL), "10s 整触发");
        assert!(
            !schedule.due(start + Duration::from_secs(19)),
            "触发后重新计 10 秒"
        );
        assert!(schedule.due(start + Duration::from_secs(20)));
    }

    /// 新连接 / 重连重置节拍：从重置时刻起重新等 10 秒。
    #[test]
    fn a_new_identity_restarts_the_probe_schedule() {
        let start = Instant::now();
        let mut schedule = ProbeSchedule::new(start);
        let switched = start + Duration::from_secs(3);
        schedule.reset(switched);

        assert!(!schedule.due(switched + Duration::from_secs(9)));
        assert!(schedule.due(switched + Duration::from_secs(10)));
    }

    /// 节点探测映射三态：成功=可达；节点侧超时=不可达；Clash API 不可用 /
    /// 节点不在运行配置=未知，都不能冒充「节点挂了」。
    #[test]
    fn api_unavailable_is_unknown_but_a_node_timeout_is_unreachable() {
        use crate::runtime::health::DelayError;

        assert_eq!(classify_node_probe(Ok(42)), Some(true));
        assert_eq!(
            classify_node_probe(Err(DelayError::Other("node timeout".into()))),
            Some(false)
        );
        assert_eq!(
            classify_node_probe(Err(DelayError::ApiUnavailable("connection refused".into()))),
            None
        );
        assert_eq!(classify_node_probe(Err(DelayError::ProxyNotFound)), None);
    }

    /// 归因补发：值没变不发；不足 1s 不发（下一拍基线事件会带新值）；≥1s 才发。
    #[test]
    fn attribution_events_reemit_only_on_change_and_after_the_debounce() {
        let start = Instant::now();
        assert!(
            !should_reemit_health(false, Some(start), start + Duration::from_secs(5)),
            "值没变不补发"
        );
        assert!(
            !should_reemit_health(true, Some(start), start + Duration::from_millis(999)),
            "不足 1s 不补发"
        );
        assert!(
            should_reemit_health(true, Some(start), start + Duration::from_secs(1)),
            "≥1s 且值变化才补发"
        );
        assert!(
            should_reemit_health(true, None, start),
            "没有上一拍时直接发"
        );
    }

    /// 无节点 id / 无 Clash 凭据时探测不可执行：必须显式写回未知，
    /// 不能把上一轮的结论留在快照里。
    #[tokio::test]
    async fn an_unavailable_node_probe_records_unknown() {
        let tun = crate::tun::session::TunSession::with_backend(
            std::sync::Arc::new(crate::tun::backend::UnsupportedBackend),
            "test",
        );
        tun.force_running_for_test(41, Some("cfg"));
        tun.begin_data_plane();
        tun.record_data_plane(false);
        tun.record_data_plane(false);
        tun.record_node_reachability(Some(false));

        let outcome = probe_current_node(&tun).await;
        assert_eq!(outcome, None, "没有节点 id 时测不了");
        assert!(record_probe_outcome(&tun, outcome), "回到未知算变化");
        assert_eq!(tun.node_reachability(), None);

        tun.set_current_node("node-a", "A");
        let outcome = probe_current_node(&tun).await;
        assert_eq!(outcome, None, "没有 Clash 凭据同样测不了");
        assert!(!record_probe_outcome(&tun, outcome), "已经是未知，不再变化");
        assert_eq!(tun.node_reachability(), None);
    }

    /// 菜单「退出 Veyl」/ Cmd+Q 是用户主动离开窗口，任何时候都弹窗
    /// （2026-11-17 产品决定，`docs/design/config-connection/design.md`「恢复、重置与退出」）。
    #[test]
    fn menu_quit_always_asks() {
        assert!(QuitRoute::Menu.asks_before_quitting());
    }

    /// 系统注销 / 关机不弹：系统有收尾超时，弹窗只会卡住关机，即便正在连接。
    #[test]
    fn system_exit_goes_straight_through_even_while_running() {
        assert!(!QuitRoute::System.asks_before_quitting());
    }

    /// 托盘「退出」意图明确，直接退出。
    #[test]
    fn tray_quit_goes_straight_through() {
        assert!(!QuitRoute::Tray.asks_before_quitting());
    }

    /// 前端没调过命令或主窗口不在时，不能用应用内弹窗；这条路径回落原生并补发 `quit-dismissed`。
    #[test]
    fn in_app_prompt_requires_a_live_frontend_and_main_window() {
        assert!(!can_use_in_app_prompt(false, true));
        assert!(!can_use_in_app_prompt(true, false));
        assert!(can_use_in_app_prompt(true, true));
    }

    /// 只有超时会在等待路径上发 `quit-dismissed`；正常决策不发。
    /// 回落原生与 panic 在各自分支直接发，`Closed` 已由回落路径发过，不重复。
    #[test]
    fn quit_dismissed_is_sent_only_when_no_decision_arrives() {
        assert!(should_emit_quit_dismissed(&PromptResult::TimedOut));
        assert!(!should_emit_quit_dismissed(&PromptResult::Decision(
            QuitDecision::Background
        )));
        assert!(!should_emit_quit_dismissed(&PromptResult::Decision(
            QuitDecision::Quit
        )));
        assert!(!should_emit_quit_dismissed(&PromptResult::Closed));
    }

    #[test]
    fn quit_decision_parses_only_the_two_actions() {
        assert_eq!(
            QuitDecision::parse("background"),
            Some(QuitDecision::Background)
        );
        assert_eq!(QuitDecision::parse("quit"), Some(QuitDecision::Quit));
        assert_eq!(QuitDecision::parse("cancel"), None);
    }

    #[tokio::test]
    async fn quit_prompt_forwards_background_and_ignores_a_second_decision() {
        let prompt = QuitPrompt::default();
        let receiver = prompt.open().expect("第一次 open 必须成功");
        assert!(prompt.decide(QuitDecision::Background));
        assert!(
            !prompt.decide(QuitDecision::Quit),
            "第二次 quit_decision 必须被忽略"
        );
        assert_eq!(
            wait_decision(receiver, Duration::from_secs(1)).await,
            PromptResult::Decision(QuitDecision::Background)
        );
        assert!(!prompt.is_open());
    }

    #[tokio::test]
    async fn quit_prompt_forwards_quit() {
        let prompt = QuitPrompt::default();
        let receiver = prompt.open().expect("第一次 open 必须成功");
        assert!(prompt.decide(QuitDecision::Quit));
        assert_eq!(
            wait_decision(receiver, Duration::from_secs(1)).await,
            PromptResult::Decision(QuitDecision::Quit)
        );
    }

    #[tokio::test]
    async fn quit_prompt_times_out_and_drops_late_decisions() {
        let prompt = QuitPrompt::default();
        let receiver = prompt.open().expect("第一次 open 必须成功");
        assert_eq!(
            wait_decision(receiver, Duration::from_millis(10)).await,
            PromptResult::TimedOut
        );
        // 生产路径在超时后必须 close，否则残留的发送端会让下一次确认打不开。
        prompt.close();
        assert!(!prompt.is_open());
        assert!(!prompt.decide(QuitDecision::Quit), "超时后的决策不能再生效");
    }

    /// 回落到原生弹窗时关掉应用内等待，之后到达的决策一律作废。
    #[tokio::test]
    async fn closing_the_prompt_falls_back_and_rejects_late_decisions() {
        let prompt = QuitPrompt::default();
        let receiver = prompt.open().expect("第一次 open 必须成功");
        prompt.close();
        assert_eq!(
            wait_decision(receiver, Duration::from_secs(1)).await,
            PromptResult::Closed
        );
        assert!(!prompt.decide(QuitDecision::Background));
    }

    #[test]
    fn quit_prompt_never_opens_twice() {
        let prompt = QuitPrompt::default();
        assert!(prompt.open().is_some());
        assert!(prompt.open().is_none(), "已有确认在等时不能重复弹");
        prompt.close();
        assert!(prompt.open().is_some(), "上一次结束后可以重新打开");
    }

    #[test]
    fn exit_interception_never_trusts_the_code() {
        // 实测 Cmd+Q 可能带 Some(0)：仍然要拦。
        assert!(should_intercept_exit(false, Some(0)));
        assert!(should_intercept_exit(false, None));
        // 我们自己 app.exit(0) 前已置位 QUITTING：放行。
        assert!(!should_intercept_exit(true, Some(0)));
        assert!(!should_intercept_exit(true, None));
    }

    #[test]
    fn tray_states_follow_the_runtime_state() {
        assert_eq!(state_to_tray(RuntimeState::Running), TrayState::Connected);
        assert_eq!(state_to_tray(RuntimeState::Degraded), TrayState::Connected);
        assert_eq!(state_to_tray(RuntimeState::Failed), TrayState::Error);
        for state in [
            RuntimeState::Idle,
            RuntimeState::Starting,
            RuntimeState::Stopping,
            RuntimeState::Restarting,
        ] {
            assert_eq!(state_to_tray(state), TrayState::Idle, "{state:?}");
        }
    }

    /// 托盘必须同时反映 manager（代理模式）与 TUN（特权助手的子进程）两条路径。
    #[test]
    fn tray_combines_manager_and_tun_state() {
        // TUN 连着、manager 不知道：这正是「连上了但图标未连接」的修复点。
        assert_eq!(
            combined_tray_state(RuntimeState::Idle, true),
            TrayState::Connected
        );
        // manager 连着、TUN 没开：代理模式。
        assert_eq!(
            combined_tray_state(RuntimeState::Running, false),
            TrayState::Connected
        );
        // 两边都连着。
        assert_eq!(
            combined_tray_state(RuntimeState::Running, true),
            TrayState::Connected
        );
        // 两边都没连。
        assert_eq!(
            combined_tray_state(RuntimeState::Idle, false),
            TrayState::Idle
        );
        assert_eq!(
            combined_tray_state(RuntimeState::Starting, false),
            TrayState::Idle
        );
    }

    /// 托盘与主界面同源：事件流的 `to` 与快照 `state` 是同一个值，
    /// 两边读同一份状态，不可能再互相矛盾。
    #[test]
    fn tray_state_agrees_with_the_event_snapshot() {
        for (state, tun_running) in [
            (RuntimeState::Starting, false),
            (RuntimeState::Running, true),
            (RuntimeState::Stopping, true),
            (RuntimeState::Idle, false),
            (RuntimeState::Failed, false),
        ] {
            let snapshot = crate::runtime::RuntimeStatus::tun_pending(state, None, None);
            assert_eq!(snapshot.state, state, "事件不变量：snapshot.state == to");
            assert_eq!(
                combined_tray_state(state, tun_running),
                combined_tray_state(snapshot.state, tun_running),
                "{state:?}"
            );
        }
        // 启动窗口不算「连着」：主界面这时也显示连接中，而不是已连接。
        assert_eq!(
            combined_tray_state(RuntimeState::Starting, false),
            TrayState::Idle
        );
    }

    /// TUN 只有 Stopped / Running，不能抢 manager 的失败语义；
    /// 但 TUN 真的在跑时优先级最高。
    #[test]
    fn tun_does_not_steal_the_manager_error_state() {
        assert_eq!(
            combined_tray_state(RuntimeState::Failed, false),
            TrayState::Error
        );
        assert_eq!(
            combined_tray_state(RuntimeState::Failed, true),
            TrayState::Connected
        );
    }
}
