package org.dessage.veyl.tunnel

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
import java.io.File
import java.util.concurrent.CopyOnWriteArraySet

/**
 * 进程内的 libbox 运行时：五态状态机 + CommandServer + 进程级 TUN fd。
 *
 * TUN fd 归这里所有：Service 实例可能先于 start 线程销毁，fd 放进程级才能保证关闭。
 * 状态经 [statusObservers] 通知进程内观察者（ControlService 等）。
 */
object TunnelRuntime {
    private const val TAG = "VeylTunnel"
    private const val START_TIMEOUT_MS = 55_000L

    /** libbox 的 Go 侧会把装配后的配置（含节点凭据）明文写到 filesDir 下的这个文件。 */
    private const val CONFIG_SNAPSHOT_FILE = "configuration.json"

    /** start 时注入的 application context：stop/abort/shutdown 没有 Context 参数时删快照用。 */
    @Volatile
    private var appContext: Context? = null

    /**
     * 系统授权弹窗的兜底：长时间停在弹窗上时别让 CONNECTING 卡死后续重试。
     * 比命令 / await 的 60 s 略短（留 5 s 余量）：让 Kotlin 先收敛到失败，避免 core 先超时
     * 返回后机器再推一条「授权超时」把错误文案覆盖掉。
     */
    private const val CONSENT_TIMEOUT_MS = 55_000L

    sealed class ControlGuardResult {
        object Ok : ControlGuardResult()
        data class Rejected(val code: String, val message: String) : ControlGuardResult()
    }

    enum class ControlStopRoute {
        ALREADY_IDLE,
        CANCEL_LOCAL,
        DISPATCH_SERVICE,
        NORMALIZE_FAILED,
    }

    /** 当前授权尝试令牌；超时后保留，用来区分迟到的授权结果（permission_expired）。 */
    private var attemptToken: String? = null

    /** ControlService 已接受 tunnelStart 并派发 ACTION_START，等待 VeylVpnService.prepareStart 接手。 */
    private var serviceStartPending = false

    /**
     * always-on 读盘恢复进行中（批 4：VeylVpnService.restoreTunnel 入口调 [beginRestore]，
     * 被抢占/失败/取消等所有未启动退出路径调 [endRestore]；[prepareStart] 会清除）。
     * 期间手动 beginPermission / tunnelStart 必须返回 start_in_progress，不能抢占后假装成功。
     */
    private var restoreInProgress = false

    private val statusObservers = CopyOnWriteArraySet<(TunnelStatus) -> Unit>()

    private val machine = TunnelStateMachine { status ->
        Log.i(TAG, "status: ${status.toJson()}")
        for (observer in statusObservers) {
            runCatching { observer(status) }
                .onFailure { Log.w(TAG, "status observer failed: ${it.javaClass.simpleName}") }
        }
    }

    /** ControlService 等进程内观察者增删。 */
    fun addStatusObserver(observer: (TunnelStatus) -> Unit) {
        statusObservers.add(observer)
    }

    fun removeStatusObserver(observer: (TunnelStatus) -> Unit) {
        statusObservers.remove(observer)
    }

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

    /** 授权弹窗兜底：到期仍是 requesting_permission 就按失败收敛，避免卡住重试。 */
    private val consentTimeout = Runnable {
        abortWithError(
            TunnelErrorInfo(
                code = "TUNNEL_START_TIMEOUT",
                message = "VPN 授权超时（55 秒）",
                hint = "重新连接；系统授权弹窗长时间未操作会按取消处理。",
            ),
            ConnectionState.CONNECTING,
        )
    }

    private fun armConsentTimeout() {
        mainHandler.removeCallbacks(consentTimeout)
        mainHandler.postDelayed(consentTimeout, CONSENT_TIMEOUT_MS)
    }

    private fun cancelConsentTimeout() {
        mainHandler.removeCallbacks(consentTimeout)
    }

    /**
     * 授权通过后放行一次 VpnService 启动。
     *
     * 不能像以前那样回 IDLE：那样会在「等待授权 → 启动」之间闪一下未连接。现在保持
     * CONNECTING/starting_service，只把「这一次 start 可以放行」记成标志，由服务守卫消费。
     */
    @Volatile
    private var startApproved = false

