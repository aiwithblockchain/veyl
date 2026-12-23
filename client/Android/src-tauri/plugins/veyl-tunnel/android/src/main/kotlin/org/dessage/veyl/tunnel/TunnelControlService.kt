package org.dessage.veyl.tunnel

import android.app.ActivityManager
import android.app.Service
import android.content.Intent
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import androidx.core.content.ContextCompat
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.File

/**
 * `:tunnel` 的控制入口：AIDL 命令转发到 TunnelRuntime / CommandBridge，并把状态与
 * 测速快照推给绑定的 UI 回调。只做状态守卫与 Intent 派发，不读不删启动交接文件。
 */
class TunnelControlService : Service() {
    companion object {
        private const val TAG = "VeylTunnelControl"
        private const val MARKER_DIR = "veyl"
        private const val MARKER_FILE = "tunnel-active"

        /** 交给 VeylVpnService ACTION_START 的启动令牌 extra（配置正文仍走 SecretVault 文件）。 */
        const val EXTRA_TOKEN = "org.dessage.veyl.tunnel.extra.TOKEN"
    }

    private data class CallbackSlot(
        val callback: ITunnelCallback,
        val death: IBinder.DeathRecipient,
    )

    private val callbackLock = Any()
    private var callbackSlot: CallbackSlot? = null

    /** 串行化控制命令的状态判定与 Service 派发，避免 tunnelStart/tunnelStop 交错。 */
    private val dispatchLock = Any()
    private val mainHandler = Handler(Looper.getMainLooper())

    private val statusObserver: (TunnelStatus) -> Unit = { status ->
        dispatchStatus(status)
    }

    private val speedListener: (String) -> Unit = { snapshotJson ->
        dispatchSpeed(snapshotJson)
    }

    private val stub: ITunnelControl.Stub = object : ITunnelControl.Stub() {
        override fun subscribe(callback: ITunnelCallback?): String = subscribeCallback(callback)

        override fun unsubscribe(callback: ITunnelCallback?) {
            unsubscribeCallback(callback)
        }

        override fun tunnelStatus(): String = tunnelStatusJson()

        override fun beginPermission(attemptToken: String?, profileId: String?): String =
            handleBeginPermission(attemptToken, profileId)

        override fun permissionGranted(attemptToken: String?): String =
            handlePermissionGranted(attemptToken)

        override fun permissionAborted(attemptToken: String?, reason: String?): String =
            handlePermissionAborted(attemptToken, reason)

        override fun tunnelStart(token: String?, profileId: String?): String =
            handleTunnelStart(token, profileId)

        override fun tunnelStop(): String = handleTunnelStop()

        override fun selectOutbound(group: String?, outbound: String?): String =
            handleSelectOutbound(group, outbound)

        override fun speedTest(tagsJson: String?): String = handleSpeedTest(tagsJson)
    }

    override fun onCreate() {
        super.onCreate()
        TunnelRuntime.addStatusObserver(statusObserver)
        CommandBridge.addSpeedListener(speedListener)
    }

    override fun onBind(intent: Intent?): IBinder? = stub

    override fun onDestroy() {
        TunnelRuntime.removeStatusObserver(statusObserver)
        CommandBridge.removeSpeedListener(speedListener)
        val old = synchronized(callbackLock) {
            val current = callbackSlot
            callbackSlot = null
            current
        }
        old?.let {
            unlinkQuietly(it.callback.asBinder(), it.death)
        }
        super.onDestroy()
    }

    // ---------- callbacks ----------

