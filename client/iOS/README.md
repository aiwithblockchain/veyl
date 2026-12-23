# veyl iOS

Tauri 2 + React 客户端。iOS 版只做 TUN：主 App 是 Tauri 壳，网络能力由 `NEPacketTunnelProvider` 扩展提供。

## 工程结构

```
src/                    React UI
src-tauri/src/          Rust 客户端核心
scripts/
  build-libbox.sh       构建 sing-box libbox xcframework
  regen-ios-project.sh  重新生成 Xcode 工程（project.yml 是唯一源）
src-tauri/ios/          iOS 工程的可重复配置（手写、随仓库维护）
  project.yml           XcodeGen 模板（Tauri 通过 bundle.iOS.template 使用）
  veyl.entitlements     主 App：App Group
  build/                libbox 产物（gitignore，不检入）
  tunnel/
    PacketTunnelProvider.swift   NEPacketTunnelProvider（当前为占位实现）
    Info.plist                   扩展的 NSExtension 声明
    veylTunnel.entitlements      扩展：Network Extension + App Group
src-tauri/gen/apple/    Tauri 生成的 Xcode 工程（提交进仓库）
```

标识：主 App `org.dessage.veyl.ios`，扩展 `org.dessage.veyl.ios.tunnel`，App Group
`group.org.dessage.veyl.ios`，最低 iOS 16，Automatic signing。

**签名团队只有一个来源**：`tauri.conf.json` 的 `bundle.iOS.developmentTeam`
（环境变量 `APPLE_DEVELOPMENT_TEAM` 可临时覆盖）。`ios/project.yml` 用
`{{apple.development-team}}` 引用它；换团队只改 config 或 env。

## 重新生成 Xcode 工程（含扩展 target）

扩展 target 不手工改 `project.pbxproj`。它是 `src-tauri/ios/project.yml` 的一部分，
由 Tauri 渲染并交给 XcodeGen。**改完 `project.yml` / plist 必须重新生成**：

```bash
cd client/iOS
bash scripts/regen-ios-project.sh
```

提交前可做漂移检查（生成物应与仓库一致）：

```bash
git diff --exit-code src-tauri/gen/apple/project.pbxproj src-tauri/gen/apple/project.yml
```

要点：

- `tauri.conf.json` 的 `bundle.iOS.template` 指向 `src-tauri/ios/project.yml`。
  该路径相对**当前工作目录**，命令要在 `client/iOS` 下执行。
  Tauri 每次 init 都会用它重新生成 `gen/apple/project.yml` 与 `.xcodeproj`。
- 不要给 `project.yml` 里的 target 写 `entitlements:` / 扩展的 `info:`；
  Tauri 的 “Generating plists” 会把它们重写成空 plist。改用
  `CODE_SIGN_ENTITLEMENTS` / `INFOPLIST_FILE` 指向 `src-tauri/ios/` 下的文件。
- 扩展源文件、Info.plist、两个 entitlements 都在 `src-tauri/ios/` 下，
  `gen/` 删掉重建也不会丢。
- `gen/apple` 的 `.gitignore` 只排除 `Externals/`、`build/`、`xcuserdata/`，
  其余（project.yml、xcodeproj、Podfile、Sources、Info.plist）随仓库提交。

## libbox（sing-box 内核）

`veylTunnel` 链接 `Libbox.xcframework`，主 App 不链接。框架是构建产物，不入库。

```bash
cd client/iOS
bash scripts/build-libbox.sh
```

- 版本锁定 `v1.14.4`（与桌面一致），可用 `LIBBOX_VERSION` 覆盖。
- sing-box 源码缓存在 `~/Library/Caches/veyl/sing-box/v1.14.4`
  （`VEYL_LIBBOX_CACHE` 可改）；首次运行浅克隆，之后复用。
- 产物 `src-tauri/ios/build/Libbox.xcframework`（已 gitignore），
  同目录 `.sha256` 与 `.build-info` 记录指纹、Go / Xcode / gomobile 版本。
