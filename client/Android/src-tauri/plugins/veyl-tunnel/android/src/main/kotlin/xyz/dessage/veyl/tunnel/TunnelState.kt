package xyz.dessage.veyl.tunnel

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.os.Build
import androidx.core.app.NotificationCompat
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/**
 * 五态状态机与通知构建。
 *
 * wire 形状对齐 `crates/veyl-client-core/src/tunnel.rs` 的 `TunnelStatusUpdate`：
 * camelCase 字段、`state` / `substate` 小写、`updatedAt` 为 ISO-8601 UTC。
 */
enum class ConnectionState(val wire: String) {
    IDLE("idle"),
    CONNECTING("connecting"),
    CONNECTED("connected"),
    DISCONNECTING("disconnecting"),
    FAILED("failed");

    companion object {
        fun fromWire(wire: String): ConnectionState =
            entries.firstOrNull { it.wire == wire } ?: IDLE
    }
}

/** 只在 `connecting` 出现。Android 目前只用到 `starting_service`，另两个与 core 保持同形。 */
enum class TunnelSubstate(val wire: String) {
    REQUESTING_PERMISSION("requesting_permission"),
    INSTALLING_PROFILE("installing_profile"),
    STARTING_SERVICE("starting_service"),
}

data class TunnelErrorInfo(
    val code: String,
    val message: String,
    val reason: String? = null,
    val hint: String? = null,
) {
    fun toJson(): JSONObject = JSONObject().apply {
        put("code", code)
        put("message", message)
        reason?.let { put("reason", it) }
        hint?.let { put("hint", it) }
    }
}

data class TunnelStatus(
    val state: ConnectionState,
    val substate: TunnelSubstate? = null,
    val profileId: String? = null,
    val node: String? = null,
    val error: TunnelErrorInfo? = null,
    val updatedAt: String = isoNow(),
) {
    fun toJson(): JSONObject = JSONObject().apply {
        put("state", state.wire)
        substate?.let { put("substate", it.wire) }
        profileId?.let { put("profileId", it) }
        node?.let { put("node", it) }
        error?.let { put("error", it.toJson()) }
        put("updatedAt", updatedAt)
    }
}

fun isoFrom(epochMillis: Long): String {
    val format = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", Locale.US)
    format.timeZone = TimeZone.getTimeZone("UTC")
    return format.format(Date(epochMillis))
}

fun isoNow(): String = isoFrom(System.currentTimeMillis())

/**
 * 串行状态机：所有迁移在锁内完成，监听器在锁外触发，避免回调里再调状态机时死锁。
 *
 * `updatedAt` 保证严格递增：core 用严格比较丢弃迟到的旧事件（相等也丢），
 * 同一毫秒内的连续迁移（典型是 disconnecting → idle）必须错开 1 ms。
 */
class TunnelStateMachine(private val onStatus: (TunnelStatus) -> Unit) {
    private val lock = Any()
    private var lastMillis = 0L

    @Volatile
    var status: TunnelStatus = TunnelStatus(ConnectionState.IDLE)
        private set

    fun idle() = transition(ConnectionState.IDLE, profileId = null, node = null)

    fun connecting(substate: TunnelSubstate, profileId: String?) =
        transition(ConnectionState.CONNECTING, substate = substate, profileId = profileId, node = null)

    fun connected(node: String? = null) = transition(ConnectionState.CONNECTED, node = node)

    fun disconnecting() = transition(ConnectionState.DISCONNECTING)

    fun failed(error: TunnelErrorInfo) = transition(ConnectionState.FAILED, error = error)

    /**
     * 返回当前状态并换成更新的 `updatedAt`；不触发监听器。
     * 供 `tunnelStatus` 使用：core 用严格比较，返回相同时间戳的响应会被丢弃。
     */
    fun fresh(): TunnelStatus = synchronized(lock) {
        val millis = maxOf(System.currentTimeMillis(), lastMillis + 1)
        lastMillis = millis
        status = status.copy(updatedAt = isoFrom(millis))
        status
    }

    private fun transition(
        state: ConnectionState,
        substate: TunnelSubstate? = null,
        profileId: String? = status.profileId,
        node: String? = status.node,
        error: TunnelErrorInfo? = null,
    ) {
        val updated = synchronized(lock) {
            val millis = maxOf(System.currentTimeMillis(), lastMillis + 1)
            lastMillis = millis
            TunnelStatus(
                state = state,
                substate = substate,
                profileId = profileId,
                node = node,
                error = error,
                updatedAt = isoFrom(millis),
            ).also { status = it }
        }
        onStatus(updated)
    }
}

/** 低重要性常驻通知：展示状态与打码后的节点名，「断开」动作直接发给 VpnService。 */
object TunnelNotification {
    const val CHANNEL_ID = "veyl-tunnel"
    const val NOTIFICATION_ID = 1

    fun ensureChannel(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        manager.createNotificationChannel(
            NotificationChannel(
                CHANNEL_ID,
                "veyl-cli 隧道",
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "VPN 隧道运行状态"
                setShowBadge(false)
            },
        )
    }

    fun build(context: Context, status: TunnelStatus): Notification {
        // 注意：status.node 目前恒为 null（Kotlin 侧还没有节点名来源）；
        // A1-3/A1-8 会从 libbox selector 的默认值取到节点名后再填这里。
        val text = when (status.state) {
            ConnectionState.CONNECTING -> "正在连接"
            ConnectionState.CONNECTED -> "已连接"
            ConnectionState.DISCONNECTING -> "正在断开"
            ConnectionState.FAILED -> "连接失败"
            ConnectionState.IDLE -> "未连接"
        }
        val node = maskedNodeName(status.node)
        val body = if (node.isNullOrEmpty()) text else "$text · $node"

        val builder = NotificationCompat.Builder(context, CHANNEL_ID)
            .setContentTitle("veyl-cli")
            .setContentText(body)
            // launcher 自适应图标做小图标会显示白块，这里用系统图标。
            .setSmallIcon(android.R.drawable.stat_sys_warning)
            .setOngoing(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setSilent(true)
            .setContentIntent(openAppIntent(context))

        if (status.state == ConnectionState.CONNECTED || status.state == ConnectionState.CONNECTING) {
            builder.addAction(
                0,
                "断开",
                PendingIntent.getService(
                    context,
                    1,
                    VeylVpnService.stopIntent(context),
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                ),
            )
        }
        return builder.build()
    }

    /** 与 core `masked_node_name` 同口径：tag 里含 `.` / `:` 时打码。 */
    fun maskedNodeName(node: String?): String? = when {
        node.isNullOrEmpty() -> null
        node.contains('.') || node.contains(':') -> "***"
        else -> node
    }

    private fun openAppIntent(context: Context): PendingIntent? {
        val launch = context.packageManager.getLaunchIntentForPackage(context.packageName)
            ?: return null
        return PendingIntent.getActivity(
            context,
            2,
            launch,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }
}
