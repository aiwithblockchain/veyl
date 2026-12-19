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

/// 节点组读不到候选时的兜底，以及切换候选的白名单：**被连的那套配置**里的节点名。
///
/// 必须是「连着的」而不是「选中的」：两者可以不同，用错一套会把正常连接判成
/// 全部不可用。传空 id（接手来的隧道记不住是哪套）时退回当前选中。
pub fn fallback_candidates(state: &AppState, config_id: &str) -> Vec<String> {
    let id = if config_id.is_empty() {
        state.store.active_id().ok().flatten()
    } else {
        Some(config_id.to_string())
    };
    let Some(id) = id else {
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

/// 被连那套配置里的直连出口 tag；唤醒探活用它分辨「节点不可用」与
/// 「底层链路还没起来」。和候选一样按**连着的那套配置**取，读不到就是 `None`。
pub fn underlay_tag(state: &AppState, config_id: &str) -> Option<String> {
    let id = if config_id.is_empty() {
        state.store.active_id().ok().flatten()
    } else {
        Some(config_id.to_string())
    }?;
    let raw = state.store.read_raw(&id).ok().flatten()?;
    let config = crate::assemble::parse(&raw).ok()?;
    crate::assemble::direct_tag(&config)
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
    // 探活要几十秒；期间用户可能断开或换了配置，恢复动作必须只作用于
    // 「探活开始时那条连接」，否则会把用户新连上的那条拆掉。
    let ConnectionState::Connected { config_id, .. } = state.connection.snapshot().state else {
        return;
    };
    let fallback = fallback_candidates(state, &config_id);
    let underlay = underlay_tag(state, &config_id);
    match state
        .connection
        .probe_after_wake(&fallback, underlay.as_deref())
        .await
    {
        WakeHealth::Healthy => log::info!("唤醒探活：节点正常"),
        WakeHealth::Recovered { .. } => log::info!("唤醒探活：已自动切换节点"),
        // 底层链路没起来（刚唤醒时网卡还没就绪）：探不通的是整条路，不是节点。
        // 拆了隧道恢复不了网络，而且链路回来隧道自己就能接着用，所以不动它。
        WakeHealth::UnderlayDown => log::info!("唤醒探活：底层链路未就绪，暂不处置"),
        WakeHealth::KernelDown => {
            if !same_connection(state, &config_id) {
                return;
            }
            log::warn!("唤醒探活：内核已退出，尝试重连");
            if let Err(error) = state.connection.disconnect().await {
                report(app, &error);
                return;
            }
            // 重连「当时连的那一套」，不是「现在选中的那一套」：两者可以不同。
            let reconnected = if config_id.is_empty() {
                commands::connect_active(state).await
            } else {
                commands::connect_profile(state, &config_id).await
            };
            match reconnected {
                Ok(snapshot) if !matches!(snapshot.state, ConnectionState::Failed { .. }) => {
                    log::info!("唤醒探活：已重连");
                }
                // Failed 已由连接层发布给界面。
                Ok(_) => {}
                Err(error) => report(app, &error),
            }
        }
        WakeHealth::AllNodesDown => {
            if !same_connection(state, &config_id) {
                return;
            }
            // 一个能用的节点都没有：继续挂着 TUN 只会把整机流量黑洞掉。
            log::warn!("唤醒探活：所有节点都不可用，断开以恢复网络");
            if let Err(error) = state.connection.disconnect().await {
                report(app, &error);
                return;
            }
            report(
                app,
                &AppError::new("WAKE_UNREACHABLE", "唤醒后所有节点都不可用，已断开")
                    .with_hint("检查网络或换个节点后再连接。"),
            );
        }
    }
}

/// 现在连着的还是不是探活开始时那条（配置 id 相同）。
fn same_connection(state: &AppState, config_id: &str) -> bool {
    matches!(
        &state.connection.snapshot().state,
        ConnectionState::Connected { config_id: current, .. } if current == config_id
    )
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
            current_node: None,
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

        assert_eq!(
            fallback_candidates(&state, ""),
            vec!["node-a".to_string()],
            "空 id 时退回当前选中的配置"
        );
    }

    /// 连着的可能是另一套配置；候选必须按「连的那套」取，否则会把正常连接
    /// 判成全部不可用。
    #[test]
    fn fallback_candidates_follow_the_connected_profile_not_the_active_one() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::state::AppState::for_tests(dir.path().to_path_buf());
        for (id, tag) in [("p1", "node-a"), ("p2", "node-b")] {
            state
                .store
                .upsert(&crate::models::Profile {
                    id: id.into(),
                    name: id.into(),
                    source: crate::models::ProfileSource::File {
                        path: format!("{id}/raw.json"),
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
                    current_node: None,
                })
                .unwrap();
            state
                .store
                .write_raw(
                    id,
                    &format!(
                        r#"{{"outbounds":[{{"type":"vless","tag":"{tag}","server":"a.example.com","server_port":443}},{{"type":"selector","tag":"proxy","outbounds":["{tag}"],"default":"{tag}"}},{{"type":"direct","tag":"direct"}}],"route":{{"final":"proxy"}}}}"#
                    ),
                )
                .unwrap();
        }
        state.store.set_active("p1").unwrap();

        assert_eq!(fallback_candidates(&state, "p2"), vec!["node-b".to_string()]);
    }

    #[test]
    fn fallback_candidates_are_empty_without_an_active_profile() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::state::AppState::for_tests(dir.path().to_path_buf());

        assert!(fallback_candidates(&state, "").is_empty());
    }

    /// 分辨「节点不可用」和「底层链路没起来」要用配置里的直连出口；
    /// tag 由配置决定，不能写死 `direct`。
    #[test]
    fn the_underlay_tag_comes_from_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::state::AppState::for_tests(dir.path().to_path_buf());
        state
            .store
            .upsert(&crate::models::Profile {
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
                current_node: None,
            })
            .unwrap();
        state
            .store
            .write_raw(
                "p1",
                r#"{"outbounds":[{"type":"vless","tag":"node-a","server":"a.example.com","server_port":443},{"type":"selector","tag":"proxy","outbounds":["node-a"],"default":"node-a"},{"type":"direct","tag":"直连"}],"route":{"final":"proxy"}}"#,
            )
            .unwrap();
        state.store.set_active("p1").unwrap();

        assert_eq!(underlay_tag(&state, "").as_deref(), Some("直连"));
    }

    #[test]
    fn the_underlay_tag_is_none_when_there_is_no_config() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::state::AppState::for_tests(dir.path().to_path_buf());

        assert!(underlay_tag(&state, "").is_none());
    }

    /// 配置里没有直连出口（例如全走节点的导入配置）：不猜一个 tag 出来，
    /// 探活退回原来的判定。
    #[test]
    fn the_underlay_tag_is_none_without_a_direct_outbound() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::state::AppState::for_tests(dir.path().to_path_buf());
        state
            .store
            .upsert(&crate::models::Profile {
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
                current_node: None,
            })
            .unwrap();
        state
            .store
            .write_raw(
                "p1",
                r#"{"outbounds":[{"type":"vless","tag":"node-a","server":"a.example.com","server_port":443},{"type":"selector","tag":"proxy","outbounds":["node-a"],"default":"node-a"}],"route":{"final":"proxy"}}"#,
            )
            .unwrap();
        state.store.set_active("p1").unwrap();

        assert!(underlay_tag(&state, "").is_none());
    }
}
