package xyz.dessage.veyl.tunnel

import android.content.Context
import android.util.Log

/**
 * always-on 恢复用的配置存储：装配后的 sing-box JSON 与 profileId 写进 [KeystoreSecrets]
 * 的独立 account（同一套 AES-GCM 实现），落盘只有密文，日志里不出现配置内容或 id。
 *
 * 手动 `tunnelStart` 与订阅同步成功后的 `tunnelStage` 都会写入；断开不删除——系统 always-on
 * 会在下次开机 / 网络变化时以无 extras 的方式拉起服务，只能靠这份密文恢复。配置被删除时由
 * [clearIfProfile] 清理。
 */
object TunnelConfigStore {
    private const val TAG = "VeylConfigStore"
    private const val ACCOUNT_CONFIG = "always-on.config"
    private const val ACCOUNT_PROFILE = "always-on.profileId"

    data class Restored(val config: String, val profileId: String?)

    /** 写入失败只记日志：always-on 下次拉起会退化为「无配置」收尾，不影响本次连接。 */
    fun save(context: Context, config: String, profileId: String) {
        try {
            val secrets = KeystoreSecrets(context)
            // 先写配置再写 id：两步之间进程死掉只会留下「新配置 + 旧 id」，恢复的仍是新配置；
            // 反过来会把旧配置挂到新 id 上。
            secrets.set(ACCOUNT_CONFIG, config)
            secrets.set(ACCOUNT_PROFILE, profileId)
        } catch (t: Throwable) {
            Log.w(TAG, "persist config failed: ${t.javaClass.simpleName}")
        }
    }

    /**
     * core 删除配置（`profile_remove` → `secretsDelete(profileId)`）后调用：持久化的 profileId
     * 正好是被删的那个时清掉两个 always-on account，避免开机恢复已删除的配置。
     */
    fun clearIfProfile(context: Context, account: String) {
        try {
            val secrets = KeystoreSecrets(context)
            if (secrets.get(ACCOUNT_PROFILE) != account) return
            // 先删 config：两步之间死掉时 load 会因缺 config 返回 null，不会恢复半份状态。
            secrets.delete(ACCOUNT_CONFIG)
            secrets.delete(ACCOUNT_PROFILE)
        } catch (t: Throwable) {
            Log.w(TAG, "clear config failed: ${t.javaClass.simpleName}")
        }
    }

    /** 没有可用配置（未写过 / 密文损坏被丢弃）时返回 null。 */
    fun load(context: Context): Restored? = try {
        val secrets = KeystoreSecrets(context)
        val config = secrets.get(ACCOUNT_CONFIG)
        if (config.isNullOrEmpty()) {
            null
        } else {
            Restored(config, secrets.get(ACCOUNT_PROFILE))
        }
    } catch (t: Throwable) {
        Log.w(TAG, "read config failed: ${t.javaClass.simpleName}")
        null
    }
}
