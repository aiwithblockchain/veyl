package xyz.dessage.veyl.android

import android.content.Intent
import android.content.res.Configuration
import android.os.Bundle
import android.util.Log
import androidx.activity.enableEdgeToEdge
import xyz.dessage.veyl.tunnel.ConnectionState
import xyz.dessage.veyl.tunnel.TunnelRuntime
import xyz.dessage.veyl.tunnel.VeylVpnService

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
  }

  override fun onConfigurationChanged(newConfig: Configuration) {
    super.onConfigurationChanged(newConfig)
    // Manifest 把 uiMode 列进了 configChanges，深浅色切换不会重建 Activity；
    // enableEdgeToEdge 只在调用那一刻按资源判断深浅色，必须在这里重新应用，
    // 否则暗色下导航栏会保留启动时的浅色 scrim（真机：三键导航栏整条发白）。
    enableEdgeToEdge()
  }

  /**
   * 划掉任务时 Android 先销毁 Activity，进程随后结束。旧路径（tao 的
   * `std::process::exit`）会跑 C/C++ 终止器，与 WebView / HWUI、libbox（Go）线程
   * 竞争已销毁的 pthread mutex：真机 SM-F711U1 / Android 14 实测 FORTIFY abort。
   * 所以在销毁前要做两件事：
   *
   * 1. 隧道在跑时同步停掉（关闭 libbox 与 TUN、删掉明文配置快照）；
   * 2. 无条件显式 `stopService`：进程退出时服务若仍处于 start-requested，AMS 会按
   *    crashed service 再拉起一次（真机 0.1.5 验收观察）。
   *
   * 退出在 `super.onDestroy()` 这一步完成：Tauri 的窗口销毁事件交给 Rust 事件循环，
   * `run_return` 返回后紧接 `_exit`，可能在本次调用返回前就结束进程；进程仍在时由
   * 末尾的 `halt(0)` 兜底。两者同语义（跳过 native 终止器，退出码 0）。
   */
  override fun onDestroy() {
    val stopping = !isChangingConfigurations &&
      TunnelRuntime.status.state != ConnectionState.IDLE
    if (stopping) {
      Log.i(
        TAG,
        "destroying with tunnel state=${TunnelRuntime.status.state}; stopping before exit",
      )
      // 退出时不再往即将销毁的 WebView 推状态。
      TunnelRuntime.statusListener = null
      val stopper = Thread({
        val cleaned = TunnelRuntime.shutdown()
        if (!cleaned) {
          // start 仍在飞：start 线程可能来不及收尾就被 halt，这里补一次快照删除。
          TunnelRuntime.deleteConfigSnapshot(applicationContext)
        }
        Log.i(TAG, "tunnel shutdown on exit: cleaned=$cleaned")
      }, "veyl-exit-stop")
      stopper.start()
      runCatching { stopper.join(EXIT_STOP_TIMEOUT_MS) }
      if (stopper.isAlive) {
        // halt 会打断 stopper，shutdown() 里的快照删除可能没跑到：这里补一次兜底。
        Log.w(TAG, "tunnel shutdown timed out after ${EXIT_STOP_TIMEOUT_MS} ms")
        TunnelRuntime.deleteConfigSnapshot(applicationContext)
      }
    }
    // 无条件停服务（不在跑时返回 false）：覆盖「服务已被 start-requested 拉起、运行时
    // 状态仍是 IDLE」这类 stopping 块不会进的窄窗口，避免 AMS 按 crashed service 重启。
    if (!isChangingConfigurations) {
      runCatching { applicationContext.stopService(Intent(this, VeylVpnService::class.java)) }
    }
    super.onDestroy()
    if (stopping) {
      // 兜底：Tauri 的退出路径没在 onDestroy() 内结束进程时走到这里。
      Log.w(TAG, "process still alive after Tauri exit path; halting")
      Runtime.getRuntime().halt(0)
    }
  }

  private companion object {
    private const val TAG = "VeylMainActivity"
    private const val EXIT_STOP_TIMEOUT_MS = 3_000L
  }
}
