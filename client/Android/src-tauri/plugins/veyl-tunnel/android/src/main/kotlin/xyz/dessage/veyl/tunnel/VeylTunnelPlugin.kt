package xyz.dessage.veyl.tunnel

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin

@TauriPlugin
class VeylTunnelPlugin(activity: Activity) : Plugin(activity) {
    @Command
    fun ping(invoke: Invoke) {
        invoke.resolveObject("pong")
    }
}
