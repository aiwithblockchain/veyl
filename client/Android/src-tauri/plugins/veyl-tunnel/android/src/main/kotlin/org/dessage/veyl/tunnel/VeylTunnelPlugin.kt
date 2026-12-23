package org.dessage.veyl.tunnel

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.VpnService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import android.webkit.WebView
import androidx.activity.result.ActivityResult
import androidx.core.content.ContextCompat
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import java.util.IdentityHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

@InvokeArg
class TunnelStartArgs {
    lateinit var config: String
    lateinit var profileId: String
}

@InvokeArg
class TunnelListenArgs {
    var statusChannel: Channel? = null
    var speedChannel: Channel? = null
}

@InvokeArg
class TunnelStageArgs {
    lateinit var config: String
    lateinit var profileId: String
}

@InvokeArg
class SecretsSetArgs {
    lateinit var account: String
    lateinit var value: String
}

@InvokeArg
class SecretsAccountArgs {
    lateinit var account: String
}

@InvokeArg
class SelectOutboundArgs {
    var group: String = ""
    var outbound: String = ""
}

@InvokeArg
class SpeedTestArgs {
    var tags: List<String> = emptyList()
}

@InvokeArg
class SpeedSnapshotArgs {
    var profileId: String = ""
}

/**
 * UI 进程薄代理：只负责参数解析、系统授权/通知权限、本地密钥与配置暂存，
 * 隧道命令与状态/测速一律经 TunnelClient 走 AIDL；不持有隧道状态机或通知。
 */
@TauriPlugin
class VeylTunnelPlugin(private val activity: Activity) : Plugin(activity) {
    companion object {
        private const val TAG = "VeylTunnelPlugin"
        private const val START_AWAIT_MS = 60_000L
        private const val STOP_AWAIT_MS = 12_000L
        private const val NOTIFICATION_PERMISSION_CODE = 7301

        /** 进程级：Activity 重建后不再重复弹通知权限。 */
        private val notificationPermissionRequested = AtomicBoolean(false)
    }

    private enum class StartPhase {
        WAITING_PERMISSION,
        STARTING,
    }

    private class PendingStart(
        val invoke: Invoke,
        val args: TunnelStartArgs,
        val attemptToken: String?,
        val startToken: String,
        val profileId: String,
        var baseline: String,
        var phase: StartPhase,
    ) {
        var settled: Boolean = false
        /** 建立授权前若需先停 FAILED 保活服务，期间的 IDLE 状态不能被当成本次启动被取消。 */
        var suppressIdleSettlement: Boolean = false
    }

