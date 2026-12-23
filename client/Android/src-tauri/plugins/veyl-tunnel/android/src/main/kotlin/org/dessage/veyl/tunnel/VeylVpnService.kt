package org.dessage.veyl.tunnel

import android.Manifest
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import androidx.core.content.ContextCompat
import io.nekohasekai.libbox.Libbox
import io.nekohasekai.libbox.RoutePrefix
import io.nekohasekai.libbox.TunOptions
import java.io.File
import java.net.InetAddress
import java.util.concurrent.atomic.AtomicBoolean

/**
 * 五态 VpnService：授权后由插件启动，前台服务常驻；状态机在 [TunnelRuntime]。
 * 启动 / 停止超时在这里看门狗：启动 55 s、停止 8 s。
 */
class VeylVpnService : VpnService() {
    companion object {
        private const val TAG = "VeylVpnService"
        const val ACTION_START = "org.dessage.veyl.tunnel.action.START"
        const val ACTION_STOP = "org.dessage.veyl.tunnel.action.STOP"
        const val EXTRA_PROFILE_ID = "org.dessage.veyl.tunnel.extra.PROFILE_ID"
        private const val START_TIMEOUT_MS = 55_000L
        private const val STOP_TIMEOUT_MS = 8_000L
        /** onCreate 后等 onStartCommand 的宽限；正常 startService 与 onCreate 同批到达。 */
        private const val START_COMMAND_GRACE_MS = 1_800L
        private const val MARKER_DIR = "veyl"
        private const val MARKER_FILE = "tunnel-active"

        fun stopIntent(context: Context): Intent =
            Intent(context, VeylVpnService::class.java).setAction(ACTION_STOP)

        private fun revokedError() = TunnelErrorInfo(
            code = "VPN_REVOKED",
            message = "系统或用户撤销了 VPN",
            hint = "重新连接；反复出现时检查系统 VPN 设置。",
        )

        private fun startTimeoutError() = TunnelErrorInfo(
            code = "TUNNEL_START_TIMEOUT",
            message = "启动超时（55 秒）",
            hint = "重试；弱网下稍后再试。",
        )

        private fun stopTimeoutError() = TunnelErrorInfo(
            code = "TUNNEL_STOP_TIMEOUT",
            message = "停止超时（8 秒），已强制收尾",
            hint = "重新检查连接状态。",
        )

        private fun corruptConfigError() = TunnelErrorInfo(
            code = TunnelIpcContract.TUNNEL_CONFIG_CORRUPT,
            message = "恢复配置损坏或版本不兼容",
            hint = "打开 App 重新连接以更新恢复配置。",
        )

        private fun invalidProfileError() = TunnelErrorInfo(
            code = TunnelIpcContract.INVALID_ARGUMENT,
            message = "缺少 profileId",
            hint = "重新连接；反复出现时重启 App。",
        )

        private fun startForegroundError(t: Throwable) = TunnelErrorInfo(
            code = "TUNNEL_START_FAILED",
            message = "无法启动前台服务：${t.javaClass.simpleName}",
            hint = "重试；反复失败时重启 App。",
        )
    }

    private lateinit var platform: VeylPlatformInterface
    private val mainHandler = Handler(Looper.getMainLooper())
    private val stopInProgress = AtomicBoolean(false)
    private var worker: Thread? = null
    private var foregroundStarted = false

    /** 本次 Service 实例是否收到过 onStartCommand；crashed-service 重启可能只跑 onCreate。 */
    private var startCommandReceived = false

    /**
     * 系统 always-on 恢复的一次尝试：失败时保留服务与错误通知，不 `stopSelf`。
     * lockdown 下隧道没起来会断网，服务消失得无声无息只会让用户更难排查。
     * 手动启动会把它重置为 false。
     */
    private var keepServiceOnFailure = false

    /** 单调令牌：手动启动 / 停止会作废仍在读盘或待投递的 always-on 恢复。 */
    private var restoreToken = 0L

    /** 本实例最近一次 token 启动的交接令牌；清理只按该令牌匹配，避免误删更新启动的文件。 */
    private var lastHandoffToken: String? = null

