use tauri::{Emitter, Manager};

mod app_location;
pub mod app_settings;
pub mod assemble;
pub mod autostart;
pub mod autosync;
pub mod commands;
pub mod connection;
pub mod data_paths;
pub mod error;
pub mod fetch;
pub mod fsutil;
pub mod health;
pub mod kernel_check;
pub mod lifecycle;
pub mod logging;
pub mod models;
pub mod platform;
pub mod probe_kernel;
pub mod proxy;
pub mod proxy_ports;
pub mod proxy_runtime;
pub mod secrets;
pub mod settings;
pub mod speed;
pub mod state;
pub mod store;
pub mod subscription_url;
pub mod update;
pub mod wake;
mod tun_identity;

// 看门狗二进制与 App 共用同一份源码；`guard.rs` 里写的是 `crate::lease` /
// `crate::recovery`（bin 里它们就在 crate 根），这里保持一致。
pub use proxy::{lease, macos_wire, recovery};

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
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            // 身份最先注入：连接路径一碰 TUN 就会读它。
            tun_identity::install();
            let data_dir = app
                .path()
                .app_data_dir()
                .map_err(|error| format!("无法定位应用数据目录：{error}"))?;
            // 日志尽早装上，后面的启动事件才进得了文件。
            let log_path = logging::init(&data_dir);
            log::info!(
                "veyl-cli 启动 version={} log={}",
                env!("CARGO_PKG_VERSION"),
                log_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "（未启用）".into())
            );
            log_app_location();
            // 上次开着自启、APP 又被移动过：把登录项指向当前位置。
            autostart::repair(app.handle());
            let service = app.config().identifier.clone();
            // 代理模式以当前用户身份跑随包内核；路径在 .app 的 Resources 下。
            let resource_dir = app
                .path()
                .resource_dir()
                .map_err(|error| format!("无法定位资源目录：{error}"))?;
            let sing_box = resource_dir
                .join("runtime")
                .join(crate::platform::RUNTIME_BINARY_NAME);
            let state = state::AppState::new(data_dir, &service, sing_box)?;
            {
                // 连接状态一变就推给界面；命令层不再各自发事件。
                let handle = app.handle().clone();
                // 只在「从别的状态进入已连接」时补一次订阅刷新：启动时没有网络
                // 而失败的配置，要在连上之后补同步回来。只重试失败的那些。
                let was_connected = std::sync::atomic::AtomicBool::new(false);
                state.connection.set_observer(std::sync::Arc::new(move |snapshot| {
                    let _ = handle.emit("connection-changed", snapshot.clone());
                    // 菜单栏与界面同源：同一个快照推图标与菜单可用状态。
                    lifecycle::apply_tray_state(&handle, lifecycle::tray_state_of(&snapshot.state));
                    lifecycle::apply_menu_state(&handle, &snapshot.state);

                    let connected = matches!(
                        &snapshot.state,
                        connection::ConnectionState::Connected { .. }
                    );
                    if !connected {
                        was_connected.store(false, std::sync::atomic::Ordering::SeqCst);
                    } else if !was_connected.swap(true, std::sync::atomic::Ordering::SeqCst) {
                        let handle = handle.clone();
                        tauri::async_runtime::spawn(async move {
                            // 刚连上时路由 / DNS 还在收尾：等几秒再补刷，
                            // 否则请求立刻失败，反而把一条健康的订阅写成 Failed。
                            tokio::time::sleep(crate::autosync::SETTLE_BEFORE_RETRY).await;
                            crate::autosync::retry_failed(&handle).await;
                        });
                    }
                }));
            }
            {
                // 连接中的上/下行速率，前端 hero 读数行用。
                let handle = app.handle().clone();
                state.connection.set_traffic_observer(std::sync::Arc::new(
                    move |traffic| {
                        let _ = handle.emit("traffic-changed", traffic);
                    },
                ));
            }
            app.manage(state);

            // 后台检查 helper 构建，并持有 presence 租约（与主 App 同一套
            // HelperUpdater）：包内 helper 比运行中的新时，等隧道断开 5 秒后
            // 静默换新，不在连接中重启。
            app.state::<state::AppState>().helper.spawn_background();

            // 旧版本导入的配置可能停在「未做内核校验」：随包内核现在能找到了，
            // 启动时补检一次，免得详情页一直提示「没有随包内核」。
            {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = handle.state::<state::AppState>();
                    if crate::commands::recheck_unchecked_profiles(&state).await {
                        let _ = handle.emit(crate::commands::EVENT_PROFILES_CHANGED, ());
                    }
                });
            }

            lifecycle::setup_tray(app.handle())?;
            // 冷启动时还没有连接快照，先把菜单摆成「未连接」：否则「断开」会
            // 一直可点，直到第一次状态变化。
            lifecycle::apply_menu_state(app.handle(), &connection::ConnectionState::Idle);

            // 窗口在配置里是 `visible: false`，由这里决定这次要不要露面：
            // 登录项拉起时只进菜单栏，不打扰；其余情况照常显示。
            if autostart::launched_at_login() {
                log::info!("本次由登录项拉起：窗口保持隐藏");
                lifecycle::hide_main_window(app.handle());
            } else {
                lifecycle::show_main_window(app.handle());
            }

            // 上一次 App 没拆干净时，helper 可能还在跑隧道：启动就把状态接过来，
            // 否则界面会显示「未连接」而流量还在隧道里。
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<state::AppState>();
                // 先收尾上次崩溃留下的系统代理与孤儿内核，再接手隧道。
                let first = {
                    let connection = state.connection.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        connection.recover_proxy_on_startup(crate::proxy::Prompt::Never)
                    })
                    .await
                    .unwrap_or_else(|error| Err(format!("启动恢复线程异常：{error}")))
                };
                // 首次用 Never：窗口还没确认可见，不能弹授权框。只有「后台被
                // 管理员拒绝」值得等窗口出来后用 Ask 再问一次；等待与重试的
                // 编排在 lifecycle 里只有一份（单独任务，不挡下面的接手与自动连接）。
                if let Some(error) = first
                    .as_ref()
                    .err()
                    .filter(|error| crate::proxy::recovery_needs_admin_retry(error.as_str()))
                {
                    lifecycle::retry_startup_proxy_recovery(handle.clone(), error.clone());
                }
                // presence 租约由上面的 HelperUpdater 后台线程持有（与主 App
                // 同一套），这里不再单独建一条。
                // 上一次 App 没拆干净时，helper 可能还在跑隧道：把当前配置的
                // id 与原始配置带上，接手的连接才能继续切换模式 / 流量范围。
                let active = {
                    let id = state.store.active_id().ok().flatten();
                    id.and_then(|id| {
                        let raw = state.store.read_raw(&id).ok().flatten()?;
                        Some((id, raw))
                    })
                };
                state.connection.adopt_existing(active).await;

                // FR-9：开了「启动时自动连接」就把当前配置接上。
                // 上面接手的是上次没拆干净的隧道，那种情况不会再连一次。
                if state.settings.auto_connect()
                    && matches!(
                        state.connection.snapshot().state,
                        connection::ConnectionState::Idle
                    )
                    && !state
                        .shutdown_started
                        .load(std::sync::atomic::Ordering::SeqCst)
                {
                    if let Some(id) = state.store.active_id().ok().flatten() {
                        let usable = state
                            .store
                            .get(&id)
                            .ok()
                            .flatten()
                            .map(|profile| profile.node_count > 0)
                            .unwrap_or(false);
                        if usable {
                            log::info!("启动时自动连接 profile={id}");
                            // 登录拉起时窗口是隐藏的，失败只剩托盘图标一个信号；
                            // 日志里补上错误码，排障时才看得出这次连接发生过。
                            if let Err(error) = commands::connect_active(&state).await {
                                log::warn!("启动自动连接失败 code={}", error.code);
                            }
                        }
                    }
                }
            });

            // FR-5：启动后刷新一次订阅，之后每 60 分钟一次。
            autosync::spawn(app.handle().clone());
            // 睡眠唤醒探活：5 秒一跳的墙钟检查，判定到唤醒才真正探活。
            wake::spawn(app.handle().clone());
            // 周期性状态对账：窗口隐藏（定时器被节流）时也保证界面与托盘
            // 跟着后台隧道的真实状态走。
            health::spawn(app.handle().clone());
            // 自动升级：10 秒后静默检查一次；发现新版本后台自动下载，
            // 就绪后由界面提示安装。静默检查只在发布构建里跑：debug 构建
            // 面向开发，不打扰；设置页的手动检查是显式用户操作，不受此限。
            let updates = std::sync::Arc::new(update::UpdateManager::new(app.handle().clone()));
            app.manage(updates.clone());
            if !cfg!(debug_assertions) {
                update::spawn_startup_check(&updates);
            }
            // macOS：不在「应用程序」里运行时，等主窗口可见后引导移到 /Applications
            // 并重开。setup 只在第一实例执行，第二实例不会弹这个框；登录项后台
            // 拉起时由 `spawn_startup_check` 自行跳过。
            app_location::spawn_startup_check(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            commands::profiles_list,
            commands::profiles_active,
            commands::profile_select,
            commands::profile_import_url,
            commands::profile_import_file,
            commands::profile_find_duplicate_file,
            commands::profile_find_duplicate_url,
            commands::profile_refresh,
            commands::profile_rename,
            commands::profile_edit_url,
            commands::profile_set_traffic_scope,
            commands::profile_set_connect_mode,
            commands::nodes_test,
            commands::profile_remove,
            commands::profile_detail,
            commands::connect,
            commands::disconnect,
            commands::connection_status,
            commands::switch_node,
            settings::settings_get,
            settings::settings_set_autostart,
            settings::settings_set_auto_connect,
            settings::settings_open_login_items,
            update::app_update_status,
            update::app_update_check,
            update::app_update_install,
        ])
        .on_window_event(|window, event| {
            // 关窗只隐藏：隧道与进程继续跑，菜单栏还在（技术设计 §3.4）。
            if window.label() != lifecycle::MAIN_WINDOW {
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // 退出流程里的关闭不要拦：否则会挡住 quit 的最后一步。
                let shutting_down = window
                    .app_handle()
                    .state::<state::AppState>()
                    .shutdown_started
                    .load(std::sync::atomic::Ordering::SeqCst);
                if shutting_down {
                    return;
                }
                api.prevent_close();
                lifecycle::hide_main_window(window.app_handle());
            }
        })
        .build(tauri::generate_context!())
        .expect("veyl-cli: failed to build app");

    app.run(|handle, event| match event {
        // Dock 图标只在窗口可见期间存在（隐藏时切了 Accessory，见
        // `hide_main_window`），所以这条通常走不到；保留它是为了将来若改为
        // 常驻 Dock 图标时仍能唤回窗口。
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => lifecycle::show_main_window(handle),

        // 有窗口的生命周期路径会发这个（关窗被我们改成隐藏，所以实际只有
        // `app.exit` 这类程序化退出）。能阻止就阻止，异步把隧道收干净再退。
        tauri::RunEvent::ExitRequested { api, .. } => {
            let already = handle
                .state::<state::AppState>()
                .shutdown_started
                .swap(true, std::sync::atomic::Ordering::SeqCst);
            if already {
                return;
            }
            // 注意：Tauri 在回调返回后立刻 try_recv 取 Prevent，异步清理来不及；
            // 这条路径只用于「先拦住退出」，真正的收尾在下面的 Exit 里同步做。
            eprintln!("veyl-cli: 收到退出请求，先拆隧道");
            api.prevent_exit();
            lifecycle::begin_shutdown(handle);
        }

        // 所有退出路径最后都会走到这里（tao 的 LoopDestroyed）。Cmd-Q 不会先发
        // ExitRequested，所以这里是唯一可靠的位置——必须同步收尾。
        tauri::RunEvent::Exit => {
            eprintln!("veyl-cli: 退出，同步停隧道");
            lifecycle::shutdown_blocking(handle);
        }

        _ => {}
    });
}

/// 启动日志用：当前 App 路径、版本、是否位于「应用程序」。
///
/// 排查时一眼看出用户是不是从 `/Applications` 运行；裸二进制（`tauri dev`）
/// 如实写可执行文件路径并标「不适用」。格式与主客户端一致。
fn log_app_location() {
    let exe = std::env::current_exe().ok();
    let bundle = exe
        .as_deref()
        .and_then(crate::app_location::find_app_bundle);
    let path = bundle.as_deref().or(exe.as_deref());
    let in_applications = match (path, bundle.is_some()) {
        (None, _) => "未知",
        (Some(path), true) => {
            if crate::app_location::needs_relocation_in(path, std::path::Path::new("/Applications"))
            {
                "否"
            } else {
                "是"
            }
        }
        (Some(_), false) => "不适用",
    };
    log::info!(
        "启动 App 路径={} 版本={} 在应用程序={}",
        path.map(|path| path.display().to_string())
            .unwrap_or_else(|| "未知".into()),
        env!("CARGO_PKG_VERSION"),
        in_applications
    );
}
