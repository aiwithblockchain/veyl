# Android 客户端开发计划（veyl-android）

- 日期：2026-12-03，2026-12-04 回写 A0 实际交付
- 状态：执行中（A0 已完成；A1 起按批次推进）
- 设计依据：[`android-technical.md`](android-technical.md)、[`android-ui.md`](android-ui.md)
- 适用范围：`client/Android`、`crates/veyl-client-core`、`client/iOS`（仅共享核心抽取阶段）

---

## 0. 结论摘要

- 先做 **P0 共享核心抽取**，再做 **A0 spike**；A0 可与 P0 并行，因为它用硬编码配置，不依赖共享核心。
- **A0 已于 2026-12-04 完成**（真机连上并上网；libbox Kotlin API、前台服务类型、minSdk/ABI、`protect` 与自身包名排除均确认，见 `android-technical.md` §14）；遗留问题分配到 A1/A2。
- A1 按「Rust 接线 → Kotlin 状态机 → 插件命令 → UI → 热切换/测速 → 刷新与错误」拆成 9 个批次，每批 2–4 个文件，独立评审。
- A2 做生命周期、撤销、Private DNS、IPv6、通知权限、打包与 GPL；A3 商店按需。
- **所有批次遵守仓库派活规矩**：一次一个批次；不 commit、不跑构建、不启动 App（由用户执行）；交付 → review → 按 review 改 → 下一批。

---

## 1. 前置条件

### 1.1 本机环境（A0 前必须就绪）

- JDK 17（`build_libbox` 强制检查）。
- Android Studio / SDK：`platforms;android-37.0` + `build-tools;37.0.0`（init 生成的 app 为 compileSdk/targetSdk 37）、`platform-tools`（`adb`）、NDK。
- 环境变量：`ANDROID_HOME` / `ANDROID_SDK_ROOT`。
- Rust targets：
  ```bash
  rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
  ```
- Go + gomobile（构建 libbox AAR 用；`build_libbox` 会自动安装 sagernet gomobile）。
- 一台 arm64 Android 真机（验收只认真机；模拟器仅开发）。

### 1.2 账号与产物

- Android 签名 keystore：从环境 / 密钥管理读取，**不入库**。
- libbox AAR：脚本构建，不入库；记录 `v1.14.4`、构建命令、sha256、Go/NDK/gomobile 版本。
- 商店资质（A3 才需要）：Google Play VPN 政策、国内商店资质。

---

## 2. 批次总览

| 阶段 | 批次 | 内容 | 预估 |
|---|---|---|---|
| P0 | P0-1 | 共享核心 crate 骨架 + `models` / `subscription_url` / `fetch` | 1 天 |
| P0 | P0-2 | `store` / `assemble` 搬入 | 1 天 |
| P0 | P0-3 | `secrets` / `tunnel` 搬入 | 1 天 |
| P0 | P0-4a | `service` / `bridge` 搬入；iOS 全量回归 | 1–2 天 |
| P0 | P0-4b | UA 参数化 + iOS 直接依赖清理 | 0.5 天 |
| P0 | P0-5 | 选择器 tag 参数化（iOS/Android 各自传入） | 0.5–1 天 |
| A0 | A0-1 | Android 工程骨架 + 工具链 | 1 天 |
| A0 | A0-2 | Kotlin 插件骨架 + ping | 1 天 |
| A0 | A0-3a | libbox AAR 构建脚本 + Gradle 依赖 | 1 天 |
| A0 | A0-3b | VpnService + PlatformInterface + 硬编码启动（含真机验证） | 2–3 天 |
| A0 | A0-3c | A0 结论回写文档 | 0.5 天 |
| A1 | A1-1 | Rust 接线：host / commands / lib | 1 天 |
| A1 | A1-2 | Kotlin 状态机 + Keystore | 2 天 |
| A1 | A1-3 | 插件命令与状态 Channel | 2 天 |
| A1 | A1-4 | UI 基础：token / App 外壳 / 导航 | 2 天 |
| A1 | A1-5 | 主页 hero + 连接状态 | 2 天 |
| A1 | A1-6 | 配置抽屉 + 导入 + 设置页 | 2–3 天 |
| A1 | A1-7 | 节点抽屉 + 测速 UI | 2 天 |
| A1 | A1-8 | 热切换 + 测速 Kotlin command client | 2–3 天 |
| A1 | A1-9 | 刷新 / 401 / 零节点 / 错误收敛 | 1–2 天 |
| A2 | A2-1 | 撤销 / 进程死亡 / 通知 / 飞行模式 | 2 天 |
| A2 | A2-2 | Private DNS / IPv6 / 兼容矩阵 | 1–2 天 |
| A2 | A2-3 | 打包、签名、GPL、内测分发 | 2 天 |
| A2 | A2-4 | 系统常驻 VPN（always-on） | 1 天 |
| A3 | A3-1 | 商店政策与材料（按需） | 待定 |

