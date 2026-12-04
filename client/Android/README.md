# veyl Android

Tauri 2 + React 的 Android 客户端。A0 spike 已完成：Kotlin 插件、libbox、VpnService
在真机上跑通（TUN 建立、出站走节点、系统标记 VPN VALIDATED）；业务界面在 A1 接入。

## 环境

- Temurin JDK 17
- Android SDK：`platforms;android-36`、`platforms;android-37.0`、`build-tools;36.0.0` /
  `37.0.0`、`platform-tools`（`adb`），`ANDROID_HOME` 指向 SDK
- Android NDK：`28.0.13004108`（可复现版本；27 也能构建但脚本会警告）
- Go ≥ 1.25.5，`$(go env GOPATH)/bin` 下同时有 `gomobile` 与 `gobind`
  （`github.com/sagernet/gomobile` v0.1.12）
- Rust Android targets：

```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
```

## 命令

```bash
cd client/Android
npm install

# 1. 构建 libbox AAR（首次需要网络；产物在 plugins/veyl-tunnel/android/libs/）
bash scripts/build-libbox-android.sh

# 2. 生成/更新 Android 工程（gen/android 已入库，通常不需要重跑）
npx tauri android init

# 3a. 日常开发：需要开发服务器可达（见下方「开发服务器」）
npx tauri android dev

# 3b. 无开发服务器时：打 debug APK 再安装
npx tauri android build --debug --apk
adb install -r src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
```

`npm run build` 只构建前端（`tsc && vite build`），不涉及 Android。

### 开发服务器

本机 Wi-Fi 有客户端隔离，手机连不到电脑上的 Vite。二选一：

```bash
# USB + adb reverse（1421 是 HMR 端口，缺了它页面能开但热更新静默失效）
adb reverse tcp:1420 tcp:1420
adb reverse tcp:1421 tcp:1421
TAURI_DEV_HOST=127.0.0.1 npx tauri android dev
```

或让手机与电脑走同一有线网络。

## A0 调试隧道（临时入口，A1 删除）

配置不放仓库，从应用私有目录读 `files/veyl-dev-profile.json`（必须是控制面「移动端
导出」的原样 sing-box 配置，`route.rules` 里的 `sniff` / `hijack-dns` 不能删）：

```bash
adb push profile.json /data/local/tmp/veyl-dev-profile.json
adb shell run-as xyz.dessage.veyl.android cp /data/local/tmp/veyl-dev-profile.json files/veyl-dev-profile.json
```

App 设置页 →「A0 连接测试 / 断开」；日志：

```bash
adb logcat -s VeylVpnService VeylTunnel VeylPlatform VeylTunnelPlugin
```

预期日志：`TUN established: fd=…`、反复 `protect(fd=…) ok`、
`addDisallowedApplication(… ) ok`、`default interface: …`。

## 工具链记录（2026-12-04 实测）

| 项 | 版本 |
|---|---|
| JDK | Temurin 17.0.21.1 |
| Gradle / AGP | AGP 9.5.2（Gradle wrapper 随 `gen/android`） |
| Kotlin | 2.2.10（jvmTarget 1.8） |
| compileSdk / targetSdk | 37 |
| minSdk | 24 |
| NDK | 28.0.13004108（可复现）；27.0.12077973 可构建但警告 |
| Go | 1.27.3 |
| gomobile | `github.com/sagernet/gomobile` v0.1.12 |
| libbox | v1.14.4（AAR sha256 `6c7ad926aef72571821cb4fed73e9e38adecc7281a9b49d597e117f404b7b21b`，arm64-v8a + armeabi-v7a，约 55 MB） |
| Rust targets | `aarch64-linux-android` / `armv7-linux-androideabi` / `x86_64-linux-android` |

## 工程与生成物

```
client/Android/
  package.json / vite.config.ts / index.html / tsconfig*.json
  scripts/build-libbox-android.sh     libbox AAR 构建（产物不入库）
  src/                                React（A0 占位 + 设置页调试卡）
  src-tauri/
    Cargo.toml / src/                 Tauri 壳
    plugins/veyl-tunnel/              Rust 插件 + android/（Kotlin + Gradle 模块）
    gen/android/                      tauri android init 生成（已入库）
```

`gen/android` 入库策略：生成物提交；**不要手改插件源码或 manifest**——插件源码在
`plugins/veyl-tunnel/android/`，service / 权限由插件 `build.rs` 用
`tauri_plugin::mobile::update_android_manifest` 注入。

`gen/android` 里有两处手工改动，重新 `tauri android init` 前必须备份重放：

1. 根 `build.gradle.kts` 的 `allprojects { repositories { flatDir { dirs(rootProject.file("../../plugins/veyl-tunnel/android/libs")) } } }`
   ——插件模块声明了 `flatDir`，但 libbox AAR 的解析发生在 app 上下文；
2. `gradle.properties` 的 `systemProp.http(s).nonProxyHosts` 公共仓库直连白名单。

## 已知遗留

A0 遗留问题与去向见 `client/docs/android-technical.md` §14.2（状态机窄竞态、接口监测
失聪、通知权限、exported/build.rs 失败处理等）。