    private fun subscribeCallback(callback: ITunnelCallback?): String {
        if (callback == null) {
            return TunnelIpcContract.failure(
                TunnelIpcContract.INVALID_ARGUMENT,
                "缺少状态回调",
            )
        }
        val binder = callback.asBinder()
        val death = IBinder.DeathRecipient {
            Log.i(TAG, "callback binder died")
            clearCallback(binder)
        }
        val linked = try {
            binder.linkToDeath(death, 0)
            true
        } catch (t: Exception) {
            Log.w(TAG, "link callback death failed: ${t.javaClass.simpleName}")
            false
        }
        if (!linked) {
            // 保留已有的健康回调；返回失败信封让插件立即感知并重试，而不是误以为订阅成功。
            return TunnelIpcContract.failure(
                TunnelIpcContract.INVALID_ARGUMENT,
                "状态回调已失效",
            )
        }
        val old = synchronized(callbackLock) {
            val previous = callbackSlot
            callbackSlot = CallbackSlot(callback, death)
            previous
        }
        old?.let {
            unlinkQuietly(it.callback.asBinder(), it.death)
        }
        return TunnelRuntime.freshStatus().toJson().toString()
    }

    private fun unsubscribeCallback(callback: ITunnelCallback?) {
        if (callback == null) return
        clearCallback(callback.asBinder())
    }

    private fun clearCallback(binder: IBinder) {
        val removed = synchronized(callbackLock) {
            val current = callbackSlot
            if (current != null && current.callback.asBinder() === binder) {
                callbackSlot = null
                current
            } else {
                null
            }
        }
        removed?.let {
            unlinkQuietly(binder, it.death)
        }
    }

    private fun clearFailedCallback(failed: CallbackSlot) {
        val removed = synchronized(callbackLock) {
            if (callbackSlot === failed) {
                callbackSlot = null
                true
            } else {
                false
            }
        }
        if (removed) {
            unlinkQuietly(failed.callback.asBinder(), failed.death)
        }
    }

    private fun unlinkQuietly(binder: IBinder, death: IBinder.DeathRecipient) {
        try {
            binder.unlinkToDeath(death, 0)
        } catch (t: Exception) {
            // binder 已死亡或已解除注册，忽略。
        }
    }

    private fun dispatchStatus(status: TunnelStatus) {
        val json = status.toJson().toString()
        mainHandler.post { broadcastStatus(json) }
    }

    private fun broadcastStatus(statusJson: String) {
        val slot = synchronized(callbackLock) { callbackSlot } ?: return
        try {
            slot.callback.onStatus(statusJson)
        } catch (t: Exception) {
            Log.w(TAG, "status callback failed: ${t.javaClass.simpleName}")
            clearFailedCallback(slot)
        }
    }

    private fun dispatchSpeed(snapshotJson: String) {
        mainHandler.post { broadcastSpeed(snapshotJson) }
    }

    private fun broadcastSpeed(snapshotJson: String) {
        val slot = synchronized(callbackLock) { callbackSlot } ?: return
        try {
            slot.callback.onSpeedSnapshot(snapshotJson)
        } catch (t: Exception) {
            Log.w(TAG, "speed callback failed: ${t.javaClass.simpleName}")
            clearFailedCallback(slot)
        }
    }

    // ---------- status / permission ----------

    private fun tunnelStatusJson(): String =
        TunnelRuntime.freshStatus().toJson().toString()

    private fun handleBeginPermission(attemptToken: String?, profileId: String?): String {
        if (attemptToken.isNullOrBlank() || profileId.isNullOrBlank()) {
            return reject(
                "beginPermission",
                TunnelIpcContract.INVALID_ARGUMENT,
                "缺少 attemptToken 或 profileId",
            )
        }
        synchronized(dispatchLock) {
            val serviceAlive = isVpnServiceAlive()
            return when (
                val result = TunnelRuntime.beginPermission(attemptToken, profileId, serviceAlive)
            ) {
                TunnelRuntime.ControlGuardResult.Ok -> TunnelIpcContract.ok()
                is TunnelRuntime.ControlGuardResult.Rejected ->
                    reject("beginPermission", result.code, result.message)
            }
        }
    }

