package xyz.dessage.veyl.tunnel

import android.app.Activity
import android.net.VpnService
import android.util.Log
import androidx.activity.result.ActivityResult
import androidx.core.content.ContextCompat
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

@TauriPlugin
class VeylTunnelPlugin(private val activity: Activity) : Plugin(activity) {
    companion object {
        private const val TAG = "VeylTunnelPlugin"
    }

    @Command
    fun ping(invoke: Invoke) {
        invoke.resolveObject("pong")
    }

    /** A0 调试入口：读 files/veyl-dev-profile.json 并启动 VpnService。 */
    @Command
    fun devStart(invoke: Invoke) {
        val context = activity.applicationContext
        val profile = File(context.filesDir, VeylVpnService.DEV_PROFILE_NAME)
        if (!profile.isFile) {
            invoke.reject(
                "缺少 ${VeylVpnService.DEV_PROFILE_NAME}：先把配置推送到 files/${VeylVpnService.DEV_PROFILE_NAME}",
                "NO_PROFILE",
            )
            return
        }

        val consent = try {
            VpnService.prepare(context)
        } catch (t: Throwable) {
            invoke.reject("VPN 权限检查失败：${t.message}", "VPN_PREPARE")
            return
        }
        if (consent != null) {
            startActivityForResult(invoke, consent, "onVpnPermissionResult")
            return
        }
        startTunnel(invoke)
    }

    @ActivityCallback
    fun onVpnPermissionResult(invoke: Invoke, result: ActivityResult) {
        if (result.resultCode == Activity.RESULT_OK) {
            startTunnel(invoke)
        } else {
            invoke.reject("VPN 授权被拒绝", "VPN_PERMISSION_DENIED")
        }
    }

    @Command
    fun devStop(invoke: Invoke) {
        val context = activity.applicationContext
        try {
            context.startService(VeylVpnService.stopIntent(context))
            invoke.resolveObject("stopping")
        } catch (t: Throwable) {
            Log.e(TAG, "devStop failed", t)
            invoke.reject("停止隧道失败：${t.message}", "STOP_FAILED")
        }
    }

    /** 供 A0 调试卡轮询；A1-3 会换成正式的 `tunnelStatus`。 */
    @Command
    fun devStatus(invoke: Invoke) {
        val status = TunnelRuntime.status
        val legacy = when (status.state) {
            ConnectionState.CONNECTING -> "STARTING"
            ConnectionState.CONNECTED -> "RUNNING"
            ConnectionState.DISCONNECTING -> "STOPPING"
            ConnectionState.FAILED -> "FAILED"
            ConnectionState.IDLE -> "IDLE"
        }
        val result = JSObject()
        result.put("state", legacy)
        result.put("wireState", status.state.wire)
        result.put("substate", status.substate?.wire ?: "")
        result.put("lastError", status.error?.message ?: "")
        invoke.resolve(result)
    }

    private fun startTunnel(invoke: Invoke) {
        val context = activity.applicationContext
        try {
            ContextCompat.startForegroundService(context, VeylVpnService.startIntent(context))
            invoke.resolveObject("starting")
        } catch (t: Throwable) {
            Log.e(TAG, "devStart failed", t)
            invoke.reject("启动隧道失败：${t.message}", "START_FAILED")
        }
    }
}
