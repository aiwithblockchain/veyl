package xyz.dessage.veyl.tunnel

import android.content.Context
import android.util.Log
import com.fasterxml.jackson.databind.DeserializationFeature
import com.fasterxml.jackson.databind.ObjectMapper

/**
 * always-on 恢复用的配置存储：装配后的 sing-box JSON 与 profileId 写入单个加密 account
 * `always-on.v2`（版本 1 信封），密文里同时包含两者，避免跨进程半写窗口。
 *
 * UI 进程独占写入/清理；`:tunnel` 恢复只经 [SecretVault] 的只读路径读取（不轮换 alias、
 * 不删密文），并兼容升级前残留的 `always-on.config` + `always-on.profileId`。
 */
object TunnelConfigStore {
    private const val TAG = "VeylConfigStore"
    const val VERSION = 1
    const val ACCOUNT_V2 = "always-on.v2"
    const val ACCOUNT_LEGACY_CONFIG = "always-on.config"
    const val ACCOUNT_LEGACY_PROFILE = "always-on.profileId"

    private val STORE_JSON = ObjectMapper()
        .enable(DeserializationFeature.FAIL_ON_TRAILING_TOKENS)

    data class Restored(val config: String, val profileId: String?)

    sealed class SaveResult {
        object Ok : SaveResult()
        data class Failed(val code: String, val message: String) : SaveResult()
    }

    sealed class LoadResult {
        data class Ok(val restored: Restored) : LoadResult()
        object Missing : LoadResult()
        data class Corrupt(val message: String) : LoadResult()
        data class Unsupported(val message: String) : LoadResult()
    }

    private sealed class V2Parse {
        data class Ok(val restored: Restored) : V2Parse()
        object Corrupt : V2Parse()
        object Unsupported : V2Parse()
    }

    /** 写入失败只记日志：always-on 下次拉起会退化为「无配置」收尾，不影响本次连接。 */
    fun save(context: Context, config: String, profileId: String) {
        try {
            val result = save(KeystoreSecrets(context), config, profileId)
            if (result is SaveResult.Failed) {
                Log.w(TAG, "persist config failed: ${result.code}")
            }
        } catch (t: Exception) {
            Log.w(TAG, "persist config failed: ${t.javaClass.simpleName}")
        }
    }

    /**
     * 写 v2 单信封；成功后 best-effort 清理旧两个 account。v2 写入失败时保留旧格式不动。
     * 返回结果供纯 Kotlin 调用方与单测判断，UI 端只记录日志。
     */
    fun save(
        vault: SecretVault,
        config: String,
        profileId: String,
        savedAt: String = TunnelConfigHandoff.isoNowUtc(),
    ): SaveResult {
        if (config.isBlank() || profileId.isBlank() || savedAt.isBlank()) {
            return SaveResult.Failed(
                TunnelIpcContract.INVALID_ARGUMENT,
                "恢复配置缺少 config、profileId 或 savedAt",
            )
        }
        val encoded = try {
            STORE_JSON.createObjectNode().apply {
                put("version", VERSION)
                put("profileId", profileId)
                put("config", config)
                put("savedAt", savedAt)
            }.toString()
        } catch (t: Exception) {
            return SaveResult.Failed(TunnelIpcContract.TUNNEL_START_FAILED, "编码恢复配置失败")
        }
        try {
            vault.set(ACCOUNT_V2, encoded)
        } catch (t: Exception) {
            return SaveResult.Failed(TunnelIpcContract.TUNNEL_START_FAILED, "写入恢复配置失败")
        }
        // 新的 v2 已落盘；旧格式清理失败不回收本次保存。
        deleteQuietly(vault, ACCOUNT_LEGACY_CONFIG)
        deleteQuietly(vault, ACCOUNT_LEGACY_PROFILE)
        return SaveResult.Ok
    }

    /**
     * core 删除配置（`profile_remove` → `secretsDelete(profileId)`）后调用：持久化的 profileId
     * 正好是被删的那个时清掉对应密文（旧格式一并清理），避免开机恢复已删除的配置。
     */
    fun clearIfProfile(context: Context, account: String) {
        try {
            clearIfProfile(KeystoreSecrets(context), account)
        } catch (t: Exception) {
            Log.w(TAG, "clear config failed: ${t.javaClass.simpleName}")
        }
    }

