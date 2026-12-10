//! 菜单栏常驻与窗口生命周期（技术设计 §3.4）。
//!
//! 只保留 veyl-cli 需要的部分：托盘图标与菜单、关窗隐藏、唤回窗口、退出前拆隧道。
//! 形态照主客户端 `src-tauri/src/lifecycle.rs` 已验证的做法：
//! - 图标用 `include_bytes!` 内嵌，`set_icon_with_as_template` 更新（单独 `set_icon`
//!   在 macOS 上会丢 template、显示成黑块）；
//! - 托盘更新会阻塞主线程，一律 `spawn_blocking` + 超时；
//! - macOS 隐藏窗口时把激活策略切到 `Accessory`，显示时切回 `Regular`。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager};

use crate::connection::ConnectionState;
use crate::proxy::Prompt;
use crate::state::AppState;

pub const TRAY_ID: &str = "veyl-cli-tray";
/// 托盘动作失败时发给界面的错误事件（载荷与命令错误同形）。
pub const EVENT_ACTION_ERROR: &str = "action-error";

/// 菜单项句柄：连接状态变了要跟着启停，不能永远可点。
pub struct TrayMenu {
    /// 只读状态行：菜单打开的第一眼就知道现在是什么状态、哪个节点。
    status: MenuItem<tauri::Wry>,
    connect: MenuItem<tauri::Wry>,
    disconnect: MenuItem<tauri::Wry>,
}
pub const MAIN_WINDOW: &str = "main";
const ICON_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    Idle,
    Connected,
    Error,
}

/// 托盘图标只看三种状态：已连接 / 出错 / 其余（含连接中、断开中）。
pub fn tray_state_of(state: &ConnectionState) -> TrayState {
    match state {
        ConnectionState::Connected { .. } => TrayState::Connected,
        ConnectionState::Failed { .. } => TrayState::Error,
        _ => TrayState::Idle,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    Connect,
    Disconnect,
    Quit,
}

pub fn action_for(id: &str) -> Option<TrayAction> {
    match id {
        "tray-show" => Some(TrayAction::Show),
        "tray-connect" => Some(TrayAction::Connect),
        "tray-disconnect" => Some(TrayAction::Disconnect),
        "tray-quit" => Some(TrayAction::Quit),
        _ => None,
    }
}

/// 建托盘。菜单四项固定，不随状态禁用——命令层本身是幂等的。
pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "tray-status", "未连接", false, None::<&str>)?;
    let show = MenuItem::with_id(app, "tray-show", "显示主界面", true, None::<&str>)?;
    let connect = MenuItem::with_id(app, "tray-connect", "连接", true, None::<&str>)?;
    let disconnect = MenuItem::with_id(app, "tray-disconnect", "断开", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "tray-quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&status, &show, &connect, &disconnect, &quit])?;

    let handle = app.clone();
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(tray_icon(TrayState::Idle)?)
        .icon_as_template(cfg!(target_os = "macos"))
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(move |_tray, event| on_menu_event(&handle, event.id().as_ref()))
        .build(app)?;
    app.manage(TrayMenu {
        status,
        connect,
        disconnect,
    });
    Ok(())
}

/// 连接、断开两个菜单项该不该可点。
///
/// 连接中/断开中两个都点不了，避免点了只拿到 `BUSY`；Failed 允许重连，
/// 也允许断开清一次状态。
fn menu_enabled(state: &ConnectionState) -> (bool, bool) {
    match state {
        ConnectionState::Connected { .. } => (false, true),
        ConnectionState::Connecting { .. } | ConnectionState::Disconnecting => (false, false),
        ConnectionState::Failed { .. } => (true, true),
        ConnectionState::Idle => (true, false),
    }
}

/// 只读状态行：菜单打开的第一眼就知道现在是什么状态、哪个节点。
fn status_text(state: &ConnectionState) -> String {
    match state {
        ConnectionState::Idle => "未连接".to_string(),
        ConnectionState::Connecting { .. } => "连接中…".to_string(),
        ConnectionState::Disconnecting => "断开中…".to_string(),
        ConnectionState::Connected { node, .. } => match node {
            Some(node) => format!("已连接 · {node}"),
            None => "已连接".to_string(),
        },
        ConnectionState::Failed { .. } => "连接失败".to_string(),
    }
}

