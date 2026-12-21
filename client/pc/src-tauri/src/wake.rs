//! 睡眠唤醒后的隧道自检：墙钟跳跃判定唤醒，探活与恢复见后续任务。

use std::future::Future;
use std::pin::Pin;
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

/// 底层链路不通之后观望多久、多久探一次，以及探通后补刷前的收尾延迟。
#[derive(Clone, Copy, Debug)]
pub struct UnderlayWatch {
    pub interval: Duration,
    pub limit: Duration,
    pub settle: Duration,
}

/// 生产取值：10 秒探一次、最久 5 分钟；探通后按连接边沿同一个收尾延迟再补刷。
pub const UNDERLAY_WATCH: UnderlayWatch = UnderlayWatch {
    interval: Duration::from_secs(10),
    limit: Duration::from_secs(5 * 60),
    settle: crate::autosync::SETTLE_BEFORE_RETRY,
};

/// 观察循环的三样注入件：守卫、探测、补刷。生产那三个在 `on_wake` 里装，测试装脚本。
pub struct WatchHooks<'a> {
    pub should_continue: Box<dyn Fn() -> bool + Send + Sync + 'a>,
    pub probe: Box<dyn Fn() -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> + Send + Sync + 'a>,
    pub retry: Box<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> + Send + Sync + 'a>,
}

/// 一次观察的结局。
#[derive(Debug, PartialEq, Eq)]
pub enum WatchOutcome {
    /// 探通并已补刷一次。
    Recovered,
    /// 窗口到顶仍未通：交给 60 分钟那一轮。
    TimedOut,
    /// 进程在退出、或连接已经换了：本次观察作废。
    Stale,
}