> 时间按「一个实现会话 + 一轮评审」估算；不含评审返工与真机等待。
>
> **批次规模**：业务批次按 2–4 个文件切；`Cargo.toml` / `lib.rs` / 一行转发层不计入业务文件。A0 的脚手架与 spike 允许略超 4 个文件，因为它们不进入产品主线、且必须作为一个整体在真机验证；A0-3 仍拆成 a/b/c，避免一次交付无法评审。

---

## 3. P0：共享核心抽取

### P0-1：crate 骨架 + 基础模块

**目标**：新建 `crates/veyl-client-core`，先搬不依赖其它模块的三件：`models`、`subscription_url`、`fetch`。

**文件**：

- 新增 `crates/veyl-client-core/Cargo.toml`
- 新增 `crates/veyl-client-core/src/lib.rs`
- 新增 `crates/veyl-client-core/src/models.rs`（从 iOS 平移）
- 新增 `crates/veyl-client-core/src/subscription_url.rs`
- 新增 `crates/veyl-client-core/src/fetch.rs`
- 修改 `client/iOS/src-tauri/Cargo.toml`（加 path 依赖）
- 修改 `client/iOS/src-tauri/src/lib.rs`（`pub mod models` 等改为转发）
- 修改 `client/iOS/src-tauri/src/{models,subscription_url,fetch}.rs`（`pub use veyl_client_core::…::*;`）

**验收**：

- 两条命令都全绿：
  ```bash
  cargo test --manifest-path crates/veyl-client-core/Cargo.toml
  cargo test --manifest-path client/iOS/src-tauri/Cargo.toml
  ```
  39 个单测（models 11 / subscription_url 15 / fetch 13）在 core 里执行；iOS 只编译转发层。
- 主客户端与 `client/pc` 不受影响（不依赖新 crate）。
- 不出现 `cfg(target_os)`。

**不要动**：`store` / `assemble` / `tunnel` / `service` / `mobile`；UI；`gen/apple`。

### P0-2：存储与装配

**文件**：

- 新增 `crates/veyl-client-core/src/store.rs`
- 新增 `crates/veyl-client-core/src/assemble.rs`
- 修改 `crates/veyl-client-core/src/lib.rs`
- 修改 `crates/veyl-client-core/Cargo.toml`
- 修改 `client/iOS/src-tauri/Cargo.lock`（core 依赖变化：`serde_json` / `uuid`）
- 修改 iOS 对应两个文件为转发

**验收**：

- core 与 iOS 两条 `cargo test` 全绿（存储原子写、B1/B2/B4、scope 注入、`runtime_config`、`main_selector_tag`）；store / assemble 的单测在 core 执行。
- **本批不参数化选择器 tag**：`assemble.rs` 原样搬入（仍是 `veyl-ios-local`），保证这一批单独可编译、iOS 测试全绿；参数化放到 P0-4，与 `service.rs` 调用点和测试一起改。
- 不改变 iOS 行为。

### P0-3：密钥与状态机

**文件**：

- 新增 `crates/veyl-client-core/src/secrets.rs`
- 新增 `crates/veyl-client-core/src/tunnel.rs`
- 修改 `crates/veyl-client-core/src/models.rs`（`TunnelSubstate` 加 `StartingService`）
- 修改 `crates/veyl-client-core/src/lib.rs`
- 修改 iOS 对应两个文件为转发

**验收**：

- core 与 iOS 两条 `cargo test` 全绿（状态机、超时、reconcile、迟到事件、切换回退）；tunnel / secrets 的单测在 core 执行。
- `StartingService` 的 serde 序列化为 `starting_service`，且只在 `connecting` 出现；补一条单测。
- `models.rs` 已由 P0-1 搬入，本批只做加法，不改已有字段。

### P0-4a：服务编排与移动桥搬入

**文件**：

- 新增 `crates/veyl-client-core/src/service.rs`
- 新增 `crates/veyl-client-core/src/bridge.rs`（`MobileBridge` trait + `MobileTunnelHost` + `MobileSecretStore` + 解析/错误映射）
- 修改 `crates/veyl-client-core/src/lib.rs`
- 修改 `crates/veyl-client-core/Cargo.toml`（`MobileTunnelHost` 用 `tauri::ipc::Channel`，加 `tauri = { version = "2", features = [] }`）
- 修改 `client/iOS/src-tauri/src/service.rs` 为转发
- 修改 `client/iOS/src-tauri/src/mobile.rs`：只保留 `TauriBridge`（实现 `MobileBridge`）
- 修改 `client/iOS/src-tauri/src/lib.rs`（从 core 的 `bridge` 构造 `MobileTunnelHost` / `MobileSecretStore`）

**验收**：

- core 与 iOS 两条 `cargo test` 全绿；service / mobile 的单测迁到 core。
- **本批不改 UA**：`fetch.rs` 仍用 `veyl-ios/<core 版本>`；UA 参数化放到 P0-4b。
- **本批不改选择器 tag**：`assemble.rs` 仍是 `veyl-ios-local`；参数化放到 P0-5。
- `crates/veyl-client-core` 不依赖任何 iOS / Android 插件 crate（只依赖 `tauri`）。

