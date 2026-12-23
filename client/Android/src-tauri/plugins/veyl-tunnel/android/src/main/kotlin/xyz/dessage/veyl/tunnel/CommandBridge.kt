package xyz.dessage.veyl.tunnel

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import app.tauri.plugin.Channel
import app.tauri.plugin.JSObject
import io.nekohasekai.libbox.CommandClient
import io.nekohasekai.libbox.CommandClientHandler
import io.nekohasekai.libbox.CommandClientOptions
import io.nekohasekai.libbox.ConnectionEvents
import io.nekohasekai.libbox.Libbox
import io.nekohasekai.libbox.LogIterator
import io.nekohasekai.libbox.OutboundGroupItemIterator
import io.nekohasekai.libbox.OutboundGroupIterator
import io.nekohasekai.libbox.StatusMessage
import io.nekohasekai.libbox.StringIterator
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.CopyOnWriteArraySet

/**
 * 隧道运行期的 libbox CommandClient：热切换与测速。
 *
 * 生命周期随 VpnService：[connect] 于 TunnelRuntime.start 成功后，[close] 于 stop/shutdown。
 *
 * 测速没有独立结果回调：`urlTest(tag)` 只是异步触发，完成时（成功 Store / 失败 Delete）
 * 服务端会推一次 outbounds 列表，条目里带 Unix 秒级 `urlTestTime` 与毫秒 `urlTestDelay`
 * （见 sing-box v1.14.4 daemon/started_service.go 的 URLTest 与 SubscribeOutbounds）。
 */
object CommandBridge {
    private const val TAG = "VeylCommandBridge"

    /** 单节点等待上限；一批 4 个顺序跑，给 UI 的 20 s 批超时留 JNI/落盘余量。 */
    private const val TAG_TIMEOUT_MS = 4_000L
    private const val SNAPSHOT_DIR = "veyl"
    private const val SNAPSHOT_FILE = "speeds.json"

    private val lock = Any()

    /** 串行化整批测速，避免多批并发同时打满 urlTest。 */
    private val batchLock = Any()
    private val mainHandler = Handler(Looper.getMainLooper())

    private var client: CommandClient? = null

    /** 最近一次连接尝试的令牌；回调按它过滤迟到的旧 client。 */
    private var clientToken: Any? = null

    /** 当前 client 的推送流已断：下一次测速/热切换时重建，而不是一直等超时。 */
    private var clientInvalid = false

    /** 每收到一次 outbounds 推送自增；配合 changedAt 判断某 tag 是否在本次调用后更新。 */
    private var generation = 0L
    private val outbounds = HashMap<String, Entry>()
    private val changedAt = HashMap<String, Long>()

    /** tunnelStart 时由插件写入；每批测速完成后向它推同一份快照。 */
    @Volatile
    var speedChannel: Channel? = null

    /** 进程内测速快照监听（TunnelControlService 转发给 AIDL subscribe 客户端）。 */
    private val speedListeners = CopyOnWriteArraySet<(String) -> Unit>()

    fun addSpeedListener(listener: (String) -> Unit) {
        speedListeners.add(listener)
    }

    fun removeSpeedListener(listener: (String) -> Unit) {
        speedListeners.remove(listener)
    }

    /** 当前连接的配置 id；测速快照按它落盘、匹配。 */
    @Volatile
    var profileId: String? = null

    private data class Entry(val time: Long, val delay: Int)

    private data class NodeResult(
        val tag: String,
        val state: String,
        val delayMs: Int? = null,
        val error: String? = null,
        val testedAt: Long? = null,
    )

    private data class Snapshot(
        val profileId: String,
        val updatedAt: String,
        val results: Map<String, NodeResult>,
    ) {
        fun toWire(fromCache: Boolean): JSONObject = JSONObject().apply {
            put("profileId", profileId)
            put("updatedAt", updatedAt)
            put("results", JSONArray().apply { results.values.forEach { put(it.toWire()) } })
            if (fromCache) put("fromCache", true)
        }

        fun toDisk(): JSONObject = JSONObject().apply {
            put("profile_id", profileId)
            put("updated_at", updatedAt)
            put("results", JSONArray().apply { results.values.forEach { put(it.toDisk()) } })
        }
    }

    private fun NodeResult.toWire(): JSONObject = JSONObject().apply {
        put("tag", tag)
        put("state", state)
        delayMs?.let { put("delayMs", it) }
        error?.let { put("error", it) }
        testedAt?.let { put("testedAt", it) }
    }