    /** 本实例的 always-on 读盘是否仍在飞；用于 beginRestore 被拒时避免清掉自己的恢复标记。 */
    private var restoreReadInFlight = false

    private lateinit var startWatchdog: Runnable
    private lateinit var stopWatchdog: Runnable
    private lateinit var orphanCleanup: Runnable

    override fun onCreate() {
        super.onCreate()
        platform = VeylPlatformInterface(this)
        TunnelNotification.ensureChannel(this)
        startWatchdog = Runnable {
            // 状态超时以 TunnelRuntime 的进程级看门狗为准；这里只补「Service 还活着」时的收尾：
            // CONNECTING → 走失败流程；已经被 runtime 置 FAILED → 只更新通知并 stopSelf。
            mainHandler.post {
                when (TunnelRuntime.status.state) {
                    ConnectionState.CONNECTING -> failWith(startTimeoutError(), ConnectionState.CONNECTING)
                    ConnectionState.FAILED -> {
                        updateNotification()
                        // always-on 失败保留服务，见 keepServiceOnFailure 的说明。
                        if (!keepServiceOnFailure) finishService()
                    }
                    else -> Unit
                }
            }
        }
        stopWatchdog = Runnable {
            if (stopInProgress.get() && TunnelRuntime.status.state == ConnectionState.DISCONNECTING) {
                Thread {
                    TunnelRuntime.abortWithError(stopTimeoutError(), ConnectionState.DISCONNECTING)
                    mainHandler.post { finishService() }
                }.start()
            }
        }
        // 系统按 start-requested 重启 crashed service 时可能只投递 onCreate、不投递 onStartCommand，
        // 旧进程留下的前台态与通知会一直挂着。宽限期后同时满足三条才收尾：
        //   1) 本实例没收到 onStartCommand；
        //   2) 运行时是 IDLE（本次进程没有在跑隧道）；
        //   3) 活动标记还在——它只由 startTunnel 在收到命令后写入，所以合法但投递慢的启动
        //      此时还没有标记，不会被误杀；而上次进程崩溃留下的标记正好命中目标场景。
        orphanCleanup = Runnable {
            if (startCommandReceived) return@Runnable
            if (TunnelRuntime.status.state != ConnectionState.IDLE) return@Runnable
            if (!activeMarkerFile().isFile) return@Runnable
            Log.w(TAG, "service restarted without onStartCommand; cleaning up orphan foreground state")
            cleanupForeground()
            clearActiveMarker()
            stopSelf()
        }
        mainHandler.postDelayed(orphanCleanup, START_COMMAND_GRACE_MS)
        logNotificationPermission()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        startCommandReceived = true
        mainHandler.removeCallbacks(orphanCleanup)
        when (intent?.action) {
            ACTION_STOP -> requestStop()
            ACTION_START -> startTunnel(intent)
            // null Intent / 系统 VpnService action：always-on 或系统重建，不带我们的 extras。
            // 只能从 Keystore 密文恢复配置；没有配置时仍然干净收尾。
            null, VpnService.SERVICE_INTERFACE -> restoreTunnel(intent)
            // 未知 action：系统拉起但没有可恢复的上下文，按原逻辑收尾。
            else -> handleUnconfiguredStart(intent)
        }
        // START_NOT_STICKY：进程被杀后系统不会带上次的 Intent 重启服务。
        // always-on 的重新拉起由系统以空 Intent / VpnService action 发起，走 restoreTunnel。
        return START_NOT_STICKY
    }

    override fun onRevoke() {
        Log.i(TAG, "VPN revoked by system")
        stopInProgress.set(true)
        restoreToken++
        cleanupHandoff()
        Thread {
            TunnelRuntime.abortWithError(revokedError())
            mainHandler.post { finishService() }
        }.start()
    }

    override fun onDestroy() {
        restoreToken++
        mainHandler.removeCallbacks(startWatchdog)
        mainHandler.removeCallbacks(stopWatchdog)
        mainHandler.removeCallbacks(orphanCleanup)
        // 正常停止走 finishService；撤销、进程回收等路径在这里兜底，别留下前台通知。
        cleanupForeground()
        clearActiveMarker()
        cleanupHandoff()
        // 保留 FAILED 终态（撤销/超时），正常停止时状态已经是 IDLE。
        val cleaned = TunnelRuntime.shutdown()
        if (cleaned) {
            // 兜底：本进程若没有 start 记录（如恢复前就没有配置），清掉上一进程留下的明文快照。
            // start 仍在飞时 shutdown 返回 false，快照由 start 线程在 server 关闭后删除。
            TunnelRuntime.deleteConfigSnapshot(this)
        }
        super.onDestroy()
    }