**不要动**：`commands.rs` 的 Tauri command 形状；UI；`gen/apple`。

### P0-4b：UA 参数化与 iOS 依赖清理

**文件**：

- 修改 `crates/veyl-client-core/src/fetch.rs`（UA 由调用方传入）
- 修改 `crates/veyl-client-core/src/service.rs`（`Service` 持有 UA，调用 fetch 时传入）
- 修改 `crates/veyl-client-core/src/lib.rs`（构造 API）
- 修改 `crates/veyl-client-core/Cargo.toml`（`tauri` 加 `default-features = false`；core 只用 `Channel` / `InvokeResponseBody`，不编译 wry）
- 修改 `client/iOS/src-tauri/src/lib.rs`（传 `concat!("veyl-ios/", env!("CARGO_PKG_VERSION"))`）
- 修改 `client/iOS/src-tauri/Cargo.toml`（删掉搬走后不再直接使用的 `reqwest` / `url` / `uuid` 与 dev `base64`）

**验收**：

- core 与 iOS 两条 `cargo test` 全绿。
- **UA 参数化完成**：iOS 恢复发送 `veyl-ios/1.0.2`；Android 在 A1-1 传自己的 UA。补一条单测钉住「传入的 UA 原样发送」。
- **iOS 直接依赖收敛**：`Cargo.toml` 只保留仍在使用的依赖，`Cargo.lock` 随之收敛。

### P0-5：选择器 tag 参数化

**文件**：

- 修改 `crates/veyl-client-core/src/assemble.rs`（`scope_support` / `inject_scope` / `runtime_config` 接收 tag）
- 修改 `crates/veyl-client-core/src/service.rs`（`Service` 持有 tag，调用点传入）
- 修改 `crates/veyl-client-core/src/lib.rs`
- 修改 `client/iOS/src-tauri/src/lib.rs`（构造 `Service` 时传 `veyl-ios-local`）
- 修改 `client/iOS/src-tauri/Cargo.toml`（清理剩余未直接使用的 `serde` / `thiserror` / dev `tempfile`，确认后）
- 修改 `assemble.rs` / `service.rs` 内测试（引用 `SCOPE_SELECTOR_TAG` 的断言改为传参）

**验收**：

- core 与 iOS 两条 `cargo test` 全绿；新增单测钉住「同名 tag 只加后缀、不覆盖」。
- iOS 与 Android 的 tag 分别由各自壳传入：`veyl-ios-local` / `veyl-android-local`；共享 crate 内无写死的 App tag。
- iOS 真机连接 / 节点热切回归（用户执行）。

**不要动**：`commands.rs` 的 Tauri command 形状；UI；`gen/apple`。

> P0 完成后，Android 的 `src-tauri/Cargo.toml` 直接依赖 `veyl-client-core`，不再复制 iOS 的 Rust 源码。

---

## 4. A0：spike（约 5–6 天）

### A0-1：Android 工程骨架

**目标**：空 Tauri Android 工程能在真机启动，显示一个占位页。

**文件**：

- 新增 `client/Android/package.json`
- 新增 `client/Android/vite.config.ts`、`index.html`、`tsconfig.json`
- 新增 `client/Android/src/main.tsx`、`src/App.tsx`（占位）
- 新增 `client/Android/src-tauri/Cargo.toml`、`src/lib.rs`、`src/main.rs`、`build.rs`
- 新增 `client/Android/src-tauri/tauri.conf.json`（identifier `xyz.dessage.veyl.android`）
- 新增 `client/Android/src-tauri/capabilities/default.json`
- `npx tauri android init` 生成 `client/Android/src-tauri/gen/android/`
- 生成各平台图标（`npx tauri icon`；母版用 `client/iOS/src-tauri/gen/apple/Assets.xcassets/AppIcon.appiconset/AppIcon-512@2x.png`，粉色 blob，与 iOS 一致）
- 记录 Gradle / AGP / Kotlin / JDK 版本；dev 本地 `localhost` cleartext 用 `networkSecurityConfig`（仅 debug）

**验收**：

- `npx tauri android dev` 在真机启动，显示占位页（用户执行）。
- `gen/android` 的提交策略已定：生成物入库；根 `build.gradle.kts` 的 `allprojects` flatDir 与 `gradle.properties` 直连白名单是手工改动，重跑 `tauri android init` 前备份重放（见 `README.md` / `android-technical.md` §11）。
- 构建工具链版本写入 `client/Android/README.md`。

**不要动**：iOS、主客户端、`crates/`。

### A0-2：Kotlin 插件骨架 + ping

**目标**：Rust ↔ Kotlin 移动插件通道打通。

**文件**：