    private val secrets by lazy { KeystoreSecrets(activity.applicationContext) }
    private val mainHandler = Handler(Looper.getMainLooper())
    private val workers = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "veyl-tunnel-worker").apply { isDaemon = true }
    }

    private val stateLock = Any()
    private var latestStatus: TunnelClient.StatusInfo? = null
    private var statusChannel: Channel? = null
    private var speedChannel: Channel? = null
    private var pendingStart: PendingStart? = null
    private val permissionPending = IdentityHashMap<Invoke, PendingStart>()
    private var lastStartToken: String? = null

    override fun load(webView: WebView) {
        super.load(webView)
    }

    @Command
    fun ping(invoke: Invoke) {
        invoke.resolveObject("pong")
    }

    /**
     * 核心在每次订阅同步成功后重新持久化装配好的配置，供 always-on 恢复用：
     * 只写加密存储，不启动服务、不影响正在运行的隧道。
     */
    @Command
    fun tunnelStage(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(TunnelStageArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        TunnelConfigStore.save(activity.applicationContext, args.config, args.profileId)
        invoke.resolve()
    }

    @Command
    fun tunnelListen(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(TunnelListenArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        workers.execute {
            updateChannels(args.statusChannel, args.speedChannel)
            val client = TunnelClient.get(activity.applicationContext)
            when (val subscribed = subscribeControl(client)) {
                is TunnelClient.CallResult.Failure ->
                    rejectOnMain(invoke, subscribed.message, subscribed.code)
                is TunnelClient.CallResult.Ok ->
                    resolveOkOnMain(invoke)
            }
        }
    }

    @Command
    fun tunnelStart(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(TunnelStartArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        workers.execute { runTunnelStart(invoke, args) }
    }

    private fun runTunnelStart(invoke: Invoke, args: TunnelStartArgs) {
        val context = activity.applicationContext
        val client = TunnelClient.get(context)

        if (!client.isSubscribed) {
            when (val subscribed = subscribeControl(client)) {
                is TunnelClient.CallResult.Failure -> {
                    rejectOnMain(invoke, subscribed.message, mapStartCode(subscribed.code))
                    return
                }
                is TunnelClient.CallResult.Ok -> Unit
            }
        }

        val statusJson = when (val result = client.tunnelStatus()) {
            is TunnelClient.CallResult.Failure -> {
                rejectOnMain(invoke, result.message, mapStartCode(result.code))
                return
            }
            is TunnelClient.CallResult.Ok -> result.value
        }
        var current = TunnelClient.parseStatus(statusJson)
        if (current == null) {
            rejectOnMain(invoke, "状态响应无效", TunnelIpcContract.TUNNEL_START_FAILED)
            return
        }
        recordStatus(current)

        if (current.state == ConnectionState.FAILED) {
            // FAILED 保活服务仍在运行时 beginPermission 会返回 invalid_state；
            // 先统一停掉上一次失败的服务并等 IDLE，再进入本次授权/启动。
            when (val idle = stopAndAwaitIdle(client, current)) {
                is TunnelClient.CallResult.Failure -> {
                    rejectOnMain(invoke, idle.message, mapStartCode(idle.code))
                    return
                }
                is TunnelClient.CallResult.Ok -> current = idle.value
            }
        }

        if (current.state == ConnectionState.CONNECTING) {
            rejectOnMain(invoke, "隧道正在启动", TunnelIpcContract.START_IN_PROGRESS)
            return
        }
        if (current.state == ConnectionState.CONNECTED ||
            current.state == ConnectionState.DISCONNECTING
        ) {
            rejectOnMain(invoke, "隧道已在运行或正在停止", TunnelIpcContract.INVALID_STATE)
            return
        }

        val consent = try {
            VpnService.prepare(context)
        } catch (t: Throwable) {
            Log.w(TAG, "prepare VPN failed: ${t.javaClass.simpleName}")
            rejectOnMain(
                invoke,
                "VPN 权限检查失败：${t.javaClass.simpleName}",
                TunnelIpcContract.VPN_PERMISSION_DENIED,
            )
            return
        }

        val attemptToken = if (consent != null) TunnelConfigHandoff.newToken() else null
        val startToken = TunnelConfigHandoff.newToken()
        val pending = PendingStart(
            invoke = invoke,
            args = args,
            attemptToken = attemptToken,
            startToken = startToken,
            profileId = args.profileId,
            baseline = current.updatedAt,
            phase = if (consent != null) StartPhase.WAITING_PERMISSION else StartPhase.STARTING,
        )
        synchronized(stateLock) {
            val existing = pendingStart
            if (existing != null && !existing.settled) {
                rejectOnMain(invoke, "隧道启动正在进行", TunnelIpcContract.START_IN_PROGRESS)
                return
            }
            pendingStart = pending
            if (attemptToken != null) {
                permissionPending[invoke] = pending
            }
            lastStartToken = startToken
        }

        if (consent == null) {
            proceedStart(client, pending)
            return
        }

        val begin = beginPermissionWithCleanup(client, pending)
        if (begin is TunnelClient.CallResult.Failure) {
            synchronized(stateLock) {
                permissionPending.remove(invoke)
                if (pendingStart === pending) pendingStart = null
                pending.settled = true
                (stateLock as java.lang.Object).notifyAll()
            }
            rejectOnMain(invoke, begin.message, mapStartCode(begin.code))
            return
        }

        activity.runOnUiThread {
            try {
                startActivityForResult(invoke, consent, "onTunnelPermissionResult")
            } catch (t: Throwable) {
                Log.w(TAG, "launch VPN consent failed: ${t.javaClass.simpleName}")
                workers.execute {
                    attemptToken?.let { client.permissionAborted(it, "拉起授权弹窗失败") }
                    synchronized(stateLock) { permissionPending.remove(invoke) }
                    settleReject(
                        pending,
                        TunnelIpcContract.TUNNEL_START_FAILED,
                        "拉起 VPN 授权失败：${t.javaClass.simpleName}",
                    )
                }
            }
        }
    }

    private fun beginPermissionWithCleanup(
        client: TunnelClient,
        pending: PendingStart,
    ): TunnelClient.CallResult<Unit> {
        val token = pending.attemptToken ?: return TunnelClient.CallResult.Ok(Unit)
        val first = client.beginPermission(token, pending.profileId)
        if (first !is TunnelClient.CallResult.Failure ||
            first.code != TunnelIpcContract.INVALID_STATE
        ) {
            return first
        }
        // 兜底：若状态快照与真实保活服务有偏差，识别 invalid_state 后先停服务再授权一次。
        val currentStatus = when (val status = client.tunnelStatus()) {
            is TunnelClient.CallResult.Failure -> return first
            is TunnelClient.CallResult.Ok -> TunnelClient.parseStatus(status.value) ?: return first
        }
        synchronized(stateLock) { pending.suppressIdleSettlement = true }
        val idle = try {
            stopAndAwaitIdle(client, currentStatus)
        } finally {
            synchronized(stateLock) { pending.suppressIdleSettlement = false }
        }
        return when (idle) {
            is TunnelClient.CallResult.Failure -> first
            is TunnelClient.CallResult.Ok -> {
                pending.baseline = idle.value.updatedAt
                client.beginPermission(token, pending.profileId)
            }
        }
    }

    @ActivityCallback
    fun onTunnelPermissionResult(invoke: Invoke, result: ActivityResult) {
        workers.execute {
            try {
                handlePermissionResult(invoke, result)
            } catch (t: Throwable) {
                Log.w(TAG, "handle permission result failed: ${t.javaClass.simpleName}")
                val pending = synchronized(stateLock) {
                    permissionPending.remove(invoke)
                        ?: pendingStart?.takeIf { it.invoke === invoke }
                }
                if (pending != null) {
                    settleReject(
                        pending,
                        TunnelIpcContract.TUNNEL_START_FAILED,
                        "处理授权结果失败",
                    )
                } else {
                    rejectOnMain(invoke, "处理授权结果失败", TunnelIpcContract.TUNNEL_START_FAILED)
                }
            }
        }
    }

    private fun handlePermissionResult(invoke: Invoke, result: ActivityResult) {
        val client = TunnelClient.get(activity.applicationContext)
        val pending = synchronized(stateLock) { permissionPending.remove(invoke) }
        if (pending == null) {
            rejectOnMain(invoke, "启动参数丢失", TunnelIpcContract.TUNNEL_START_FAILED)
            return
        }
        val attemptToken = pending.attemptToken
        if (pending.settled) {
            // 55 s 超时等路径已结算 Invoke；迟到的 Activity 结果只做尝试清理。
            if (!attemptToken.isNullOrBlank()) {
                val reason =
                    if (result.resultCode == Activity.RESULT_OK) "授权结果迟到" else "VPN 授权被拒绝"
                client.permissionAborted(attemptToken, reason)
            }
            return
        }
        if (result.resultCode != Activity.RESULT_OK) {
            if (!attemptToken.isNullOrBlank()) {
                client.permissionAborted(attemptToken, "VPN 授权被拒绝")
            }
            settleReject(
                pending,
                TunnelIpcContract.VPN_PERMISSION_DENIED,
                "VPN 授权被拒绝",
            )
            return
        }
        if (attemptToken.isNullOrBlank()) {
            settleReject(pending, TunnelIpcContract.TUNNEL_START_FAILED, "启动参数丢失")
            return
        }
        proceedStart(client, pending)
    }

    private fun proceedStart(client: TunnelClient, pending: PendingStart) {
        if (isSettled(pending)) return
        val attemptToken = pending.attemptToken
        if (attemptToken != null) {
            when (val granted = client.permissionGranted(attemptToken)) {
                is TunnelClient.CallResult.Failure -> {
                    settleReject(pending, mapStartCode(granted.code), granted.message)
                    return
                }
                is TunnelClient.CallResult.Ok -> Unit
            }
        }
        if (isSettled(pending)) return

        ensureNotificationPermission()

        val context = activity.applicationContext
        val token = pending.startToken
        val file = TunnelConfigHandoff.fileUnder(context.filesDir)
        when (
            val written = TunnelConfigHandoff.write(
                file,
                token,
                pending.profileId,
                pending.args.config,
            )
        ) {
            is TunnelConfigHandoff.WriteResult.Failed -> {
                if (attemptToken != null) {
                    client.permissionAborted(attemptToken, "写入启动配置失败")
                }
                cleanupHandoffToken(token)
                settleReject(pending, mapStartCode(written.code), written.message)
                return
            }
            TunnelConfigHandoff.WriteResult.Ok -> Unit
        }

        TunnelConfigStore.save(context, pending.args.config, pending.profileId)
        if (isSettled(pending)) {
            cleanupHandoffToken(token)
            return
        }

        synchronized(stateLock) {
            pending.phase = StartPhase.STARTING
            (stateLock as java.lang.Object).notifyAll()
        }

        when (val started = client.tunnelStart(token, pending.profileId)) {
            is TunnelClient.CallResult.Failure -> {
                if (attemptToken != null) {
                    client.permissionAborted(attemptToken, "启动请求被拒绝")
                }
                cleanupHandoffToken(token)
                settleReject(pending, mapStartCode(started.code), started.message)
                return
            }
            is TunnelClient.CallResult.Ok -> Unit
        }

        val connected = awaitStartOutcome(pending, START_AWAIT_MS)
        if (connected) {
            settleResolveOk(pending)
        } else if (!isSettled(pending)) {
            settleReject(
                pending,
                TunnelIpcContract.TUNNEL_START_TIMEOUT,
                "启动隧道超时",
            )
        }
    }

    @Command
    fun tunnelStop(invoke: Invoke) {
        workers.execute {
            val context = activity.applicationContext
            val client = TunnelClient.get(context)
            if (!client.isSubscribed) {
                when (val subscribed = subscribeControl(client)) {
                    is TunnelClient.CallResult.Failure -> {
                        rejectOnMain(invoke, subscribed.message, TunnelIpcContract.TUNNEL_STOP_FAILED)
                        return@execute
                    }
                    is TunnelClient.CallResult.Ok -> Unit
                }
            }
            val statusJson = when (val result = client.tunnelStatus()) {
                is TunnelClient.CallResult.Failure -> {
                    rejectOnMain(invoke, result.message, TunnelIpcContract.TUNNEL_STOP_FAILED)
                    return@execute
                }
                is TunnelClient.CallResult.Ok -> result.value
            }
            val before = TunnelClient.parseStatus(statusJson)
            if (before == null) {
                rejectOnMain(invoke, "状态响应无效", TunnelIpcContract.TUNNEL_STOP_FAILED)
                return@execute
            }
            recordStatus(before)

            cleanupLastStartToken()

            when (val stopped = client.tunnelStop()) {
                is TunnelClient.CallResult.Failure -> {
                    rejectOnMain(invoke, stopped.message, mapStopCode(stopped.code))
                    return@execute
                }
                is TunnelClient.CallResult.Ok -> Unit
            }

            if (before.state == ConnectionState.IDLE) {
                resolveOkOnMain(invoke)
                return@execute
            }
            val settled = awaitStatusNewer(before.updatedAt, STOP_AWAIT_MS) {
                it.state == ConnectionState.IDLE || it.state == ConnectionState.FAILED
            }
            when {
                settled == null -> rejectOnMain(
                    invoke,
                    "停止隧道超时",
                    TunnelIpcContract.TUNNEL_STOP_TIMEOUT,
                )
                settled.state == ConnectionState.IDLE -> resolveOkOnMain(invoke)
                else -> rejectOnMain(
                    invoke,
                    settled.errorMessage ?: "停止隧道失败",
                    settled.errorCode ?: TunnelIpcContract.TUNNEL_STOP_FAILED,
                )
            }
        }
    }

    @Command
    fun tunnelStatus(invoke: Invoke) {
        workers.execute {
            val client = TunnelClient.get(activity.applicationContext)
            if (!client.isSubscribed) {
                when (val subscribed = subscribeControl(client)) {
                    is TunnelClient.CallResult.Failure -> {
                        rejectOnMain(invoke, subscribed.message, subscribed.code)
                        return@execute
                    }
                    is TunnelClient.CallResult.Ok -> Unit
                }
            }
            when (val result = client.tunnelStatus()) {
                is TunnelClient.CallResult.Failure ->
                    rejectOnMain(invoke, result.message, result.code)
                is TunnelClient.CallResult.Ok -> {
                    TunnelClient.parseStatus(result.value)?.let { recordStatus(it) }
                    resolveJsonOnMain(invoke, result.value)
                }
            }
        }
    }

    @Command
    fun secretsSet(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(SecretsSetArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        runCatching { secrets.set(args.account, args.value) }
            .onSuccess { invoke.resolveObject("ok") }
            .onFailure { invoke.reject("写入密钥失败：${it.message}", "SECRET_FAILED") }
    }

    @Command
    fun secretsGet(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(SecretsAccountArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        runCatching { secrets.get(args.account) }
            .onSuccess { value ->
                if (value == null) invoke.resolve() else invoke.resolveObject(value)
            }
            .onFailure { invoke.reject("读取密钥失败：${it.message}", "SECRET_FAILED") }
    }

    @Command
    fun secretsDelete(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(SecretsAccountArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        runCatching { secrets.delete(args.account) }
            .onSuccess {
                // 删的正好是已持久化的 always-on 配置所属 profile 时，一并清掉密文副本。
                TunnelConfigStore.clearIfProfile(activity.applicationContext, args.account)
                invoke.resolveObject("ok")
            }
            .onFailure { invoke.reject("删除密钥失败：${it.message}", "SECRET_FAILED") }
    }

    @Command
    fun selectOutbound(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(SelectOutboundArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        workers.execute {
            val client = TunnelClient.get(activity.applicationContext)
            val result = JSObject()
            when (val selected = client.selectOutbound(args.group, args.outbound)) {
                is TunnelClient.CallResult.Ok -> result.put("ok", true)
                is TunnelClient.CallResult.Failure -> {
                    result.put("ok", false)
                    result.put("error", selected.code)
                }
            }
            resolveJsOnMain(invoke, result)
        }
    }

    @Command
    fun speedTest(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(SpeedTestArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        val tagsJson = JSONArray().apply {
            args.tags.forEach { put(it) }
        }.toString()
        workers.execute {
            val client = TunnelClient.get(activity.applicationContext)
            when (val tested = client.speedTest(tagsJson)) {
                is TunnelClient.CallResult.Ok -> resolveJsonOnMain(invoke, tested.value)
                is TunnelClient.CallResult.Failure ->
                    rejectOnMain(invoke, tested.message, tested.code)
            }
        }
    }

    @Command
    fun speedSnapshot(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(SpeedSnapshotArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        workers.execute {
            val snapshot = TunnelClient.readSpeedSnapshot(activity.applicationContext, args.profileId)
            if (snapshot == null) {
                resolveEmptyOnMain(invoke)
            } else {
                resolveJsonOnMain(invoke, snapshot)
            }
        }
    }

    // ---------- A1-6b 通知权限（设置页用） ----------

    @Command
    fun notificationPermission(invoke: Invoke) {
        val status = when {
            Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU -> "unsupported"
            ContextCompat.checkSelfPermission(
                activity.applicationContext,
                Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED -> "granted"
            else -> "denied"
        }
        val result = JSObject()
        result.put("status", status)
        invoke.resolve(result)
    }

    @Command
    fun openNotificationSettings(invoke: Invoke) {
        val context = activity.applicationContext
        try {
            // 从 applicationContext 启动 Activity 必须带 NEW_TASK。
            context.startActivity(
                Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                    .putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
            invoke.resolve()
        } catch (t: Throwable) {
            Log.e(TAG, "open notification settings failed", t)
            invoke.reject("无法打开系统通知设置：${t.message}", "SETTINGS_UNAVAILABLE")
        }
    }

    // ---------- internals ----------

    private fun updateChannels(status: Channel?, speed: Channel?) {
        synchronized(stateLock) {
            status?.let { statusChannel = it }
            speed?.let { speedChannel = it }
        }
    }

    private fun subscribeControl(client: TunnelClient): TunnelClient.CallResult<Unit> {
        val result = client.subscribe(::onControlStatus, ::onControlSpeed)
        return when (result) {
            is TunnelClient.CallResult.Failure -> result
            is TunnelClient.CallResult.Ok -> {
                val raw = result.value
                val info = TunnelClient.parseStatus(raw)
                    ?: return TunnelClient.CallResult.Failure(
                        TunnelIpcContract.NOT_READY,
                        "状态响应无效",
                    )
                recordStatus(info)
                forwardStatus(raw)
                TunnelClient.CallResult.Ok(Unit)
            }
        }
    }

    private fun recordStatus(info: TunnelClient.StatusInfo) {
        synchronized(stateLock) {
            val current = latestStatus
            if (current == null || info.updatedAt >= current.updatedAt) {
                latestStatus = info
            }
            (stateLock as java.lang.Object).notifyAll()
        }
    }

    private fun onControlStatus(raw: String) {
        val info = TunnelClient.parseStatus(raw) ?: return
        var pendingToFail: PendingStart? = null
        synchronized(stateLock) {
            val current = latestStatus
            if (current == null || info.updatedAt >= current.updatedAt) {
                latestStatus = info
            }
            (stateLock as java.lang.Object).notifyAll()
            val pending = pendingStart
            if (pending != null && !pending.settled &&
                info.updatedAt > pending.baseline &&
                (info.state == ConnectionState.FAILED ||
                    (info.state == ConnectionState.IDLE && !pending.suppressIdleSettlement))
            ) {
                pendingToFail = pending
            }
        }
        pendingToFail?.let { pending ->
            val code = when (info.state) {
                ConnectionState.IDLE -> TunnelIpcContract.TUNNEL_START_FAILED
                else -> mapStartCode(info.errorCode ?: TunnelIpcContract.TUNNEL_START_FAILED)
            }
            val message = when (info.state) {
                ConnectionState.IDLE -> "启动已取消"
                else -> info.errorMessage ?: "隧道操作失败"
            }
            settleReject(pending, code, message)
        }
        forwardStatus(raw)
    }

    private fun onControlSpeed(raw: String) {
        val channel = synchronized(stateLock) { speedChannel } ?: return
        sendToChannel(channel, raw)
    }

    private fun forwardStatus(raw: String) {
        val channel = synchronized(stateLock) { statusChannel } ?: return
        sendToChannel(channel, raw)
    }

    private fun sendToChannel(channel: Channel, raw: String) {
        mainHandler.post {
            runCatching { channel.send(JSObject(raw)) }
                .onFailure { Log.w(TAG, "channel send failed: ${it.javaClass.simpleName}") }
        }
    }

    private fun isSettled(pending: PendingStart): Boolean =
        synchronized(stateLock) { pending.settled }

    private fun settleReject(pending: PendingStart, code: String, message: String) {
        val shouldReject = synchronized(stateLock) {
            if (pending.settled) {
                false
            } else {
                pending.settled = true
                if (pendingStart === pending) pendingStart = null
                (stateLock as java.lang.Object).notifyAll()
                true
            }
        }
        if (!shouldReject) return
        cleanupHandoffToken(pending.startToken)
        rejectOnMain(pending.invoke, message, code)
    }

    private fun settleResolveOk(pending: PendingStart) {
        val shouldResolve = synchronized(stateLock) {
            if (pending.settled) {
                false
            } else {
                pending.settled = true
                if (pendingStart === pending) pendingStart = null
                (stateLock as java.lang.Object).notifyAll()
                true
            }
        }
        if (shouldResolve) resolveOkOnMain(pending.invoke)
    }

    private fun awaitStartOutcome(pending: PendingStart, timeoutMs: Long): Boolean {
        val deadline = System.currentTimeMillis() + timeoutMs
        synchronized(stateLock) {
            while (true) {
                if (pending.settled) return false
                val status = latestStatus
                if (status != null && status.updatedAt > pending.baseline &&
                    status.state == ConnectionState.CONNECTED &&
                    (status.profileId == null || status.profileId == pending.profileId)
                ) {
                    return true
                }
                val remaining = deadline - System.currentTimeMillis()
                if (remaining <= 0) return false
                try {
                    (stateLock as java.lang.Object).wait(minOf(remaining, 500L))
                } catch (t: InterruptedException) {
                    Thread.currentThread().interrupt()
                    return false
                }
            }
        }
    }

    private fun awaitStatusNewer(
        baseline: String,
        timeoutMs: Long,
        predicate: (TunnelClient.StatusInfo) -> Boolean,
    ): TunnelClient.StatusInfo? {
        val deadline = System.currentTimeMillis() + timeoutMs
        synchronized(stateLock) {
            while (true) {
                val status = latestStatus
                if (status != null && status.updatedAt > baseline && predicate(status)) {
                    return status
                }
                val remaining = deadline - System.currentTimeMillis()
                if (remaining <= 0) return null
                try {
                    (stateLock as java.lang.Object).wait(minOf(remaining, 500L))
                } catch (t: InterruptedException) {
                    Thread.currentThread().interrupt()
                    return null
                }
            }
        }
    }

    private fun stopAndAwaitIdle(
        client: TunnelClient,
        from: TunnelClient.StatusInfo,
    ): TunnelClient.CallResult<TunnelClient.StatusInfo> {
        cleanupLastStartToken()
        when (val stopped = client.tunnelStop()) {
            is TunnelClient.CallResult.Failure -> return stopped
            is TunnelClient.CallResult.Ok -> Unit
        }
        if (from.state == ConnectionState.IDLE) {
            return TunnelClient.CallResult.Ok(from)
        }
        val settled = awaitStatusNewer(from.updatedAt, STOP_AWAIT_MS) {
            it.state == ConnectionState.IDLE || it.state == ConnectionState.FAILED
        } ?: return TunnelClient.CallResult.Failure(
            TunnelIpcContract.TUNNEL_STOP_TIMEOUT,
            "停止隧道超时",
        )
        if (settled.state == ConnectionState.IDLE) {
            return TunnelClient.CallResult.Ok(settled)
        }
        return TunnelClient.CallResult.Failure(
            settled.errorCode ?: TunnelIpcContract.TUNNEL_STOP_FAILED,
            settled.errorMessage ?: "停止隧道失败",
        )
    }

    private fun mapStartCode(code: String): String {
        if (code.isBlank()) return TunnelIpcContract.TUNNEL_START_FAILED
        return TunnelIpcContract.pluginRejectCode(code)
    }

    private fun mapStopCode(code: String): String =
        if (code.isBlank()) TunnelIpcContract.TUNNEL_STOP_FAILED else code

    private fun cleanupLastStartToken() {
        val token = synchronized(stateLock) { lastStartToken } ?: return
        cleanupHandoffToken(token)
    }

    private fun cleanupHandoffToken(token: String) {
        if (token.isBlank()) return
        val file = TunnelConfigHandoff.fileUnder(activity.applicationContext.filesDir)
        TunnelConfigHandoff.deleteIfTokenMatches(file, token)
    }

    private fun rejectOnMain(invoke: Invoke, message: String, code: String) {
        mainHandler.post {
            runCatching { invoke.reject(message, code) }
                .onFailure { Log.w(TAG, "reject invoke failed: ${it.javaClass.simpleName}") }
        }
    }

    private fun resolveOkOnMain(invoke: Invoke) {
        mainHandler.post {
            runCatching { invoke.resolveObject("ok") }
                .onFailure { Log.w(TAG, "resolve invoke failed: ${it.javaClass.simpleName}") }
        }
    }

    private fun resolveEmptyOnMain(invoke: Invoke) {
        mainHandler.post {
            runCatching { invoke.resolve() }
                .onFailure { Log.w(TAG, "resolve invoke failed: ${it.javaClass.simpleName}") }
        }
    }

    private fun resolveJsonOnMain(invoke: Invoke, json: String) {
        mainHandler.post {
            runCatching { invoke.resolve(JSObject(json)) }
                .onFailure { Log.w(TAG, "resolve invoke failed: ${it.javaClass.simpleName}") }
        }
    }

    private fun resolveJsOnMain(invoke: Invoke, result: JSObject) {
        mainHandler.post {
            runCatching { invoke.resolve(result) }
                .onFailure { Log.w(TAG, "resolve invoke failed: ${it.javaClass.simpleName}") }
        }
    }

    /**
     * Android 13+ 首次连接时请求 POST_NOTIFICATIONS（每进程一次）。
     * 不看回调：设置页重新可见时会重读状态。
     */
    private fun ensureNotificationPermission() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        val granted = ContextCompat.checkSelfPermission(
            activity.applicationContext,
            Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
        if (granted) return
        if (!notificationPermissionRequested.compareAndSet(false, true)) return
        activity.runOnUiThread {
            try {
                activity.requestPermissions(
                    arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                    NOTIFICATION_PERMISSION_CODE,
                )
            } catch (t: Throwable) {
                Log.w(TAG, "request notification permission failed: ${t.javaClass.simpleName}")
            }
        }
    }
}
