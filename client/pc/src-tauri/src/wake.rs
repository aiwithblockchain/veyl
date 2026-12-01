//! 睡眠唤醒后的隧道自检：墙钟跳跃判定唤醒，探活与恢复见后续任务。

use std::time::{Duration, SystemTime};

use tauri::{AppHandle, Emitter, Manager};

use crate::commands;
use crate::connection::{ConnectionState, WakeHealth};
use crate::error::AppError;
use crate::state::AppState;

/// 墙钟检查的步长。
pub const TICK: Duration = Duration::from_secs(5);
/// 两次 tick 的墙钟差达到这个值，就认为期间经历了一次睡眠。
pub const WAKE_GAP: Duration = Duration::from_secs(60);

pub fn wake_gap(last: SystemTime, now: SystemTime) -> Option<Duration> {
    now.duration_since(last).ok().filter(|gap| *gap >= WAKE_GAP)
}

pub fn should_probe(state: &ConnectionState) -> bool {
    matches!(state, ConnectionState::Connected { .. })
}

/// 节点组读不到候选时的兜底：当前配置里的节点名。
pub fn fallback_candidates(state: &AppState) -> Vec<String> {
    let Some(id) = state.store.active_id().ok().flatten() else {
        return Vec::new();
    };
    let Some(raw) = state.store.read_raw(&id).ok().flatten() else {
        return Vec::new();
    };
    let Ok(config) = crate::assemble::parse(&raw) else {
        return Vec::new();
    };
    crate::assemble::nodes_of(&config)
        .into_iter()
        .map(|node| node.tag)
        .collect()
}

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;
        let mut last = SystemTime::now();
        loop {
            ticker.tick().await;
            let now = SystemTime::now();
            let woke = wake_gap(last, now).is_some();
            last = now;
            if !woke {
                continue;
            }
            let state = app.state::<AppState>();
            if state
                .shutdown_started
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return;
            }
            if !should_probe(&state.connection.snapshot().state) {
                continue;
            }
            log::info!("唤醒探活：开始");
            on_wake(&app, &state).await;
        }
    });
}

async fn on_wake(app: &AppHandle, state: &AppState) {
    let fallback = fallback_candidates(state);
    match state.connection.probe_after_wake(&fallback).await {
        WakeHealth::Healthy => log::info!("唤醒探活：节点正常"),
        WakeHealth::Recovered { .. } => log::info!("唤醒探活：已自动切换节点"),
        WakeHealth::KernelDown => {
            // 探活期间用户可能已经手动断开；这时不能把连接“复活”。
            if !matches!(
                state.connection.snapshot().state,
                ConnectionState::Connected { .. }
            ) {
                return;
            }
            log::warn!("唤醒探活：内核已退出，尝试重连");
            if let Err(error) = state.connection.disconnect().await {
                report(app, &error);
                return;
            }
            match commands::connect_active(state).await {
                Ok(snapshot) if !matches!(snapshot.state, ConnectionState::Failed { .. }) => {
                    log::info!("唤醒探活：已重连");
                }
                // Failed 已由连接层发布给界面。
                Ok(_) => {}
                Err(error) => report(app, &error),
            }
        }
        WakeHealth::AllNodesDown => {
            log::warn!("唤醒探活：所有节点都不可用");
            report(
                app,
                &AppError::new("WAKE_UNREACHABLE", "唤醒后所有节点都不可用")
                    .with_hint("检查网络后切换节点，或等网络恢复再重试。"),
            );
        }
    }
}

fn report(app: &AppHandle, error: &AppError) {
    let _ = app.emit(crate::lifecycle::EVENT_ACTION_ERROR, error.clone());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::ConnectionState;
    use std::time::{Duration, SystemTime};

    fn base() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    #[test]
    fn a_minute_or_more_is_a_wake() {
        assert_eq!(
            wake_gap(base(), base() + Duration::from_secs(60)),
            Some(Duration::from_secs(60))
        );
    }

    #[test]
    fn shorter_gaps_are_not_wakes() {
        assert_eq!(wake_gap(base(), base() + Duration::from_secs(59)), None);
    }

    #[test]
    fn a_clock_that_goes_back_is_not_a_wake() {
        assert_eq!(wake_gap(base(), base() - Duration::from_secs(5)), None);
    }

    #[test]
    fn only_connected_is_probed() {
        assert!(should_probe(&ConnectionState::Connected {
            config_id: "p1".into(),
            pid: 1,
            since: String::new(),
            node: None,
        }));
        assert!(!should_probe(&ConnectionState::Idle));
        assert!(!should_probe(&ConnectionState::Connecting {
            config_id: "p1".into()
        }));
        assert!(!should_probe(&ConnectionState::Disconnecting));
        assert!(!should_probe(&ConnectionState::Failed {
            code: "X".into(),
            message: String::new(),
            reason: String::new(),
            hint: String::new(),
        }));
    }

    #[test]
    fn fallback_candidates_come_from_the_active_profile() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::state::AppState::for_tests(dir.path().to_path_buf());
        let profile = crate::models::Profile {
            id: "p1".into(),
            name: "测试配置".into(),
            source: crate::models::ProfileSource::File {
                path: "p1/raw.json".into(),
                name: "test.json".into(),
            },
            node_count: 1,
            last_synced_at: None,
            sync_state: crate::models::SyncState::Never,
            sync_error: None,
            created_at: 0,
            kernel_check: crate::models::KernelCheck::Unavailable,
            connect_mode: crate::models::ConnectMode::Tun,
            traffic_scope: crate::models::TrafficScope::Smart,
        };
        state.store.upsert(&profile).unwrap();
        state
            .store
            .write_raw(
                "p1",
                r#"{"outbounds":[{"type":"vless","tag":"node-a","server":"a.example.com","server_port":443},{"type":"selector","tag":"proxy","outbounds":["node-a"],"default":"node-a"},{"type":"direct","tag":"direct"}],"route":{"final":"proxy"}}"#,
            )
            .unwrap();
        state.store.set_active("p1").unwrap();

        assert_eq!(fallback_candidates(&state), vec!["node-a".to_string()]);
    }

    #[test]
    fn fallback_candidates_are_empty_without_an_active_profile() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::state::AppState::for_tests(dir.path().to_path_buf());

        assert!(fallback_candidates(&state).is_empty());
    }
}
