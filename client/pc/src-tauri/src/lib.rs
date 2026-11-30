use tauri::{Emitter, Manager};

pub mod assemble;
pub mod commands;
pub mod connection;
pub mod error;
pub mod fetch;
pub mod fsutil;
pub mod kernel_check;
pub mod lifecycle;
pub mod models;
pub mod platform;
pub mod secrets;
pub mod state;
pub mod store;
pub mod subscription_url;
mod tun_identity;

#[derive(serde::Serialize)]
struct AppInfo {
    name: &'static str,
    version: &'static str,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        name: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
    }
}

pub fn run() {
    let app = tauri::Builder::default()
        // 单实例插件必须第一个注册：它的 setup 在 build 阶段跑，第二个实例
        // 要在用户代码之前就退出去。
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            lifecycle::show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // 身份最先注入：连接路径一碰 TUN 就会读它。
            tun_identity::install();
            let data_dir = app
                .path()
                .app_data_dir()
                .map_err(|error| format!("无法定位应用数据目录：{error}"))?;
            let service = app.config().identifier.clone();
            let state = state::AppState::new(data_dir, &service)?;
            {
                // 连接状态一变就推给界面；命令层不再各自发事件。
                let handle = app.handle().clone();
                state.connection.set_observer(std::sync::Arc::new(move |snapshot| {
                    let _ = handle.emit("connection-changed", snapshot.clone());
                    // 菜单栏图标与界面同源：同一个快照推两处。
                    lifecycle::apply_tray_state(&handle, lifecycle::tray_state_of(&snapshot.state));
                }));
            }
            app.manage(state);

            lifecycle::setup_tray(app.handle())?;

            // 上一次 App 没拆干净时，helper 可能还在跑隧道：启动就把状态接过来，
            // 否则界面会显示「未连接」而流量还在隧道里。
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<state::AppState>();
                // 先挂上 presence 租约：即便进程被强杀，helper 也会在宽限期后
                // 停掉隧道；再去接手可能已经在跑的隧道。
                {
                    let connection = state.connection.clone();
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        connection.hold_presence_lease();
                    })
                    .await;
                }
                state.connection.adopt_existing().await;
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            commands::profiles_list,
            commands::profiles_active,
            commands::profile_select,
            commands::profile_import_url,
            commands::profile_import_file,
            commands::profile_refresh,
            commands::profile_rename,
            commands::profile_remove,
            commands::profile_detail,
            commands::connect,
            commands::disconnect,
            commands::connection_status,
            commands::switch_node,
        ])
        .on_window_event(|window, event| {
            // 关窗只隐藏：隧道与进程继续跑，菜单栏还在（技术设计 §3.4）。
            if window.label() != lifecycle::MAIN_WINDOW {
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                lifecycle::hide_main_window(window.app_handle());
            }
        })
        .build(tauri::generate_context!())
        .expect("veyl-cli: failed to build app");

    app.run(|handle, event| {
        // macOS 上点 Dock 图标唤回：窗口被关掉（其实是隐藏）时重新显示。
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen {
            has_visible_windows,
            ..
        } = event
        {
            if !has_visible_windows {
                lifecycle::show_main_window(handle);
            }
        }

        // 显式退出/关窗退出前先拆隧道：关掉进程却留着隧道是最坏的一种「已断开」。
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            let already = handle
                .state::<state::AppState>()
                .shutdown_started
                .swap(true, std::sync::atomic::Ordering::SeqCst);
            if already {
                return;
            }
            api.prevent_exit();
            lifecycle::begin_shutdown(handle);
        }
    });
}