    /** 服务守卫调用：仅当处于 starting_service 且带放行标志时返回 true，并清除标志。 */
    @Synchronized
    fun consumeStartApproved(): Boolean {
        val current = machine.status
        val approved = startApproved &&
            current.state == ConnectionState.CONNECTING &&
            current.substate == TunnelSubstate.STARTING_SERVICE
        startApproved = false
        return approved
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
        appContext = context.applicationContext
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
            deleteConfigSnapshot(context)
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
            deleteConfigSnapshot(context)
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
        check(commandServer == null) { "隧道已在运行" }
        stopRequested = false
        failedAbort = false
        // 放行标志只服务于守卫那一次；进入真正的启动流程后不再保留。
        startApproved = false
        serviceStartPending = false
        restoreInProgress = false
        attemptToken = null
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
            deleteConfigSnapshot(context)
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
                // 没有 server 也可能是上一次进程留下的快照，顺手清掉。
                deleteConfigSnapshot(null)
                return
            }
            commandServer = null
            current
        }
        runCatching { server.closeService() }
            .onFailure { Log.w(TAG, "closeService failed: ${it.message}") }
        runCatching { server.close() }
        // 按收尾顺序在 close 之后删除；运行期 libbox 不读该文件。
        deleteConfigSnapshot(null)
        machine.idle()
        Log.i(TAG, "libbox service stopped")
    }

    @Synchronized
    fun beginStop() {
        stopRequested = true
        // 停止优先：授权没走完就放弃放行，避免迟到的 start 在 DISCONNECTING 后又被接住。
        startApproved = false
        serviceStartPending = false
        restoreInProgress = false
        attemptToken = null
        cancelConsentTimeout()
        if (machine.status.state != ConnectionState.DISCONNECTING) {
            machine.disconnecting()
        }
    }

    /**
     * 拉起系统 VPN 授权弹窗前调用：进入 connecting/requesting_permission，让 UI 显示
     * 「等待系统授权」。弹窗期间不跑 55 s 启动看门狗（用户操作时长不可控），改用
     * [consentTimeout] 兜底；真正的启动看门狗从 [permissionGranted] 开始计时。
     */
    @Synchronized
    fun requestPermission(profileId: String?) {
        Log.i(TAG, "requesting VPN permission, profile=$profileId")
        cancelStartTimeout()
        startApproved = false
        serviceStartPending = false
        attemptToken = null
        machine.connecting(TunnelSubstate.REQUESTING_PERMISSION, profileId)
        armConsentTimeout()
    }

    /**
     * 授权被取消（用户拒绝 / 启动参数丢失 / 拉起弹窗或 VpnService 失败）时收敛回 IDLE。
     * 只在仍处于「等待授权」，或「已放行但服务还没接手」时生效；看门狗已置 FAILED 时不覆盖。
     */
    @Synchronized
    fun permissionAborted(reason: String) {
        val current = machine.status
        val waitingConsent = current.state == ConnectionState.CONNECTING &&
            current.substate == TunnelSubstate.REQUESTING_PERMISSION
        val waitingService = current.state == ConnectionState.CONNECTING &&
            current.substate == TunnelSubstate.STARTING_SERVICE && startApproved
        if (waitingConsent || waitingService) {
            cancelConsentTimeout()
            cancelStartTimeout()
            startApproved = false
            serviceStartPending = false
            attemptToken = null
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
     * 授权通过、即将拉起 VpnService 时调用：留在 CONNECTING，但把子状态推进到
     * starting_service 并置放行标志，由 [VeylVpnService] 的守卫消费（否则它看到
     * CONNECTING 会直接返回，prepareStart 永远不执行）。
     *
     * 55 s 启动看门狗从这里开始计时，覆盖「服务未按预期接手」的窗口；prepareStart 会重置它。
     * 看门狗已置 FAILED 时是 no-op：服务守卫对 FAILED 放行，prepareStart 会重置后正常起。
     */
    @Synchronized
    fun permissionGranted() {
        val current = machine.status
        if (current.state == ConnectionState.CONNECTING &&
            current.substate == TunnelSubstate.REQUESTING_PERMISSION
        ) {
            cancelConsentTimeout()
            machine.connecting(TunnelSubstate.STARTING_SERVICE, current.profileId)
            startApproved = true
            armStartTimeout()
            Log.i(TAG, "permission granted, handing over to VpnService")
        }
    }

    // ---------- always-on restore-pending ----------

    /**
     * always-on 恢复读盘前由 VeylVpnService.restoreTunnel 调用；已有连接/启动/恢复在飞时返回
     * false，调用方应直接放弃本次恢复。
     */
    @Synchronized
    fun beginRestore(): Boolean {
        val current = machine.status
        if (restoreInProgress || startInFlight || serviceStartPending ||
            current.state == ConnectionState.CONNECTING ||
            current.state == ConnectionState.CONNECTED ||
            current.state == ConnectionState.DISCONNECTING
        ) {
            Log.i(TAG, "begin restore ignored: state=${current.state}")
            return false
        }
        restoreInProgress = true
        Log.i(TAG, "always-on restore pending")
        return true
    }

    /** 恢复读盘被抢占或未进入 prepareStart 的失败路径由 VeylVpnService 调用。 */
    @Synchronized
    fun endRestore() {
        if (!restoreInProgress) return
        restoreInProgress = false
        Log.i(TAG, "always-on restore ended")
    }

    /** 是否有已派发待服务接手的控制启动，或 always-on 恢复读盘仍在飞。 */
    @Synchronized
    fun hasPendingControlStartOrRestore(): Boolean = serviceStartPending || restoreInProgress

    // ---------- 控制服务授权阶段（带 attemptToken） ----------

    private fun busyStartRejection(
        current: TunnelStatus,
        serviceAlive: Boolean,
    ): ControlGuardResult.Rejected? {
        if (restoreInProgress) {
            return ControlGuardResult.Rejected(
                TunnelIpcContract.START_IN_PROGRESS,
                "正在恢复上次连接配置",
            )
        }
        if (startInFlight || serviceStartPending) {
            return ControlGuardResult.Rejected(
                TunnelIpcContract.START_IN_PROGRESS,
                "隧道启动正在进行",
            )
        }
        return when (current.state) {
            ConnectionState.CONNECTING -> ControlGuardResult.Rejected(
                TunnelIpcContract.START_IN_PROGRESS,
                "隧道正在连接",
            )
            ConnectionState.CONNECTED -> ControlGuardResult.Rejected(
                TunnelIpcContract.INVALID_STATE,
                "隧道已在运行",
            )
            ConnectionState.DISCONNECTING -> ControlGuardResult.Rejected(
                TunnelIpcContract.INVALID_STATE,
                "隧道正在停止",
            )
            ConnectionState.FAILED -> {
                if (serviceAlive) {
                    // 批 4：FAILED 保活服务（keepServiceOnFailure）可能还挂着旧通知/VPN；
                    // 拒绝发起新授权，先由 tunnelStop 清掉保活服务再重试。
                    ControlGuardResult.Rejected(
                        TunnelIpcContract.INVALID_STATE,
                        "上次失败的服务仍在运行，请先停止隧道",
                    )
                } else {
                    null
                }
            }
            ConnectionState.IDLE -> null
        }
    }

    @Synchronized
    fun beginPermission(
        token: String,
        profileId: String,
        serviceAlive: Boolean = false,
    ): ControlGuardResult {
        if (token.isBlank() || profileId.isBlank()) {
            return ControlGuardResult.Rejected(
                TunnelIpcContract.INVALID_ARGUMENT,
                "缺少 attemptToken 或 profileId",
            )
        }
        val current = machine.status
        busyStartRejection(current, serviceAlive)?.let { return it }
        cancelStartTimeout()
        startApproved = false
        serviceStartPending = false
        attemptToken = token
        machine.connecting(TunnelSubstate.REQUESTING_PERMISSION, profileId)
        armConsentTimeout()
        Log.i(TAG, "begin permission, state=requesting_permission")
        return ControlGuardResult.Ok
    }

    @Synchronized
    fun permissionGrantedWithToken(token: String): ControlGuardResult {
        if (token.isBlank()) {
            return ControlGuardResult.Rejected(
                TunnelIpcContract.INVALID_ARGUMENT,
                "缺少 attemptToken",
            )
        }
        val current = machine.status
        if (attemptToken != token) {
            Log.i(TAG, "permission granted ignored: attempt mismatch state=${current.state}")
            return ControlGuardResult.Rejected(
                TunnelIpcContract.INVALID_STATE,
                "授权请求不匹配或已失效",
            )
        }
        if (current.state == ConnectionState.FAILED &&
            current.error?.code == TunnelIpcContract.TUNNEL_START_TIMEOUT
        ) {
            Log.i(TAG, "permission granted rejected: attempt expired")
            return ControlGuardResult.Rejected(
                TunnelIpcContract.PERMISSION_EXPIRED,
                "授权请求已过期",
            )
        }
        if (current.state == ConnectionState.CONNECTING &&
            current.substate == TunnelSubstate.REQUESTING_PERMISSION
        ) {
            cancelConsentTimeout()
            machine.connecting(TunnelSubstate.STARTING_SERVICE, current.profileId)
            startApproved = true
            serviceStartPending = false
            armStartTimeout()
            Log.i(TAG, "permission granted, handing over to VpnService")
            return ControlGuardResult.Ok
        }
        return ControlGuardResult.Rejected(
            TunnelIpcContract.INVALID_STATE,
            "当前状态不接受授权结果",
        )
    }

    @Synchronized
    fun permissionAbortedWithToken(token: String, reason: String): ControlGuardResult {
        if (token.isBlank()) {
            return ControlGuardResult.Rejected(
                TunnelIpcContract.INVALID_ARGUMENT,
                "缺少 attemptToken",
            )
        }
        if (attemptToken != token) {
            Log.i(TAG, "permission abort ignored: attempt mismatch")
            return ControlGuardResult.Ok
        }
        val current = machine.status
        val waitingConsent = current.state == ConnectionState.CONNECTING &&
            current.substate == TunnelSubstate.REQUESTING_PERMISSION
        val waitingService = current.state == ConnectionState.CONNECTING &&
            current.substate == TunnelSubstate.STARTING_SERVICE &&
            startApproved && !serviceStartPending
        if (waitingConsent || waitingService) {
            cancelConsentTimeout()
            cancelStartTimeout()
            startApproved = false
            attemptToken = null
            machine.idle()
            Log.i(TAG, "permission aborted: $reason")
        } else {
            Log.i(
                TAG,
                "permission abort ignored in state=${current.state}/${current.substate?.wire}",
            )
        }
        return ControlGuardResult.Ok
    }

    /** ControlService 的 tunnelStart 守卫：消费一次授权放行后派发 ACTION_START。 */
    @Synchronized
    fun beginControlStart(profileId: String): ControlGuardResult {
        if (profileId.isBlank()) {
            return ControlGuardResult.Rejected(
                TunnelIpcContract.INVALID_ARGUMENT,
                "缺少 profileId",
            )
        }
        if (restoreInProgress) {
            return ControlGuardResult.Rejected(
                TunnelIpcContract.START_IN_PROGRESS,
                "正在恢复上次连接配置",
            )
        }
        val current = machine.status
        if (startInFlight || serviceStartPending) {
            return ControlGuardResult.Rejected(
                TunnelIpcContract.START_IN_PROGRESS,
                "隧道启动正在进行",
            )
        }
        return when (current.state) {
            ConnectionState.CONNECTING -> {
                if (current.substate == TunnelSubstate.STARTING_SERVICE && startApproved) {
                    if (current.profileId != null && current.profileId != profileId) {
                        return ControlGuardResult.Rejected(
                            TunnelIpcContract.INVALID_ARGUMENT,
                            "profileId 与授权请求不一致",
                        )
                    }
                    startApproved = false
                    attemptToken = null
                    serviceStartPending = true
                    ControlGuardResult.Ok
                } else {
                    ControlGuardResult.Rejected(
                        TunnelIpcContract.START_IN_PROGRESS,
                        "隧道正在启动",
                    )
                }
            }
            ConnectionState.CONNECTED -> ControlGuardResult.Rejected(
                TunnelIpcContract.INVALID_STATE,
                "隧道已在运行",
            )
            ConnectionState.DISCONNECTING -> ControlGuardResult.Rejected(
                TunnelIpcContract.INVALID_STATE,
                "隧道正在停止",
            )
            ConnectionState.IDLE, ConnectionState.FAILED -> {
                cancelConsentTimeout()
                cancelStartTimeout()
                startApproved = false
                attemptToken = null
                serviceStartPending = true
                // 批 4：VeylVpnService 对已接手的 token 路径任何早退都必须调用
                // failControlStartDispatch()，避免这里依赖 55 s 看门狗兜底。
                armStartTimeout()
                ControlGuardResult.Ok
            }
        }
    }

    /**
     * VeylVpnService 的 token ACTION_START 守卫：只放行 ControlService.beginControlStart
     * 刚接受并派发的那次启动；晚到/重复的 ACTION_START 或授权等待态不会命中。
     */
    @Synchronized
    fun consumeServiceStartPending(): Boolean {
        if (!serviceStartPending) return false
        serviceStartPending = false
        return true
    }

    /** ControlService 派发 ACTION_START 失败（含 Android 12+ 前台服务限制）：收敛为失败并清 pending。 */
    fun failControlStartDispatch(error: TunnelErrorInfo) {
        var forcedServer: CommandServer? = null
        var forced = false
        synchronized(this) {
            serviceStartPending = false
            if (machine.status.state == ConnectionState.FAILED) {
                cancelStartTimeout()
                cancelConsentTimeout()
                startApproved = false
                stopRequested = true
                stopCallback = null
                startInFlight = false
                failedAbort = true
                closeTunLocked()
                CommandBridge.close()
                forcedServer = commandServer
                commandServer = null
                forced = true
            }
        }
        if (!forced) {
            abortWithError(error)
            return
        }
        forcedServer?.let { server ->
            runCatching { server.closeService() }
            runCatching { server.close() }
        }
        deleteConfigSnapshot(null)
        machine.failed(error)
        Log.w(TAG, "control start dispatch failed: ${error.code} ${error.message}")
    }

    /** ControlService 的 tunnelStop 路由：避免为已死服务或纯授权等待拉起 VeylVpnService。 */
    @Synchronized
    fun planControlStop(serviceAlive: Boolean): ControlStopRoute {
        // 恢复读盘在飞时即使状态仍是 IDLE/FAILED，也由 VeylVpnService 的 ACTION_STOP
        // 递增 restoreToken 取消恢复，不能只在 broker 本地归一。
        if (restoreInProgress) return ControlStopRoute.DISPATCH_SERVICE
        if (startInFlight || serviceStartPending) return ControlStopRoute.DISPATCH_SERVICE
        val current = machine.status
        return when (current.state) {
            ConnectionState.IDLE -> ControlStopRoute.ALREADY_IDLE
            ConnectionState.CONNECTING -> {
                val waitingWithoutService = current.substate == TunnelSubstate.REQUESTING_PERMISSION ||
                    (current.substate == TunnelSubstate.STARTING_SERVICE && startApproved)
                if (waitingWithoutService) {
                    ControlStopRoute.CANCEL_LOCAL
                } else {
                    ControlStopRoute.DISPATCH_SERVICE
                }
            }
            ConnectionState.CONNECTED, ConnectionState.DISCONNECTING ->
                ControlStopRoute.DISPATCH_SERVICE
            ConnectionState.FAILED ->
                if (serviceAlive) ControlStopRoute.DISPATCH_SERVICE else ControlStopRoute.NORMALIZE_FAILED
        }
    }

    /**
     * ACTION_STOP 派发成功后立即置停止优先；若 Service 在派发返回到这里之前已收尾到
     * IDLE/FAILED，则不重复迁移，避免把已结束的状态重新置成 DISCONNECTING。
     */
    @Synchronized
    fun markControlStopDispatched(serviceAlive: Boolean) {
        val current = machine.status
        val active = restoreInProgress || startInFlight || serviceStartPending ||
            current.state == ConnectionState.CONNECTING ||
            current.state == ConnectionState.CONNECTED ||
            current.state == ConnectionState.DISCONNECTING ||
            (current.state == ConnectionState.FAILED && serviceAlive)
        if (!active) {
            Log.i(TAG, "control stop already settled in state=${current.state}")
            return
        }
        stopRequested = true
        startApproved = false
        serviceStartPending = false
        attemptToken = null
        cancelConsentTimeout()
        if (!startInFlight) {
            cancelStartTimeout()
        }
        if (current.state != ConnectionState.DISCONNECTING) {
            machine.disconnecting()
        }
    }

    /** 授权等待/已放行但服务尚未拉起时取消：不创建服务，直接回到 IDLE。 */
    @Synchronized
    fun cancelPendingWithoutService() {
        cancelConsentTimeout()
        cancelStartTimeout()
        startApproved = false
        serviceStartPending = false
        attemptToken = null
        stopRequested = false
        if (machine.status.state != ConnectionState.IDLE) {
            machine.idle()
        }
        Log.i(TAG, "pending start cancelled without service")
    }

    /** FAILED 但没有存活服务实例：直接归一 IDLE，不为停止拉起服务。 */
    @Synchronized
    fun normalizeFailedToIdle() {
        if (machine.status.state != ConnectionState.FAILED) return
        cancelStartTimeout()
        cancelConsentTimeout()
        startApproved = false
        serviceStartPending = false
        restoreInProgress = false
        attemptToken = null
        stopRequested = false
        failedAbort = false
        machine.idle()
        Log.i(TAG, "failed runtime normalized to idle without service")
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
            val wasServiceStartPending = serviceStartPending
            cancelStartTimeout()
            cancelConsentTimeout()
            startApproved = false
            serviceStartPending = false
            val currentState = machine.status.state
            val applicable = when (expected) {
                null -> currentState != ConnectionState.FAILED
                // 启动超时也覆盖「已经进入 DISCONNECTING 但 start 线程仍挂住」的组合，
                // 以及 ControlService 已派发但 Service 还没 prepareStart 的 pending 窗口。
                ConnectionState.CONNECTING ->
                    currentState == ConnectionState.CONNECTING || startInFlight || wasServiceStartPending
                else -> currentState == expected
            }
            if (!applicable) {
                Log.i(TAG, "abort ignored in state=$currentState (expected=$expected)")
                return
            }
            restoreInProgress = false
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
        // 强制收尾同样是最终 teardown；快照只在 server 关掉之后删。
        deleteConfigSnapshot(null)
        machine.failed(error)
        Log.w(TAG, "tunnel aborted: ${error.code} ${error.message}")
    }

    /**
     * Service 销毁时清资源，但保留 FAILED 终态（撤销/超时要能在销毁后被读到）。
     * 返回 false 表示 start 仍在飞：native 收尾与快照删除由 start 线程负责，调用方不要重复删除。
     */
    @Synchronized
    fun shutdown(): Boolean {
        cancelConsentTimeout()
        startApproved = false
        serviceStartPending = false
        restoreInProgress = false
        // start 仍可能在飞：保留进程级启动看门狗，让状态最终收敛；否则取消。
        if (!startInFlight) {
            cancelStartTimeout()
        }
        if (startInFlight) {
            // 不能在这里 close native：start 线程可能停在 startOrReloadService 里。
            // 它返回时会看到 stopRequested，自行 close server/TUN 并收尾。
            stopRequested = true
            Log.i(TAG, "shutdown while start in flight, start thread will clean up")
            return false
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
        deleteConfigSnapshot(null)
        if (machine.status.state != ConnectionState.FAILED) {
            machine.idle()
        }
        return true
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

    /**
     * libbox 的 Go 侧把含节点凭据的明文配置快照写到 `filesDir/configuration.json`。隧道终止后
     * best-effort 删除，避免它随 Auto Backup 外流；调用方按收尾顺序在 command server 关闭后调用
     * （运行期 libbox 不读该文件）。`crash_reports/` 下的副本暂不处理：当前没有导出日志功能。
     */
    fun deleteConfigSnapshot(context: Context?) {
        val ctx = context ?: appContext ?: return
        val file = File(ctx.filesDir, CONFIG_SNAPSHOT_FILE)
        if (!file.exists()) return
        if (!file.delete()) {
            Log.w(TAG, "delete libbox config snapshot failed")
        }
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
        val versionName = runCatching {
            context.packageManager.getPackageInfo(context.packageName, 0).versionName
        }.getOrNull() ?: "0.1.2"
        Libbox.setup(
            SetupOptions().apply {
                basePath = context.filesDir.path
                workingPath = context.filesDir.path
                tempPath = context.cacheDir.path
                logMaxLines = 3000
                debug = true
                crashReportSource = "veyl-android"
                appVersion = versionName
                appMarketingVersion = versionName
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
            throw UnsupportedOperationException("SSH agent 尚未实现")

        override fun triggerNativeCrash() {}

        override fun writeDebugMessage(message: String) {
            Log.d(TAG, "libbox: $message")
        }
    }
}