    fun clearIfProfile(vault: SecretVault, account: String): Boolean {
        if (account.isBlank()) return false
        return when (val v2 = safeRead(vault, ACCOUNT_V2)) {
            is SecretRead.Ok -> {
                val parsed = parseV2(v2.value)
                if (parsed !is V2Parse.Ok || parsed.restored.profileId != account) {
                    return false
                }
                deleteQuietly(vault, ACCOUNT_V2)
                deleteQuietly(vault, ACCOUNT_LEGACY_CONFIG)
                deleteQuietly(vault, ACCOUNT_LEGACY_PROFILE)
                true
            }
            SecretRead.Corrupt -> false
            SecretRead.Missing -> {
                val legacyProfile = safeRead(vault, ACCOUNT_LEGACY_PROFILE)
                if (legacyProfile !is SecretRead.Ok || legacyProfile.value != account) {
                    return false
                }
                // 先删 config：两步之间死掉时 load 会因缺 config 返回 Missing，不会恢复半份状态。
                deleteQuietly(vault, ACCOUNT_LEGACY_CONFIG)
                deleteQuietly(vault, ACCOUNT_LEGACY_PROFILE)
                true
            }
        }
    }

    /**
     * `:tunnel` 恢复入口：优先读 v2；不存在时才回退旧两 account。
     * 密文或信封损坏/版本不识别返回明确失败，不删除密文、不轮换 alias。
     */
    fun loadForRestore(context: Context): LoadResult {
        return try {
            loadForRestore(KeystoreSecrets(context).readOnly())
        } catch (t: Exception) {
            Log.w(TAG, "read config failed: ${t.javaClass.simpleName}")
            LoadResult.Corrupt("读取恢复配置失败")
        }
    }

    fun loadForRestore(vault: SecretVault): LoadResult {
        when (val v2 = safeRead(vault, ACCOUNT_V2)) {
            is SecretRead.Ok -> return when (val parsed = parseV2(v2.value)) {
                is V2Parse.Ok -> LoadResult.Ok(parsed.restored)
                V2Parse.Corrupt -> LoadResult.Corrupt("恢复配置损坏")
                V2Parse.Unsupported -> LoadResult.Unsupported("恢复配置版本不兼容")
            }
            SecretRead.Corrupt -> return LoadResult.Corrupt("恢复配置损坏")
            SecretRead.Missing -> Unit
        }

        val legacyConfig = when (val read = safeRead(vault, ACCOUNT_LEGACY_CONFIG)) {
            is SecretRead.Ok -> read.value
            SecretRead.Missing -> return LoadResult.Missing
            SecretRead.Corrupt -> return LoadResult.Corrupt("恢复配置损坏")
        }
        if (legacyConfig.isBlank()) return LoadResult.Missing
        val profileId = when (val read = safeRead(vault, ACCOUNT_LEGACY_PROFILE)) {
            is SecretRead.Ok -> read.value.takeIf { it.isNotBlank() }
            SecretRead.Missing -> null
            SecretRead.Corrupt -> return LoadResult.Corrupt("恢复配置损坏")
        }
        return LoadResult.Ok(Restored(legacyConfig, profileId))
    }

    private fun parseV2(raw: String): V2Parse {
        val root = parseStrictJson(raw.toByteArray(Charsets.UTF_8)) ?: return V2Parse.Corrupt
        if (!root.isObject) return V2Parse.Corrupt
        val version = root.get("version") ?: return V2Parse.Corrupt
        if (!version.isIntegralNumber) return V2Parse.Corrupt
        if (!version.canConvertToInt() || version.intValue() != VERSION) {
            return V2Parse.Unsupported
        }
        val profileId = root.nonBlankText("profileId") ?: return V2Parse.Corrupt
        val config = root.nonBlankText("config") ?: return V2Parse.Corrupt
        root.nonBlankText("savedAt") ?: return V2Parse.Corrupt
        return V2Parse.Ok(Restored(config, profileId))
    }

    private fun safeRead(vault: SecretVault, account: String): SecretRead = try {
        vault.read(account)
    } catch (t: Exception) {
        SecretRead.Corrupt
    }

    private fun deleteQuietly(vault: SecretVault, account: String) {
        try {
            vault.delete(account)
        } catch (t: Exception) {
            // best-effort 清理：旧格式或残留文件删不掉不影响当前恢复路径。
        }
    }

    private fun com.fasterxml.jackson.databind.JsonNode.nonBlankText(field: String): String? {
        val node = get(field) ?: return null
        if (!node.isTextual) return null
        return node.textValue().takeIf { it.isNotBlank() }
    }
}