    private fun NodeResult.toDisk(): JSONObject = JSONObject().apply {
        put("tag", tag)
        put("state", state)
        delayMs?.let { put("delay_ms", it) }
        error?.let { put("error", it) }
        testedAt?.let { put("tested_at", it) }
    }

    // ---------- 生命周期 ----------

    /**
     * 隧道起来后接上 command.sock；失败只降级（测速/热切换回 not_ready），不影响隧道。
     * client 已被标记失效（推送流断开）时会重建：先摘掉旧的，dial 期间 `client` 为空，
     * 并发测速立刻拿到 not_ready，而不是拿断流的 client 干等超时。
     */
    fun connect() {
        if (synchronized(lock) { client != null && !clientInvalid }) return
        val token = Any()
        val stale = synchronized(lock) {
            // 双检：等锁期间可能已被别的线程重建。
            if (client != null && !clientInvalid) return
            val old = client
            client = null
            // 先占住令牌：重建期间的初始 outbounds 全量推送不能被当成旧 client 丢掉。
            clientToken = token
            clientInvalid = false
            generation++
            outbounds.clear()
            changedAt.clear()
            (lock as java.lang.Object).notifyAll()
            old
        }
        stale?.let { runCatching { it.disconnect() } }

        val created = try {
            Libbox.newCommandClient(
                newHandler(token),
                CommandClientOptions().apply { addCommand(Libbox.CommandOutbounds) },
            )
        } catch (t: Throwable) {
            Log.w(TAG, "newCommandClient failed: ${t.message}")
            clearToken(token)
            return
        }
        try {
            created.connect()
        } catch (t: Throwable) {
            Log.w(TAG, "command client connect failed: ${t.message}")
            runCatching { created.disconnect() }
            clearToken(token)
            return
        }
        var superseded = false
        synchronized(lock) {
            if (clientToken === token) {
                // 不重置 clientInvalid：dial 期间若已收到本次 client 的断流，安装后仍按失效处理。
                client = created
                generation++
                (lock as java.lang.Object).notifyAll()
            } else {
                // close() 或另一次重建在 dial 期间接管了，本次创建作废。
                superseded = true
            }
        }
        if (superseded) {
            runCatching { created.disconnect() }
            Log.i(TAG, "command client superseded during connect, discarded")
        } else {
            Log.i(TAG, "command client connected")
        }
    }

    private fun clearToken(token: Any) {
        synchronized(lock) {
            if (clientToken === token) clientToken = null
            (lock as java.lang.Object).notifyAll()
        }
    }

    fun close() {
        val previous = synchronized(lock) {
            val old = client
            client = null
            clientToken = null
            clientInvalid = false
            generation++
            outbounds.clear()
            changedAt.clear()
            (lock as java.lang.Object).notifyAll()
            old
        }
        previous?.let {
            runCatching { it.disconnect() }
                .onFailure { error -> Log.w(TAG, "command client disconnect failed: ${error.message}") }
        }
    }

    /** client 为空或推送流已断时（重新）连接；失败就保持空，调用方降级 not_ready。 */
    private fun ensureConnected() {
        if (synchronized(lock) { client == null || clientInvalid }) connect()
    }

    /** 按实例过滤断流：只有当前 client 的断开才标记失效，迟到的旧回调只记日志。 */
    private fun markInvalid(token: Any, message: String) {
        synchronized(lock) {
            if (token !== clientToken) {
                Log.i(TAG, "stale command client disconnected: $message")
                return
            }
            if (!clientInvalid) {
                clientInvalid = true
                // 不在这里摘 client：正在跑的批次看到 invalid 会中止，下一次调用懒连重建。
                Log.w(TAG, "command client disconnected, will rebuild on next call: $message")
            }
            (lock as java.lang.Object).notifyAll()
        }
    }

    // ---------- 热切换 ----------

    /** null = 成功；否则是 core 认的错误 token（not_ready / not_found / invalid_argument / select_failed）。 */
    fun selectOutbound(group: String, outbound: String): String? {
        if (group.isBlank() || outbound.isBlank()) return "invalid_argument"
        // CONNECTED 先于 bridge 就绪、或推送流刚断开时都靠这里（重）连，避免误报 not_ready。
        ensureConnected()
        val current = synchronized(lock) { client } ?: return "not_ready"
        return try {
            current.selectOutbound(group, outbound)
            null
        } catch (t: Throwable) {
            val message = t.message ?: t.javaClass.simpleName
            Log.w(TAG, "selectOutbound($group, $outbound) failed: $message")
            when {
                message.contains("not_ready", true) -> "not_ready"
                message.contains("not found", true) -> "not_found"
                message.contains("invalid", true) -> "invalid_argument"
                else -> "select_failed"
            }
        }
    }

