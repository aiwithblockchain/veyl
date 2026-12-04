package xyz.dessage.veyl.tunnel

import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.util.Log
import androidx.core.app.NotificationCompat
import io.nekohasekai.libbox.Libbox
import io.nekohasekai.libbox.RoutePrefix
import io.nekohasekai.libbox.TunOptions
import java.io.File
import java.net.InetAddress

/**
 * A0-3b 的最小 VpnService：从应用私有目录读 sing-box 配置，建立 TUN，
 * 由 [TunnelRuntime] 驱动 libbox。状态机、授权回调与通知细节在 A1-2 重做。
 */
class VeylVpnService : VpnService() {
    companion object {
        private const val TAG = "VeylVpnService"
        const val ACTION_START = "xyz.dessage.veyl.tunnel.action.START"
        const val ACTION_STOP = "xyz.dessage.veyl.tunnel.action.STOP"
        const val DEV_PROFILE_NAME = "veyl-dev-profile.json"
        private const val CHANNEL_ID = "veyl-tunnel"
        private const val NOTIFICATION_ID = 1

        fun startIntent(context: android.content.Context): Intent =
            Intent(context, VeylVpnService::class.java).setAction(ACTION_START)

        fun stopIntent(context: android.content.Context): Intent =
            Intent(context, VeylVpnService::class.java).setAction(ACTION_STOP)
    }

    private lateinit var platform: VeylPlatformInterface
    private var worker: Thread? = null

    override fun onCreate() {
        super.onCreate()
        platform = VeylPlatformInterface(this)
        createNotificationChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopTunnel()
            return START_NOT_STICKY
        }
        startTunnel()
        return START_NOT_STICKY
    }

    override fun onRevoke() {
        Log.i(TAG, "VPN revoked by system")
        stopTunnel()
    }

    override fun onDestroy() {
        stopTunnel()
        super.onDestroy()
    }

    private fun startTunnel() {
        startForegroundCompat()

        if (worker?.isAlive == true) {
            Log.i(TAG, "start already in progress")
            return
        }
        if (TunnelRuntime.state == TunnelRuntime.State.RUNNING ||
            TunnelRuntime.state == TunnelRuntime.State.STARTING
        ) {
            Log.i(TAG, "tunnel already running")
            return
        }

        val profile = File(filesDir, DEV_PROFILE_NAME)
        if (!profile.isFile) {
            fail("缺少 ${DEV_PROFILE_NAME}：请先按交付说明把配置推到 files/${DEV_PROFILE_NAME}")
            return
        }
        val configJson = runCatching { profile.readText() }.getOrElse {
            fail("读取 $DEV_PROFILE_NAME 失败：${it.message}")
            return
        }

        worker = Thread({
            try {
                if (TunnelRuntime.start(this, platform, configJson) { stopTunnel() }) {
                    notifyForeground("隧道运行中")
                }
            } catch (t: Throwable) {
                fail("libbox 启动失败：${t.message ?: t.javaClass.simpleName}")
            }
        }, "veyl-tunnel-start").also { it.start() }
    }

    @Synchronized
    private fun stopTunnel() {
        TunnelRuntime.stop()
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        stopSelf()
    }

    private fun fail(message: String) {
        Log.e(TAG, message)
        TunnelRuntime.markFailure(message)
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

        // A0-3b 要验证的项：排除自身包名是否生效。失败只记录，不阻断启动。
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

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = getSystemService(NotificationManager::class.java) ?: return
        val channel = NotificationChannel(
            CHANNEL_ID,
            "veyl 隧道",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "VPN 隧道运行状态"
            setShowBadge(false)
        }
        manager.createNotificationChannel(channel)
    }

    private fun startForegroundCompat() {
        val notification = buildNotification("正在建立隧道")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun notifyForeground(text: String) {
        val manager = getSystemService(NotificationManager::class.java) ?: return
        manager.notify(NOTIFICATION_ID, buildNotification(text))
    }

    private fun buildNotification(text: String) =
        NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("veyl")
            .setContentText(text)
            .setSmallIcon(if (applicationInfo.icon != 0) applicationInfo.icon else android.R.drawable.stat_sys_warning)
            .setOngoing(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setSilent(true)
            .build()
}