pub fn apply_menu_state(app: &AppHandle, state: &ConnectionState) {
    let (connect, disconnect) = menu_enabled(state);
    let menu = app.state::<TrayMenu>();
    let _ = menu.status.set_text(status_text(state));
    let _ = menu.connect.set_enabled(connect);
    let _ = menu.disconnect.set_enabled(disconnect);
}

fn on_menu_event(app: &AppHandle, id: &str) {
    match action_for(id) {
        Some(TrayAction::Show) => show_main_window(app),
        Some(TrayAction::Connect) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                match crate::commands::connect_active(&state).await {
                    // 已经连着同一套配置时 connect 会直接返回快照、不发状态变更；
                    // 这里补发一次，界面才知道「这次动作成功了」，把旧错误条清掉。
                    Ok(snapshot) => {
                        let _ = app.emit("connection-changed", snapshot);
                    }
                    Err(error) => report_action_failure(&app, &error),
                }
            });
        }
        Some(TrayAction::Disconnect) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                if let Err(error) = state.connection.disconnect().await {
                    report_action_failure(&app, &error);
                }
            });
        }
        Some(TrayAction::Quit) => request_quit(app),
        None => {}
    }
}

/// 托盘动作失败：把窗口叫出来并把错误交给界面显示。
///
/// 从菜单点「连接」时用户可能根本没开窗口；静默失败等于「点了没反应」。
fn report_action_failure(app: &AppHandle, error: &crate::error::AppError) {
    show_main_window(app);
    let _ = app.emit(EVENT_ACTION_ERROR, error.clone());
}

fn tray_icon(state: TrayState) -> tauri::Result<Image<'static>> {
    #[cfg(target_os = "windows")]
    let bytes: &'static [u8] = match state {
        TrayState::Idle => include_bytes!("../icons/tray-idle-win-32.png"),
        TrayState::Connected => include_bytes!("../icons/tray-connected-win-32.png"),
        TrayState::Error => include_bytes!("../icons/tray-error-win-32.png"),
    };
    #[cfg(not(target_os = "windows"))]
    let bytes: &'static [u8] = match state {
        TrayState::Idle => include_bytes!("../icons/tray-idle-mac.png"),
        TrayState::Connected => include_bytes!("../icons/tray-connected-mac.png"),
        TrayState::Error => include_bytes!("../icons/tray-error-mac.png"),
    };
    Image::from_bytes(bytes)
}

/// 托盘图标的更新序号：后发起的更新才算数，快速切换时不会被旧任务盖回去。
///
/// 必须是原子量、不能用互斥量：换图标要在阻塞线程里调 `set_icon_with_as_template`，
/// 它会同步等主线程执行；而主线程在退出流程里也会调 `apply_tray_state`。
/// 一旦主线程在等这把锁，就成了永久死锁（真机采样确认过）。
static TRAY_ICON_SEQ: AtomicU64 = AtomicU64::new(0);

/// 换图标。Tauri 的 setter 会阻塞主线程，放到阻塞线程并限时。
pub fn apply_tray_state(app: &AppHandle, state: TrayState) {
    let seq = TRAY_ICON_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let task = tauri::async_runtime::spawn_blocking(move || {
            // 更新前比较一次：最后一次更新赢，不会出现「先发的后完成」。
            // 千万别在这里持锁去等主线程，否则会和退出流程互等。
            if seq != TRAY_ICON_SEQ.load(Ordering::SeqCst) {
                return;
            }
            if let Some(tray) = app.tray_by_id(TRAY_ID) {
                if let Ok(icon) = tray_icon(state) {
                    let _ = tray.set_icon_with_as_template(Some(icon), cfg!(target_os = "macos"));
                }
            }
        });
        let _ = tokio::time::timeout(ICON_TIMEOUT, task).await;
    });
}

pub fn show_main_window(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        // 隐藏时切到了 Accessory，这里切回来，菜单栏与 Dock 才正常。
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn hide_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.hide();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
}

