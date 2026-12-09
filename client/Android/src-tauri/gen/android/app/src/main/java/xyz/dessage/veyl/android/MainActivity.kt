package xyz.dessage.veyl.android

import android.content.res.Configuration
import android.os.Bundle
import android.util.Log
import androidx.activity.enableEdgeToEdge
import xyz.dessage.veyl.tunnel.ConnectionState
import xyz.dessage.veyl.tunnel.TunnelRuntime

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
   * 划掉任务时 Android 先销毁 Activity，Tauri 随后在最后一个窗口销毁时退出整个进程
   * （tao 的 `std::process::exit`）。此时进程里还有 libbox（Go）与 WebView / HWUI
   * （Chromium）线程，exit 的 C/C++ 终止器会和它们竞争已销毁的 pthread mutex：真机
   * （SM-F711U1 / Android 14）实测打出 FORTIFY abort 并把隧道一起带走。
   *
   * 连接状态下先同步停隧道（关闭 libbox 与 TUN、删掉明文配置快照），再在 Activity
   * 正常销毁后直接结束进程，跳过 native 终止器。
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
    super.onDestroy()
    if (stopping) {
      Log.i(TAG, "task removed with tunnel stopped; halting process")
      Runtime.getRuntime().halt(0)
    }
  }

  private companion object {
    private const val TAG = "VeylMainActivity"
    private const val EXIT_STOP_TIMEOUT_MS = 3_000L
  }
}
