//! Veyl Android 主 App 的 Rust 核心入口。

use std::path::PathBuf;
use std::sync::Arc;

use tauri::Manager;

use veyl_client_core::models::SpeedSnapshot;
use veyl_client_core::secrets::SecretStore;
use veyl_client_core::service::{HttpFetcher, Service};
use veyl_client_core::store::Store;
use veyl_client_core::tunnel::{Tunnel, TunnelHost, TunnelStatusUpdate};

// `pub mod` 与 iOS 保持同形：host / commands 的项在桌面构建里也不会被判成 dead code。
pub mod commands;
pub mod host;

/// Tauri 在 Android 上的 `app_data_dir()` 是应用私有目录；再拼 `veyl`。
const DATA_DIR_NAME: &str = "veyl";

/// 流量范围注入的选择器 tag；两端各用一个，避免共享配置里撞名。
const SCOPE_SELECTOR_TAG: &str = "veyl-android-local";

/// Android 上跳过 C/C++ 终止器的进程退出；场景见 `run` 里的说明。
#[cfg(target_os = "android")]
extern "C" {
    fn _exit(code: std::os::raw::c_int) -> !;
}

fn data_dir_from(app_data_dir: PathBuf) -> PathBuf {
    app_data_dir.join(DATA_DIR_NAME)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_veyl_tunnel::init())
        .setup(|app| {
            let data_dir = data_dir_from(app.path().app_data_dir()?);
            let store = Store::new(&data_dir)?;
            // 第一次 list 之前对账：孤儿目录、残留临时文件与失效的 active_id。
            store.recover()?;

            #[cfg(target_os = "android")]
            let (tunnel_host, secrets, status_rx, speed_rx): (
                Arc<dyn TunnelHost>,
                Arc<dyn SecretStore>,
                Option<tokio::sync::mpsc::UnboundedReceiver<TunnelStatusUpdate>>,
                Option<tokio::sync::mpsc::UnboundedReceiver<SpeedSnapshot>>,
            ) = {
                let bridge = Arc::new(host::TauriBridge::new(app.handle().clone()));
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

            #[cfg(not(target_os = "android"))]
            let (tunnel_host, secrets, status_rx, speed_rx): (
                Arc<dyn TunnelHost>,
                Arc<dyn SecretStore>,
                Option<tokio::sync::mpsc::UnboundedReceiver<TunnelStatusUpdate>>,
                Option<tokio::sync::mpsc::UnboundedReceiver<SpeedSnapshot>>,
            ) = (
                Arc::new(veyl_client_core::tunnel::UnsupportedTunnelHost),
                Arc::new(veyl_client_core::secrets::UnsupportedSecretStore),
                None,
                None,
            );

            let tunnel = Tunnel::new(
                tunnel_host,
                Arc::new(veyl_client_core::tunnel::SystemClock),
                Arc::new(commands::TauriConnectionEvents {
                    app: app.handle().clone(),
                }),
            );
            let service = Arc::new(
                Service::with_tunnel(
                    store,
                    secrets,
                    Arc::new(HttpFetcher::new(concat!(
                        "veyl-android/",
                        env!("CARGO_PKG_VERSION")
                    ))),
                    tunnel,
                    SCOPE_SELECTOR_TAG,
                )
                .with_speed_events(Arc::new(commands::TauriSpeedEvents {
                    app: app.handle().clone(),
                })),
            );

            // Kotlin 从 statusChannel 推送状态；串行消费，避免乱序事件把新状态盖回旧状态。
            #[cfg(target_os = "android")]
            if let Some(mut status_rx) = status_rx {
                let worker_service = service.clone();
                tauri::async_runtime::spawn(async move {
                    while let Some(status) = status_rx.recv().await {
                        worker_service.apply_tunnel_status(status).await;
                    }
                });
            }
            #[cfg(not(target_os = "android"))]
            let _ = status_rx;

            // 宿主落盘的测速结果经 speedChannel 推来；按配置缓存并发 `speeds-changed`。
            #[cfg(target_os = "android")]
            if let Some(mut speed_rx) = speed_rx {
                let worker_service = service.clone();
                tauri::async_runtime::spawn(async move {
                    while let Some(snapshot) = speed_rx.recv().await {
                        worker_service.apply_speed_snapshot(snapshot);
                    }
                });
            }
            #[cfg(not(target_os = "android"))]
            let _ = speed_rx;

            // 启动时先对账，避免内存快照与 VpnService 的真实状态不一致。
            let startup_service = service.clone();
            tauri::async_runtime::spawn(async move {
                let _ = startup_service.reconcile_connection().await;
            });

            app.manage(commands::AppState { service });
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
            commands::notification_permission,
            commands::open_notification_settings,
            commands::open_privacy_policy,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    #[cfg(target_os = "android")]
    {
        // tao 在最后一个窗口销毁后调用 std::process::exit(0)。进程里还有 libbox（Go）
        // 与 WebView / HWUI（Chromium）线程，exit 的 C/C++ 终止器会和它们竞争已销毁的
        // pthread mutex：真机（SM-F711U1 / Android 14）实测打出 FORTIFY abort。
        // 改用 _exit：进程即将消失，Android 不依赖这些析构。
        let exit_code = app.run_return(|_, _| {});
        unsafe { _exit(exit_code) }
    }

    #[cfg(not(target_os = "android"))]
    app.run(|_, _| {});
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_is_the_veyl_subdirectory_of_app_data() {
        assert_eq!(
            data_dir_from(PathBuf::from("/data/user/0/org.dessage.veyl.android")),
            PathBuf::from("/data/user/0/org.dessage.veyl.android/veyl")
        );
    }
}