    /**
     * 未知 action 的系统拉起：没有可恢复的上下文，只清理收尾并 stopSelf，避免用户看到假 FAILED。
     * 用活动标记与 always-on 设置区分来源：标记还在 → 上次会话跨进程重启；always-on 指向本应用
     * → 系统开机拉起；否则是普通空 Intent。null Intent 与 VpnService action 走 [restoreTunnel]。
     */
    private fun handleUnconfiguredStart(intent: Intent?) {
        val state = TunnelRuntime.status.state
        if (state == ConnectionState.CONNECTING ||
            state == ConnectionState.CONNECTED ||
            state == ConnectionState.DISCONNECTING
        ) {
            Log.i(TAG, "ignore start without config while state=$state")
            return
        }
        // ALWAYS_ON_VPN_APP 是隐藏 API（SDK stub 里没有这个常量），只能按字面 key 读。
        val alwaysOnApp = runCatching {
            Settings.Secure.getString(contentResolver, "always_on_vpn_app")
        }.getOrNull()
        val source = when {
            activeMarkerFile().isFile -> "process-restart（活动标记还在，配置随进程丢失）"
            alwaysOnApp == packageName -> "always-on（系统按 always-on 设置拉起，未携带配置）"
            else -> "stray（普通空 Intent，未配置 always-on）"
        }
        Log.i(TAG, "ignore start without config: source=$source action=${intent?.action}")
        clearActiveMarker()
        cleanupForeground()
        stopSelf()
    }

    // ---------- 启动 ----------

    private fun startTunnel(intent: Intent?) {
        val token = intent?.getStringExtra(TunnelControlService.EXTRA_TOKEN)
        if (token.isNullOrBlank()) {
            handleMissingStartToken()
            return
        }
        startTunnelWithToken(intent, token)
    }

    /**
     * 无 token 的 ACTION_START 不是合法控制路径：打 warn 且绝不启动隧道。
     * 仅在确认没有运行中隧道、停机流程或在飞的 always-on 恢复时，才清理孤立前台并收尾。
     */
    private fun handleMissingStartToken() {
        Log.w(TAG, "ignore ACTION_START without token")
        val state = TunnelRuntime.status.state
        if (state != ConnectionState.IDLE ||
            worker?.isAlive == true ||
            stopInProgress.get() ||
            restoreReadInFlight ||
            keepServiceOnFailure ||
            TunnelRuntime.hasPendingControlStartOrRestore()
        ) {
            Log.i(TAG, "ignore tokenless start while state=$state")
            return
        }
        cleanupHandoff()
        if (lastHandoffToken == null) {
            // fresh 进程没有本实例令牌，安全收尾时一并清掉上一进程残留的 handoff 与 .tmp。
            TunnelConfigHandoff.delete(TunnelConfigHandoff.fileUnder(filesDir))
        }
        clearActiveMarker()
        cleanupForeground()
        stopSelf()
    }

