package xyz.dessage.veyl.tunnel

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

/**
 * Android Keystore AES-GCM 存储（每个 account 一个密文文件）。
 *
 * 目录说明：Kotlin 自己的密钥材料放在 `filesDir/veyl/secrets/`，与 Rust `Store`
 * 使用的 `<app data>/veyl`（配置/密钥由 Rust 自己管）不是同一个目录，两边互不读写。
 *
 * 损坏处理：解密失败（GCM tag 不匹配、IV 截断、密钥失效）时删除该密文并返回 null，
 * 下一次 `set` 会写入新的密文；密钥永久失效时删掉 alias 重新生成一次。
 */
class KeystoreSecrets(context: Context) {
    private val dir = File(context.filesDir, "veyl/secrets").apply { mkdirs() }

    @Synchronized
    fun set(account: String, value: String) {
        val (iv, ciphertext) = encrypt(value.toByteArray(Charsets.UTF_8))
        val file = fileFor(account)
        val tmp = File(file.parentFile, file.name + ".tmp")
        tmp.writeBytes(iv + ciphertext)
        if (!tmp.renameTo(file)) {
            tmp.delete()
            throw IllegalStateException("写入密钥文件失败：${file.name}")
        }
    }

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
            String(decrypt(iv, ciphertext), Charsets.UTF_8)
        } catch (t: Throwable) {
            Log.w(TAG, "解密失败，丢弃密文：${t.message}")
            file.delete()
            null
        }
    }

    @Synchronized
    fun delete(account: String) {
        fileFor(account).delete()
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

    private fun decrypt(iv: ByteArray, ciphertext: ByteArray): ByteArray {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(TAG_LENGTH_BITS, iv))
        return cipher.doFinal(ciphertext)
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