    // ---------- 测速 ----------

    /** 连接未建立时返回 null（插件映射成 not_ready reject）；否则按 tags 顺序返回结果数组。 */
    fun speedTest(context: Context, tags: List<String>): JSONArray? {
        // CONNECTED 先于 bridge 就绪、或推送流刚断开时都靠这里（重）连。
        ensureConnected()
        val batchClient = synchronized(lock) { client } ?: return null
        // 绑定本批的 client 与 profile：中途 stop/重连时不拿 A 的 tag 去 B 测、也不按 B 落盘。
        val batchProfile = profileId
        if (tags.isEmpty()) return JSONArray()
        synchronized(batchLock) {
            val results = ArrayList<NodeResult>(tags.size)
            for (tag in tags) {
                if (synchronized(lock) { client !== batchClient || clientInvalid }) return null
                val result = urlTestOne(tag, batchClient) ?: return null
                results.add(result)
            }
            if (synchronized(lock) { client !== batchClient }) return null
            if (batchProfile != null) {
                publish(context, batchProfile, results)
            }
            return JSONArray().apply { results.forEach { put(it.toWire()) } }
        }
    }

    /** 返回 null 表示本批已被 stop/重连/断流打断，调用方应立即中止整批。 */
    private fun urlTestOne(tag: String, batchClient: CommandClient): NodeResult? {
        val snapshot = synchronized(lock) {
            if (client !== batchClient || clientInvalid) return null
            Pair(outbounds[tag], generation)
        }
        val beforeEntry = snapshot.first
        val beforeGen = snapshot.second
        try {
            batchClient.urlTest(tag)
        } catch (t: Throwable) {
            val message = t.message ?: t.javaClass.simpleName
            Log.w(TAG, "urlTest($tag) failed: $message")
            return NodeResult(tag, "untested", error = "urltest_failed")
        }
        val deadline = System.currentTimeMillis() + TAG_TIMEOUT_MS
        synchronized(lock) {
            // 订阅建立时的全量推送也会把条目标记成「变化」，用消费游标跳过不可判定的推送。
            var seenGen = beforeGen
            while (true) {
                if (client !== batchClient || clientInvalid) return null
                val changeGen = changedAt[tag] ?: 0L
                if (changeGen > seenGen) {
                    seenGen = changeGen
                    val entry = outbounds[tag]
                    if (entry != null && entry.delay > 0) {
                        return NodeResult(
                            tag = tag,
                            state = "ok",
                            delayMs = entry.delay,
                            testedAt = entry.time * 1000,
                        )
                    }
                    // 失败时服务端删掉测试历史：只有此前有成功记录才能确认失败，
                    // 否则（从未测过）继续等本轮结果，直到超时。
                    if (beforeEntry != null && beforeEntry.delay > 0) {
                        return NodeResult(tag, "unreachable", error = "urltest_failed")
                    }
                }
                val remaining = deadline - System.currentTimeMillis()
                if (remaining <= 0) {
                    return NodeResult(tag, "unreachable", error = "timeout")
                }
                runCatching { (lock as java.lang.Object).wait(minOf(remaining, 100L)) }
            }
        }
    }

    /** 合并本批结果到落盘快照，原子写盘并把同一份 camelCase 快照推到 speedChannel。 */
    private fun publish(context: Context, profile: String, batch: List<NodeResult>) {
        val merged = LinkedHashMap<String, NodeResult>()
        loadSnapshot(context, profile)?.let { merged.putAll(it.results) }
        for (result in batch) {
            merged[result.tag] = result
        }
        val snapshot = Snapshot(profile, isoNow(), merged)
        writeSnapshot(context, snapshot)
        val wire = snapshot.toWire(fromCache = false)
        val wireJson = wire.toString()
        mainHandler.post {
            for (listener in speedListeners) {
                runCatching { listener(wireJson) }
                    .onFailure { Log.w(TAG, "speed listener failed: ${it.javaClass.simpleName}") }
            }
            val channel = speedChannel ?: return@post
            runCatching { channel.send(JSObject(wireJson)) }
                .onFailure { Log.w(TAG, "speed channel send failed: ${it.message}") }
        }
    }