    /**
     * 新 token 路径：ControlService 已经消费授权放行并设置 serviceStartPending。
     * 任何在 prepareStart 之前的失败都用 failControlStartDispatch 收敛，不留 CONNECTING 等 55 s 看门狗。
     */
    private fun startTunnelWithToken(intent: Intent, token: String) {
        if (worker?.isAlive == true) {
            Log.i(TAG, "ignore token start: worker already running")
            cleanupHandoffForToken(token)
            return
        }
        if (stopInProgress.get()) {
            Log.i(TAG, "ignore token start while stopping")
            cleanupHandoffForToken(token)
            return
        }

        val profileId = intent.getStringExtra(EXTRA_PROFILE_ID)
        if (profileId.isNullOrBlank()) {
            if (TunnelRuntime.consumeServiceStartPending()) {
                keepServiceOnFailure = false
                restoreToken++
                lastHandoffToken = token
                failControlStart(token, invalidProfileError())
            } else {
                Log.i(TAG, "ignore token start without profile or approved dispatch")
                cleanupHandoffForToken(token)
            }
            return
        }

        val startedForegroundHere = !foregroundStarted
        if (startedForegroundHere) {
            try {
                startForegroundCompat()
            } catch (t: Throwable) {
                Log.w(TAG, "token start foreground failed: ${t.javaClass.simpleName}")
                if (TunnelRuntime.consumeServiceStartPending()) {
                    keepServiceOnFailure = false
                    restoreToken++
                    lastHandoffToken = token
                    failControlStart(token, startForegroundError(t))
                } else {
                    cleanupHandoffForToken(token)
                }
                return
            }
        }

        val file = TunnelConfigHandoff.fileUnder(filesDir)
        when (val consumed = TunnelConfigHandoff.consume(file, token, profileId)) {
            is TunnelConfigHandoff.ConsumeResult.Ready -> {
                // 只有 ControlService.beginControlStart 接受并派发的那次启动才能消费放行标记；
                // 授权等待（CONNECTING/REQUESTING_PERMISSION）、重复派发与 55 s 超时后的
                // 晚到 ACTION_START 都不命中，不能把隧道重新拉起来。
                if (!TunnelRuntime.consumeServiceStartPending()) {
                    Log.i(TAG, "ignore token start without approved dispatch")
                    if (startedForegroundHere) cleanupForeground()
                    return
                }
                keepServiceOnFailure = false
                restoreToken++
                lastHandoffToken = token
                launchWorker(consumed.config, consumed.profileId)
            }
            is TunnelConfigHandoff.ConsumeResult.Failed -> {
                if (consumed.code == TunnelIpcContract.INVALID_STATE) {
                    // 文件已被更新的一次启动覆盖：不删文件，也不动新启动的放行标记。
                    Log.w(TAG, "token start ignored: handoff token mismatch")
                    if (startedForegroundHere) cleanupForeground()
                    return
                }
                if (!TunnelRuntime.consumeServiceStartPending()) {
                    Log.i(TAG, "ignore unapproved token start after handoff failure")
                    if (startedForegroundHere) cleanupForeground()
                    cleanupHandoffForToken(token)
                    return
                }
                keepServiceOnFailure = false
                restoreToken++
                lastHandoffToken = token
                failControlStart(
                    token,
                    TunnelErrorInfo(
                        code = consumed.code,
                        message = consumed.message,
                        hint = "重新连接；反复失败时重启 App。",
                    ),
                )
            }
        }
    }

    private fun failControlStart(token: String, error: TunnelErrorInfo) {
        Log.w(TAG, "token start failed: ${error.code}")
        cleanupHandoffForToken(token)
        failWith(error, controlStart = true)
    }

