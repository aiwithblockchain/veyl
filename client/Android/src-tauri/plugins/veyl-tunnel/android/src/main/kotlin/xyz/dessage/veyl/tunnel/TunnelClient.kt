package xyz.dessage.veyl.tunnel

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import android.os.RemoteException
import android.util.Log
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.File
import java.text.SimpleDateFormat
import java.util.Locale
import java.util.TimeZone

/**
 * UI 进程侧的控制服务代理：绑定 TunnelControlService，转发 AIDL 命令与状态/测速回调。
 * 所有方法都阻塞等待 binder 结果（含 bindService 超时），调用方必须放在 worker 线程。
 */
class TunnelClient private constructor(private val context: Context) {
    sealed class CallResult<out T> {
        data class Ok<T>(val value: T) : CallResult<T>()
        data class Failure(val code: String, val message: String) : CallResult<Nothing>()
    }

    data class StatusInfo(
        val state: ConnectionState,
        val substate: TunnelSubstate?,
        val profileId: String?,
        val node: String?,
        val errorCode: String?,
        val errorMessage: String?,
        val updatedAt: String,
        val rawJson: String,
    )

    private val lock = Any()
    private val listenerLock = Any()
    private val statusLock = Any()

    private var service: ITunnelControl? = null
    private var bound = false
    private var subscribed = false

    private var statusListener: ((String) -> Unit)? = null
    private var speedListener: ((String) -> Unit)? = null

    private var lastStateWire: String? = null
    private var lastUpdatedMillis = 0L

