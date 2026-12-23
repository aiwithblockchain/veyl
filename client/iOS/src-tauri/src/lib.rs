//! Veyl iOS 主 App 的 Rust 核心入口。

use std::path::PathBuf;
use std::sync::Arc;

use tauri::Manager;

use crate::commands::AppState;
use crate::service::{HttpFetcher, Service};
use crate::store::Store;

#[cfg(not(target_os = "ios"))]
use crate::secrets::UnsupportedSecretStore;

// `models` / `subscription_url` / `fetch` / `store` / `assemble` / `secrets` / `tunnel`
// / `service` 已移到 crates/veyl-client-core；同名文件只做转发，模块路径与 mod
// 声明保持不变。`mobile` 只剩 iOS 的 Tauri 桥，其余模块仍在本 crate。
pub mod assemble;
pub mod commands;
pub mod fetch;
pub mod mobile;
pub mod models;
pub mod secrets;
pub mod service;
pub mod store;
pub mod subscription_url;
pub mod tunnel;

/// iOS 上 Tauri 的 `app_data_dir()` 是 `Library/Application Support/org.dessage.veyl.ios`；
/// 再拼 `veyl` 得到 `Library/Application Support/org.dessage.veyl.ios/veyl/`。
/// 配置与令牌在主 App 沙盒；扩展只读 App Group `group.org.dessage.veyl.ios` 的 `Library/veyl/config.json`
/// （1.0.4 及更早为组根 `veyl/config.json`，两端读取时自动迁移）。
/// **I0 需在真机包的产物里核对一次实际路径。**
const DATA_DIR_NAME: &str = "veyl";

/// 流量范围注入的选择器 tag；两端各用一个，避免共享配置里撞名。
const SCOPE_SELECTOR_TAG: &str = "veyl-ios-local";

fn data_dir_from(app_data_dir: PathBuf) -> PathBuf {
    app_data_dir.join(DATA_DIR_NAME)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(veyl_tunnel::init())
        .setup(|app| {
            let data_dir = data_dir_from(app.path().app_data_dir()?);
            let store = Store::new(&data_dir)?;
            // 第一次 list 之前对账：孤儿目录、残留临时文件与失效的 active_id。
            store.recover()?;

            #[cfg(target_os = "ios")]
            let (tunnel_host, secrets, status_rx, speed_rx): (
                Arc<dyn crate::tunnel::TunnelHost>,
                Arc<dyn crate::secrets::SecretStore>,
                Option<tokio::sync::mpsc::UnboundedReceiver<crate::tunnel::TunnelStatusUpdate>>,
                Option<tokio::sync::mpsc::UnboundedReceiver<crate::models::SpeedSnapshot>>,
            ) = {
                let bridge = Arc::new(crate::mobile::TauriBridge::new(app.handle().clone()));
                let (status_tx, status_rx) = tokio::sync::mpsc::unbounded_channel();
                let (speed_tx, speed_rx) = tokio::sync::mpsc::unbounded_channel();
                (
                    Arc::new(veyl_client_core::bridge::MobileTunnelHost::new(
                        bridge.clone(),
                        status_tx,
                        speed_tx,
                    )),
                    Arc::new(veyl_client_core::bridge::MobileSecretStore::new(bridge)),
                    Some(status_rx),
                    Some(speed_rx),
                )
            };

            #[cfg(not(target_os = "ios"))]
            let (tunnel_host, secrets, status_rx, speed_rx): (
                Arc<dyn crate::tunnel::TunnelHost>,
                Arc<dyn crate::secrets::SecretStore>,
                Option<tokio::sync::mpsc::UnboundedReceiver<crate::tunnel::TunnelStatusUpdate>>,
                Option<tokio::sync::mpsc::UnboundedReceiver<crate::models::SpeedSnapshot>>,
            ) = (
                Arc::new(crate::tunnel::UnsupportedTunnelHost),
                Arc::new(UnsupportedSecretStore),
                None,
                None,
            );

            let tunnel = crate::tunnel::Tunnel::new(
                tunnel_host,
                Arc::new(crate::tunnel::SystemClock),
                Arc::new(commands::TauriConnectionEvents {
                    app: app.handle().clone(),
                }),
            );
            let service = Arc::new(
                Service::with_tunnel(
                    store,
                    secrets,
                    Arc::new(HttpFetcher::new(concat!(
                        "veyl-ios/",
                        env!("CARGO_PKG_VERSION")
                    ))),
                    tunnel,
                    SCOPE_SELECTOR_TAG,
                )
                .with_speed_events(Arc::new(commands::TauriSpeedEvents {
                    app: app.handle().clone(),
                })),
            );

            // Swift 从 statusChannel 推送状态；串行消费，避免乱序事件把新状态盖回旧状态。
            #[cfg(target_os = "ios")]
            if let Some(mut status_rx) = status_rx {
                let worker_service = service.clone();
                tauri::async_runtime::spawn(async move {
                    while let Some(status) = status_rx.recv().await {
                        worker_service.apply_tunnel_status(status).await;
                    }
                });
            }
            #[cfg(not(target_os = "ios"))]
            let _ = status_rx;

            // 扩展落盘的测速结果经 speedChannel 推来；按配置缓存并发 `speeds-changed`。
            #[cfg(target_os = "ios")]
            if let Some(mut speed_rx) = speed_rx {
                let worker_service = service.clone();
                tauri::async_runtime::spawn(async move {
                    while let Some(snapshot) = speed_rx.recv().await {
                        worker_service.apply_speed_snapshot(snapshot);
                    }
                });
            }
            #[cfg(not(target_os = "ios"))]
            let _ = speed_rx;

            // 启动时先对账，避免内存快照与 NE 的真实状态不一致。
            let startup_service = service.clone();
            tauri::async_runtime::spawn(async move {
                let _ = startup_service.reconcile_connection().await;
            });

            app.manage(AppState { service });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::profiles_list,
            commands::profiles_active,
            commands::profile_nodes,
            commands::profile_import_url,
            commands::profile_select,
            commands::profile_remove,
            commands::profile_rename,
            commands::profile_refresh,
            commands::connect,
            commands::disconnect,
            commands::switch_node,
            commands::connection_status,
            commands::speed_test,
            commands::connection_speeds,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_is_the_veyl_subdirectory_of_app_data() {
        assert_eq!(
            data_dir_from(PathBuf::from(
                "/Library/Application Support/org.dessage.veyl.ios"
            )),
            PathBuf::from("/Library/Application Support/org.dessage.veyl.ios/veyl")
        );
    }
}