/// 轮询直到条件成立或到达上限，返回条件是否成立。
async fn wait_until(
    cap: Duration,
    interval: Duration,
    mut ready: impl FnMut() -> bool,
) -> bool {
    let deadline = tokio::time::Instant::now() + cap;
    loop {
        if ready() {
            return true;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        tokio::time::sleep(interval.min(deadline - now)).await;
    }
}

fn main_window_visible(app: &AppHandle) -> bool {
    app.get_webview_window(MAIN_WINDOW)
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(false)
}

/// 启动收尾系统代理补授权前，等主窗口真正可见的上限。
///
/// 登录项拉起时窗口本来就不显示，等满这个上限就放弃，不在后台偷弹授权框。
const STARTUP_RECOVERY_WINDOW_WAIT: Duration = Duration::from_secs(30);

/// 启动时 `Never` 恢复系统代理被管理员拒绝后，在窗口可见时补一次 `Ask`。
///
/// 整个重试只在这里实现一份：lib.rs 初次恢复失败后交给它，它负责等窗口、
/// 判断值不值得再问一次、以及只重试一次。必须单独起任务——等窗口（最长
/// 30 秒）与授权框（最长 120 秒）都不能挡住启动流程里的隧道接手与自动连接。
pub fn retry_startup_proxy_recovery(app: AppHandle, first_error: String) {
    tauri::async_runtime::spawn(async move {
        let connection = app.state::<AppState>().connection.clone();
        // 每一轮都过闸门：用户开始退出就立刻收尾，不再等窗口、不再弹授权框。
        // 窗口可见但退出标记已置位时仍然是 Abandon，返回 Retry 才往下走。
        let mut gate = crate::proxy::RecoveryGate::KeepWaiting;
        let _ = wait_until(STARTUP_RECOVERY_WINDOW_WAIT, Duration::from_millis(250), || {
            gate = crate::proxy::startup_recovery_gate(
                main_window_visible(&app),
                connection.proxy_shutdown_requested(),
            );
            gate != crate::proxy::RecoveryGate::KeepWaiting
        })
        .await;
        match gate {
            crate::proxy::RecoveryGate::Abandon => {
                log::info!("启动恢复重试：应用已开始退出，放弃补授权");
                return;
            }
            crate::proxy::RecoveryGate::Retry => {}
            // wait_until 到时仍没有结论：登录项拉起时窗口一直隐藏，放弃是对的。
            crate::proxy::RecoveryGate::KeepWaiting => {
                log::info!(
                    "启动恢复重试：主窗口 {} 秒内没有显示，放弃补授权",
                    STARTUP_RECOVERY_WINDOW_WAIT.as_secs()
                );
                return;
            }
        }
        // 判定与恢复放在同一个阻塞闭包、紧挨着执行：中间不再隔一次调度，
        // 尽量不给新连接留出交错窗口。进恢复前再判一次退出标记——等窗口的
        // 这几十秒里用户完全可能已经开始退出。
        let outcome = tauri::async_runtime::spawn_blocking(move || {
            if connection.proxy_shutdown_requested() {
                log::info!("启动恢复重试：进入恢复前发现已开始退出，放弃补授权");
                return None;
            }
            match crate::connection::startup_recovery_retry(
                Some(first_error.as_str()),
                true,
                connection.startup_recovery_is_safe(),
            ) {
                crate::connection::StartupRecoveryRetry::Retry => {
                    Some(connection.recover_proxy_on_startup(Prompt::Ask))
                }
                other => {
                    log::info!("跳过启动恢复重试：{other:?}");
                    None
                }
            }
        })
        .await;
        match outcome {
            Ok(Some(Ok(()))) => log::info!("窗口可见后重试系统代理恢复成功"),
            Ok(Some(Err(error))) => log::warn!("窗口可见后重试系统代理恢复仍失败：{error}"),
            Ok(None) => {}
            Err(error) => log::warn!("启动恢复重试线程异常：{error}"),
        }
    });
}

/// 菜单「退出」：与 Cmd-Q 走同一条清理路径。
pub fn request_quit(app: &AppHandle) {
    if app
        .state::<AppState>()
        .shutdown_started
        .swap(true, Ordering::SeqCst)
    {
        return;
    }
    eprintln!("veyl-cli: 菜单退出，先拆隧道");
    begin_shutdown(app);
}

/// `RunEvent::Exit` 的最后一步：**同步**把隧道停掉。
///
/// Cmd-Q 走 macOS 的应用终止路径，Tauri 不会先送 `ExitRequested`（真机实测：
/// 应用 stderr 里一条回调日志都没有），所以这里不能 spawn，必须同步做完。
/// 因此这条路径上的 Ask 授权无法中止退出：失败只能保留租约，交给看门狗与
/// 下次启动恢复。
pub fn shutdown_blocking(app: &AppHandle) {
    let state = app.state::<AppState>();
    // 先置退出标记：启动恢复线程立刻放弃等窗口与补授权，别和这里并发写代理。
    state.connection.note_proxy_shutdown();
    state.connection.disconnect_blocking();
}

/// 退出前清理：拒绝新连接、等在飞的连接落地、断开隧道，最后退出进程。
///
/// 只由 `request_quit` 或 `ExitRequested`（首次）触发；`shutdown_started`
/// 保证重入时直接放行退出。
///
/// 系统代理模式下不能给这次清理套 15 秒超时：
/// - 提权调用自身有 120 秒上限（`macos_wire::ELEVATION_TIMEOUT`），截断只会让
///   进程先退出、授权框还挂着，代理留在系统里没人还原；
/// - `enable` 与 `disable` 共用控制器的同一把锁，且可能在授权框打开期间持锁；
///   若退出时正好在连接，这里会先等那次授权结束，再走自己的还原提权。两次
///   等待各自有 120 秒上限，所以退出有界，不会无限阻塞。
/// 正常退出必须等授权完成；只有系统代理确实没还原时才中止退出，其余失败
/// 照常退出，别把人卡在退不出去的状态。
pub fn begin_shutdown(app: &AppHandle) {
    // 退出意图先同步置位：异步任务起来之前，启动恢复线程就已经能看到标记，
    // 不必等 spawn 被调度。
    app.state::<AppState>().connection.note_proxy_shutdown();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let proxy_exit = {
            let state = app.state::<AppState>();
            state.connection.begin_shutdown();

            // 只等 3 秒：helper 的 start 上限远大于它，剩下的交给 presence 租约兜底。
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while state.connection.inflight_connections() > 0
                && tokio::time::Instant::now() < deadline
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            state.connection.exit_needs_proxy_disable()
        };

        if proxy_exit {
            let connection = app.state::<AppState>().connection.clone();
            match connection.disconnect().await {
                // 退出只关心「断开这件事成没成」，快照本身不用。
                Ok(_) => {}
                // 只有「系统代理没还原」值得中止退出：进程走了，系统代理还指着
                // 本机端口，用户的网络就留在半截。租约保留，看门狗与下次启动
                // 仍会尝试恢复。
                Err(error) if error.code == "PROXY_RESTORE_FAILED" => {
                    log::warn!("退出时系统代理没有还原，已中止退出：{}", error.message);
                    let state = app.state::<AppState>();
                    state.shutdown_started.store(false, Ordering::SeqCst);
                    // 应用继续运行：先清退出标记让后台恢复重新可用，再解除拒连。
                    state.connection.clear_proxy_shutdown();
                    state.connection.abort_shutdown();
                    // 失败态由 disconnect 里的 fail_with 推给界面；窗口叫出来
                    // 就看得见，不再额外发一条 action-error，免得同一段话显示两次。
                    show_main_window(&app);
                    // 用户刚在授权框上点过取消：兜底恢复只用 Never，绝不再弹框；
                    // 且只在连接完全空闲、用户没有立刻再次退出时才做。
                    let connection = state.connection.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        if !connection.startup_recovery_is_safe() {
                            log::info!("退出已中止：连接非空闲，跳过代理兜底恢复");
                            return;
                        }
                        if connection.proxy_shutdown_requested() {
                            log::info!("退出已中止：用户已重新发起退出，跳过代理兜底恢复");
                            return;
                        }
                        match connection.recover_proxy_only(Prompt::Never) {
                            Ok(()) => log::info!("退出已中止：后台补做了一次不弹框的代理恢复"),
                            Err(error) => log::warn!("退出已中止：兜底代理恢复失败：{error}"),
                        }
                    });
                    return;
                }
                // 代理已还原、只是内核没停下（或线程异常）：照常退出，别把人卡在
                // 退不出去的状态；残留内核交给 presence 租约与下次启动的 cleanup_stale。
                Err(error) => {
                    log::warn!("退出前断开失败，继续退出 code={}", error.code);
                }
            }
        } else {
            // TUN：helper 的停止预算本身是 10 秒，15 秒足够；失败也不拦退出，
            // 由 presence 租约与下次启动的接手兜底。
            let connection = app.state::<AppState>().connection.clone();
            let _ = tokio::time::timeout(Duration::from_secs(15), connection.disconnect()).await;
        }
        app.exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_state_follows_the_connection_state() {
        assert_eq!(
            tray_state_of(&ConnectionState::Idle),
            TrayState::Idle
        );
        assert_eq!(
            tray_state_of(&ConnectionState::Connecting {
                config_id: "p1".into()
            }),
            TrayState::Idle
        );
        assert_eq!(
            tray_state_of(&ConnectionState::Disconnecting),
            TrayState::Idle
        );
        assert_eq!(
            tray_state_of(&ConnectionState::Connected {
                config_id: "p1".into(),
                pid: 1,
                since: String::new(),
                node: None,
            }),
            TrayState::Connected
        );
        assert_eq!(
            tray_state_of(&ConnectionState::Failed {
                code: "TUN_DENIED".into(),
                message: "x".into(),
                reason: String::new(),
                hint: String::new(),
            }),
            TrayState::Error
        );
    }

    #[test]
    fn the_status_line_names_the_state_and_node() {
        assert_eq!(status_text(&ConnectionState::Idle), "未连接");
        assert_eq!(
            status_text(&ConnectionState::Connecting {
                config_id: "p1".into()
            }),
            "连接中…"
        );
        assert_eq!(status_text(&ConnectionState::Disconnecting), "断开中…");
        assert_eq!(
            status_text(&ConnectionState::Connected {
                config_id: "p1".into(),
                pid: 1,
                since: String::new(),
                node: Some("新加坡".into()),
            }),
            "已连接 · 新加坡"
        );
        assert_eq!(
            status_text(&ConnectionState::Connected {
                config_id: String::new(),
                pid: 1,
                since: String::new(),
                node: None,
            }),
            "已连接"
        );
        assert_eq!(
            status_text(&ConnectionState::Failed {
                code: "X".into(),
                message: "m".into(),
                reason: String::new(),
                hint: String::new(),
            }),
            "连接失败"
        );
    }

    #[test]
    fn menu_items_follow_the_connection_state() {
        let idle = ConnectionState::Idle;
        let connecting = ConnectionState::Connecting {
            config_id: "p1".into(),
        };
        let connected = ConnectionState::Connected {
            config_id: "p1".into(),
            pid: 1,
            since: String::new(),
            node: None,
        };
        let failed = ConnectionState::Failed {
            code: "X".into(),
            message: "m".into(),
            reason: String::new(),
            hint: String::new(),
        };
        assert_eq!(menu_enabled(&idle), (true, false));
        assert_eq!(menu_enabled(&connecting), (false, false));
        assert_eq!(menu_enabled(&connected), (false, true));
        assert_eq!(menu_enabled(&failed), (true, true));
    }

    #[test]
    fn menu_ids_map_to_actions() {
        assert_eq!(action_for("tray-show"), Some(TrayAction::Show));
        assert_eq!(action_for("tray-connect"), Some(TrayAction::Connect));
        assert_eq!(action_for("tray-disconnect"), Some(TrayAction::Disconnect));
        assert_eq!(action_for("tray-quit"), Some(TrayAction::Quit));
        assert_eq!(action_for("tray-unknown"), None);
    }

    #[tokio::test]
    async fn the_window_wait_gives_up_at_the_cap() {
        assert!(
            !wait_until(Duration::from_millis(40), Duration::from_millis(5), || false).await,
            "窗口一直不可见时必须按时放弃，不能在后台弹授权框"
        );
        assert!(wait_until(Duration::from_secs(1), Duration::from_millis(5), || true).await);
    }
}