- 新增 `client/Android/src-tauri/plugins/veyl-tunnel/Cargo.toml`（`links = "tauri-plugin-veyl-tunnel"`）
- 新增 `client/Android/src-tauri/plugins/veyl-tunnel/build.rs`（`android_path("android")`）
- 新增 `client/Android/src-tauri/plugins/veyl-tunnel/src/lib.rs`（`register_android_plugin` + `debug_call`）
- 新增 `client/Android/src-tauri/plugins/veyl-tunnel/android/build.gradle.kts`
- 新增 `.../android/src/main/kotlin/xyz/dessage/veyl/tunnel/VeylTunnelPlugin.kt`（`tunnelPing`）
- 修改 `client/Android/src-tauri/Cargo.toml`、`src/lib.rs`（注册插件）
- 新增 `client/Android/src-tauri/src/host.rs`（A0 只需空壳或 `TauriBridge` 雏形）

**验收**：

- 真机点一次「ping」，Rust 拿到 `"pong"`（用户执行）。
- 确认插件类名 / 包名、`Channel` 类型、命令线程模型（主线程 / IO）。

**不要动**：libbox、VpnService。

### A0-3a：libbox AAR 构建

**目标**：脚本能从锁定 tag 产出 `libbox.aar` 并放进插件目录，Gradle 能引用。

**文件**：

- 新增 `client/Android/scripts/build-libbox-android.sh`：锁 `v1.14.4`，浅克隆到 `~/.cache/veyl-android/libbox/v1.14.4/src`（`VEYL_LIBBOX_BUILD_DIR` 可覆盖），执行 `go run ./cmd/internal/build_libbox -target android -platform android/arm64,android/arm`（默认只出 arm64-v8a + armeabi-v7a，`VEYL_LIBBOX_PLATFORMS=android` 可改全 ABI），把 `libbox.aar` 拷到插件 `android/libs/` 并写 `libbox.aar.sha256`
- 修改 `.../android/build.gradle.kts`：`flatDir` + `implementation(mapOf("name" to "libbox", "ext" to "aar"))`，用 `exists()` 包住（AAR 未生成时工程仍能编译）
- 修改根 `gen/android/build.gradle.kts`：同样加 flatDir（AAR 解析发生在 app 上下文，只在插件模块声明不够）
- 修改 `.../android/.gitignore`：忽略 `/libs/`、`/build`、`/.tauri`

**前置（脚本报错但不会自动安装）**：Go ≥ 1.25.5、OpenJDK 17、Android SDK（`licenses/android-sdk-license`、`build-tools`、`platforms/android-24+` 的 `android.jar`）、NDK、`$(go env GOPATH)/bin` 下同时有 `gomobile` 与 `gobind`（`github.com/sagernet/gomobile` v0.1.12）。`-javapkg` / `-libname` 是 build_libbox 源码写死的参数，不是命令行 flag。

**验收**：脚本能从干净目录一次产出 AAR；重复执行幂等；AAR 缺失时 Android 工程仍能编译；记录 sha256 与工具链版本；AAR 生成后 `./gradlew :tauri-plugin-veyl-tunnel:assembleDebug` 通过（需先有一次 Android 构建生成 `tauri.settings.gradle`）。

**不要动**：VpnService、Rust 核心、UI。

### A0-3b：VpnService + PlatformInterface（硬编码配置）

**目标**：真机建立 TUN 并上网；确认 libbox Kotlin API 与平台接口。

**文件**（实际交付）：

- 新增 `.../android/src/main/kotlin/.../VeylVpnService.kt`（VpnService；前台服务；openTun；TUN fd 由运行时持有）
- 新增 `.../android/src/main/kotlin/.../PlatformInterface.kt`（`VeylPlatformInterface`：openTun 委托、`protect(fd)`、接口监测、26 个方法全实现）
- 新增 `.../android/src/main/kotlin/.../TunnelRuntime.kt`（单例状态、`Libbox.setup`、CommandServer、停止/竞态处理）
- 修改 `.../VeylTunnelPlugin.kt`（`devStart` / `devStop` / `devStatus`，`VpnService.prepare` + `@ActivityCallback`）
- 修改插件 `src/lib.rs`、`build.rs`、`permissions/default.toml`（dev_start / dev_stop / dev_status 与 ACL）
- 修改插件 `android/build.gradle.kts`（`androidx.activity`，ActivityResult 回调）
- 修改 `client/Android/src/App.tsx`（设置页 A0 连接/断开 + dev_status 轮询；临时入口，A1 删）

**结果（2026-12-04，真机 SM-F711U1 / Android 15）**：

- TUN 建立、出站走 shadowsocks、系统 VPN `CONNECTED` + `VALIDATED`，浏览器可上网；libbox 内部启动约 0.16 s，端到端（点按到首包，冷启动含 DNS/规则准备）约 10 s，后者作为 A1-9 规则集缓存的基线。
- `protect(fd)` 反复 `ok`；`addDisallowedApplication(自身包名)` `ok`；`specialUse` 前台服务被接受。
- 结论见 `android-technical.md` §8 / §14。

