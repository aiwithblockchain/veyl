package xyz.dessage.veyl.tunnel

import android.Manifest
import android.app.Activity
import android.app.NotificationManager
import android.content.Intent
import android.content.pm.PackageManager
import android.net.VpnService
import android.os.Build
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
import java.util.concurrent.atomic.AtomicBoolean

@InvokeArg
class TunnelStartArgs {
    lateinit var config: String
    lateinit var profileId: String
    lateinit var statusChannel: Channel
    lateinit var speedChannel: Channel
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

@TauriPlugin
class VeylTunnelPlugin(private val activity: Activity) : Plugin(activity) {
    /**
     * 进程被系统杀掉或覆盖安装后，前台通知可能残留在通知栏（服务已死，没人 cancel）。
     * 插件加载时隧道若未运行，清掉这条残留；系统 VPN 图标由系统持有，重新连接/断开一次即可回收。
     */
    override fun load(webView: WebView) {
        super.load(webView)
        if (TunnelRuntime.status.state == ConnectionState.IDLE) {
            activity.getSystemService(NotificationManager::class.java)
                ?.cancel(TunnelNotification.NOTIFICATION_ID)
        }
    }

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

    @Command
    fun ping(invoke: Invoke) {
        invoke.resolveObject("pong")
    }

    // ---------- A1-3 正式命令 ----------

    /**
     * 核心在每次订阅同步成功后重新持久化装配好的配置，供 always-on 恢复用：
     * 只写加密存储，不启动服务、不影响正在运行的隧道。写入失败在
     * [TunnelConfigStore.save] 内已按尽力而为处理，这里只有参数解析失败才 reject。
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
        CommandBridge.profileId = args.profileId
        CommandBridge.speedChannel = args.speedChannel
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
                // 停止后不再往旧 Channel 发状态或测速快照。
                TunnelRuntime.statusListener = null
                statusSender = null
                CommandBridge.speedChannel = null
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
        val error = CommandBridge.selectOutbound(args.group, args.outbound)
        val result = JSObject()
        if (error == null) {
            result.put("ok", true)
        } else {
            result.put("ok", false)
            result.put("error", error)
        }
        invoke.resolve(result)
    }

    @Command
    fun speedTest(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(SpeedTestArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        val context = activity.applicationContext
        // Tauri 的 @Command 跑在主线程，而 urlTest 要阻塞等结果：留在主线程会把 WebView
        // 冻住，按钮来不及切到「测速中」，排队期间的连点也会在测速结束后依次触发。
        Thread({
            val results = try {
                CommandBridge.speedTest(context, args.tags)
            } catch (t: Throwable) {
                Log.e(TAG, "speedTest failed", t)
                activity.runOnUiThread {
                    invoke.reject("urltest_failed: ${t.message}", "urltest_failed")
                }
                return@Thread
            }
            activity.runOnUiThread {
                if (results == null) {
                    invoke.reject("not_ready: 隧道未运行", "not_ready")
                    return@runOnUiThread
                }
                val result = JSObject()
                result.put("results", results)
                invoke.resolve(result)
            }
        }, "veyl-speedtest").start()
    }

    @Command
    fun speedSnapshot(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(SpeedSnapshotArgs::class.java)
        } catch (t: Throwable) {
            invoke.reject("参数解析失败：${t.message}", "invalid_argument")
            return
        }
        val snapshot = CommandBridge.snapshot(activity.applicationContext, args.profileId)
        if (snapshot == null) {
            invoke.resolve()
        } else {
            invoke.resolve(JSObject(snapshot.toString()))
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
        // 授权弹窗回来时把状态推进一步：requesting_permission → starting_service，并置放行
        // 标志，由 VpnService 的守卫消费后启动。consent 为 null（无需弹窗）时这里是 no-op，
        // 服务守卫对 IDLE/FAILED 直接放行，prepareStart 再置 starting_service。
        TunnelRuntime.permissionGranted()
        // VPN 授权已通过，此时再请通知权限，用户连续两次授权符合预期。
        ensureNotificationPermission()
        // always-on：系统之后可能在无 Activity / core 的进程里拉起服务，配置只能从密文恢复。
        // 写入失败只记日志，不阻断本次连接；断开时保留，供下次系统拉起。
        TunnelConfigStore.save(activity.applicationContext, args.config, args.profileId)
        // 启动前的基线：Service 的 prepareStart 还没跑，当前可能还是上一次的 FAILED。
        val baseline = TunnelRuntime.status.updatedAt
        try {
            ContextCompat.startForegroundService(
                context,
                VeylVpnService.startIntent(context, args.config, args.profileId),
            )
        } catch (t: Throwable) {
            Log.e(TAG, "tunnelStart failed", t)
            val detail = t.message ?: t.javaClass.simpleName
            // 服务根本没起来：立即收敛到 FAILED（并清 startApproved 与 consent 计时），
            // 否则会停在 CONNECTING(starting_service) 直到 55 s 看门狗，期间重试被判 invalid_state。
            TunnelRuntime.abortWithError(
                TunnelErrorInfo(
                    code = "TUNNEL_START_FAILED",
                    message = "拉起 VPN 服务失败：$detail",
                    hint = "重试；反复失败时重启 App。",
                ),
            )
            invoke.reject("启动隧道失败：$detail", "TUNNEL_START_FAILED")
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
