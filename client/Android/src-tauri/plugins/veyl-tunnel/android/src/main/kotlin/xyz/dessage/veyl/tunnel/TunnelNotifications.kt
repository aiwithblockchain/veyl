package xyz.dessage.veyl.tunnel

import android.os.Handler
import android.os.Looper
import app.tauri.plugin.Channel
import app.tauri.plugin.JSObject

/**
 * 把状态机事件统一 post 到主线程再发到 Tauri `Channel`。
 *
 * 监听器在 TunnelRuntime 的锁内被调用：这里只做 `Handler.post`（非阻塞），
 * 不回调 TunnelRuntime；真正的 send 一律在主线程执行，单个事件发送失败只记日志。
 */
class StatusChannelSender(private val channel: Channel) {
    private val mainHandler = Handler(Looper.getMainLooper())

    fun post(status: TunnelStatus) {
        // 锁内只投递引用：序列化与 Channel send 都放到主线程，避免拖住状态机锁。
        mainHandler.post {
            runCatching { channel.send(JSObject(status.toJson().toString())) }
                .onFailure { android.util.Log.w(TAG, "status channel send failed: ${it.message}") }
        }
    }

    companion object {
        private const val TAG = "VeylStatusChannel"
    }
}
