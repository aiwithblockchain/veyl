package xyz.dessage.veyl.android

import android.content.res.Configuration
import android.os.Bundle
import androidx.activity.enableEdgeToEdge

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

  override fun onDestroy() {
    // 隧道与通知归独立进程服务所有；UI 退出不停止隧道，Tauri 的 _exit 仍由 Rust 侧收尾。
    super.onDestroy()
  }
}