    /**
     * 系统拉起（always-on / 无 extras）：配置只存在于 Keystore 密文里，读盘放工作线程，
     * 不阻塞 onStartCommand。状态机与通知走同一条启动流程，App 之后起来 `tunnelStatus` 会对上。
     */
    private fun restoreTunnel(intent: Intent?) {
        if (stopInProgress.get()) {
            Log.i(TAG, "ignore always-on start while stopping")
            TunnelRuntime.endRestore()
            return
        }
        val state = TunnelRuntime.status.state
        if (state == ConnectionState.CONNECTING ||
            state == ConnectionState.CONNECTED ||
            state == ConnectionState.DISCONNECTING
        ) {
            Log.i(TAG, "ignore always-on start while state=$state")
            TunnelRuntime.endRestore()
            return
        }
        if (!TunnelRuntime.beginRestore()) {
            Log.i(TAG, "always-on restore ignored: start or restore in progress")
            // 若是本实例另一条读盘仍在飞，不能清掉它的恢复标记；其余情况 endRestore 是 no-op。
            if (!restoreReadInFlight) {
                TunnelRuntime.endRestore()
            }
            return
        }
        restoreReadInFlight = true
        keepServiceOnFailure = true
        val token = ++restoreToken
        Thread({
            val result = try {
                TunnelConfigStore.loadForRestore(this)
            } catch (t: Throwable) {
                Log.w(TAG, "always-on restore read failed: ${t.javaClass.simpleName}")
                TunnelConfigStore.LoadResult.Corrupt("restore read failed")
            }
            mainHandler.post {
                restoreReadInFlight = false
                if (token != restoreToken) {
                    Log.i(TAG, "always-on restore superseded before apply")
                    TunnelRuntime.endRestore()
                    return@post
                }
                when (result) {
                    TunnelConfigStore.LoadResult.Missing -> {
                        Log.i(
                            TAG,
                            "always-on start without persisted config; " +
                                "action=${intent?.action} marker=${activeMarkerFile().isFile}; cleaning up",
                        )
                        keepServiceOnFailure = false
                        clearActiveMarker()
                        cleanupForeground()
                        TunnelRuntime.endRestore()
                        stopSelf()
                    }
                    is TunnelConfigStore.LoadResult.Corrupt,
                    is TunnelConfigStore.LoadResult.Unsupported -> {
                        val kind = if (result is TunnelConfigStore.LoadResult.Corrupt) "corrupt" else "unsupported"
                        Log.w(TAG, "always-on restore config unavailable: $kind")
                        if (!foregroundStarted) {
                            val fgError = try {
                                startForegroundCompat()
                                null
                            } catch (t: Throwable) {
                                Log.w(TAG, "restore foreground failed: ${t.javaClass.simpleName}")
                                startForegroundError(t)
                            }
                            if (fgError != null) {
                                keepServiceOnFailure = false
                                failWith(fgError, controlStart = true)
                                return@post
                            }
                        }
                        markActive()
                        failWith(corruptConfigError(), controlStart = true)
                    }
                    is TunnelConfigStore.LoadResult.Ok -> {
                        // 读盘期间可能已被手动启动或另一次恢复接管。
                        val current = TunnelRuntime.status.state
                        if (worker?.isAlive == true ||
                            current == ConnectionState.CONNECTING ||
                            current == ConnectionState.CONNECTED ||
                            current == ConnectionState.DISCONNECTING
                        ) {
                            Log.i(TAG, "always-on restore superseded by running start")
                            TunnelRuntime.endRestore()
                            return@post
                        }
                        if (token != restoreToken || stopInProgress.get()) {
                            Log.i(TAG, "always-on restore superseded before launch")
                            TunnelRuntime.endRestore()
                            return@post
                        }
                        if (!foregroundStarted) {
                            try {
                                startForegroundCompat()
                            } catch (t: Throwable) {
                                Log.w(TAG, "restore foreground failed: ${t.javaClass.simpleName}")
                                keepServiceOnFailure = false
                                failWith(startForegroundError(t), controlStart = true)
                                return@post
                            }
                        }
                        Log.i(TAG, "always-on restore starting with persisted config")
                        launchWorker(result.restored.config, result.restored.profileId)
                    }
                }
            }
        }, "veyl-tunnel-restore").start()
    }

    /** 手动启动与 always-on 恢复共用的启动线程：活动标记、看门狗与 TunnelRuntime.start。 */
    private fun launchWorker(configJson: String, profileId: String?) {
        // 活动标记：进程被回收后，空 Intent 的系统拉起据此认出「上次会话丢了配置」。
        markActive()
        mainHandler.removeCallbacks(startWatchdog)
        mainHandler.postDelayed(startWatchdog, START_TIMEOUT_MS)

        worker = Thread({
            try {
                if (TunnelRuntime.start(this, platform, configJson, profileId) { requestStop() }) {
                    mainHandler.removeCallbacks(startWatchdog)
                    mainHandler.post { updateNotification() }
                }
            } catch (t: Throwable) {
                mainHandler.removeCallbacks(startWatchdog)
                val message = t.message ?: t.javaClass.simpleName
                mainHandler.post {
                    failWith(
                        TunnelErrorInfo(
                            "TUNNEL_START_FAILED",
                            message,
                            hint = "重试；反复失败时重启 App。",
                        ),
                        ConnectionState.CONNECTING,
                    )
                }
            }
        }, "veyl-tunnel-start").also { it.start() }
    }

    // ---------- 停止 ----------