    private fun handlePermissionGranted(attemptToken: String?): String {
        if (attemptToken.isNullOrBlank()) {
            return reject(
                "permissionGranted",
                TunnelIpcContract.INVALID_ARGUMENT,
                "缺少 attemptToken",
            )
        }
        synchronized(dispatchLock) {
            return when (
                val result = TunnelRuntime.permissionGrantedWithToken(attemptToken)
            ) {
                TunnelRuntime.ControlGuardResult.Ok -> TunnelIpcContract.ok()
                is TunnelRuntime.ControlGuardResult.Rejected ->
                    reject("permissionGranted", result.code, result.message)
            }
        }
    }

    private fun handlePermissionAborted(attemptToken: String?, reason: String?): String {
        if (attemptToken.isNullOrBlank()) {
            return reject(
                "permissionAborted",
                TunnelIpcContract.INVALID_ARGUMENT,
                "缺少 attemptToken",
            )
        }
        synchronized(dispatchLock) {
            return when (
                val result = TunnelRuntime.permissionAbortedWithToken(
                    attemptToken,
                    reason ?: "授权被取消",
                )
            ) {
                TunnelRuntime.ControlGuardResult.Ok -> TunnelIpcContract.ok()
                is TunnelRuntime.ControlGuardResult.Rejected ->
                    reject("permissionAborted", result.code, result.message)
            }
        }
    }

    // ---------- start / stop ----------

    private fun handleTunnelStart(token: String?, profileId: String?): String {
        if (token.isNullOrBlank() || profileId.isNullOrBlank()) {
            return reject(
                "tunnelStart",
                TunnelIpcContract.INVALID_ARGUMENT,
                "缺少 token 或 profileId",
            )
        }
        synchronized(dispatchLock) {
            when (val guard = TunnelRuntime.beginControlStart(profileId)) {
                TunnelRuntime.ControlGuardResult.Ok -> Unit
                is TunnelRuntime.ControlGuardResult.Rejected ->
                    return reject("tunnelStart", guard.code, guard.message)
            }
            val intent = Intent(this, VeylVpnService::class.java)
                .setAction(VeylVpnService.ACTION_START)
                .putExtra(EXTRA_TOKEN, token)
                .putExtra(VeylVpnService.EXTRA_PROFILE_ID, profileId)
            try {
                ContextCompat.startForegroundService(this, intent)
            } catch (t: Exception) {
                val detail = t.message ?: t.javaClass.simpleName
                Log.w(TAG, "tunnelStart dispatch failed: ${t.javaClass.simpleName}")
                TunnelRuntime.failControlStartDispatch(
                    TunnelErrorInfo(
                        code = TunnelIpcContract.TUNNEL_START_FAILED,
                        message = "拉起 VPN 服务失败：$detail",
                        hint = "重试；反复失败时重启 App。",
                    ),
                )
                return reject(
                    "tunnelStart",
                    TunnelIpcContract.TUNNEL_START_FAILED,
                    "拉起 VPN 服务失败：$detail",
                )
            }
            Log.i(TAG, "tunnelStart dispatched")
            return TunnelIpcContract.ok()
        }
    }

    private fun handleTunnelStop(): String {
        synchronized(dispatchLock) {
            val serviceAlive = isVpnServiceAlive()
            return when (TunnelRuntime.planControlStop(serviceAlive)) {
                TunnelRuntime.ControlStopRoute.ALREADY_IDLE -> {
                    Log.i(TAG, "tunnelStop: already idle")
                    TunnelIpcContract.ok()
                }
                TunnelRuntime.ControlStopRoute.CANCEL_LOCAL -> {
                    TunnelRuntime.cancelPendingWithoutService()
                    Log.i(TAG, "tunnelStop: cancelled local pending start")
                    TunnelIpcContract.ok()
                }
                TunnelRuntime.ControlStopRoute.NORMALIZE_FAILED -> {
                    // 批 4：插件对 tunnelStop/拒绝残留的 config.json 只按自身 token 匹配清理；
                    // 本服务不读删交接文件。
                    TunnelRuntime.normalizeFailedToIdle()
                    Log.i(TAG, "tunnelStop: normalized failed runtime without service")
                    TunnelIpcContract.ok()
                }
                TunnelRuntime.ControlStopRoute.DISPATCH_SERVICE -> {
                    try {
                        startService(VeylVpnService.stopIntent(this))
                    } catch (t: Exception) {
                        val detail = t.message ?: t.javaClass.simpleName
                        Log.w(TAG, "tunnelStop dispatch failed: ${t.javaClass.simpleName}")
                        return reject(
                            "tunnelStop",
                            TunnelIpcContract.TUNNEL_STOP_FAILED,
                            "发送停止命令失败：$detail",
                        )
                    }
                    // 立即置停止优先，阻止并发的 tunnelStart；Service 的 ACTION_STOP 会完成收尾。
                    TunnelRuntime.markControlStopDispatched(serviceAlive)
                    Log.i(TAG, "tunnelStop dispatched")
                    TunnelIpcContract.ok()
                }
            }
        }
    }

