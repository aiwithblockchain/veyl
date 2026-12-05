//! 周期性状态对账：界面与托盘显示的状态必须跟着后台隧道走。
//!
//! 事件是主路径，但断开事件只能来自「有人调 `TunSession::status()`」。窗口隐藏
//! （菜单栏模式）时 webview 的定时器会被系统节流，没人轮询就没人发现隧道被外部
//! 停掉（双隧道接管、helper 被杀）。这条循环每 5 秒替所有消费者问一次；发现
//! 分叉时由连接层修正缓存并发 `connection-changed`，UI 仍然只订阅事件。
//!
//! 只在「本地认为连着」或启动窗口内真正探测，空闲时不产生 IPC（见
//! `ConnectionManager::needs_reconcile`）。

use std::sync::Arc;
use std::time::Duration;

use tauri::Manager;

use crate::connection::ConnectionState;
use crate::state::AppState;

/// 与共享 crate 的 `RUNNING_RECHECK_INTERVAL`（5 秒）同频：
/// 再快也只命中缓存，再慢会让界面在外部终止后多停一拍。
pub const TICK: Duration = Duration::from_secs(5);

pub fn spawn(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // 第一次 tick 立刻完成，跳过：启动接手由 `adopt_existing` 负责。
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let state = app.state::<AppState>();
            if state
                .shutdown_started
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return;
            }
            let connection = Arc::clone(&state.connection);
            if !connection.needs_reconcile() {
                continue;
            }
            // 只有本地是未连接 / 失败时才需要「接手」上下文；连着的时候
            // 不必每 5 秒读一次配置文件。读取本身也放进阻塞线程。
            let needs_context = matches!(
                connection.snapshot().state,
                ConnectionState::Idle | ConnectionState::Failed { .. }
            );
            let store = state.store.clone();
            // `reconcile` 会阻塞在特权探测上（上限 10 秒），不能放在异步工作线程。
            let _ = tauri::async_runtime::spawn_blocking(move || {
                let active = if needs_context {
                    crate::commands::active_profile_raw(&store)
                } else {
                    None
                };
                connection.reconcile(active)
            })
            .await;
        }
    });
}
