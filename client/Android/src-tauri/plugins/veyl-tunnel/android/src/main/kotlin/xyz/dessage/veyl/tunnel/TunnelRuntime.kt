package xyz.dessage.veyl.tunnel

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.util.Log
import io.nekohasekai.libbox.CommandServer
import io.nekohasekai.libbox.CommandServerHandler
import io.nekohasekai.libbox.Libbox
import io.nekohasekai.libbox.OverrideOptions
import io.nekohasekai.libbox.PlatformInterface
import io.nekohasekai.libbox.SetupOptions
import io.nekohasekai.libbox.SystemProxyStatus

/**
 * 进程内的 libbox 运行时：五态状态机 + CommandServer + 进程级 TUN fd。
 *
 * TUN fd 归这里所有：Service 实例可能先于 start 线程销毁，fd 放进程级才能保证关闭。
 * 状态经 [statusListener] 推给插件（A1-3 接 statusChannel）。
 */
object TunnelRuntime {
    private const val TAG = "VeylTunnel"
    private const val START_TIMEOUT_MS = 55_000L

    private val machine = TunnelStateMachine { status ->
        Log.i(TAG, "status: ${status.toJson()}")
        statusListener?.invoke(status)
    }

    /** A1-3 会把它接到 Tauri `Channel<TunnelStatusUpdate>`。 */
    @Volatile
    var statusListener: ((TunnelStatus) -> Unit)? = null

    val status: TunnelStatus get() = machine.status

    /** 给 `tunnelStatus` 用：返回带新 `updatedAt` 的当前状态。 */
    fun freshStatus(): TunnelStatus = machine.fresh()

    private val mainHandler = Handler(Looper.getMainLooper())

    /**
     * 启动超时放在进程级（不挂 Service 实例）：Service 先于 55 s 销毁时，
     * 状态仍会从 CONNECTING 收敛到 FAILED，而不是永远卡住。
     */
    private val startTimeout = Runnable {
        abortWithError(
            TunnelErrorInfo(
                code = "TUNNEL_START_TIMEOUT",
                message = "启动超时（55 秒）",
                hint = "重试；弱网下稍后再试。",
            ),
            ConnectionState.CONNECTING,
        )
    }

    private fun armStartTimeout() {
        mainHandler.removeCallbacks(startTimeout)
        mainHandler.postDelayed(startTimeout, START_TIMEOUT_MS)
    }

    private fun cancelStartTimeout() {
        mainHandler.removeCallbacks(startTimeout)
    }

    private var commandServer: CommandServer? = null
    private var setupDone = false
    private var stopCallback: (() -> Unit)? = null
    private var stopRequested = false
    private var tun: ParcelFileDescriptor? = null

    /** start 线程是否仍在 libbox 启动流程里；此期间 stop 不 close native，交给 start 线程收尾。 */
    @Volatile
    private var startInFlight = false

    /** 已经由 abortWithError 强制置 FAILED；start 线程收尾时不得再翻回 IDLE。 */
    @Volatile
    private var failedAbort = false

    /**
     * 启动 libbox。RUNNING 返回 true；被并发 stop 取消返回 false；失败置 FAILED 并抛出。
     */
    fun start(
        context: Context,
        platform: PlatformInterface,
        configJson: String,
        profileId: String?,
        onStopRequested: () -> Unit,
    ): Boolean {
        val server = prepareStart(context, platform, profileId, onStopRequested)
        try {
            // CommandServer.start() 必须先于 startOrReloadService：它负责建立 command.sock。
            server.start()
            server.startOrReloadService(configJson, OverrideOptions())
        } catch (t: Throwable) {
            val aborted = synchronized(this) {
                cancelStartTimeout()
                val wasStopRequested = stopRequested
                startInFlight = false
                if (commandServer === server) commandServer = null
                stopCallback = null
                closeTunLocked()
                if (wasStopRequested && !failedAbort && machine.status.state != ConnectionState.FAILED) {
                    machine.idle()
                }
                wasStopRequested
            }
            runCatching { server.closeService() }
            runCatching { server.close() }
            if (aborted) {
                Log.i(TAG, "start aborted by stop request")
                return false
            }
            val error = startFailedError(t)
            Log.e(TAG, "libbox start failed: ${error.message}", t)
            machine.failed(error)
            throw t
        }

        val aborted = synchronized(this) {
            cancelStartTimeout()
            startInFlight = false
            if (stopRequested) {
                if (commandServer === server) commandServer = null
                stopCallback = null
                closeTunLocked()
                if (!failedAbort && machine.status.state != ConnectionState.FAILED) machine.idle()
                true
            } else {
                // 在锁内迁移到 CONNECTED，避免与并发 stop 的 DISCONNECTING/IDLE 互相覆盖。
                machine.connected()
                // 同一把锁内接 command client：与 stop 的 close 串行，避免竞态与 client 泄漏。
                CommandBridge.connect()
                false
            }
        }
        if (aborted) {
            Log.i(TAG, "start aborted by stop request")
            runCatching { server.closeService() }
            runCatching { server.close() }
            return false
        }
        Log.i(TAG, "libbox service started")
        return true
    }

