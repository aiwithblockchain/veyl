package org.dessage.veyl.tunnel

import com.fasterxml.jackson.databind.DeserializationFeature
import com.fasterxml.jackson.databind.JsonNode
import com.fasterxml.jackson.databind.ObjectMapper
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import java.util.UUID

private val HANDOFF_JSON = ObjectMapper()
    .enable(DeserializationFeature.FAIL_ON_TRAILING_TOKENS)

/** 严格解析一个根 JSON；尾随其他 token（如 `{...}junk`）按损坏处理，返回 null。 */
internal fun parseStrictJson(raw: ByteArray): JsonNode? = try {
    HANDOFF_JSON.factory.createParser(raw).use { parser ->
        val node = HANDOFF_JSON.readTree<JsonNode>(parser)
        if (node == null || parser.nextToken() != null) null else node
    }
} catch (t: Exception) {
    null
}

/**
 * 手动启动交接文件 `filesDir/veyl/running/config.json`（版本 1）的纯 Kotlin 原语。
 *
 * 单一消费者是 :tunnel 的 VeylVpnService ACTION_START worker；配置正文走文件，避免
 * Binder 事务大小限制。文件含节点凭据，写入后只能被匹配 token 的那次启动消费并删除；
 * 不匹配说明文件已被更新的启动覆盖，不能删除。
 */
object TunnelConfigHandoff {
    const val VERSION = 1

    /** 解码后的 config 正文（UTF-8）上限，保持设计稿的 2 MiB 口径。 */
    const val MAX_CONFIG_BYTES = 2 * 1024 * 1024

    /**
     * 原始文件读取上限：在 2 MiB 正文之外再预留 64 KiB 给 version/token/profileId/
     * writtenAt 字段及 JSON 转义开销，避免先读入超大文件再拒绝；配置正文本身仍按
     * [MAX_CONFIG_BYTES] 判定。
     */
    const val MAX_FILE_BYTES = MAX_CONFIG_BYTES + 64 * 1024

    const val ERROR_CONFIG_INVALID = TunnelIpcContract.CONFIG_INVALID
    const val ERROR_INVALID_STATE = TunnelIpcContract.INVALID_STATE
    const val ERROR_TUNNEL_START_FAILED = TunnelIpcContract.TUNNEL_START_FAILED

    private const val DIR_NAME = "veyl/running"
    private const val FILE_NAME = "config.json"
    private const val TEMP_SUFFIX = ".tmp"