- 只构建 `ios,iossimulator`（`LIBBOX_PLATFORMS` 可改）；用的是 sing-box 官方
  `cmd/internal/build_libbox`，其默认 tags 已含 `with_gvisor`（profile 用 stack=gvisor）。
- 幂等：框架存在且指纹一致时直接退出。
- 网络受限时先给 git 与 Go modules 加代理：
  `HTTPS_PROXY=http://127.0.0.1:7890 bash scripts/build-libbox.sh`。
- 框架更新后重新生成工程，让 XcodeGen 重新解析依赖：
  `bash scripts/regen-ios-project.sh`。

## Rust ↔ Swift 插件桥（veyl-tunnel）

- Rust 插件 crate：`src-tauri/plugins/veyl-tunnel`
  - `Cargo.toml` 必须 `links = "tauri-plugin-veyl-tunnel"`
  - `build.rs`：`tauri_plugin::Builder::new(COMMANDS).ios_path("ios").build()`
  - `src/lib.rs`：`tauri::ios_plugin_binding!(init_plugin_veyl_tunnel)`，
    `Builder::new("veyl-tunnel").setup(|app, api| api.register_ios_plugin(...))`
- Swift：`plugins/veyl-tunnel/ios/Package.swift` + `Sources/VeylTunnelPlugin.swift`。
  插件 build.rs 会在 iOS 构建时用 SwiftPM 编译并静态链接，**不需要改 Xcode 工程**。
- 注册：主 App `Cargo.toml` 加
  `veyl-tunnel = { path = "plugins/veyl-tunnel", package = "tauri-plugin-veyl-tunnel" }`，
  `lib.rs` 的 builder 加 `.plugin(veyl_tunnel::init())`。
- Rust 调 Swift：`PluginHandle::run_mobile_plugin::<T>("命令名", payload)`。
- 事件：Swift `trigger("tunnel-status", data:)` 只到 JS；Rust 要在
  `tunnelStart` payload 里传一个 `tauri::ipc::Channel`（字段 `statusChannel`），
  Swift 会同时向 channel 发同样的状态对象。

命令（Swift 侧，native→native）：

| 命令 | 参数 | 返回 |
|---|---|---|
| `tunnelPing` | `{}` | `"pong"` |
| `tunnelStart` | `{config: String, profileId: String, statusChannel?: Channel}` | `()` 或 `start_failed` |
| `tunnelStop` | `{}` | `()` 或 `stop_failed` |
| `tunnelStatus` | `{}` | `{state, substate?, profileId?, node?, error?, updatedAt}` |
| `secretsSet` | `{account, value}` | `()` 或 `secret_failed` |
| `secretsGet` | `{account}` | `String | null` 或 `secret_failed` |
| `secretsDelete` | `{account}` | `()` 或 `secret_failed` |

`state`：`idle / connecting / connected / disconnecting / failed`；
`failed` 时读 App Group `veyl/tunnel-status.json` 的 `error` 原样带回；
`updatedAt` 为 ISO-8601 UTC（带毫秒）。

## 扩展启动链路（openTun）

- 配置：App Group 容器下 `Library/veyl/config.json`（1.0.4 及更早为组根
  `veyl/config.json`，App 写入或扩展读取时自动迁移），信封
  `{"schemaVersion":1,"profileId":"…","writtenAt":"ISO8601","config":{…}}`。
  TUN 入站由主 App 装配，扩展不改 inbound。
- 启动参数：`providerConfiguration` 只放 `{profileId, schemaVersion}`；
  扩展始终读 `config.json`，profileId 不匹配 → `PROFILE_MISMATCH`。
- 状态：`veyl/tunnel-status.json`，`phase = starting|ready|failed`；
  starting 每 2 s 刷新，ready 每 30 s 心跳，原子写。
