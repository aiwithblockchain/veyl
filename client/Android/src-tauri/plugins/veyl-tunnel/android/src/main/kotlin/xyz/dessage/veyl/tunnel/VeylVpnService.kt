package xyz.dessage.veyl.tunnel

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
        const val ACTION_START = "xyz.dessage.veyl.tunnel.action.START"
        const val ACTION_STOP = "xyz.dessage.veyl.tunnel.action.STOP"
        const val EXTRA_CONFIG = "xyz.dessage.veyl.tunnel.extra.CONFIG"
        const val EXTRA_PROFILE_ID = "xyz.dessage.veyl.tunnel.extra.PROFILE_ID"
        const val DEV_PROFILE_NAME = "veyl-dev-profile.json"
        private const val DEV_PROFILE_ID = "dev"
        private const val START_TIMEOUT_MS = 55_000L
        private const val STOP_TIMEOUT_MS = 8_000L

        fun startIntent(context: Context, config: String? = null, profileId: String? = null): Intent =
            Intent(context, VeylVpnService::class.java).setAction(ACTION_START).apply {
                config?.let { putExtra(EXTRA_CONFIG, it) }
                profileId?.let { putExtra(EXTRA_PROFILE_ID, it) }
            }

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
    }

    private lateinit var platform: VeylPlatformInterface
    private val mainHandler = Handler(Looper.getMainLooper())
    private val stopInProgress = AtomicBoolean(false)
    private var worker: Thread? = null
    private var foregroundStarted = false

    private lateinit var startWatchdog: Runnable
    private lateinit var stopWatchdog: Runnable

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
                        finishService()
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
        logNotificationPermission()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> requestStop()
            else -> startTunnel(intent)
        }
        return START_NOT_STICKY
    }

    override fun onRevoke() {
        Log.i(TAG, "VPN revoked by system")
        stopInProgress.set(true)
        Thread {
            TunnelRuntime.abortWithError(revokedError())
            mainHandler.post { finishService() }
        }.start()
    }

    override fun onDestroy() {
        mainHandler.removeCallbacks(startWatchdog)
        mainHandler.removeCallbacks(stopWatchdog)
        // 保留 FAILED 终态（撤销/超时），正常停止时状态已经是 IDLE。
        TunnelRuntime.shutdown()
        super.onDestroy()
    }

    // ---------- 启动 ----------

    private fun startTunnel(intent: Intent?) {
        if (!foregroundStarted) {
            startForegroundCompat()
        }
        if (worker?.isAlive == true) {
            Log.i(TAG, "start already in progress")
            return
        }
        val state = TunnelRuntime.status.state
        if (state == ConnectionState.CONNECTING ||
            state == ConnectionState.CONNECTED ||
            state == ConnectionState.DISCONNECTING ||
            stopInProgress.get()
        ) {
            Log.i(TAG, "ignore start while state=$state stopInProgress=${stopInProgress.get()}")
            return
        }

        val configJson = intent?.getStringExtra(EXTRA_CONFIG) ?: readDevProfile()
        if (configJson == null) return
        val profileId = intent?.getStringExtra(EXTRA_PROFILE_ID) ?: DEV_PROFILE_ID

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

    private fun readDevProfile(): String? {
        val profile = File(filesDir, DEV_PROFILE_NAME)
        if (!profile.isFile) {
            failWith(
                TunnelErrorInfo(
                    code = "TUNNEL_START_FAILED",
                    message = "缺少 ${DEV_PROFILE_NAME}：先把配置推送到 files/${DEV_PROFILE_NAME}",
                ),
            )
            return null
        }
        return runCatching { profile.readText() }.getOrElse {
            failWith(TunnelErrorInfo("TUNNEL_START_FAILED", "读取 $DEV_PROFILE_NAME 失败：${it.message}"))
            null
        }
    }

    // ---------- 停止 ----------

    private fun requestStop() {
        if (!stopInProgress.compareAndSet(false, true)) return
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

    private fun failWith(error: TunnelErrorInfo, expected: ConnectionState? = null) {
        Log.e(TAG, "tunnel failed: ${error.code} ${error.message}")
        // closeService 可能阻塞，失败收尾放到工作线程，主线程只负责收通知。
        Thread({
            TunnelRuntime.abortWithError(error, expected)
            mainHandler.post {
                updateNotification()
                finishService()
            }
        }, "veyl-tunnel-fail").start()
    }

    private fun finishService() {
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        stopSelf()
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
            .setSession("veyl")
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