**不要动**：Rust 核心、A1 的界面组件。

### A0-3c：A0 结论回写

**文件**：

- 修改 `client/docs/android-technical.md` §14（待核实项逐条标结论，新增 §14.2 遗留问题与去向）
- 修改 `client/Android/README.md`（工具链版本、命令、真机步骤、gen/android 提交策略、Gradle 直连说明）
- 修改 `client/docs/android-plan.md`（A0 实际交付与本节的遗留分配）

**验收**：A0 的待核实项有明确结论；未解决项写清风险与去向。**2026-12-04 已完成。**

### A0 遗留问题分配

| 问题 | 去向 |
|---|---|
| 状态机窄竞态：`stop` 落在 `STARTING` 且 start 线程未返回时再 `connect` 会短暂报「隧道已在运行」 | A1-2（启动超时 + 状态机） |
| `CommandServerHandler.serviceStop()` 在 libbox 线程直接回调停服务，线程模型未定义 | A1-3（统一切主线程/串行队列） |
| VPN 启动后接口监测可能失聪（默认回调返回 tun 或收不到底层变化） | A2-2 |
| Private DNS / IPv6 / 真机版本矩阵 | A2-2 |
| 通知权限请求、通知小图标 | A1-2 / A1-3 |
| `SetupOptions.fixAndroidStack` 评估 | A1-2 |
| `exported` 与 `build.rs` 注入失败只打 warning | A1-2（构建期显式失败） |
| reload 路径可能二次 `establish()` | A1-8 |

---

## 5. A1：产品闭环

> 依赖 P0 完成。每批 2–4 个文件；先交付、评审，再开下一批。

### A1-1：Rust 接线

**文件**：

- 修改 `client/Android/src-tauri/Cargo.toml`（依赖 `veyl-client-core`）
- 修改 `client/Android/src-tauri/src/lib.rs`（data_dir、AppState、状态/测速 channel worker、启动 reconcile）
- 新增/修改 `client/Android/src-tauri/src/host.rs`（`TauriBridge` 实现 `MobileBridge`）
- 新增 `client/Android/src-tauri/src/commands.rs`（与 iOS 同名同形的 command）

**验收**：`profiles_list` / `profile_import_url` / `connect` / `disconnect` / `connection_status` 形状与 iOS 一致；Rust 单测通过（不依赖真机）。

### A1-2：Kotlin 状态机 + Keystore

**文件**：

- 修改 `.../VeylVpnService.kt`（五态、授权、前台服务、通知、onRevoke、onDestroy、超时）
- 新增 `.../TunnelState.kt`（状态机 / 通知构建）
- 新增 `.../KeystoreSecrets.kt`（AES-GCM、别名、损坏覆盖）
- 修改 `.../TunnelRuntime.kt`

**验收**：Kotlin 单测（Robolectric / instrumented）覆盖状态映射、Keystore 往返与损坏恢复；真机授权允许/拒绝/撤销三条路径（用户执行）。

### A1-3：插件命令与状态 Channel

**文件**：

- 修改 `.../VeylTunnelPlugin.kt`（`tunnelStart` / `tunnelStop` / `tunnelStatus` / `secrets*`）
- 新增 `.../TunnelNotifications.kt`
- 修改插件 `build.rs`（通知权限）

**验收**：Rust `MobileTunnelHost` 能拿到状态事件；`tunnelStart` 只在 ready 后返回；真机连接/断开（用户执行）。**本批不暴露 `selectOutbound` / `speedTest` / `speedSnapshot`**，它们与 command client 一起放在 A1-8，避免依赖倒置。

### A1-4：UI 基础

**文件**：

- 新增 `client/Android/src/styles/tokens.css`
- 新增 `client/Android/src/styles/app.css`
- 修改 `client/Android/src/App.tsx`（单主页 + 设置 push + 返回键）
- 修改 `client/Android/src/main.tsx`
- 修改 `client/Android/package.json`（加 `@tauri-apps/plugin-clipboard-manager`）
- 修改 `client/Android/src-tauri/Cargo.toml`、`src/lib.rs`（加 `tauri-plugin-clipboard-manager` 依赖与 `init()`）
- 修改 `client/Android/src-tauri/capabilities/default.json`（剪贴板权限）
- 复制 `client/Android/src/types.ts`、`src/api/*`、`src/i18n/zh.ts`、`src/utils/*`（从 iOS）；复制时给 `ConnectionSubstate` 补 `starting_service`（iOS 侧本次不动，避免碰并行 UI 文件）

**验收**：静态预览（`npm run dev`）在 Android 尺寸下不破版；tokens 与 `android-ui.md` §4 一致；返回键在浏览器中模拟（真机 A1-5 再验）。

### A1-5：主页 hero + 连接状态

**文件**：

- 新增 `src/components/TopBar.tsx`
- 新增 `src/components/HeroCard.tsx`
- 新增 `src/components/NodeCard.tsx`
- 修改 `src/components/HomePage.tsx`（或新增）