    private val UTC_FORMAT = object : ThreadLocal<SimpleDateFormat>() {
        override fun initialValue(): SimpleDateFormat =
            SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", Locale.US).apply {
                timeZone = TimeZone.getTimeZone("UTC")
            }
    }

    sealed class WriteResult {
        object Ok : WriteResult()
        data class Failed(val code: String, val message: String) : WriteResult()
    }

    sealed class ConsumeResult {
        data class Ready(
            val config: String,
            val profileId: String,
            val token: String,
        ) : ConsumeResult()

        data class Failed(val code: String, val message: String) : ConsumeResult()
    }

    private data class Envelope(
        val token: String,
        val profileId: String,
        val config: String,
    )

    private sealed class ParseOutcome {
        data class Ok(val envelope: Envelope) : ParseOutcome()
        data class Invalid(val message: String) : ParseOutcome()
    }

    /** 每次启动生成一个新的 UUID；与授权阶段的 attemptToken 独立，契约不要求两者相等。 */
    fun newToken(): String = UUID.randomUUID().toString()

    fun isoNowUtc(): String = UTC_FORMAT.get().format(Date())

    fun fileUnder(filesDir: File): File = File(File(filesDir, DIR_NAME), FILE_NAME)

    fun tempFileFor(file: File): File = File(file.parentFile, file.name + TEMP_SUFFIX)

    /** UI 进程写入：先清旧 .tmp，写 .tmp 后原子 rename 到目标；失败时不留半截目标文件。 */
    fun write(
        file: File,
        token: String,
        profileId: String,
        config: String,
    ): WriteResult = write(file, token, profileId, config, isoNowUtc())

    fun write(
        file: File,
        token: String,
        profileId: String,
        config: String,
        writtenAt: String,
    ): WriteResult {
        if (token.isBlank() || profileId.isBlank() || writtenAt.isBlank()) {
            return WriteResult.Failed(ERROR_CONFIG_INVALID, "启动配置缺少 token、profileId 或 writtenAt")
        }
        if (config.isBlank()) {
            return WriteResult.Failed(ERROR_CONFIG_INVALID, "启动配置正文为空")
        }
        if (config.toByteArray(Charsets.UTF_8).size > MAX_CONFIG_BYTES) {
            return WriteResult.Failed(ERROR_CONFIG_INVALID, "启动配置超过 2 MiB 上限")
        }
        if (file.isDirectory) {
            return WriteResult.Failed(ERROR_TUNNEL_START_FAILED, "启动配置路径无效")
        }

        val parent = file.parentFile
            ?: return WriteResult.Failed(ERROR_TUNNEL_START_FAILED, "启动配置路径无效")
        if (!parent.isDirectory && !parent.mkdirs()) {
            return WriteResult.Failed(ERROR_TUNNEL_START_FAILED, "创建启动配置目录失败")
        }

        val encoded = try {
            val node = HANDOFF_JSON.createObjectNode().apply {
                put("version", VERSION)
                put("token", token)
                put("profileId", profileId)
                put("writtenAt", writtenAt)
                put("config", config)
            }
            HANDOFF_JSON.writeValueAsBytes(node)
        } catch (t: Exception) {
            return WriteResult.Failed(ERROR_TUNNEL_START_FAILED, "编码启动配置失败")
        }
        if (encoded.size > MAX_FILE_BYTES) {
            return WriteResult.Failed(ERROR_CONFIG_INVALID, "启动配置信封超过大小上限")
        }

        val temp = tempFileFor(file)
        deleteQuietly(temp)
        if (temp.exists()) {
            return WriteResult.Failed(ERROR_TUNNEL_START_FAILED, "清理旧临时启动配置失败")
        }
        return try {
            temp.writeBytes(encoded)
            if (!temp.renameTo(file)) {
                deleteQuietly(temp)
                WriteResult.Failed(ERROR_TUNNEL_START_FAILED, "写入启动配置失败：重命名失败")
            } else {
                WriteResult.Ok
            }
        } catch (t: Exception) {
            deleteQuietly(temp)
            WriteResult.Failed(ERROR_TUNNEL_START_FAILED, "写入启动配置失败：${t.message}")
        }
    }

    /**
     * 服务侧唯一消费者：按设计稿规则校验并在合适时机删除文件。
     * - 缺文件：TUNNEL_START_FAILED，不删；
     * - 损坏/版本不符/缺字段/超限：删除，config_invalid；
     * - token 不匹配：invalid_state，不删（留给更新后的那次启动）；
     * - token 匹配但 profileId 不符：删除，config_invalid；
     * - 全部匹配：先把 config 读入内存再删除，返回 Ready。
     */
    fun consume(file: File, expectedToken: String, expectedProfileId: String): ConsumeResult {
        if (!file.isFile) {
            return ConsumeResult.Failed(ERROR_TUNNEL_START_FAILED, "缺少启动配置")
        }
        if (file.length() > MAX_FILE_BYTES) {
            return failAndDelete(file, ERROR_CONFIG_INVALID, "启动配置超过大小上限")
        }
        // 读取失败可能是瞬时异常：不删文件，按启动失败上报，避免误删有效配置。
        val raw = try {
            file.readBytes()
        } catch (t: Exception) {
            return ConsumeResult.Failed(ERROR_TUNNEL_START_FAILED, "读取启动配置失败")
        }
        if (raw.size > MAX_FILE_BYTES) {
            return failAndDelete(file, ERROR_CONFIG_INVALID, "启动配置超过大小上限")
        }

        val envelope = when (val outcome = parseEnvelope(raw)) {
            is ParseOutcome.Ok -> outcome.envelope
            is ParseOutcome.Invalid ->
                return failAndDelete(file, ERROR_CONFIG_INVALID, outcome.message)
        }
        if (envelope.token != expectedToken) {
            return ConsumeResult.Failed(
                ERROR_INVALID_STATE,
                "启动令牌不匹配，已被新的启动请求覆盖",
            )
        }
        if (envelope.profileId != expectedProfileId) {
            return failAndDelete(file, ERROR_CONFIG_INVALID, "启动配置的 profileId 与请求不一致")
        }
        if (!deleteWithTemp(file)) {
            return ConsumeResult.Failed(ERROR_TUNNEL_START_FAILED, "无法清理启动配置文件")
        }
        return ConsumeResult.Ready(envelope.config, envelope.profileId, envelope.token)
    }

    /** UI 侧清理边界：仅信封可解析且 token 与本端一致才删除目标（.tmp 尽力清理），避免误删新启动。 */
    fun deleteIfTokenMatches(file: File, expectedToken: String): Boolean {
        if (expectedToken.isBlank() || !file.isFile || file.length() > MAX_FILE_BYTES) {
            return false
        }
        val raw = try {
            file.readBytes()
        } catch (t: Exception) {
            return false
        }
        if (raw.size > MAX_FILE_BYTES) return false
        val envelope = when (val outcome = parseEnvelope(raw)) {
            is ParseOutcome.Ok -> outcome.envelope
            is ParseOutcome.Invalid -> return false
        }
        if (envelope.token != expectedToken) return false
        return deleteWithTemp(file)
    }

    /** 服务停止/失败收尾用：无条件清理目标与残留 .tmp。 */
    fun delete(file: File): Boolean = deleteWithTemp(file)

    fun cleanupTemp(file: File) {
        deleteQuietly(tempFileFor(file))
    }

    private fun failAndDelete(file: File, code: String, message: String): ConsumeResult {
        deleteWithTemp(file)
        return ConsumeResult.Failed(code, message)
    }

    private fun deleteWithTemp(file: File): Boolean {
        deleteQuietly(file)
        // .tmp 清理是尽力而为，不阻断已读到内存的配置启动；启动成功只要求目标文件已删除。
        deleteQuietly(tempFileFor(file))
        return !file.exists()
    }

    private fun deleteQuietly(file: File): Boolean = try {
        !file.exists() || file.delete()
    } catch (t: Exception) {
        false
    }

    private fun parseEnvelope(raw: ByteArray): ParseOutcome {
        val root = parseStrictJson(raw)
            ?: return ParseOutcome.Invalid("启动配置无法解析")
        if (!root.isObject) {
            return ParseOutcome.Invalid("启动配置无法解析")
        }
        val version = root.get("version")
        if (version == null || !version.isIntegralNumber ||
            !version.canConvertToInt() || version.intValue() != VERSION
        ) {
            return ParseOutcome.Invalid("启动配置版本不受支持")
        }
        val token = root.nonBlankText("token")
            ?: return ParseOutcome.Invalid("启动配置字段不完整")
        val profileId = root.nonBlankText("profileId")
            ?: return ParseOutcome.Invalid("启动配置字段不完整")
        root.nonBlankText("writtenAt")
            ?: return ParseOutcome.Invalid("启动配置字段不完整")
        val config = root.nonBlankText("config")
            ?: return ParseOutcome.Invalid("启动配置字段不完整")
        if (config.toByteArray(Charsets.UTF_8).size > MAX_CONFIG_BYTES) {
            return ParseOutcome.Invalid("启动配置超过 2 MiB 上限")
        }
        return ParseOutcome.Ok(Envelope(token = token, profileId = profileId, config = config))
    }

    private fun JsonNode.nonBlankText(field: String): String? {
        val node = get(field) ?: return null
        if (!node.isTextual) return null
        return node.textValue().takeIf { it.isNotBlank() }
    }
}

