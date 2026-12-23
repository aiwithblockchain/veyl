package org.dessage.veyl.tunnel

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

sealed class SecretRead {
    data class Ok(val value: String) : SecretRead()
    object Missing : SecretRead()
    object Corrupt : SecretRead()
}

/**
 * 加密 account 存储接口：UI 写路径经 [set]/[delete] 创建、轮换、删除密文；
 * `:tunnel` 恢复只走 [read]，不得触发任何密钥或文件变更。
 */
interface SecretVault {
    fun read(account: String): SecretRead
    fun set(account: String, value: String)
    fun delete(account: String)
}

/**
 * Android Keystore AES-GCM 存储（每个 account 一个密文文件）。
 *
 * 目录说明：Kotlin 自己的密钥材料放在 `filesDir/veyl/secrets/`，与 Rust `Store`
 * 使用的 `<app data>/veyl`（配置/密钥由 Rust 自己管）不是同一个目录，两边互不读写。
 *
 * 读写分离：UI 进程的 [get]/[set]/[delete] 保持原有「坏密文删除、alias 失效重建」行为；
 * [read] 只加载既有 alias 解密，失败返回 [SecretRead.Corrupt]，不生成/轮换 alias、不删文件。
 * `:tunnel` 只能使用只读路径，避免恢复失败时破坏 UI 侧所有订阅令牌密文。
 */
class KeystoreSecrets(context: Context) : SecretVault {
    private val dir = File(context.filesDir, "veyl/secrets").apply { mkdirs() }

    @Synchronized
    override fun set(account: String, value: String) {
        val (iv, ciphertext) = encrypt(value.toByteArray(Charsets.UTF_8))
        val file = fileFor(account)
        val tmp = File(file.parentFile, file.name + ".tmp")
        try {
            tmp.writeBytes(iv + ciphertext)
            if (!tmp.renameTo(file)) {
                throw IllegalStateException("写入密钥文件失败：${file.name}")
            }
        } catch (t: Exception) {
            runCatching { tmp.delete() }
            throw t
        }
    }

    @Synchronized
    override fun read(account: String): SecretRead {
        val file = fileFor(account)
        if (!file.isFile) return SecretRead.Missing
        val bytes = try {
            file.readBytes()
        } catch (t: Exception) {
            Log.w(TAG, "只读读取密文失败：${t.message}")
            return SecretRead.Corrupt
        }
        if (bytes.size <= IV_LENGTH) {
            Log.w(TAG, "只读解密：密文过短")
            return SecretRead.Corrupt
        }
        val iv = bytes.copyOfRange(0, IV_LENGTH)
        val ciphertext = bytes.copyOfRange(IV_LENGTH, bytes.size)
        return try {
            SecretRead.Ok(String(decrypt(iv, ciphertext, existingKey()), Charsets.UTF_8))
        } catch (t: Exception) {
            Log.w(TAG, "只读解密失败：${t.message}")
            SecretRead.Corrupt
        }
    }

    /** UI 专用旧读取路径：兼容损坏即丢弃、alias 失效重建；只读调用方必须用 [read]。 */
    @Synchronized
    fun get(account: String): String? {
        val file = fileFor(account)
        if (!file.isFile) return null
        val bytes = runCatching { file.readBytes() }.getOrElse {
            Log.w(TAG, "读取密文失败，丢弃：${it.message}")
            file.delete()
            return null
        }
        if (bytes.size <= IV_LENGTH) {
            Log.w(TAG, "密文过短，丢弃")
            file.delete()
            return null
        }
        val iv = bytes.copyOfRange(0, IV_LENGTH)
        val ciphertext = bytes.copyOfRange(IV_LENGTH, bytes.size)
        return try {
            String(decrypt(iv, ciphertext, key()), Charsets.UTF_8)
        } catch (t: Throwable) {
            Log.w(TAG, "解密失败，丢弃密文：${t.message}")
            file.delete()
            null
        }
    }

    @Synchronized
    override fun delete(account: String) {
        fileFor(account).delete()
    }

    /** 给 `:tunnel` 用的只读视图：写删操作直接拒绝，读取走不轮换 alias 的 [read]。 */
    fun readOnly(): SecretVault = object : SecretVault {
        override fun read(account: String): SecretRead = this@KeystoreSecrets.read(account)
        override fun set(account: String, value: String) {
            throw UnsupportedOperationException("只读密钥视图不允许写入")
        }
        override fun delete(account: String) {
            throw UnsupportedOperationException("只读密钥视图不允许删除")
        }
    }

    private fun fileFor(account: String): File {
        val name = Base64.encodeToString(
            account.toByteArray(Charsets.UTF_8),
            Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING,
        )
        return File(dir, name)
    }

    private fun encrypt(plain: ByteArray): Pair<ByteArray, ByteArray> {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val ciphertext = cipher.doFinal(plain)
        return cipher.iv to ciphertext
    }

    private fun decrypt(iv: ByteArray, ciphertext: ByteArray, secretKey: SecretKey): ByteArray {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, secretKey, GCMParameterSpec(TAG_LENGTH_BITS, iv))
        return cipher.doFinal(ciphertext)
    }

    /** 只读路径：alias 不存在直接失败，不创建也不删除。 */
    private fun existingKey(): SecretKey {
        val keyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        val entry = keyStore.getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry
            ?: throw IllegalStateException("既有密钥 alias 不存在")
        return entry.secretKey
    }

    private fun key(): SecretKey = try {
        loadOrCreateKey()
    } catch (t: Throwable) {
        // 密钥被系统永久失效（KeyPermanentlyInvalidatedException 等）：删掉重来一次。
        Log.w(TAG, "读取密钥失败，重建 alias：${t.message}")
        runCatching {
            KeyStore.getInstance(KEYSTORE).apply { load(null) }.deleteEntry(ALIAS)
        }
        loadOrCreateKey()
    }

    private fun loadOrCreateKey(): SecretKey {
        val keyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        (keyStore.getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }

        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
        generator.init(
            KeyGenParameterSpec.Builder(
                ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(KEY_SIZE_BITS)
                .build(),
        )
        return generator.generateKey()
    }

    companion object {
        private const val TAG = "VeylKeystore"
        private const val KEYSTORE = "AndroidKeyStore"
        private const val ALIAS = "veyl-tunnel-secrets"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val KEY_SIZE_BITS = 256
        private const val TAG_LENGTH_BITS = 128
        private const val IV_LENGTH = 12
    }
}
