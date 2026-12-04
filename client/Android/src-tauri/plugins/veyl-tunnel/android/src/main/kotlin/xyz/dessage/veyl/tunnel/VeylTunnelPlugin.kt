package xyz.dessage.veyl.tunnel

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.VpnService
import android.os.Build
import android.provider.Settings
import android.util.Log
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
import java.util.concurrent.atomic.AtomicBoolean

@InvokeArg
class TunnelStartArgs {
    lateinit var config: String
    lateinit var profileId: String
    lateinit var statusChannel: Channel
    lateinit var speedChannel: Channel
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

    private val secrets by lazy { KeystoreSecrets(activity.applicationContext) }

    private var statusSender: StatusChannelSender? = null
    private var pendingStartArgs: TunnelStartArgs? = null

    /** A1-8 用它推测速快照；现在只保存引用。 */
    private var speedChannel: Channel? = null

    @Command
    fun ping(invoke: Invoke) {
        invoke.resolveObject("pong")
    }

    // ---------- A1-3 正式命令 ----------

    @Command
    fun tunnelStart(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(TunnelStartArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }

        val state = TunnelRuntime.status.state
        if (state == ConnectionState.CONNECTING ||
            state == ConnectionState.CONNECTED ||
            state == ConnectionState.DISCONNECTING
        ) {
            invoke.reject("隧道已在运行或正在停止", "invalid_state")
            return
        }

        val sender = StatusChannelSender(args.statusChannel)
        statusSender = sender
        speedChannel = args.speedChannel
        // 监听器只做非阻塞投递，不回调 TunnelRuntime。
        TunnelRuntime.statusListener = { status -> sender.post(status) }
        sender.post(TunnelRuntime.status)

        val context = activity.applicationContext
        val consent = try {
            VpnService.prepare(context)
        } catch (t: Throwable) {
            invoke.reject("VPN 权限检查失败：${t.message}", "VPN_PERMISSION_DENIED")
            return
        }
        if (consent != null) {
            pendingStartArgs = args
            // 系统弹窗期间就要进 connecting/requesting_permission，让 UI 能显示「等待系统授权」；
            // consent 为 null 时不推这一跳，直接进 STARTING_SERVICE。
            TunnelRuntime.requestPermission(args.profileId)
            // core 经 spawn_blocking 调进来，授权必须在 UI 线程发起。
            activity.runOnUiThread {
                try {
                    startActivityForResult(invoke, consent, "onTunnelPermissionResult")
                } catch (t: Throwable) {
                    Log.e(TAG, "launch vpn consent failed", t)
                    TunnelRuntime.permissionAborted("拉起授权弹窗失败：${t.message}")
                    invoke.reject("拉起 VPN 授权失败：${t.message}", "TUNNEL_START_FAILED")
                }
            }
            return
        }
        beginTunnelStart(invoke, args)
    }

    @ActivityCallback
    fun onTunnelPermissionResult(invoke: Invoke, result: ActivityResult) {
        val args = pendingStartArgs
        pendingStartArgs = null
        if (result.resultCode != Activity.RESULT_OK) {
            TunnelRuntime.permissionAborted("VPN 授权被拒绝")
            invoke.reject("VPN 授权被拒绝", "VPN_PERMISSION_DENIED")
            return
        }
        if (args == null) {
            TunnelRuntime.permissionAborted("启动参数丢失")
            invoke.reject("启动参数丢失", "TUNNEL_START_FAILED")
            return
        }
        beginTunnelStart(invoke, args)
    }

    @Command
    fun tunnelStop(invoke: Invoke) {
        val context = activity.applicationContext
        // 停止前的基线：若失败状态的时间戳没变，说明失败发生在这次 stop 之前。
        val baseline = TunnelRuntime.status.updatedAt
        try {
            // 隧道在跑时服务是前台服务，startService 不会触发后台限制；
            // 不在 running 时也不该用 startForegroundService（服务不会 startForeground）。
            context.startService(VeylVpnService.stopIntent(context))
        } catch (t: Throwable) {
            invoke.reject("停止隧道失败：${t.message}", "TUNNEL_STOP_FAILED")
            return
        }
        awaitState(
            invoke = invoke,
            expected = ConnectionState.IDLE,
            timeoutMs = STOP_AWAIT_MS,
            timeoutMessage = "停止隧道超时",
            timeoutCode = "TUNNEL_STOP_TIMEOUT",
            baseline = baseline,
            onDone = {
                // 别让 A0 调试入口继续往已停止的 Channel 里发状态。
                TunnelRuntime.statusListener = null
                statusSender = null
            },
        )
    }

