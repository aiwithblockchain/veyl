# libbox 由 gomobile 生成：Go 侧通过 JNI 按名调用，R8 不能混淆或删除。
-keep class io.nekohasekai.libbox.** { *; }
-keep class go.** { *; }
-dontwarn io.nekohasekai.libbox.**
-dontwarn go.**

# 插件与 VpnService 由 manifest / Tauri 反射入口引用；保留整体避免 R8 full mode 误删。
-keep class xyz.dessage.veyl.tunnel.** { *; }

# 注解在运行期被读取（@Command / @ActivityCallback 等）。
-keepattributes *Annotation*