**验收**：五态渲染、计时器、主按钮、错误三段式、空态；与 `android-ui.md` §5.1 / §6 一致；真机连接/断开（用户执行）。

### A1-6：配置抽屉 + 导入 + 设置

**文件**：

- 新增 `src/components/ConfigSheet.tsx`
- 新增 `src/components/ImportDialog.tsx`
- 新增 `src/components/SettingsPage.tsx`
- 新增 `src/components/Snackbar.tsx`（或复用）

**验收**：导入成功/失败、重名提示、删除确认、401 标记、设置页通知权限状态；真机走查（用户执行）。

### A1-7：节点抽屉 + 测速 UI

**文件**：

- 新增 `src/components/NodeSheet.tsx`
- 修改 `src/api/useSpeedTest.ts`（如需要 Android 适配）
- 新增 `src/components/SpeedBadge.tsx`

**验收**：节点列表、选中、测速进度/三态、未连接禁用；真机测速（用户执行）。

### A1-8：热切换 + 测速 Kotlin command client

**文件**：

- 新增 `.../command/CommandBridge.kt`（`CommandOutbounds`、`urlTest`、`selectOutbound`）
- 修改 `.../VeylVpnService.kt` / `TunnelRuntime.kt`（持有 command client、结果回调）
- 修改 `.../VeylTunnelPlugin.kt`（补 `selectOutbound` / `speedTest` / `speedSnapshot`）
- 修改 `client/Android/src-tauri/src/host.rs`（错误码映射）

**验收**（真机，用户执行）：热切换不断流、出口 IP 变化；热切失败回退重启；测速三态；冷启动读 `speeds.json`；多节点配置下重复三次。

### A1-9：刷新 / 401 / 零节点 / 错误收敛

**文件**：

- 修改 `client/Android/src/api/useProfiles.ts`
- 修改 `client/Android/src/api/useConnection.ts`
- 修改 `client/Android/src/components/HomePage.tsx`（错误条与失败动作）
- 修改 `client/Android/src/components/SettingsPage.tsx`（配置同步状态）

**验收**：手动刷新、前台 60 分钟刷新、401 保留旧配置与隧道、零节点 `NO_NODES`、429/网络失败保留旧配置；真机走查（用户执行）。

**A1-5 顺延的跟进项**（2026-12-04 评审记录；以下各项已由 `ed405642` 处理，保留背景供追溯）：

- ✅ **core 持锁丢子状态**：已改为 `apply_external_status` 不取 op 锁、按 `updatedAt` 排序应用；`requesting_permission → starting_service` 现在能到 UI，Kotlin 授权后不再回 IDLE（`startApproved` 一次性放行服务守卫）。
- ✅ **拒绝原因被压成通用启动失败**：新增 `TunnelError::PermissionDenied`（`VPN_PERMISSION_DENIED`），bridge 与 `start_host` 保留该码。
- ✅ **consent 计入启动看门狗**：consent 用独立的 55 s 兜底（比命令/await 的 60 s 早 5 s 收敛），启动阶段的 55 s 仍由 `prepareStart` 重置。
- ✅ **配置列表逻辑重复**：抽成 `ConfigList` 组件，`ConfigSheet` 与 `SettingsPage` 共用，403/401 原因统一展示。
- ✅ **CommandClient 断流不重建**：按 client 实例令牌过滤迟到回调，下一次调用懒重建。

---

## 6. A2：加固

### A2-1：生命周期与系统事件

**文件**：

- 修改 `.../VeylVpnService.kt`（`onRevoke` / `onDestroy` / 空 Intent / `startForeground` 清理）
- 修改 `.../TunnelRuntime.kt`（进程重启后的状态对账）
- 修改 `.../VeylTunnelPlugin.kt`（启动时 `tunnelStatus`）
- 修改 `client/Android/src/App.tsx`（回前台对账、通知权限提示）

**内容**：

- 划掉任务 / 主进程被回收 / 服务被杀后重启 App 的状态恢复。
- `onRevoke`、`onDestroy`、空 Intent `stopSelf`、always-on 启动的检测；`<service>` 显式声明 `SUPPORTS_ALWAYS_ON=false` 退出系统常驻候选（`ed405642`）。
- 飞行模式、断网恢复后的一键重连。
- 通知权限被拒的提示。
- 键盘抬升判定补高度变化源：改名/导入对话框在错误条、粘贴提示出现后可能从「放得下」变成被盖住而不再抬；用 ResizeObserver 观察面板高度，或把高度变化加进 effect 依赖。

**验收**：真机清单（用户执行）；决定是否升级为 `:tunnel` 进程（依据实测断开频率）。

### A2-2：Private DNS / IPv6 / 兼容矩阵

**文件**：

- 修改 `.../PlatformInterface.kt`（按底层网络裁剪 v6 路由 / 接口监测）
- 修改 `.../TunnelRuntime.kt`（启动前判断底层 IPv6）
- 修改 `client/docs/android-technical.md` §8 / §12（记录结论）

