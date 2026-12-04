use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime,
};

#[cfg(target_os = "android")]
use tauri::plugin::PluginHandle;

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "xyz.dessage.veyl.tunnel";

/// 插件句柄。Android 上持有通往 Kotlin `VeylTunnelPlugin` 的通道。
pub struct VeylTunnel<R: Runtime> {
    #[cfg(target_os = "android")]
    handle: PluginHandle<R>,
    #[cfg(not(target_os = "android"))]
    // `fn() -> R` 让 marker 与原类型脱钩，保证非 Android 目标上 VeylTunnel<R> 也是 Send + Sync。
    _marker: std::marker::PhantomData<fn() -> R>,
}

#[cfg(target_os = "android")]
fn run_mobile_command<R: Runtime>(
    tunnel: &VeylTunnel<R>,
    command: &str,
) -> Result<String, String> {
    tunnel
        .handle
        .run_mobile_plugin::<String>(command, ())
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "android")]
fn run_mobile_value<R: Runtime>(
    tunnel: &VeylTunnel<R>,
    command: &str,
) -> Result<serde_json::Value, String> {
    tunnel
        .handle
        .run_mobile_plugin::<serde_json::Value>(command, ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn ping<R: Runtime>(
    _app: tauri::AppHandle<R>,
    tunnel: tauri::State<'_, VeylTunnel<R>>,
) -> Result<String, String> {
    #[cfg(target_os = "android")]
    {
        run_mobile_command(&tunnel, "ping")
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = tunnel;
        Err("veyl-tunnel: ping 仅支持 Android".to_string())
    }
}

#[tauri::command]
fn dev_start<R: Runtime>(
    _app: tauri::AppHandle<R>,
    tunnel: tauri::State<'_, VeylTunnel<R>>,
) -> Result<String, String> {
    #[cfg(target_os = "android")]
    {
        run_mobile_command(&tunnel, "devStart")
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = tunnel;
        Err("veyl-tunnel: devStart 仅支持 Android".to_string())
    }
}

#[tauri::command]
fn dev_stop<R: Runtime>(
    _app: tauri::AppHandle<R>,
    tunnel: tauri::State<'_, VeylTunnel<R>>,
) -> Result<String, String> {
    #[cfg(target_os = "android")]
    {
        run_mobile_command(&tunnel, "devStop")
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = tunnel;
        Err("veyl-tunnel: devStop 仅支持 Android".to_string())
    }
}

#[tauri::command]
fn dev_status<R: Runtime>(
    _app: tauri::AppHandle<R>,
    tunnel: tauri::State<'_, VeylTunnel<R>>,
) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "android")]
    {
        run_mobile_value(&tunnel, "devStatus")
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = tunnel;
        Err("veyl-tunnel: devStatus 仅支持 Android".to_string())
    }
}

/// 通用移动端命令入口：返回 Kotlin 解析后的 JSON。
///
/// 只暴露「按命令名调用」，`VeylTunnel.handle` 保持私有；这是 Rust→Kotlin，
/// 不经过 ACL（ACL 只约束 JS→Rust 命令）。
pub fn debug_call<R: Runtime>(
    app: &tauri::AppHandle<R>,
    command: &str,
    payload: impl serde::Serialize,
) -> Result<serde_json::Value, String> {
    use tauri::Manager;
    let state = app.state::<VeylTunnel<R>>();
    #[cfg(target_os = "android")]
    {
        state
            .handle
            .run_mobile_plugin::<serde_json::Value>(command, payload)
            .map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (state, command, payload);
        Err("veyl-tunnel: 仅支持 Android".to_string())
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::<R>::new("veyl-tunnel")
        .invoke_handler(tauri::generate_handler![
            ping,
            dev_start,
            dev_stop,
            dev_status
        ])
        .setup(|app, api| {
            use tauri::Manager;
            #[cfg(target_os = "android")]
            {
                let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "VeylTunnelPlugin")?;
                app.manage(VeylTunnel { handle });
            }
            #[cfg(not(target_os = "android"))]
            {
                let _ = api;
                app.manage(VeylTunnel {
                    _marker: std::marker::PhantomData::<fn() -> R>,
                });
            }
            Ok(())
        })
        .build()
}