    @Command
    fun tunnelStatus(invoke: Invoke) {
        invoke.resolve(JSObject(TunnelRuntime.freshStatus().toJson().toString()))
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
            .onSuccess { invoke.resolveObject("ok") }
            .onFailure { invoke.reject("删除密钥失败：${it.message}", "SECRET_FAILED") }
    }

    @Command
    fun selectOutbound(invoke: Invoke) {
        // A1-8 接入 libbox command client 后实现。
        invoke.reject("not_ready: selectOutbound 将在 A1-8 接入", "not_ready")
    }

    @Command
    fun speedTest(invoke: Invoke) {
        // A1-8 接入 libbox command client 后实现。
        invoke.reject("urltest_failed: speedTest 将在 A1-8 接入", "urltest_failed")
    }

    @Command
    fun speedSnapshot(invoke: Invoke) {
        // 还没有落盘的测速快照；返回 null 让 core 视为无缓存。
        invoke.resolve()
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
                Log.e(TAG, "request notification permission failed", t)
            }
        }
    }

    private fun beginTunnelStart(invoke: Invoke, args: TunnelStartArgs) {
        val context = activity.applicationContext
        // 先在状态机侧收敛：requesting_permission 还挂着时，VpnService 的守卫会拒绝启动。
        TunnelRuntime.permissionGranted()
        // VPN 授权已通过，此时再请通知权限，用户连续两次授权符合预期。
        ensureNotificationPermission()
        // 启动前的基线：Service 的 prepareStart 还没跑，当前可能还是上一次的 FAILED。
        val baseline = TunnelRuntime.status.updatedAt
        try {
            ContextCompat.startForegroundService(
                context,
                VeylVpnService.startIntent(context, args.config, args.profileId),
            )
        } catch (t: Throwable) {
            Log.e(TAG, "tunnelStart failed", t)
            invoke.reject("启动隧道失败：${t.message}", "TUNNEL_START_FAILED")
            return
        }
        awaitState(
            invoke = invoke,
            expected = ConnectionState.CONNECTED,
            timeoutMs = START_AWAIT_MS,
            timeoutMessage = "启动隧道超时",
            timeoutCode = "TUNNEL_START_TIMEOUT",
            baseline = baseline,
        )
    }

    /**
     * 在后台线程等状态迁移；core 的 tunnelStart/tunnelStop 经 spawn_blocking 调用，
     * 这里阻塞不会卡主线程。core 期望 ready 之后才返回，所以不在 "starting" 时提前 resolve。
     *
     * [baseline] 是发起操作前的 `updatedAt`：时间戳没变的 FAILED 属于操作之前的旧失败
     * （典型是失败后重试），要跳过而不是当成本次失败。停止场景下这类旧 FAILED 直接视为已停止。
     */
    private fun awaitState(
        invoke: Invoke,
        expected: ConnectionState,
        timeoutMs: Long,
        timeoutMessage: String,
        timeoutCode: String,
        baseline: String? = null,
        onDone: (() -> Unit)? = null,
    ) {
        Thread({
            val deadline = System.currentTimeMillis() + timeoutMs
            while (System.currentTimeMillis() < deadline) {
                val status = TunnelRuntime.status
                when (status.state) {
                    expected -> {
                        onDone?.invoke()
                        invoke.resolveObject("ok")
                        return@Thread
                    }

                    ConnectionState.FAILED -> {
                        val stale = baseline != null && status.updatedAt == baseline
                        if (stale) {
                            if (expected == ConnectionState.IDLE) {
                                // 失败发生在 stop 之前：本来就不在运行，顺手把状态收敛到 IDLE。
                                TunnelRuntime.stop()
                                onDone?.invoke()
                                invoke.resolveObject("ok")
                                return@Thread
                            }
                            // 旧失败：继续等本次启动的新状态。
                        } else {
                            onDone?.invoke()
                            val error = status.error
                            invoke.reject(
                                error?.message ?: "隧道操作失败",
                                error?.code ?: timeoutCode,
                            )
                            return@Thread
                        }
                    }

                    else -> Unit
                }
                Thread.sleep(50)
            }
            onDone?.invoke()
            invoke.reject(timeoutMessage, timeoutCode)
        }, "veyl-tunnel-await").start()
    }
}