    private fun requestStop() {
        if (!stopInProgress.compareAndSet(false, true)) return
        keepServiceOnFailure = false
        // 停止优先：作废在飞的 always-on 恢复，别让它在停止后把隧道又拉起来。
        restoreToken++
        cleanupHandoff()
        TunnelRuntime.beginStop()
        mainHandler.removeCallbacks(startWatchdog)
        mainHandler.postDelayed(stopWatchdog, STOP_TIMEOUT_MS)
        updateNotification()
        Thread({
            TunnelRuntime.stop()
            mainHandler.removeCallbacks(stopWatchdog)
            mainHandler.post { finishService() }
        }, "veyl-tunnel-stop").start()
    }

    private fun failWith(
        error: TunnelErrorInfo,
        expected: ConnectionState? = null,
        controlStart: Boolean = false,
    ) {
        Log.e(TAG, "tunnel failed: ${error.code} ${error.message}")
        cleanupHandoff()
        // closeService 可能阻塞，失败收尾放到工作线程，主线程只负责收通知。
        Thread({
            if (controlStart) {
                // restore 失败（含 Corrupt/Unsupported）与 token 启动早退都要清掉恢复标记，
                // 再走控制启动失败收敛；FAILED 保活服务由主线程按 keepServiceOnFailure 决定去留。
                TunnelRuntime.endRestore()
                TunnelRuntime.failControlStartDispatch(error)
            } else {
                TunnelRuntime.abortWithError(error, expected)
            }
            mainHandler.post {
                updateNotification()
                if (keepServiceOnFailure) {
                    // always-on 恢复失败：保留服务与错误通知（lockdown 下断网时用户能看到
                    // 发生了什么），等下一次系统拉起或用户打开 App 重试。
                    Log.w(TAG, "always-on restore failed; service kept for visibility")
                } else {
                    finishService()
                }
            }
        }, "veyl-tunnel-fail").start()
    }

    private fun finishService() {
        cleanupForeground()
        clearActiveMarker()
        cleanupHandoff()
        stopInProgress.set(false)
        stopSelf()
    }

    private fun cleanupHandoff() {
        val token = lastHandoffToken ?: return
        val file = TunnelConfigHandoff.fileUnder(filesDir)
        TunnelConfigHandoff.deleteIfTokenMatches(file, token)
    }

    private fun cleanupHandoffForToken(token: String) {
        val file = TunnelConfigHandoff.fileUnder(filesDir)
        TunnelConfigHandoff.deleteIfTokenMatches(file, token)
    }

    private fun cleanupForeground() {
        // 不 early-return：crashed-service 重启的新进程里 foregroundStarted 是 false，
        // 但系统还挂着旧进程的 isForeground 与通知，这里要一并清掉。
        foregroundStarted = false
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        runCatching {
            getSystemService(NotificationManager::class.java)?.cancel(TunnelNotification.NOTIFICATION_ID)
        }
    }

    private fun activeMarkerFile(): File = File(File(filesDir, MARKER_DIR), MARKER_FILE)

    private fun markActive() {
        runCatching {
            val file = activeMarkerFile()
            file.parentFile?.mkdirs()
            file.writeText("")
        }.onFailure { Log.w(TAG, "write active marker failed: ${it.message}") }
    }

    private fun clearActiveMarker() {
        runCatching { activeMarkerFile().delete() }
    }

    // ---------- libbox 平台回调 ----------

    /**
     * 由 libbox 在 startOrReloadService 时回调。签名来自 AAR：
     * `int openTun(TunOptions)`；返回 TUN 的文件描述符。
     */
    fun openTunFromLibbox(options: TunOptions): Int {
        if (prepare(this) != null) {
            error("VPN 权限未授予或已被撤销")
        }

        val builder = Builder()
            .setSession("veyl-cli")
            .setMtu(options.getMTU())
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            builder.setMetered(false)
        }

        val inet4Address = options.inet4Address
        while (inet4Address.hasNext()) {
            val address = inet4Address.next()
            builder.addAddress(address.address(), address.prefix())
        }
        val inet6Address = options.inet6Address
        while (inet6Address.hasNext()) {
            val address = inet6Address.next()
            builder.addAddress(address.address(), address.prefix())
        }

