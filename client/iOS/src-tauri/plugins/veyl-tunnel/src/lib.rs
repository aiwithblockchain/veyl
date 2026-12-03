use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime, State,
};

#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_veyl_tunnel);

struct VeylTunnel<R: Runtime> {
    #[cfg(target_os = "ios")]
    handle: tauri::plugin::PluginHandle<R>,
    #[cfg(not(target_os = "ios"))]
    _marker: std::marker::PhantomData<fn() -> R>,
}

// 桥接自检：Rust 调 Swift 的 tunnelPing，确认移动插件通道可用。
#[tauri::command]
async fn ping<R: Runtime>(
    _app: tauri::AppHandle<R>,
    state: State<'_, VeylTunnel<R>>,
) -> Result<String, String> {
    #[cfg(target_os = "ios")]
    {
        state
            .handle
            .run_mobile_plugin_async::<String>("tunnelPing", ())
            .await
            .map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = state;
        Ok("pong (desktop stub)".to_string())
    }
}

/// 桥接自检（I0 验证用）：从任意位置取插件状态并调用 Swift tunnelPing。
pub fn debug_ping<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<String, String> {
    debug_call(app, "tunnelPing", serde_json::Value::Null)?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "unexpected ping response".to_string())
}

/// 通用移动端命令自检：返回 Swift 解析后的 JSON。
pub fn debug_call<R: Runtime>(
    app: &tauri::AppHandle<R>,
    command: &str,
    payload: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let state = app.state::<VeylTunnel<R>>();
    #[cfg(target_os = "ios")]
    {
        state
            .handle
            .run_mobile_plugin::<serde_json::Value>(command, payload)
            .map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (state, command, payload);
        Ok(serde_json::json!("pong (desktop stub)"))
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("veyl-tunnel")
        .setup(|app, api| {
            #[cfg(not(target_os = "ios"))]
            let _ = &api;
            #[cfg(target_os = "ios")]
            let handle = api.register_ios_plugin(init_plugin_veyl_tunnel)?;
            let state: VeylTunnel<R> = VeylTunnel {
                #[cfg(target_os = "ios")]
                handle,
                #[cfg(not(target_os = "ios"))]
                _marker: std::marker::PhantomData,
            };
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![ping])
        .build()
}