    private val callbackStub: ITunnelCallback.Stub by lazy {
        object : ITunnelCallback.Stub() {
            override fun onStatus(statusJson: String?) {
                handleStatus(statusJson)
            }

            override fun onSpeedSnapshot(snapshotJson: String?) {
                handleSpeed(snapshotJson)
            }
        }
    }

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, binder: IBinder?) {
            val connected = ITunnelControl.Stub.asInterface(binder)
            var shouldUnbind = false
            synchronized(lock) {
                if (!bound || connected == null) {
                    shouldUnbind = bound
                    (lock as java.lang.Object).notifyAll()
                } else {
                    service = connected
                    (lock as java.lang.Object).notifyAll()
                }
            }
            if (shouldUnbind) {
                runCatching { context.unbindService(this) }
            }
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            handleServiceLost("disconnected")
        }

        override fun onBindingDied(name: ComponentName?) {
            handleServiceLost("binding died")
        }

        override fun onNullBinding(name: ComponentName?) {
            handleServiceLost("null binding")
        }
    }

    val isSubscribed: Boolean
        get() = synchronized(lock) { subscribed }

    // ---------- binding ----------

    private fun ensureService(timeoutMs: Long = BIND_TIMEOUT_MS): ITunnelControl? {
        val deadline = System.currentTimeMillis() + timeoutMs
        synchronized(lock) {
            service?.let { return it }
            if (!bound) {
                val intent = Intent(context, TunnelControlService::class.java)
                bound = try {
                    context.bindService(intent, connection, Context.BIND_AUTO_CREATE)
                } catch (t: Exception) {
                    Log.w(TAG, "bindService failed: ${t.javaClass.simpleName}")
                    false
                }
                if (!bound) return null
            }
            while (service == null) {
                val remaining = deadline - System.currentTimeMillis()
                if (remaining <= 0) {
                    if (bound) {
                        bound = false
                        runCatching { context.unbindService(connection) }
                    }
                    Log.w(TAG, "bindService timeout")
                    return null
                }
                try {
                    (lock as java.lang.Object).wait(remaining)
                } catch (t: InterruptedException) {
                    Thread.currentThread().interrupt()
                    return null
                }
            }
            return service
        }
    }

    private fun handleServiceLost(reason: String) {
        var shouldUnbind = false
        var hadService = false
        synchronized(lock) {
            hadService = service != null || bound
            service = null
            if (bound) {
                bound = false
                shouldUnbind = true
            }
            subscribed = false
            (lock as java.lang.Object).notifyAll()
        }
        if (shouldUnbind) {
            runCatching { context.unbindService(connection) }
        }
        if (!hadService) return
        Log.w(TAG, "control service lost: $reason")
        dispatchSyntheticIdleIfNeeded()
    }

    // ---------- commands ----------

    fun tunnelStatus(timeoutMs: Long = BIND_TIMEOUT_MS): CallResult<String> {
        val raw = when (
            val result = callService(TunnelIpcContract.NOT_READY, timeoutMs) { it.tunnelStatus() }
        ) {
            is CallResult.Failure -> return result
            is CallResult.Ok -> result.value
        }
        failureEnvelope(raw)?.let { return it }
        if (parseStatus(raw) == null) {
            return CallResult.Failure(TunnelIpcContract.NOT_READY, "状态响应无效")
        }
        recordStatus(raw)
        return CallResult.Ok(raw)
    }

    fun tunnelStart(token: String, profileId: String): CallResult<Unit> =
        envelopeCommand(TunnelIpcContract.TUNNEL_START_FAILED) {
            it.tunnelStart(token, profileId)
        }

    fun tunnelStop(): CallResult<Unit> =
        envelopeCommand(TunnelIpcContract.TUNNEL_STOP_FAILED) { it.tunnelStop() }

    fun beginPermission(attemptToken: String, profileId: String): CallResult<Unit> =
        envelopeCommand(TunnelIpcContract.NOT_READY) {
            it.beginPermission(attemptToken, profileId)
        }

    fun permissionGranted(attemptToken: String): CallResult<Unit> =
        envelopeCommand(TunnelIpcContract.TUNNEL_START_FAILED) {
            it.permissionGranted(attemptToken)
        }

    fun permissionAborted(attemptToken: String, reason: String): CallResult<Unit> =
        envelopeCommand(TunnelIpcContract.NOT_READY) {
            it.permissionAborted(attemptToken, reason)
        }

    fun selectOutbound(group: String, outbound: String): CallResult<Unit> =
        envelopeCommand(TunnelIpcContract.SELECT_FAILED) { it.selectOutbound(group, outbound) }

    fun speedTest(tagsJson: String): CallResult<String> {
        val raw = when (
            val result = callService(TunnelIpcContract.URLTEST_FAILED) {
                it.speedTest(tagsJson)
            }
        ) {
            is CallResult.Failure -> return result
            is CallResult.Ok -> result.value
        }
        val parsed = try {
            JSONObject(raw)
        } catch (t: JSONException) {
            return CallResult.Failure(TunnelIpcContract.URLTEST_FAILED, "测速响应无效")
        }
        if (parsed.optBoolean("ok", false)) return CallResult.Ok(raw)
        val code = parsed.optString("code")
            .takeIf { it.isNotBlank() }
            ?: TunnelIpcContract.URLTEST_FAILED
        val message = parsed.optString("message")
            .takeIf { it.isNotBlank() }
            ?: "测速失败"
        return CallResult.Failure(code, message)
    }

    fun subscribe(
        onStatus: (String) -> Unit,
        onSpeed: (String) -> Unit,
    ): CallResult<String> {
        val previous = synchronized(listenerLock) {
            val prev = statusListener to speedListener
            statusListener = onStatus
            speedListener = onSpeed
            prev
        }
        var lastFailure: CallResult.Failure? = null
        for (attempt in 0 until 2) {
            val result = callService(TunnelIpcContract.NOT_READY) { it.subscribe(callbackStub) }
            when (result) {
                is CallResult.Ok -> {
                    val raw = result.value
                    val failure = failureEnvelope(raw)
                    if (failure != null) {
                        lastFailure = failure
                    } else if (parseStatus(raw) == null) {
                        lastFailure = CallResult.Failure(TunnelIpcContract.NOT_READY, "状态响应无效")
                    } else {
                        recordStatus(raw)
                        synchronized(lock) { subscribed = true }
                        return CallResult.Ok(raw)
                    }
                }
                is CallResult.Failure -> lastFailure = result
            }
            if (attempt == 0) {
                try {
                    Thread.sleep(100)
                } catch (t: InterruptedException) {
                    Thread.currentThread().interrupt()
                    break
                }
            }
        }
        synchronized(listenerLock) {
            statusListener = previous.first
            speedListener = previous.second
        }
        return lastFailure ?: CallResult.Failure(TunnelIpcContract.NOT_READY, "订阅隧道状态失败")
    }

    fun unsubscribe() {
        val controller = synchronized(lock) { service }
        if (controller != null) {
            runCatching { controller.unsubscribe(callbackStub) }
                .onFailure { Log.w(TAG, "unsubscribe failed: ${it.javaClass.simpleName}") }
        }
        synchronized(listenerLock) {
            statusListener = null
            speedListener = null
        }
        synchronized(lock) {
            subscribed = false
        }
    }

    // ---------- internal ----------

    private fun envelopeCommand(
        fallbackCode: String,
        block: (ITunnelControl) -> String?,
    ): CallResult<Unit> {
        val raw = when (val result = callService(fallbackCode, BIND_TIMEOUT_MS, block)) {
            is CallResult.Failure -> return result
            is CallResult.Ok -> result.value
        }
        return parseEnvelope(raw, fallbackCode)
    }

    private fun parseEnvelope(raw: String, fallbackCode: String): CallResult<Unit> {
        val obj = try {
            JSONObject(raw)
        } catch (t: JSONException) {
            return CallResult.Failure(fallbackCode, "隧道控制服务响应无效")
        }
        if (obj.optBoolean("ok", false)) return CallResult.Ok(Unit)
        val code = obj.optString("code").takeIf { it.isNotBlank() } ?: fallbackCode
        val message = obj.optString("message").takeIf { it.isNotBlank() } ?: "隧道控制服务返回失败"
        return CallResult.Failure(code, message)
    }

    private fun failureEnvelope(raw: String): CallResult.Failure? {
        val obj = try {
            JSONObject(raw)
        } catch (t: JSONException) {
            return CallResult.Failure(TunnelIpcContract.NOT_READY, "隧道控制服务响应无效")
        }
        if (!obj.has("ok") || obj.optBoolean("ok", false)) return null
        val code = obj.optString("code").takeIf { it.isNotBlank() } ?: TunnelIpcContract.NOT_READY
        val message = obj.optString("message").takeIf { it.isNotBlank() } ?: "隧道控制服务返回失败"
        return CallResult.Failure(code, message)
    }

    private fun callService(
        fallbackCode: String,
        timeoutMs: Long = BIND_TIMEOUT_MS,
        block: (ITunnelControl) -> String?,
    ): CallResult<String> {
        val controller = ensureService(timeoutMs)
            ?: return CallResult.Failure(TunnelIpcContract.NOT_READY, "隧道控制服务不可用")
        return try {
            val raw = block(controller)
            if (raw.isNullOrBlank()) {
                CallResult.Failure(fallbackCode, "隧道控制服务返回空响应")
            } else {
                CallResult.Ok(raw)
            }
        } catch (t: RemoteException) {
            Log.w(TAG, "control call failed: ${t.javaClass.simpleName}")
            handleServiceLost("binder ${t.javaClass.simpleName}")
            CallResult.Failure(TunnelIpcContract.NOT_READY, "隧道控制服务连接已断开")
        } catch (t: Exception) {
            Log.w(TAG, "control call failed: ${t.javaClass.simpleName}")
            CallResult.Failure(fallbackCode, "隧道控制服务调用失败：${t.javaClass.simpleName}")
        }
    }

    private fun handleStatus(raw: String?) {
        if (raw.isNullOrBlank()) return
        if (parseStatus(raw) == null) {
            Log.w(TAG, "drop malformed status callback")
            return
        }
        recordStatus(raw)
        val listener = synchronized(listenerLock) { statusListener } ?: return
        runCatching { listener(raw) }
            .onFailure { Log.w(TAG, "status listener failed: ${it.javaClass.simpleName}") }
    }

    private fun handleSpeed(raw: String?) {
        if (raw.isNullOrBlank()) return
        if (runCatching { JSONObject(raw) }.isFailure) {
            Log.w(TAG, "drop malformed speed callback")
            return
        }
        val listener = synchronized(listenerLock) { speedListener } ?: return
        runCatching { listener(raw) }
            .onFailure { Log.w(TAG, "speed listener failed: ${it.javaClass.simpleName}") }
    }

    private fun recordStatus(raw: String) {
        val info = parseStatus(raw) ?: return
        val millis = parseIsoMillis(info.updatedAt)
        synchronized(statusLock) {
            if (lastStateWire == null || millis >= lastUpdatedMillis) {
                lastStateWire = info.state.wire
                if (millis > lastUpdatedMillis) lastUpdatedMillis = millis
            }
        }
    }

    private fun dispatchSyntheticIdleIfNeeded() {
        val listener = synchronized(listenerLock) { statusListener } ?: return
        val json = synchronized(statusLock) {
            val millis = maxOf(System.currentTimeMillis(), lastUpdatedMillis + 1)
            lastUpdatedMillis = millis
            lastStateWire = ConnectionState.IDLE.wire
            TunnelStatus(ConnectionState.IDLE, updatedAt = isoFrom(millis)).toJson().toString()
        }
        runCatching { listener(json) }
            .onFailure { Log.w(TAG, "synthetic idle listener failed: ${it.javaClass.simpleName}") }
    }

    companion object {
        private const val TAG = "VeylTunnelClient"
        private const val BIND_TIMEOUT_MS = 3_000L

        @Volatile
        private var instance: TunnelClient? = null

        fun get(context: Context): TunnelClient {
            val appContext = context.applicationContext
            return instance ?: synchronized(this) {
                instance ?: TunnelClient(appContext).also { instance = it }
            }
        }

        fun parseStatus(raw: String?): StatusInfo? {
            if (raw.isNullOrBlank()) return null
            val obj = try {
                JSONObject(raw)
            } catch (t: JSONException) {
                return null
            }
            val stateWire = obj.optString("state")
            if (stateWire.isBlank()) return null
            val state = ConnectionState.entries.firstOrNull { it.wire == stateWire } ?: return null
            val substate = obj.optString("substate")
                .takeIf { it.isNotBlank() }
                ?.let { wire -> TunnelSubstate.entries.firstOrNull { it.wire == wire } }
            val profileId = obj.optString("profileId").takeIf { it.isNotBlank() }
            val node = obj.optString("node").takeIf { it.isNotBlank() }
            val error = obj.optJSONObject("error")
            val errorCode = error?.optString("code")?.takeIf { it.isNotBlank() }
            val errorMessage = error?.optString("message")?.takeIf { it.isNotBlank() }
            val updatedAt = obj.optString("updatedAt").takeIf { it.isNotBlank() } ?: return null
            return StatusInfo(
                state = state,
                substate = substate,
                profileId = profileId,
                node = node,
                errorCode = errorCode,
                errorMessage = errorMessage,
                updatedAt = updatedAt,
                rawJson = raw,
            )
        }

        fun readSpeedSnapshot(context: Context, profileId: String): String? {
            if (profileId.isBlank()) return null
            val file = File(File(context.filesDir, "veyl"), "speeds.json")
            if (!file.isFile) return null
            return try {
                val root = JSONObject(file.readText())
                if (root.optString("profile_id") != profileId) return null
                val disk = root.optJSONArray("results") ?: JSONArray()
                val mapped = LinkedHashMap<String, JSONObject>()
                for (index in 0 until disk.length()) {
                    val item = disk.optJSONObject(index) ?: continue
                    val tag = item.optString("tag")
                    if (tag.isEmpty()) continue
                    mapped[tag] = JSONObject().apply {
                        put("tag", tag)
                        put("state", item.optString("state", "untested"))
                        val delay = item.optInt("delay_ms", -1)
                        if (delay >= 0) put("delayMs", delay)
                        val error = item.optString("error")
                        if (error.isNotEmpty()) put("error", error)
                        val testedAt = item.optLong("tested_at", 0L)
                        if (testedAt > 0) put("testedAt", testedAt)
                    }
                }
                val results = JSONArray()
                mapped.values.forEach { results.put(it) }
                JSONObject().apply {
                    put("profileId", profileId)
                    put("updatedAt", root.optString("updated_at"))
                    put("results", results)
                    put("fromCache", true)
                }.toString()
            } catch (t: Exception) {
                Log.w(TAG, "read speed snapshot failed: ${t.javaClass.simpleName}")
                null
            }
        }

        private fun parseIsoMillis(value: String): Long = try {
            val format = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", Locale.US)
            format.timeZone = TimeZone.getTimeZone("UTC")
            format.parse(value)?.time ?: 0L
        } catch (t: Exception) {
            0L
        }
    }
}