/** AIDL 返回信封与错误码映射的纯 Kotlin 常量；供后续 TunnelControlService/插件共用。 */
object TunnelIpcContract {
    const val INVALID_ARGUMENT = "invalid_argument"
    const val INVALID_STATE = "invalid_state"
    const val NOT_READY = "not_ready"
    const val NOT_FOUND = "not_found"
    const val SELECT_FAILED = "select_failed"
    const val URLTEST_FAILED = "urltest_failed"
    const val TUNNEL_START_FAILED = "TUNNEL_START_FAILED"
    const val TUNNEL_STOP_FAILED = "TUNNEL_STOP_FAILED"
    const val TUNNEL_STOP_TIMEOUT = "TUNNEL_STOP_TIMEOUT"
    const val TUNNEL_START_TIMEOUT = "TUNNEL_START_TIMEOUT"
    const val VPN_PERMISSION_DENIED = "VPN_PERMISSION_DENIED"

    const val START_IN_PROGRESS = "start_in_progress"
    const val CONFIG_INVALID = "config_invalid"
    const val PERMISSION_EXPIRED = "permission_expired"
    const val TUNNEL_CONFIG_CORRUPT = "TUNNEL_CONFIG_CORRUPT"

    fun ok(): String = "{\"ok\":true}"

    fun failure(code: String, message: String): String = HANDOFF_JSON.createObjectNode().apply {
        put("ok", false)
        put("code", code)
        put("message", message)
    }.toString()

    /** 插件对 Tauri reject 的错误码映射；未知码保持原样。 */
    fun pluginRejectCode(code: String): String = when (code) {
        CONFIG_INVALID -> TUNNEL_START_FAILED
        PERMISSION_EXPIRED -> TUNNEL_START_TIMEOUT
        else -> code
    }
}
