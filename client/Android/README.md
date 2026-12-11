# veyl Android

Tauri 2 + React 的 Android 客户端。隧道层是 Kotlin 插件 `veyl-tunnel` + libbox（sing-box），
业务界面在 `src/`。隧道/状态机/测速/热切换均已接入；兼容性只做过 Android 15 真机验收
（见文末「兼容与已知限制」）。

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

## 开发命令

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

### 调试日志

```bash
adb logcat -s VeylVpnService VeylTunnel VeylPlatform VeylTunnelPlugin \
  VeylCommandBridge VeylStatusChannel
```

## Release 构建与签名

### 一次性准备

生成 keystore（**务必离线备份**；丢失后已安装的包无法再升级）：

```bash
keytool -genkeypair -v \
  -keystore ~/veyl-release.jks -alias veyl \
  -keyalg RSA -keysize 4096 -validity 10000
```

凭据存放二选一（**绝不提交到仓库**；`*.jks` / `*.key` 已在根 `.gitignore`）：

```bash
# A. 环境变量
export VEYL_ANDROID_KEYSTORE=~/veyl-release.jks
export VEYL_ANDROID_KEYSTORE_PASSWORD=...
export VEYL_ANDROID_KEY_ALIAS=veyl
export VEYL_ANDROID_KEY_PASSWORD=...

# B. macOS keychain（推荐；密码字段是一段 JSON）
security add-generic-password -s veyl-android-keystore -a "$USER" -w \
  '{"keystore":"/Users/you/veyl-release.jks","storePassword":"...","keyAlias":"veyl","keyPassword":"..."}'
```

### 打包

```bash
cd client/Android
bash scripts/release-android.sh
```

脚本按「环境变量 → keychain」读取凭据，缺任意一项直接失败并打印上面的生成命令，**不会
产出 unsigned 包**。脚本内部执行的实际命令（不带 `--debug` 即 release；`-t` 接受多值）：

```bash
npx tauri android build --apk --split-per-abi -t aarch64 armv7
```

构建前脚本会清空 `app/build/outputs/apk/<flavor>/release/`（arm64 / arm / 等 flavor 全清），
避免历次残留的 APK 混进 `dist`；拷贝后逐个用 `apksigner verify --print-certs` 验签（找不到
`apksigner` 时退化为检查 APK 内的 v1 签名文件或 APK Signing Block），任何未签名或签名损坏
的包都会让脚本直接失败。

产物（文件名由 Gradle flavor 决定，脚本最后会用 `ls -lh` 列一遍实际文件）：

```
client/Android/dist/android-release/
  app-arm64-release.apk      # 绝大多数手机
  app-arm-release.apk        # 老 32 位设备（libbox 只覆盖这两个 ABI）
  SHA256SUMS
```

`dist/` 已被 `.gitignore` 覆盖（与前端产物同目录），不会入库。

Gradle 侧（`gen/android/app/build.gradle.kts`）在缺凭据时会让任何 `*Release` 任务在配置期
失败；只跑 debug 与 IDE 同步不受影响。

### minify 与 ABI split 的取舍

- **R8 开启**：release 沿用 Tauri 生成模板的 `optimization { enable = true }`。插件通过
  `consumerProguardFiles("proguard-rules.pro")` 保留 `io.nekohasekai.libbox.**`、`go.**`
  与插件类（gomobile JNI 按名调用）；Tauri 自带的 consumer rules 已覆盖 `@TauriPlugin` /
  `@InvokeArg` / Jackson。规则在首次 release 构建时若报缺失，优先补规则，不关 minify。
- **ABI split**：libbox AAR 约 55 MB，universal 包会把 arm64 与 armeabi-v7a 都塞进去。
  内测分发按 ABI 给单个 APK，体积减半；Play 上架时改出 AAB 即可，不需要 split。

## 内测分发

- 直接把 `dist/android-release/` 里对应 ABI 的 APK 发给测试者（微信/网盘/`adb install -r`）。
- 覆盖安装必须使用同一签名（同一个 keystore）；签名变了只能卸载重装。
- 升级版本号：改 `src-tauri/tauri.conf.json` 的 `version`，`tauri.android.versionCode`
  随构建生成；`0.1.2` 为当前内测版本。
- 测试者遇到问题时请附 `adb logcat -s VeylVpnService VeylTunnel` 日志。

## 许可证与源码