- 日志：`veyl/logs/extension.log`，2 MiB 轮转、保留 7 天；不写完整 URL/令牌/节点地址，
  含 `.`/`:` 的节点名在状态与日志里打码为 `***`。
- 停止原因映射写在 `PacketTunnelProvider.swift` 顶部注释；
  错误码字符串在 `SharedConstants.swift`，Rust 侧镜像同一组常量。
- 模拟器 ad-hoc 签名下 App Group 可能不可用，扩展会退回自己的缓存目录，仅本地调试用。

模拟器灌配置（不把节点凭据写进仓库）：

```bash
bash scripts/seed-appgroup-config.sh --udid booted \
  --profile /path/to/sing-box-config.json --id dev-profile
```

模拟器没有真实 utun，扩展无法进入 `ready`，只能验证编译与启动前逻辑。
真机验证按这个顺序：装 App 与扩展 → 在 App 里连接一次（`tunnelStart` /
`tunnelStage` 会建好 `Library/veyl` 并写出信封）→ 关掉 VPN → 用 devicectl
覆盖成要测的配置：

```bash
xcrun devicectl device copy to --device <udid> \
  --domain-type appGroupDataContainer \
  --domain-identifier group.org.dessage.veyl.ios \
  --source ./config.json \
  --destination Library/veyl/config.json
```

覆盖后从系统设置里开启 VPN，不要从 App 里连接——从 App 连接会先经
`writeConfigEnvelope` 把信封重写成 App 自己的配置。信封里的 `profileId`
必须与当前 profile 一致，否则扩展报 `PROFILE_MISMATCH`。
之后看 Console `[veyl]` 日志与 `veyl/tunnel-status.json`。

## 本地构建（模拟器）

```bash
npx tauri ios build --debug --target aarch64-sim --ci
```

产物：`src-tauri/gen/apple/build/arm64-sim/veyl.app`（内含
`PlugIns/veylTunnel.appex`）。

不要直接对工程跑 `xcodebuild`：preBuild 的 “Build Rust Code” 会调用
`tauri ios xcode-script`，它依赖 `tauri ios build/dev` 启动的
`gen/apple/.tauri/cli-options-server.json`，直连会报该文件不存在。

构建入口固定为终端里的 `npm` / `tauri` 命令。pre-build 脚本已把
`/opt/homebrew/bin`、`/usr/local/bin` 加进 PATH，但 Xcode GUI 直接点 Run
仍可能缺 Node 环境，不作为支持的入口。

只验证扩展（不需要 Rust）：

```bash
xcodebuild -project src-tauri/gen/apple/veyl-ios.xcodeproj \
  -target veylTunnel -sdk iphonesimulator CODE_SIGNING_ALLOWED=NO build
```

## Apple 开发者后台还需要配的

1. App ID `org.dessage.veyl.ios`：勾选 App Groups **与 Network Extensions（Packet Tunnel Provider）**。
   主 App 也必须有 `packet-tunnel-provider` entitlement，否则 `saveToPreferences` 会在系统弹授权前失败。
2. App ID `org.dessage.veyl.ios.tunnel`：勾选 Network Extensions（Packet Tunnel Provider）+ App Groups。
3. App Group `group.org.dessage.veyl.ios`：两个 App ID 都关联。
4. Network Extension entitlement 需要在开发者账号里申请（packet-tunnel-provider）；
   未获批前真机安装会报 provisioning 错误，模拟器构建不受影响。
5. Xcode 首次真机运行前确认两个 target 的 Signing & Capabilities 为 Automatic、
   Team = 2XYK8RBB6M。

## 当前状态

- `veylTunnel` 链接 `Libbox.xcframework`，实现 `PlatformInterface.openTun`
  （`NEPacketTunnelNetworkSettings` + `NEPacketTunnelFlow`），通过 libbox
  command server 启动/停止服务，读写 App Group 配置与状态文件。
- 主 App 尚未接入 `NETunnelProviderManager`，配置写入与连接发起交给后续批次。