/// 底层不通之后接着测**同一条判据**（内核直连出口），探通就把失败的订阅补刷一次。
///
/// 判据一个字不改，改的只是观察的时间跨度：从「唤醒时测一次」变成「测到不通之后接着测」。
/// 上限防的是「一直没网时无限重试」；`should_continue` 收「退出中」与「连接已换」两条守卫。
pub async fn watch_underlay_recovery(hooks: WatchHooks<'_>, watch: UnderlayWatch) -> WatchOutcome {
    let started = tokio::time::Instant::now();
    loop {
        if !(hooks.should_continue)() {
            return WatchOutcome::Stale;
        }
        if started.elapsed() >= watch.limit {
            log::info!(
                "底层链路观察：{:?} 窗口已到，交给定时刷新",
                watch.limit
            );
            return WatchOutcome::TimedOut;
        }
        tokio::time::sleep(watch.interval).await;
        if !(hooks.should_continue)() {
            return WatchOutcome::Stale;
        }
        if !(hooks.probe)().await {
            continue;
        }
        tokio::time::sleep(watch.settle).await;
        log::info!("底层链路恢复：补刷失败的订阅");
        (hooks.retry)().await;
        return WatchOutcome::Recovered;
    }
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
        WakeHealth::UnderlayDown => {
            log::info!("唤醒探活：底层链路未就绪，暂不处置");
            // 但链路回来之后要把上次失败的订阅补刷一次，否则要等到 60 分钟那一轮。
            // `UnderlayDown` 只在直连出口探不通时才会返回，所以这里按构造必有 tag。
            let Some(tag) = underlay else {
                return;
            };
            let any_failed = state
                .store
                .list()
                .map(|profiles| crate::autosync::has_retryable_failed(&profiles))
                .unwrap_or(false);
            let connection = state.connection.clone();
            let app_handle = app.clone();
            watch_underlay_recovery(
                WatchHooks {
                    // 退出中、或用户已经换了／断开了连接（探活开始时那条不在了）：本次观察作废。
                    should_continue: Box::new(|| {
                        !state.shutdown_started.load(std::sync::atomic::Ordering::SeqCst)
                            && same_connection(state, &config_id)
                            && any_failed
                    }),
                    probe: Box::new(move || {
                        let connection = connection.clone();
                        let tag = tag.clone();
                        Box::pin(async move { connection.probe_node_delay(&tag).await.is_ok() })
                    }),
                    retry: Box::new(move || {
                        let app = app_handle.clone();
                        Box::pin(async move { crate::autosync::retry_failed(&app).await })
                    }),
                },
                UNDERLAY_WATCH,
            )
            .await;
        }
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
    use std::sync::atomic::Ordering;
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

    // ---- 底层链路恢复后的观察（specs/2026-12-21-retry-failed-on-underlay-recovery-design.md）----

    /// 脚本化的注入件：探测结果按顺序发，同时数探测与补刷各被调了几次。
    #[derive(Default)]
    struct Script {
        probes: std::sync::Mutex<Vec<bool>>,
        probe_calls: std::sync::atomic::AtomicUsize,
        retry_calls: std::sync::atomic::AtomicUsize,
        guard: std::sync::atomic::AtomicBool,
        lose_guard_after: Option<usize>,
    }

    impl Script {
        fn new(probes: Vec<bool>) -> std::sync::Arc<Self> {
            Self::with_guard(probes, None)
        }

        fn with_guard(probes: Vec<bool>, lose_guard_after: Option<usize>) -> std::sync::Arc<Self> {
            std::sync::Arc::new(Self {
                probes: std::sync::Mutex::new(probes),
                guard: std::sync::atomic::AtomicBool::new(true),
                lose_guard_after,
                ..Self::default()
            })
        }

        fn hooks(self: &std::sync::Arc<Self>) -> WatchHooks<'static> {
            let for_probe = self.clone();
            let for_guard = self.clone();
            let for_retry = self.clone();
            WatchHooks {
                should_continue: Box::new(move || for_guard.guard.load(Ordering::SeqCst)),
                probe: Box::new(move || {
                    let call =
                        for_probe.probe_calls.fetch_add(1, Ordering::SeqCst) + 1;
                    if for_probe.lose_guard_after == Some(call) {
                        for_probe.guard.store(false, Ordering::SeqCst);
                    }
                    let next = for_probe.probes.lock().unwrap().remove(0);
                    Box::pin(async move { next })
                }),
                retry: Box::new(move || {
                    for_retry.retry_calls.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async {})
                }),
            }
        }

        fn probe_calls(&self) -> usize {
            self.probe_calls.load(Ordering::SeqCst)
        }

        fn retry_calls(&self) -> usize {
            self.retry_calls.load(Ordering::SeqCst)
        }

        fn stop(&self) {
            self.guard.store(false, Ordering::SeqCst);
        }
    }

    fn quick(interval_ms: u64, limit_ms: u64) -> UnderlayWatch {
        UnderlayWatch {
            interval: Duration::from_millis(interval_ms),
            limit: Duration::from_millis(limit_ms),
            settle: Duration::from_millis(1),
        }
    }

    #[tokio::test]
    async fn a_failed_refresh_is_retried_once_the_underlay_comes_back() {
        let script = Script::new(vec![false, false, true]);
        assert_eq!(
            watch_underlay_recovery(script.hooks(), quick(5, 500)).await,
            WatchOutcome::Recovered
        );
        assert_eq!(script.probe_calls(), 3);
        assert_eq!(script.retry_calls(), 1);
    }

    #[tokio::test]
    async fn the_underlay_watcher_does_not_start_when_nothing_failed() {
        // 守卫为假＝不该开窗口（生产的守卫还包含「退出中」与「连接已换」两条）。
        let script = Script::new(vec![true, true]);
        script.stop();
        assert_eq!(
            watch_underlay_recovery(script.hooks(), quick(5, 500)).await,
            WatchOutcome::Stale
        );
        assert_eq!(script.probe_calls(), 0);
        assert_eq!(script.retry_calls(), 0);
    }

    #[tokio::test]
    async fn the_watcher_gives_up_after_its_window() {
        let script = Script::new(vec![false; 200]);
        assert_eq!(
            watch_underlay_recovery(script.hooks(), quick(5, 30)).await,
            WatchOutcome::TimedOut
        );
        assert!(script.probe_calls() >= 1);
        assert_eq!(script.retry_calls(), 0);
    }

    #[tokio::test]
    async fn the_watcher_stops_when_the_connection_changes() {
        let script = Script::with_guard(vec![false; 200], Some(2));
        assert_eq!(
            watch_underlay_recovery(script.hooks(), quick(5, 500)).await,
            WatchOutcome::Stale
        );
        assert_eq!(script.retry_calls(), 0);
    }
}
