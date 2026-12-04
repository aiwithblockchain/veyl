package xyz.dessage.veyl.tunnel

import android.content.Context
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
 * 进程内的 libbox 运行时。A0-3b 只做「硬编码配置启动 / 停止」，
 * A1 会在这里接五态状态机与重启对账。
 *
 * TUN fd 归这里所有：Service 实例可能先于 start 线程销毁，fd 放进程级才能保证关闭。
 */
object TunnelRuntime {
    private const val TAG = "VeylTunnel"

    enum class State { IDLE, STARTING, RUNNING, STOPPING, FAILED }

    @Volatile
    var state: State = State.IDLE
        private set

    @Volatile
    var lastError: String? = null
        private set

    private var commandServer: CommandServer? = null
    private var setupDone = false
    private var stopCallback: (() -> Unit)? = null
    private var stopRequested = false
    private var tun: ParcelFileDescriptor? = null

    /**
     * 启动 libbox。RUNNING 返回 true；被并发 stop 取消返回 false；失败置 FAILED 并抛出。
     */
    fun start(
        context: Context,
        platform: PlatformInterface,
        configJson: String,
        onStopRequested: () -> Unit,
    ): Boolean {
        val server = prepareStart(context, platform, onStopRequested)
        try {
            // CommandServer.start() 必须先于 startOrReloadService：它负责建立 command.sock。
            server.start()
            server.startOrReloadService(configJson, OverrideOptions())
        } catch (t: Throwable) {
            val aborted = synchronized(this) {
                val wasStopRequested = stopRequested
                if (commandServer === server) commandServer = null
                stopCallback = null
                closeTunLocked()
                if (wasStopRequested) {
                    state = State.IDLE
                } else {
                    lastError = t.describe()
                    state = State.FAILED
                }
                wasStopRequested
            }
            runCatching { server.closeService() }
            runCatching { server.close() }
            if (aborted) {
                Log.i(TAG, "start aborted by stop request")
                return false
            }
            Log.e(TAG, "libbox start failed: $lastError", t)
            throw t
        }

        val aborted = synchronized(this) {
            if (stopRequested) {
                if (commandServer === server) commandServer = null
                stopCallback = null
                closeTunLocked()
                state = State.IDLE
                true
            } else {
                state = State.RUNNING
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
        onStopRequested: () -> Unit,
    ): CommandServer {
        check(commandServer == null) { "veyl-tunnel: 隧道已在运行" }
        state = State.STARTING
        lastError = null
        stopRequested = false
        stopCallback = onStopRequested

        val server = try {
            setupLibbox(context)
            CommandServer(handler, platform)
        } catch (t: Throwable) {
            lastError = t.describe()
            state = State.FAILED
            stopCallback = null
            Log.e(TAG, "libbox prepare failed: $lastError", t)
            throw t
        }
        commandServer = server
        return server
    }

    /**
     * 停止。STARTING 时只置 stopRequested 并关闭已建立的 TUN，
     * 由 start 线程在 openTun/返回处自行收尾，避免在 native 启动过程中 close server。
     */
    @Synchronized
    fun stop() {
        stopRequested = true
        stopCallback = null
        closeTunLocked()

        val server = commandServer
        when {
            server == null -> {
                state = State.IDLE
                Log.i(TAG, "stop requested, nothing running")
            }

            state == State.STARTING -> {
                // 不在这里 close server：start 线程返回时会看到 stopRequested 并收尾。
                state = State.IDLE
                Log.i(TAG, "stop requested while starting, start thread will clean up")
            }

            else -> {
                state = State.STOPPING
                runCatching { server.closeService() }
                    .onFailure { Log.w(TAG, "closeService failed: ${it.message}") }
                runCatching { server.close() }
                commandServer = null
                state = State.IDLE
                Log.i(TAG, "libbox service stopped")
            }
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

    @Synchronized
    fun closeTun() {
        closeTunLocked()
    }

    /** Service 侧的非 libbox 失败（缺配置、读写失败等），让 UI 能查到原因。 */
    @Synchronized
    fun markFailure(message: String) {
        stopRequested = true
        stopCallback = null
        closeTunLocked()
        if (state != State.FAILED) {
            lastError = message
            state = State.FAILED
        }
    }

    private fun closeTunLocked() {
        tun?.let { runCatching { it.close() } }
        tun = null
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
            },
        )
        setupDone = true
        Log.i(TAG, "libbox ${Libbox.version()} setup, base=${context.filesDir.path}")
    }

    private fun Throwable.describe(): String =
        message?.takeIf { it.isNotBlank() } ?: javaClass.simpleName

    private val handler = object : CommandServerHandler {
        override fun serviceReload() {
            Log.i(TAG, "serviceReload requested by libbox")
        }

        override fun serviceStop() {
            Log.i(TAG, "serviceStop requested by libbox")
            stopCallback?.invoke()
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