**内容**：

- Private DNS 开启 / 关闭各一次。
- 底层 IPv6 可用 / 不可用时，profile 带 `::/0` 的行为；必要时按底层网络裁剪 v6 路由。
- Android 13/14/15 + minSdk 24 设备矩阵。

**验收**：真机矩阵全绿；把结论写回 `android-technical.md` §8 / §12。

### A2-3：打包、签名、GPL、内测分发

**文件**：

- 新增 `client/Android/scripts/release-android.sh`（构建、ABI split、签名、sha256）
- 修改 `client/Android/src-tauri/tauri.conf.json`（Android bundle / signing 配置）
- 修改 `.../android/build.gradle.kts`（`consumerProguardFiles("proguard-rules.pro")`，让插件规则进入 App 的 R8）
- 新增 `.../android/proguard-rules.pro`（libbox JNI 与 `io.nekohasekai.libbox` 的 keep 规则）
- 修改 `client/Android/src/components/SettingsPage.tsx`（关于页：版本、GPL、源码获取）
- 新增 `client/Android/README.md`（发布与内测说明）

**内容**：

- release 构建、ABI split、体积实测。
- keystore 从环境读取；签名校验。
- GPL-3.0 材料（LICENSE、源码获取说明、关于页声明）。
- 内测 APK 分发说明。

**验收**：可分发的 APK；安装后连接/断开/热切/测速通过。

### A2-4：系统常驻 VPN（always-on）

**文件**：

- 新增 `.../TunnelConfigStore.kt`（Keystore AES-GCM 保存装配配置与 profileId）
- 修改 `.../VeylVpnService.kt`（空 Intent / `VpnService` action 恢复、失败保留服务）
- 修改 `.../VeylTunnelPlugin.kt`（连接时保存、删除配置时清理密文）
- 修改 `.../build.rs`（`SUPPORTS_ALWAYS_ON=true`）
- 修改 `client/Android/src-tauri/gen/android/.../MainActivity.kt`（uiMode 变化后重算 edge-to-edge）
- 修改 `SettingsPage.tsx` / `zh.ts` / `android-ui.md` / `android-technical.md`（支持说明与已知行为）

**机制**：手动连接后把装配 JSON 与 profileId 加密落盘；系统拉起时 Kotlin 后台解密并复用同一启动流程，不依赖 Activity 与 Rust core；恢复失败保留服务与错误通知（lockdown 可见）；删除配置时按 profileId 清理密文。

**已知行为**：恢复线程已进入启动流程后手动连接会被忽略（窄窗口，非 bug）；热切换不回写密文，重启后恢复的是上次连接时的节点；配置过期需打开 App 刷新。

**验收（2026-12-04 真机，SM-F711U1 / Android 15）**：系统设置开启「始终开启 VPN」→ `adb reboot` → 开机后自动恢复（日志 `always-on restore starting with persisted config` → `connected`，`ip rule` 存在 tun0 规则）；未连接时选择节点提示「已选择 X，下次连接生效」；明暗切换导航栏跟随。真机：用户执行。

---

## 7. A3：商店（按需）

- Google Play VPN 政策、数据安全表单、前台服务类型声明。
- 国内商店资质（如需要）。
- AAB 构建与提交材料。
- **不在 A2 前启动**；政策核实不过就不提交。

---

## 8. 评审与交付规则

每个批次必须满足：

1. **一次一个批次**：不把多个批次塞给同一个会话；一批 2–4 个文件（P0 的 crate 搬运按模块分批）。
2. **文件边界**：两个会话不碰同一批文件；UI 与 Kotlin 与 Rust 分开。
3. **交付内容**：改动文件清单、验收怎么判定、明确「不要动」的范围。
4. **不 commit、不跑构建、不启动 App**：由用户执行编译与真机；实现会话只做代码与单测。
5. **交叉 review**：每批由另一位工程师 review；review 结论写明所审 sha（这版已审 / 未审）。
6. **文档同步**：A0 结论回写 `android-technical.md` §14；每批完成后更新 `client/Android/README.md` 的必要段落。
7. **测试**：Rust 共享核心与 iOS 各跑一条：
   ```bash
   cargo test --manifest-path crates/veyl-client-core/Cargo.toml
   cargo test --manifest-path client/iOS/src-tauri/Cargo.toml
   ```
   Kotlin 跑对应单测；真机项由用户在验收清单上勾。

---

## 9. 风险与应对