    @Synchronized
    private fun prepareStart(
        context: Context,
        platform: PlatformInterface,
        profileId: String?,
        onStopRequested: () -> Unit,
    ): CommandServer {
        check(commandServer == null) { "veyl-tunnel: 隧道已在运行" }
        stopRequested = false
        failedAbort = false
        startInFlight = true
        stopCallback = onStopRequested
        machine.connecting(TunnelSubstate.STARTING_SERVICE, profileId)
        armStartTimeout()

        val server = try {
            setupLibbox(context)
            CommandServer(handler, platform)
        } catch (t: Throwable) {
            val error = startFailedError(t)
            stopCallback = null
            startInFlight = false
            Log.e(TAG, "libbox prepare failed: ${error.message}", t)
            machine.failed(error)
            throw t
        }
        commandServer = server
        return server
    }

    /** 停止入口：先置 DISCONNECTING；start 在飞时只打标记，不与 native 启动流程并发 close。 */
    fun stop() {
        beginStop()
        // start 在飞时保留启动计时器：native 挂住时要靠它把 DISCONNECTING 收敛到 FAILED。
        if (!startInFlight) {
            cancelStartTimeout()
        }
        val server = synchronized(this) {
            stopCallback = null
            closeTunLocked()
            // 与 start 的 connect 同一把锁：先关 client 再关 command server。
            CommandBridge.close()
            if (startInFlight) {
                Log.i(TAG, "stop requested while start in flight, start thread will clean up")
                return
            }
            val current = commandServer
            if (current == null) {
                machine.idle()
                return
            }
            commandServer = null
            current
        }
        runCatching { server.closeService() }
            .onFailure { Log.w(TAG, "closeService failed: ${it.message}") }
        runCatching { server.close() }
        machine.idle()
        Log.i(TAG, "libbox service stopped")
    }

    @Synchronized
    fun beginStop() {
        stopRequested = true
        if (machine.status.state != ConnectionState.DISCONNECTING) {
            machine.disconnecting()
        }
    }

    /**
     * 拉起系统 VPN 授权弹窗前调用：进入 connecting/requesting_permission，让 UI 显示
     * 「等待系统授权」。复用进程级启动看门狗——弹窗被系统吞掉或 Activity 重建时，
     * 55 s 后由 [abortWithError] 收敛到 FAILED，而不是永远停在 CONNECTING。
     */
    @Synchronized
    fun requestPermission(profileId: String?) {
        Log.i(TAG, "requesting VPN permission, profile=$profileId")
        machine.connecting(TunnelSubstate.REQUESTING_PERMISSION, profileId)
        armStartTimeout()
    }

    /**
     * 授权被取消（用户拒绝 / 启动参数丢失 / 拉起弹窗失败）时收敛回 IDLE。
     * 只在仍处于「等待授权」时生效；看门狗已置 FAILED 时不覆盖，保留超时错误。
     */
    @Synchronized
    fun permissionAborted(reason: String) {
        val current = machine.status
        if (current.state == ConnectionState.CONNECTING &&
            current.substate == TunnelSubstate.REQUESTING_PERMISSION
        ) {
            cancelStartTimeout()
            machine.idle()
            Log.i(TAG, "permission aborted: $reason")
        } else {
            Log.i(
                TAG,
                "permission abort ignored in state=${current.state}/${current.substate?.wire}: $reason",
            )
        }
    }

    /**
     * 授权通过、即将拉起 VpnService 时调用：把 requesting_permission 收敛回 IDLE。
     *
     * 必须先行，否则 VeylVpnService.startTunnel 的「连接中」守卫会看到 CONNECTING 直接返回，
     * prepareStart 永远不执行，全新安装/撤销权限后的首次连接必失败。
     * 看门狗已置 FAILED 时是 no-op：服务守卫对 FAILED 放行，prepareStart 会重置后正常起。
     */
    @Synchronized
    fun permissionGranted() {
        val current = machine.status
        if (current.state == ConnectionState.CONNECTING &&
            current.substate == TunnelSubstate.REQUESTING_PERMISSION
        ) {
            cancelStartTimeout()
            machine.idle()
            Log.i(TAG, "permission granted, hand over to VpnService")
        }
    }