- 隧道内核是 [sing-box](https://github.com/SagerNet/sing-box)（GPL-3.0），本仓库锁定
  `v1.14.4`，用 `scripts/build-libbox-android.sh` 本地构建 libbox AAR（AAR 不入库）。
- 本应用与 SagerNet 无关联；上游源码与许可证随 AAR 一起分发说明。App 内
  「关于」页只标注归属「sing-box · GPL-3.0」，源码获取方式以本仓库、Release
  说明与上游官网为准。
- 对外分发二进制时需同时提供对应源码获取方式（上述 GitHub 仓库 + 锁定的 commit）。

## 兼容与已知限制

- 真机只验过 **Android 15（SM-F711U1）**；Android 13/14 与 minSdk 24–32 均为「未测 /
  依据 API 文档判断」，见 `client/docs/android-technical.md` §12.4。
- 只支持 arm64-v8a 与 armeabi-v7a；x86 模拟器可以开发调试，但不打 release。
- 常驻 VPN 已支持（A2-4）：系统在开机 / 重启后以空 Intent 拉起服务，从 Keystore
  密文恢复上次手动连接的配置，不经 Activity 重新授权；恢复失败保留服务与错误通知
  （lockdown 下按系统策略断网），无配置时 `stopSelf`，不做假连接。
- 从最近任务划掉 App 会结束整个进程：连接中划掉时先停隧道（关 libbox / TUN、删明文
  配置快照）并显式 stopService（避免 AMS 按 crashed service 再拉起一次），退出在
  `super.onDestroy()` 这一步完成：Tauri 的 `_exit` 可能在该调用返回前就结束进程，
  未结束时由末尾 `halt(0)` 兜底；两者都跳过 native 终止器；重开 App 需重新连接；
  若系统设置了 always-on VPN，划掉后系统可能重新拉起服务并从暂存配置恢复连接；
  按 Home 切后台不影响隧道。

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
  scripts/release-android.sh          release 打包（签名 + ABI split + sha256）
  src/                                React
  dist/android-release/               release 产物（不入库）
  src-tauri/
    Cargo.toml / src/                 Tauri 壳
    plugins/veyl-tunnel/              Rust 插件 + android/（Kotlin + Gradle 模块 + ProGuard）
    gen/android/                      tauri android init 生成（已入库）
```

`gen/android` 入库策略：生成物提交；插件源码在 `plugins/veyl-tunnel/android/`，service /
权限由插件 `build.rs` 用 `tauri_plugin::mobile::update_android_manifest` 注入。

`gen/android` 里有六处手工改动，重新 `tauri android init` 前必须备份重放：

1. 根 `build.gradle.kts` 的 `allprojects { repositories { flatDir { dirs(...plugins/veyl-tunnel/android/libs) } } }`
   ——插件模块声明了 `flatDir`，但 libbox AAR 的解析发生在 app 上下文；
2. `gradle.properties` 的 `systemProp.http(s).nonProxyHosts` 公共仓库直连白名单；
3. `app/build.gradle.kts` 的 `signingConfigs` / release `signingConfig` 与缺凭据守卫（见
   「Release 构建与签名」）；
4. `app/src/main/java/.../MainActivity.kt` 的 `onConfigurationChanged` 里重新
   `enableEdgeToEdge()`——模板 manifest 的 `configChanges` 含 `uiMode`，Activity 不重建，
   不重算就会在暗色下保留浅色导航栏（见 A2-4 修复）；
5. `app/src/main/AndroidManifest.xml` 的 `<application android:allowBackup="false">`——libbox
   运行期会把含节点凭据的配置明文快照写到 `filesDir/configuration.json`，关掉 Auto Backup
   防止它被系统备份带走（Kotlin 在终止路径上也会删除该文件）。只挡云备份：Android 12+ 的
   D2D 迁移在部分 OEM 机型上无法从 manifest 关闭（官方文档明确）。
6. `app/src/main/AndroidManifest.xml` 的活动 `android:screenOrientation="portrait"` 与
   `<application>` 下的 `android.window.PROPERTY_COMPAT_ALLOW_RESTRICTED_RESIZABILITY`——
   App 只做竖屏；后者保留 targetSdk 36+ 在大屏（≥600dp）上的竖屏限制。

与上面六处相反的一处删除：`app/src/main/res/drawable/ic_launcher_background.xml`（#3DDC84 绿底 +
白色网格线）与 `drawable-v24/ic_launcher_foreground.xml`（白色安卓机器人）是模板自带的自适应图标
素材，全工程没有任何引用——生效的是 `mipmap-anydpi-v26/ic_launcher.xml` 引用的 mipmap PNG，加上
`values/ic_launcher_background.xml` 的 `#FFFFFF`。两份已删；重跑 `tauri android init` 会再带回来，
删掉即可（图标 PNG 由 `client/scripts/generate-mobile-icons.py` 重出，不碰 `res/drawable`）。

A0 遗留问题与去向见 `client/docs/android-technical.md` §14.2。