| 风险 | 影响 | 应对 |
|---|---|---|
| libbox `PlatformInterface` 方法多、签名不确定 | A0 卡住 | 以 AAR 生成的 Java 接口为准；对照 openmesh 的 `OpenMeshVpnService.kt` 与 SFA；空实现先跑通，再补 |
| `addDisallowedApplication(自己的包名)` 不生效 | 控制面走隧道 | 退回 iOS 口径（控制面走隧道），只保证 `protect`；不阻塞 A0 |
| Tauri Android 插件 `Channel` / 线程模型不符 | 状态回传失败 | A0-2 先验 ping + Channel；必要时改用 Tauri 事件 + 轮询 |
| OEM 激进清理导致隧道断开 | 体验下降 | 同进程前台服务先上线；A2 依据实测决定是否拆 `:tunnel` |
| libbox AAR 体积 / ABI | 安装包过大 | 只打 arm64 + armv7；x86_64 仅 debug；必要时 ABI split |
| `gen/android` 被重新生成覆盖 | 构建不可重复 | 插件源码放 `android_path`；manifest 用 build.rs 注入；A0 定提交策略 |
| GPL / Play VPN 政策 | 无法分发 | A3 前核实；第一版内测 APK；关于页与 LICENSE 先行 |
| UI 在 WebView 中不够「Android」 | 体验割裂 | 按 `android-ui.md` 的 Material 3 结构重做；A1-4/A1-5 先做静态走查 |

---

## 10. 验收清单（汇总）

> 详细口径见 `android-technical.md` §12。以下为真机执行的最小集。
>
> A1-9a 记录已覆盖其中「连接 / 断开 / 热切换 / 测速 / 零节点 / 同步失效」的主路径；因这几条中的部分子项（通知常驻可见性、出口 IP 变化）尚未单独验证，清单暂不勾选，待完整走查后统一打勾。

- [ ] 导入链接成功；节点数与桌面一致；免费/试用节点不出现。
- [ ] 连接：系统 VPN 标志出现，浏览器能上网，通知常驻。
- [ ] 断开：通知消失，状态回未连接。
- [ ] 授权拒绝：提示权限问题；重试仍能弹。
- [ ] 撤销：系统设置里断开 VPN，App 显示已断开。
- [ ] 热切换：出口 IP 变化，隧道不断；失败回退重启。
- [ ] Smart/Global：切换后重启生效；能恢复。
- [ ] 测速：三态正确；冷启动读上次快照；未连接禁用。
- [ ] 手动刷新：节点数更新；401 保留旧配置与隧道。
- [ ] 零节点：导入成功，连接报 `NO_NODES`，不建假 VPN。
- [ ] 划掉任务：以 `tunnelStatus()` 为准；重启 App 状态正确。
- [ ] 飞行模式 / 断网恢复：可一键重连。
- [ ] Private DNS 开/关各一次；IPv6 可用/不可用各一次。
- [ ] 日志中搜不到完整 URL、令牌、节点密码。
- [ ] 深色模式、字体放大、TalkBack 基本可用。

### A1-9a 真机验收记录（2026-12-04，SM-F711U1 / Android 15）

A1 主要路径已实测：

- 首次授权连接：卸载撤销授权 → 连接弹 VPN 授权 → 确定后 0.3 s 内 `connected`（当时日志顺序 `requesting_permission → idle → starting_service → connected`；`ed405642` 后已改为不回 idle，顺序为 `requesting_permission → starting_service → connected`）。
- 通知权限：撤销 `POST_NOTIFICATIONS` → 连接时弹请求 → 允许后设置页显示「已允许」，连接正常。
- 配置抽屉、导入框（聚焦与键盘抬升）、设置页四组内容；A0 调试卡已移除。
- 节点与测速：连接后自动测速、全部测速进度、单节点重测、冷启动读 `speeds.json`（「上次测得 · N 分钟前」）、抽屉底部安全区。
- 热切换：切到另一节点不断流，Snackbar 提示正确。
- 同步失效：注入 `sync_error`「账户已停用」显示停用提示且无导入入口；「订阅令牌已失效…」显示令牌提示并给「导入新链接」。
- 零节点：注入 `node_count=0` 后连接禁用并显示说明卡（刷新 / 导入）；刷新失败就地报错。
- `visibilitychange`：切后台再回前台会重拉状态。

未验收（留给 A2 / 发布前）：授权拒绝、系统撤销、飞行模式与断网恢复、Private DNS / IPv6、通知常驻可见性、热切换出口 IP 变化。

---

## 11. 待确认

| # | 事项 | 建议 |
|---|---|---|
| 1 | P0 是否在 A0 前完成 | P0 与 A0 可并行；A1 前必须完成 |
| 2 | 共享 crate 命名 | `crates/veyl-client-core` |
| 3 | Android 插件 crate 命名 | `tauri-plugin-veyl-tunnel`（与 iOS 同名，各自独立工程） |
| 4 | 是否在 A0 就接 `addDisallowedApplication` | 是，A0 一次验证，失败则记录并退回 |
| 5 | A1 的 UI 批次是否再拆 | 先按 4 批；如果单批超过 4 个文件再拆 |
| 6 | 真机型号 / Android 版本 | 由用户指定；至少 arm64 + Android 13/14/15 |
| 7 | 是否需要 x86_64 模拟器包 | 仅开发用；不作为验收 |