        if (options.autoRoute) {
            if (options.getDNSMode().value != Libbox.DNSModeDisabled) {
                val dnsServers = options.dnsServerAddress
                while (dnsServers.hasNext()) {
                    builder.addDnsServer(dnsServers.next())
                }
            }

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                var hasV4Route = false
                val inet4Route = options.inet4RouteAddress
                while (inet4Route.hasNext()) {
                    hasV4Route = true
                    builder.addRoute(inet4Route.next().toIpPrefix())
                }
                if (!hasV4Route && options.inet4Address.hasNext()) {
                    builder.addRoute("0.0.0.0", 0)
                }

                var hasV6Route = false
                val inet6Route = options.inet6RouteAddress
                while (inet6Route.hasNext()) {
                    hasV6Route = true
                    builder.addRoute(inet6Route.next().toIpPrefix())
                }
                if (!hasV6Route && options.inet6Address.hasNext()) {
                    builder.addRoute("::", 0)
                }

                val inet4Exclude = options.inet4RouteExcludeAddress
                while (inet4Exclude.hasNext()) {
                    builder.excludeRoute(inet4Exclude.next().toIpPrefix())
                }
                val inet6Exclude = options.inet6RouteExcludeAddress
                while (inet6Exclude.hasNext()) {
                    builder.excludeRoute(inet6Exclude.next().toIpPrefix())
                }
            } else {
                val inet4Route = options.inet4RouteRange
                while (inet4Route.hasNext()) {
                    val route = inet4Route.next()
                    builder.addRoute(route.address(), route.prefix())
                }
                val inet6Route = options.inet6RouteRange
                while (inet6Route.hasNext()) {
                    val route = inet6Route.next()
                    builder.addRoute(route.address(), route.prefix())
                }
            }

            val includePackage = options.includePackage
            while (includePackage.hasNext()) {
                try {
                    builder.addAllowedApplication(includePackage.next())
                } catch (t: Throwable) {
                    Log.w(TAG, "addAllowedApplication failed: ${t.message}")
                }
            }
            val excludePackage = options.excludePackage
            while (excludePackage.hasNext()) {
                try {
                    builder.addDisallowedApplication(excludePackage.next())
                } catch (t: Throwable) {
                    Log.w(TAG, "addDisallowedApplication failed: ${t.message}")
                }
            }
        }

        // 排除自身包名，让控制面走底层网络；失败只记录，不阻断启动。
        try {
            builder.addDisallowedApplication(packageName)
            Log.i(TAG, "addDisallowedApplication($packageName) ok")
        } catch (t: Throwable) {
            Log.w(TAG, "addDisallowedApplication($packageName) failed: ${t.message}")
        }

        if (TunnelRuntime.isStopRequested()) {
            error("veyl-tunnel: 已请求停止，取消建立 TUN")
        }
        val pfd = builder.establish() ?: error("establish() 返回 null：VPN 权限被撤销？")
        TunnelRuntime.attachTun(pfd)
        Log.i(TAG, "TUN established: fd=${pfd.fd} mtu=${options.getMTU()}")
        return pfd.fd
    }

    private fun RoutePrefix.toIpPrefix() =
        android.net.IpPrefix(InetAddress.getByName(address()), prefix())

    // ---------- 通知 ----------

    private fun startForegroundCompat() {
        val notification = TunnelNotification.build(this, TunnelRuntime.status)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(
                TunnelNotification.NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            )
        } else {
            startForeground(TunnelNotification.NOTIFICATION_ID, notification)
        }
        foregroundStarted = true
    }

    private fun updateNotification() {
        if (!foregroundStarted) return
        val manager = getSystemService(NotificationManager::class.java) ?: return
        runCatching {
            manager.notify(
                TunnelNotification.NOTIFICATION_ID,
                TunnelNotification.build(this, TunnelRuntime.status),
            )
        }
    }

    /** Android 13+ 未授予 POST_NOTIFICATIONS 时服务照跑，但通知可能不显示；先记下来。 */
    private fun logNotificationPermission() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        val granted = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
        Log.i(TAG, "POST_NOTIFICATIONS granted=$granted")
    }
}