    // ---------- 落盘快照 ----------

    /** 读落盘快照；profile 不匹配或没有文件时返回 null。 */
    fun snapshot(context: Context, profile: String): JSONObject? {
        if (profile.isBlank()) return null
        val snapshot = loadSnapshot(context, profile) ?: return null
        return snapshot.toWire(fromCache = true)
    }

    private fun snapshotFile(context: Context): File =
        File(File(context.filesDir, SNAPSHOT_DIR), SNAPSHOT_FILE)

    private fun loadSnapshot(context: Context, profile: String): Snapshot? {
        val file = snapshotFile(context)
        if (!file.isFile) return null
        return try {
            val root = JSONObject(file.readText())
            if (root.optString("profile_id") != profile) return null
            val results = LinkedHashMap<String, NodeResult>()
            val array = root.optJSONArray("results") ?: JSONArray()
            for (index in 0 until array.length()) {
                val item = array.optJSONObject(index) ?: continue
                val tag = item.optString("tag")
                if (tag.isEmpty()) continue
                results[tag] = NodeResult(
                    tag = tag,
                    state = item.optString("state", "untested"),
                    delayMs = item.optInt("delay_ms", -1).takeIf { it >= 0 },
                    error = item.optString("error").takeIf { it.isNotEmpty() },
                    testedAt = item.optLong("tested_at", 0L).takeIf { it > 0 },
                )
            }
            Snapshot(profile, root.optString("updated_at"), results)
        } catch (t: Throwable) {
            Log.w(TAG, "read speed snapshot failed: ${t.message}")
            null
        }
    }

    private fun writeSnapshot(context: Context, snapshot: Snapshot) {
        try {
            val dir = File(context.filesDir, SNAPSHOT_DIR)
            if (!dir.isDirectory && !dir.mkdirs()) {
                error("mkdirs 失败：$dir")
            }
            val target = File(dir, SNAPSHOT_FILE)
            val tmp = File(dir, "$SNAPSHOT_FILE.tmp")
            tmp.writeText(snapshot.toDisk().toString())
            if (!tmp.renameTo(target)) {
                tmp.delete()
                error("renameTo 失败：$target")
            }
        } catch (t: Throwable) {
            Log.w(TAG, "write speed snapshot failed: ${t.message}")
        }
    }

    // ---------- libbox 回调 ----------

    /** 每个 client 一个 handler：断流与推送都按创建时的令牌过滤，迟到旧回调不会污染新连接。 */
    private fun newHandler(token: Any): CommandClientHandler = object : CommandClientHandler {
        override fun connected() {
            Log.i(TAG, "handler connected")
        }

        override fun disconnected(message: String) {
            // 推送流断开后 outbounds 不会再更新，测速只能等超时；标记失效，下一次调用重建。
            markInvalid(token, message)
        }

        override fun writeOutbounds(items: OutboundGroupItemIterator) {
            val next = HashMap<String, Entry>()
            while (items.hasNext()) {
                val item = items.next()
                next[item.getTag()] = Entry(item.getURLTestTime(), item.getURLTestDelay())
            }
            synchronized(lock) {
                if (token !== clientToken) {
                    Log.d(TAG, "ignore outbounds from stale command client")
                    return
                }
                val nextGen = generation + 1
                // SubscribeOutbounds 每次都发全量列表（失败条目仍在，time/delay 归零），
                // 所以只需按条目值变化标记，不存在「从列表消失」的分支。
                for ((tag, entry) in next) {
                    val previous = outbounds[tag]
                    if (previous == null || previous.time != entry.time || previous.delay != entry.delay) {
                        changedAt[tag] = nextGen
                    }
                }
                outbounds.clear()
                outbounds.putAll(next)
                generation = nextGen
                (lock as java.lang.Object).notifyAll()
            }
        }

        override fun writeGroups(groups: OutboundGroupIterator) = Unit

        override fun writeStatus(message: StatusMessage) = Unit

        override fun writeLogs(messageList: LogIterator) = Unit

        override fun clearLogs() = Unit

        override fun setDefaultLogLevel(level: Int) = Unit

        override fun initializeClashMode(modeList: StringIterator, currentMode: String) = Unit

        override fun updateClashMode(newMode: String) = Unit

        override fun writeConnectionEvents(events: ConnectionEvents) = Unit
    }
}
