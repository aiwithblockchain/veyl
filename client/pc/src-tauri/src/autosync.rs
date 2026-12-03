//! 订阅自动更新（FR-5）：启动时刷新一次，运行期每 60 分钟再刷新。
//!
//! 与手动刷新走同一条 `commands::refresh`：失败保留旧配置并标记
//! （`sync_state = failed`），401 标记 `unauthorized` 并停止该配置的自动刷新。
//! 文件来源不参与（`sync_state` 固定 `never`）。
//!
//! 「前台」指进程在跑：窗口隐藏到菜单栏时定时器照常工作，CA-6 才是对的。

use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use crate::models::{Profile, ProfileSource, SyncState};
use crate::state::AppState;

pub const AUTO_SYNC_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// 启动后稍等再同步：先把隧道接手、窗口与菜单摆好，再去动网络。
const STARTUP_DELAY: Duration = Duration::from_secs(3);

/// 哪些配置参与自动更新：订阅来源，且没有被判为令牌失效。
pub fn should_auto_sync(profile: &Profile) -> bool {
    matches!(profile.source, ProfileSource::Subscription { .. })
        && profile.sync_state != SyncState::Unauthorized
}

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(STARTUP_DELAY).await;
        sync_once(&app).await;

        let mut ticker = tokio::time::interval(AUTO_SYNC_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // interval 的第一次 tick 立即返回；启动那次已经做过，跳过它。
        ticker.tick().await;
        loop {
            ticker.tick().await;
            sync_once(&app).await;
        }
    });
}

/// 刷新所有该刷新的订阅。串行执行：一轮没跑完不会叠上一轮。
pub async fn sync_once(app: &AppHandle) {
    sync_matching(app, |_| true).await;
}

/// 连上之后补刷：只重试上次标记为失败的配置（启动时还没网的那种）。
///
/// 不要顺手刷健康的配置——刚连上时路由、DNS 还在收尾，这时候打接口很容易
/// 失败，反而把一条好好的订阅写成 Failed（真机 16:30 撞到过）。
pub async fn retry_failed(app: &AppHandle) {
    sync_matching(app, should_retry).await;
}

fn should_retry(profile: &Profile) -> bool {
    profile.sync_state == SyncState::Failed
}

async fn sync_matching(app: &AppHandle, keep: impl Fn(&Profile) -> bool) {
    let state = app.state::<AppState>();
    if state
        .shutdown_started
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return;
    }
    let profiles = match state.store.list() {
        Ok(list) => list,
        Err(error) => {
            log::warn!("自动同步读不到配置列表：{error}");
            return;
        }
    };

    for profile in profiles
        .into_iter()
        .filter(should_auto_sync)
        .filter(|profile| keep(profile))
    {
        match crate::commands::refresh(&state, &profile.id).await {
            Ok(updated) => {
                log::info!(
                    "自动刷新订阅 profile={} nodes={} state={:?}",
                    updated.id,
                    updated.node_count,
                    updated.sync_state
                );
                let _ = app.emit("sync-changed", updated);
            }
            Err(error) => {
                // 拉取/校验失败已在 refresh 里 mark_sync；到这里的都是命令层错误
                // （配置刚被删、退出中）。
                log::warn!("自动刷新失败 profile={} code={}", profile.id, error.code);
            }
        }
        if state
            .shutdown_started
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::KernelCheck;

    fn profile(source: ProfileSource, sync_state: SyncState) -> Profile {
        Profile {
            id: "p1".into(),
            name: "配置一".into(),
            source,
            node_count: 1,
            last_synced_at: None,
            sync_state,
            sync_error: None,
            created_at: 0,
            kernel_check: KernelCheck::Passed,
            connect_mode: crate::models::ConnectMode::Tun,
            traffic_scope: crate::models::TrafficScope::Smart,
            current_node: None,
        }
    }

    #[test]
    fn only_live_subscriptions_are_refreshed() {
        let subscription = ProfileSource::Subscription {
            host: "vpn.example.com".into(),
        };
        assert!(should_auto_sync(&profile(subscription.clone(), SyncState::Ok)));
        assert!(should_auto_sync(&profile(subscription.clone(), SyncState::Failed)));
        // 令牌失效后不再自动打接口，等用户重新导入。
        assert!(!should_auto_sync(&profile(
            subscription,
            SyncState::Unauthorized
        )));
        assert!(!should_auto_sync(&profile(
            ProfileSource::File {
                path: "profiles/p1/raw.json".into(),
                name: "mine.json".into(),
            },
            SyncState::Never,
        )));
    }

    /// 连上之后只补刷失败的：健康的配置不该被路由/ DNS 收尾窗口里的请求拖坏。
    #[test]
    fn only_failed_profiles_are_retried_after_connecting() {
        let subscription = ProfileSource::Subscription {
            host: "vpn.example.com".into(),
        };
        assert!(should_retry(&profile(
            subscription.clone(),
            SyncState::Failed
        )));
        assert!(!should_retry(&profile(subscription.clone(), SyncState::Ok)));
        assert!(!should_retry(&profile(
            subscription,
            SyncState::Unauthorized
        )));
    }

    #[test]
    fn the_cycle_is_one_hour() {
        assert_eq!(AUTO_SYNC_INTERVAL, Duration::from_secs(3600));
    }
}