    /**
     * 强制失败收尾（启动/停止超时、系统撤销）。关闭 server 与 TUN 后把状态置 FAILED，
     * 不经过 IDLE，好让 UI 看到原因。
     *
     * [expected] 非空时只在对应状态生效（启动超时 → CONNECTING，停止超时 → DISCONNECTING）；
     * IDLE / FAILED 下不重复置失败。
     */
    fun abortWithError(error: TunnelErrorInfo, expected: ConnectionState? = null) {
        val server = synchronized(this) {
            cancelStartTimeout()
            val currentState = machine.status.state
            val applicable = when (expected) {
                null -> currentState != ConnectionState.FAILED
                // 启动超时也覆盖「已经进入 DISCONNECTING 但 start 线程仍挂住」的组合。
                ConnectionState.CONNECTING ->
                    currentState == ConnectionState.CONNECTING || startInFlight
                else -> currentState == expected
            }
            if (!applicable) {
                Log.i(TAG, "abort ignored in state=$currentState (expected=$expected)")
                return
            }
            if (startInFlight) {
                Log.w(TAG, "force abort while start in flight: ${error.code}")
            }
            stopRequested = true
            stopCallback = null
            startInFlight = false
            failedAbort = true
            closeTunLocked()
            CommandBridge.close()
            val current = commandServer
            commandServer = null
            current
        }
        if (server != null) {
            runCatching { server.closeService() }
            runCatching { server.close() }
        }
        machine.failed(error)
        Log.w(TAG, "tunnel aborted: ${error.code} ${error.message}")
    }

    /** Service 销毁时清资源，但保留 FAILED 终态（撤销/超时要能在销毁后被读到）。 */
    @Synchronized
    fun shutdown() {
        // start 仍可能在飞：保留进程级启动看门狗，让状态最终收敛；否则取消。
        if (!startInFlight) {
            cancelStartTimeout()
        }
        if (startInFlight) {
            // 不能在这里 close native：start 线程可能停在 startOrReloadService 里。
            // 它返回时会看到 stopRequested，自行 close server/TUN 并收尾。
            stopRequested = true
            Log.i(TAG, "shutdown while start in flight, start thread will clean up")
            return
        }
        CommandBridge.close()
        val server = commandServer
        commandServer = null
        stopCallback = null
        closeTunLocked()
        if (server != null) {
            runCatching { server.closeService() }
            runCatching { server.close() }
        }
        if (machine.status.state != ConnectionState.FAILED) {
            machine.idle()
        }
    }

    @Synchronized
    fun isStopRequested(): Boolean = stopRequested

    /** 由 openTun 回调在 establish 之后登记 fd；期间收到 stop 则立即关闭并放弃。 */
    @Synchronized
    fun attachTun(pfd: ParcelFileDescriptor) {
        if (stopRequested) {
            runCatching { pfd.close() }
            error("veyl-tunnel: 已请求停止，放弃 TUN")
        }
        closeTunLocked()
        tun = pfd
    }

    private fun closeTunLocked() {
        tun?.let { runCatching { it.close() } }
        tun = null
    }

    private fun startFailedError(t: Throwable): TunnelErrorInfo {
        val message = t.message?.takeIf { it.isNotBlank() } ?: t.javaClass.simpleName
        return TunnelErrorInfo(
            code = "TUNNEL_START_FAILED",
            message = message,
            hint = "重试；反复失败时重启 App。",
        )
    }

    private fun setupLibbox(context: Context) {
        if (setupDone) return
        Libbox.setup(
            SetupOptions().apply {
                basePath = context.filesDir.path
                workingPath = context.filesDir.path
                tempPath = context.cacheDir.path
                logMaxLines = 3000
                debug = true
                crashReportSource = "veyl-android"
                appVersion = "0.1.0"
                appMarketingVersion = "0.1.0"
                oomKillerEnabled = false
                powerReportEnabled = false
                // 与 SFA 的 Bugs.fixAndroidStack 同口径：绕开 golang/go#68760 的 JNI 回调栈问题。
                fixAndroidStack = true
            },
        )
        setupDone = true
        Log.i(TAG, "libbox ${Libbox.version()} setup, base=${context.filesDir.path}")
    }

    private val handler = object : CommandServerHandler {
        override fun serviceReload() {
            Log.i(TAG, "serviceReload requested by libbox")
        }

        override fun serviceStop() {
            Log.i(TAG, "serviceStop requested by libbox")
            // libbox 在 JNI 回调线程里调这里，统一回主线程再停服务。
            mainHandler.post { stopCallback?.invoke() }
        }

        override fun setSystemProxyEnabled(enabled: Boolean) {}

        override fun getSystemProxyStatus(): SystemProxyStatus =
            SystemProxyStatus().apply {
                available = false
                this.enabled = false
            }

        override fun connectSSHAgent(): Int =
            throw UnsupportedOperationException("veyl-tunnel: SSH agent 未实现")

        override fun triggerNativeCrash() {}

        override fun writeDebugMessage(message: String) {
            Log.d(TAG, "libbox: $message")
        }
    }
}