    /**
     * 同进程 Service 实例检测；活动标记只由启动流程写入，作为服务存活辅助信号。
     * ActivityManager.getRunningServices 在 API 26+ 只返回调用方应用（同 UID）自己的服务，
     * 因此这里只用于识别本应用的 VeylVpnService，不依赖跨应用可见性。
     */
    private fun isVpnServiceAlive(): Boolean {
        val marker = File(File(filesDir, MARKER_DIR), MARKER_FILE)
        if (marker.isFile) return true
        return try {
            val manager = getSystemService(ActivityManager::class.java) ?: return false
            @Suppress("DEPRECATION")
            val running = manager.getRunningServices(Int.MAX_VALUE)
            running.any { it.service.className == VeylVpnService::class.java.name }
        } catch (t: Exception) {
            false
        }
    }

    // ---------- data / speed ----------

    private fun handleSelectOutbound(group: String?, outbound: String?): String {
        if (group.isNullOrBlank() || outbound.isNullOrBlank()) {
            return reject(
                "selectOutbound",
                TunnelIpcContract.INVALID_ARGUMENT,
                "缺少 group 或 outbound",
            )
        }
        val error = CommandBridge.selectOutbound(group, outbound)
        if (error == null) return TunnelIpcContract.ok()
        val message = when (error) {
            TunnelIpcContract.NOT_READY -> "隧道未运行"
            TunnelIpcContract.NOT_FOUND -> "节点不存在"
            TunnelIpcContract.INVALID_ARGUMENT -> "节点参数无效"
            else -> "切换节点失败"
        }
        return reject("selectOutbound", error, message)
    }

    private fun handleSpeedTest(tagsJson: String?): String {
        val tags = parseTags(tagsJson)
        if (tags == null) {
            return reject(
                "speedTest",
                TunnelIpcContract.INVALID_ARGUMENT,
                "tagsJson 必须是字符串数组",
            )
        }
        val results = try {
            CommandBridge.speedTest(applicationContext, tags)
        } catch (t: Exception) {
            Log.w(TAG, "speedTest failed: ${t.javaClass.simpleName}")
            return reject("speedTest", TunnelIpcContract.URLTEST_FAILED, "测速失败")
        }
        if (results == null) {
            return reject("speedTest", TunnelIpcContract.NOT_READY, "隧道未运行")
        }
        return try {
            JSONObject().apply {
                put("ok", true)
                put("results", results)
            }.toString()
        } catch (t: JSONException) {
            reject("speedTest", TunnelIpcContract.URLTEST_FAILED, "编码测速结果失败")
        }
    }

    private fun parseTags(raw: String?): List<String>? {
        if (raw.isNullOrBlank()) return null
        return try {
            val array = JSONArray(raw)
            val tags = ArrayList<String>(array.length())
            for (index in 0 until array.length()) {
                val item = array.get(index)
                if (item !is String) return null
                tags.add(item)
            }
            tags
        } catch (t: JSONException) {
            null
        }
    }

    private fun reject(command: String, code: String, message: String): String {
        Log.i(TAG, "$command rejected: code=$code")
        return TunnelIpcContract.failure(code, message)
    }
}
