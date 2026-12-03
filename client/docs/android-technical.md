# Android 客户端技术设计（veyl-android）

- 日期：2026-12-02
- 状态：设计稿，待评审
- 依赖：
  - 需求：[`client-apps.md`](client-apps.md)（FR-1…FR-16、CA-1…CA-13）
  - 三端总体设计：[`client-apps-technical.md`](client-apps-technical.md)（§4、§6.0、§6.2、§6.3）
- 范围：Android 第一版。**只做 TUN**，不提供系统代理模式（2026-12-02 拍板）。

---

## 0. 结论摘要

- 工程形态：Tauri 2 Android（React UI）+ Rust 客户端核心 + 仓库内 Kotlin 插件 `veyl-tunnel`；隧道由 `VpnService` + 自建 `libbox.aar` 承担。
- 数据流：订阅链接 → Rust 拉取/校验/保存 → 连接时 Rust 装配配置 → Kotlin 起 `VpnService` + libbox。
- 配置策略：**原样使用服务端 profile 的 TUN/DNS/分流**，只做两处内存内改写：Smart/Global 注入本地选择器，节点切换改写选择器默认值。
- 第一版节点/分流切换采用「改写配置 + 重启 VpnService」，不断言热切；热切能力在 A2 验证后再升级。
- 令牌由 Android Keystore 加密后落盘；配置只进应用私有目录；日志不出现令牌、URL、节点地址。

---

## 1. 第一版范围

### 1.1 必做

| # | 能力 | 说明 |
|---|---|---|
| A-1 | 导入订阅链接 | 粘贴 `https://veyl:<token>@主机/v1/mobile/profile` → 拉取校验 → 保存 |
| A-2 | 配置列表 | 多条并存、选中、删除；同名用创建时间区分；重命名可后置 |
| A-3 | 连接 / 断开 | VpnService 授权、前台服务、通知、三态可见 |
| A-4 | 节点列表与切换 | 切换后重启隧道生效，不重新导入 |
| A-5 | 智能 / 全局 | 复用 PC 的分流改写算法，切换后重启隧道生效 |
| A-6 | 手动刷新 | 按需重新拉取；失败保留旧配置并标记 |
| A-7 | 错误与日志 | reason / hint 可见；日志可查看；敏感信息打码 |

### 1.2 明确不做（第一版）

系统代理模式、自动定时刷新（仅前台过期刷新）、本地文件导入（FR-2/CA-2 延后到第二版，第一版只做链接）、启动自动连接（FR-9，默认关且第一版不提供）、开机自启（FR-13，移动端不适用）、扫码、账号/支付、节点组、测速/流量统计、多语言、常驻 VPN（always-on）开关。

> 桌面专属项：FR-14 / FR-15 / FR-16（菜单栏、关窗后台、无主界面形态）在 Android 上不适用。文件导入的延后是 2026-12-02 的分期决策，已回写需求文档与总体设计。

---

## 2. 总体架构

```
┌──────────────────────────────────────────────┐
│ React UI（client/Android/src）               │
│  配置列表 / 连接页 / 导入弹层 / 设置与日志    │
└───────────────┬──────────────────────────────┘
                │ invoke / event（Tauri IPC）
┌───────────────▼──────────────────────────────┐
│ Rust 客户端核心（src-tauri）                  │
│  subscription_url / fetch / store / models   │
│  assemble_scope（Smart/Global、节点选择）     │
│  SecretStore（经 Kotlin 插件落盘）            │
└───────────────┬──────────────────────────────┘
                │ run_mobile_plugin（内存传配置）
┌───────────────▼──────────────────────────────┐
│ Kotlin 插件 veyl-tunnel                      │
│  VpnService 生命周期 / 前台服务 / 通知        │
│  libbox 启动与 PlatformInterface（openTun）   │
│  Android Keystore 加解密                      │
└───────────────┬──────────────────────────────┘
                │ libbox（Go，AAR）
┌───────────────▼──────────────────────────────┐
│ sing-box 内核（libbox）                      │
│  TUN / DNS / 分流 / outbounds                │
└──────────────────────────────────────────────┘
```

设计原则：

1. **配置不经过 JS**：Rust 组装好后直接交给 Kotlin 插件；JS 只拿状态与错误。
2. **隧道只有一层**：Android 用 VpnService + libbox，不复用桌面 `crates/veyl-tun`（那是特权 helper 模型）。
3. **配置只读不改 TUN**：移动端沿用服务端 profile 的 TUN 入站、DNS 与路由；客户端只改选择器默认值与分流目标。
4. **单一活动连接**：同一时刻只允许一个配置处于连接态；切换配置需先断开。

---

## 3. 工程与模块

### 3.1 目录

```
client/Android/
  package.json
  src/                      React UI（Tauri 前端）
  src-tauri/
    Cargo.toml
    src/                    Rust 客户端核心（见 §3.3）
    gen/android/            Tauri 生成的 Android 工程
      app/
        libs/libbox.aar     由 CI 构建/下载，不入库
        src/main/
          AndroidManifest.xml
          java/.../          插件与 VpnService 实现
```

### 3.2 标识与平台参数

| 项 | 值（建议，可改） |
|---|---|
| applicationId | `io.github.aiwithblockchain.veyl.android` |
| 应用名 | `veyl` |
| minSdk | 26（待 A0 按 libbox 与 Tauri 要求锁定） |
| compileSdk / targetSdk | 35（随 Tauri 2 当前要求） |
| ABI | `arm64-v8a`、`armeabi-v7a`（第一版；模拟器另出 x86_64 debug） |
| 数据目录 | `context.filesDir/veyl/` |
| 允许备份 | `android:allowBackup="false"` |

### 3.3 Rust 侧模块

| 模块 | 来源 | 说明 |
|---|---|---|
| `subscription_url` | 复制自 `client/pc` | 解析、打码、固定路径与令牌形态 |
| `fetch` | 复制自 `client/pc` | Basic 认证、10s/20s、512 KiB、不跟随重定向 |
| `store` | 复制自 `client/pc` | `profiles.json` + `profiles/<id>/profile.json` 原子写 |
| `models` | 复制自 `client/pc` | Profile / SyncState / 节点摘要 |
| `assemble_scope` | 抽取自 `client/pc/assemble.rs` | 只保留 Smart/Global 与节点选择器改写 |
| `secrets` | 新写 | 调 Kotlin 插件做 Keystore 加解密，不落明文 |

> 第一版先复制，避免在 PC 评审修复尚未收口时抽共享 crate。**复制基线必须是 PC 修复后的版本**：PC 当前已知的刷新/删除竞态、同步错误落盘、secrets 损坏不可恢复等问题不能带到移动端；复制时逐条核对报告编号，并在 §14 登记待同步项。等 PC 稳定后再把模块抽到 `crates/veyl-client-core`。

### 3.4 Kotlin 插件 `veyl-tunnel`

对 Rust 暴露的移动端命令：

```
tunnel_start(configJson: String, profileId: String) -> TunnelStatus
tunnel_stop() -> TunnelStatus
tunnel_status() -> TunnelStatus
secrets_set(account: String, value: String) -> void
secrets_get(account: String) -> String?
secrets_delete(account: String) -> void
```

对 Rust 推送的事件：

```
tunnel-state  { state, profileId?, node?, since?, code?, message?, reason?, hint? }
```

> Tauri 2 的 Rust↔Kotlin 具体调用方式（`run_mobile_plugin` / 插件事件）以锁定的 Tauri 版本为准，A0 验证。**结论**：插件以仓库内的 Tauri 移动端插件形式存在（Rust 侧一个薄 wrapper + `gen/android` 内的 Kotlin 实现），`gen/` 重新生成后由脚本恢复 Kotlin 源与依赖；退路是 Rust 先通过插件把配置写入应用私有文件，再由 JS 只传 `profileId` 触发启动——配置内容不经过 JS。

---

## 4. 关键流程

### 4.1 导入订阅

```
React 粘贴链接 → Rust subscription_url::parse
  → fetch（Basic、无重定向、512 KiB）
  → 结构校验（outbounds/route/dns）
  → 节点数 > 0？
  → 保存 profile.json + profiles.json
  → secret_set(profile.id, 完整链接)
  → 事件 profiles-changed
```

- 失败不落库；密钥写失败回滚配置目录。
- 重复导入按「主机 + 令牌」提示，不自动覆盖。

### 4.2 连接

```
React connect(profileId)
  → Rust 读取 profile + token，按当前 scope 组装配置
  → Kotlin plugin tunnel_start(config, profileId)
      → VpnService.prepare：未授权则拉起系统 consent
      → startForeground（5 秒内）+ 常驻通知
      → libbox 启动（PlatformInterface.openTun 建 TUN）
      → 成功/失败通过事件回传
  → Rust 更新状态 → 事件 connection-changed → React
```

- 零节点不发起连接。
- 授权被拒 → `VPN_PERMISSION_DENIED`，提示是权限问题，不是网络故障。
- libbox 启动失败 → `TUNNEL_START_FAILED`，附内核首条错误（截断、打码）。
- **启动超时**：从 `tunnel_start` 发出算起 30 s 内未就绪 → 主动 `libbox close` + `stopForeground` + `stopSelf`，状态 `FAILED(TUNNEL_START_TIMEOUT)`，避免 UI 永久停在「连接中」。

### 4.3 断开

```
React disconnect → Rust → Kotlin tunnel_stop
  → libbox close → VpnService 停止 → stopForeground → 通知移除
  → 状态 idle
```

- `VpnService.onRevoke`（用户在系统里撤销 VPN）同样走停止流程并上报 `VPN_REVOKED`。
- 用户从通知点「断开」走同一条路径。
- **断开超时**：`libbox close` 或服务停止 10 s 未完成 → 强制 `stopForeground`/`stopSelf`，状态 `FAILED(TUNNEL_STOP_TIMEOUT)`；残留进程在下次启动时按 `tunnel_status` 收尾。

### 4.4 节点切换

1. Rust 校验 tag 属于当前配置的节点集合；
2. 若未连接：只更新 `selected_node`，下次连接生效；
3. 若已连接：停止当前隧道 → 用新 selector 默认值重新组装 → 重新启动；启动失败时用**切换前的配置**再试一次，仍失败才保持断开并报 `SWITCH_FAILED`；
4. UI 显示「切换中…」；用户可在失败后重试或回退到原节点。

第一版接受切换期间短暂断流；热切在 A2 评估 libbox command server 后再做。

### 4.5 智能 / 全局切换

**以 PC 的 `client/pc/src-tauri/src/assemble.rs`（`scope_support` / `inject_scope`）为规格**，本文只给摘要：

- 支持判定不只「有没有可改写的直连规则」：`route.final` 是 `direct` 或缺失也算支持（靠兜底规则生效）；已存在可复用的 `route-local` / 同名选择器也算支持。
- 注入时优先复用主客户端导出的 `route-local`（若其成员是 direct + proxy），否则新建 `veyl-android-local`；已有同名 tag 时加后缀。
- 只改写「带 `rule_set` 或 domain 条件、`outbound=direct`、`action=route`」的规则；私网、DNS 控制面（`ip_cidr 223.5.5.5/32`）、进程规则保持直连。
- `route.final` 是 `direct` 或缺失时，在规则末尾追加 `{ "outbound": selector }` 兜底；否则保持 `final` 不变。
- 配置不支持时隐藏控件；已连接时「改配置 + 重启」，未连接时只记偏好。

### 4.6 手动刷新

- 拉取成功 → 保存 → 更新 `node_count` / `last_synced_at`；
- 已连接时不热替换整份配置；界面提示「配置已更新，重连后生效」，由用户点「重新连接」；
- 401 → 标记 `unauthorized`，保留节点与当前隧道，停止后续自动刷新；
- 403/429/网络失败 → 保留旧配置并标记。

### 4.7 前台过期刷新

进入前台时若 `last_synced_at` 超过 60 分钟，尝试刷新一次；失败不影响使用。后台不承诺定时（系统限制），与总体设计 §6.2 一致。CA-6 在移动端的口径即「每次进入前台刷新一次，后台不承诺」，需求与验收映射按此登记。

---

## 5. 配置装配

### 5.1 移动端规则

| 字段 | 处理 |
|---|---|
| `inbounds` | **原样使用**服务端 TUN 入站；接入文件导入时，缺 TUN 则补一个最小 TUN（第一版仅链接，不触发） |
| `dns` / `route` / `rule_set` / `outbounds` | 原样保留 |
| `experimental` | 丢弃（第一版不需要 Clash API；A2 热切若需要再注入） |
| `log` | 设为 `warn`，不写外部路径；libbox 日志走平台接口 |
| Smart/Global | 注入 `veyl-android-local` 选择器并改写分流规则（§4.5） |
| 节点切换 | 改写主选择器（`route.final` 指向的 selector；否则第一个 selector）的 `default` |

### 5.2 结构校验

与 PC `assemble.rs::validate_structure` 同一口径：

- `outbounds` 必须是数组；
- `route.final` 若存在必须指向已有出站；
- `route.rules[].outbound`、`dns.servers[].detour` 必须指向已有出站；
- **导入阶段不判断节点数**：零节点（只有 `direct` / `block` / `dns`、`route.final = direct`、无 `dns`）是服务端合法响应，必须通过结构校验并保存；连接时返回 `NO_NODES`，不建立假 VPN（CA-8）；
- 不合法时拒绝导入并显示第一条可读错误。

> 2026-12-03 评审修订：删除「至少一个非 direct/block/dns」与「零节点但带 dns → 拒绝导入」两条规则——它们会把服务端的合法零节点响应挡在导入阶段。§4.1 流程里的「节点数 > 0？」同样不成立，以本节为准。

### 5.3 与 PC 的差异

| 项 | PC | Android |
|---|---|---|
| TUN 网段 | 重写为 veyl-cli 专属网段 | 原样使用服务端 profile |
| `experimental.clash_api` | 注入（热切/状态） | 第一版不注入 |
| 节点/分流切换 | Clash API 热切 | 改配置 + 重启 VpnService |
| 配置来源 | 链接 + 文件 | 第一版仅链接 |

---

## 6. 状态机与事件

```
IDLE
  ├─ connect → REQUESTING_PERMISSION
  │                ├─ 拒绝 → FAILED(VPN_PERMISSION_DENIED)
  │                └─ 允许 → STARTING
  ├─ STARTING → CONNECTED
  │                └─ 失败 → FAILED
  ├─ CONNECTED → DISCONNECTING → IDLE
  ├─ CONNECTED → onRevoke → FAILED(VPN_REVOKED)
  └─ FAILED → connect（重试）/ disconnect（回 idle）
```

事件载荷（与 PC 的 `ConnectionSnapshot` 尽量同形）：

```json
{
  "state": "idle|connecting|connected|disconnecting|failed",
  "profileId": "…",
  "node": "节点名或 null",
  "since": "2026-12-02T12:00:00Z",
  "code": "TUNNEL_START_FAILED",
  "message": "…",
  "reason": "…",
  "hint": "…"
}
```

- 状态以 Kotlin 服务为唯一真源，Rust 不自行推断；
- 事件不包含配置内容、令牌、节点地址；`node` 只放展示名，含 `.` / `:` 的 tag（可能是主机名或 IP）统一下发打码后的文案；
- **存活语义**：
  - 从最近任务划掉 App 不保证停止前台服务，隧道可能继续；App 每次启动/回前台先调 `tunnel_status()`，以服务为准：服务在跑且带配置 → 直接恢复为 `CONNECTED`（带 `profileId` / 节点），不假设 IDLE；服务不在跑 → IDLE。
  - `onStartCommand` 返回 `START_NOT_STICKY`；系统用空 Intent 重建服务且没有活动配置时立即 `stopSelf`，不自行拉起隧道。
  - 服务进程被系统杀死 → 隧道停止；下次启动仍以 `tunnel_status()` 为准。
  - 用户设置 always-on VPN 时系统可绕过「用户前台动作」直接启动服务；第一版不支持，检测到空 Intent 且无活动配置时 `stopSelf` 并在设置页说明，不承诺联动。

---

## 7. 存储与密钥

| 数据 | 位置 | 保护 |
|---|---|---|
| 配置元数据 | `filesDir/veyl/profiles.json` | 私有目录，原子写 |
| 原始配置 | `filesDir/veyl/profiles/<id>/profile.json` | 私有目录，含节点凭据 |
| 订阅链接 | Keystore 加密后的密文 | AES-GCM，密钥在 Android Keystore |
| 日志 | `filesDir/veyl/logs/` | 2 MiB 轮转、保留 7 天、敏感信息打码 |
| 偏好（选中节点/分流） | `profiles.json` 内 | 私有目录 |

- `android:allowBackup="false"`：避免配置与令牌进入系统备份。
- 不写外部存储；不导出配置（第一版不做）。
- 文件导入接入后再提示用户可删除源文件；第一版仅链接导入，无此步骤。

---

## 8. VpnService 与 libbox

### 8.1 VpnService 生命周期

- `VpnService.prepare()` 返回非 null 时拉起系统授权；结果在 `onActivityResult` 回传插件。
- 授权成功后 `startForeground`，再启动 libbox；失败/断开时必须 `stopForeground` + `stopSelf`。
- 前台服务类型：按目标 SDK 声明（Android 14+ 需要明确类型，VPN 场景通常 `specialUse`，具体值与 Play 声明要求 A0 核实）；需要 `FOREGROUND_SERVICE` 与对应类型权限。
- 通知：低重要性常驻通知，内容「已连接 · 展示名」，动作「断开」，点击打开 App；展示名对含 `.` / `:` 的 tag 打码，避免锁屏暴露节点地址。
- Android 13+ 首次连接请求 `POST_NOTIFICATIONS`；被拒不影响隧道，但通知不可见，需在设置页提示。

### 8.2 libbox 集成

- AAR 从锁定 tag（与桌面一致，当前 1.14.4）用官方 `build_libbox` 构建；多 ABI 用 `merge_aar` 合并；仓库只记录版本、命令与 sha256，不提交 AAR。
- Kotlin 侧实现 libbox 的 `PlatformInterface`（预期接口，名称以锁定版本为准）：
  - `openTun(options)`：用 `VpnService.Builder` 建 TUN，填入 libbox 给出的地址、路由、DNS、MTU，`establish().detachFd()` 交回；
  - `useProcFS`、`findConnectionOwner`、`packageNameByUid`、`uidByPackageName`、`writablePath`、`autoDetectInterfaceControl` 等按需实现，参照 SFA 的 Android 平台实现；
  - 日志接口：转发到 Android log 与私有日志文件，节点地址按设计打码。
- 启动：`libbox.Setup(...)` 之后 `NewService(config, platform)` → `start()`；停止：`close()`。工作目录放 `filesDir/veyl/libbox/`。
- 控制面拉取（Rust reqwest）在隧道建立后默认也会走 VPN；第一版接受这一行为；若出现控制面域名解析/连接问题，再给 socket 加 `VpnService.protect` 或绑定底层网络。

### 8.3 进程与系统约束

- VpnService 只能由用户前台动作启动（Android 12+ 后台启动限制）；不做开机自启与自动重连。
- 从最近任务划掉 App 不保证停止前台服务：服务可能继续持有隧道。App 启动/回前台必须先 `tunnel_status()`，以服务状态为准（§6）。
- `onStartCommand` 返回 `START_NOT_STICKY`；空 Intent 且无活动配置时 `stopSelf`，不自动重连。
- 系统回收服务后隧道停止；`onRevoke`、`onDestroy` 必须清理 libbox 与通知。
- Always-on VPN / Lockdown 第一版不支持：系统绕过用户动作启动服务时，若没有活动配置则 `stopSelf` 并在设置页提示「暂不支持常驻 VPN」，不承诺联动。

---

## 9. 订阅拉取

直接复用 PC 的规则（总体设计 §6.2）：

- `GET /v1/mobile/profile`，`Authorization: Basic base64("veyl:<token>")`；
- 连接 10s / 总 20s；512 KiB 上限；不跟随重定向；
- 401 → `unauthorized`（停止自动刷新，保持当前隧道）；403 → 账户停用；429 → 按 `Retry-After` 退避；5xx/网络 → `failed`，保留旧配置；
- 同一配置同时只允许一个拉取，后到请求复用进行中的结果。

---

## 10. 错误与日志

| code | 触发 | 界面提示方向 |
|---|---|---|
| `VPN_PERMISSION_DENIED` | 用户拒绝 VPN 授权 | 权限问题，去系统设置 |
| `VPN_REVOKED` | 系统/用户撤销 VPN | 已断开，重新连接 |
| `TUNNEL_START_FAILED` | libbox/VpnService 启动失败 | 附内核首条错误，重试 |
| `TUNNEL_START_TIMEOUT` | 30 s 内未就绪 | 重试；弱网下稍后 |
| `TUNNEL_STOP_TIMEOUT` | 断开 10 s 未完成，已强制收尾 | 重新检查连接状态 |
| `VPN_ALWAYS_ON_UNSUPPORTED` | 系统以 always-on 启动但没有活动配置 | 设置页提示暂不支持常驻 VPN |
| `CONFIG_INVALID` | 结构校验失败 | 重新导入 |
| `NO_NODES` | 零节点 | 刷新/回桌面检查 |
| `TOKEN_INVALID` | 401 | 重新粘贴链接 |
| `NETWORK` | 拉取失败 | 保留旧配置，重试 |
| `SWITCH_FAILED` | 节点/分流切换后启动失败 | 恢复原选择或提示重试 |

日志：

- 只记事件、状态、耗时、错误码；
- 不写完整 URL、令牌、节点地址与密码；
- 内核日志可能含节点地址，进设置页时提示「仅本机排障」。

---

## 11. 构建与依赖

- Tauri 2 Android 构建：`npm run tauri android build`（debug/dev）与 CI release；签名 keystore 从环境/密钥管理读取，不入库。
- libbox：CI 从锁定 tag 构建 AAR，校验 sha256 后放入 `gen/android/app/libs/`（不入库）；本地开发首次构建由脚本下载。
- ABI：第一版 `arm64-v8a` + `armeabi-v7a`；x86_64 仅模拟器 debug。
- 体积：APK/AAB 构建后实测；超阈值时按 ABI split。
- GPL：随包附 sing-box LICENSE 与源码获取说明，关于页标注「与上游无关联」；合规结论仍按总体设计 §9/§13 待法务确认。
- 商店分发（按需）：Google Play 的 VPN 政策与国内商店资质按需求 R2 先核实，再决定是否提交 AAB；第一版以内测 APK 为主。

---

## 12. 测试与验收

### 12.1 单元

- Rust：URL 解析/打码、拉取状态映射、存储原子写、scope 注入（复用 PC 测试样本）；
- Kotlin：状态机、通知构建、Keystore 加解密（Robolectric 或 instrumented）。

### 12.2 真机

- 授权：允许/拒绝/撤销三条路径；
- 连接：导入链接 → 连接 → 浏览器能上网，通知常驻；
- 生命周期：最近任务划掉后隧道是否仍在（以服务为准）、重启 App 的状态恢复、空 Intent 重建服务、always-on 启动；
- 切换：节点切换出口 IP 变化；Smart/Global 生效且能恢复；切换失败回退原配置；
- 刷新：手动刷新后节点数更新；401 保留旧配置与隧道；规则源不可达时可见失败（CA-12）；
- 异常：飞行模式、系统杀进程、配置零节点、启动/断开超时；
- 兼容：**minSdk 对应的最低版本**、Android 13/14/15，arm64 真机；Private DNS 开启与关闭各一次。

### 12.3 验收映射与平台适用性

| 需求/验收 | Android 第一版 |
|---|---|
| FR-2 / CA-2 本地文件导入 | 延后到第二版；第一版仅链接 |
| FR-6 配置重名 | 适用：同名用创建时间区分 |
| FR-9 启动自动连接 | 第一版不做（默认关） |
| FR-13 开机自启 | 移动端不适用 |
| FR-14 / FR-15 / FR-16 菜单栏、关窗后台、无主界面形态 | 桌面专属，N/A |
| CA-1 导入 | 适用 |
| CA-3 连接 | 适用，仅验 TUN |
| CA-4 分流 | 适用 |
| CA-5 节点切换 | 适用（重启隧道生效） |
| CA-6 自动更新 | 受限：每次进入前台刷新一次，后台不承诺 |
| CA-7 令牌轮换 | 适用 |
| CA-8 零节点 | 适用 |
| CA-9 退出 | **平台改写**：App 内断开或系统撤销后隧道关闭；从最近任务划掉不保证关闭（前台服务可能继续），以 `tunnel_status()` 为准 |
| CA-10 断网恢复 | 第一版不承诺自动恢复；真机验证「断网后可一键重连」 |
| CA-11 日志 | 适用 |
| CA-12 冷启动规则集 | 适用：首次连接拉取成功；规则源不可达时可见失败 |
| CA-13 关窗与唤回 | 桌面专属，N/A |

> 验收以本表为准，不再按「CA 全项通过」表述；桌面专属项标 N/A，受限项按表中的替代口径验收。

---

## 13. 里程碑

| 阶段 | 内容 | 出口条件 |
|---|---|---|
| **A0 spike（3–5 天）** | 空 Tauri Android 工程 + Kotlin 插件 + libbox + VpnService；硬编码一份 dev profile | 真机连上并上网；确认 libbox API、前台服务类型、minSdk/ABI |
| **A1 产品闭环（2–3 周）** | 导入链接、配置列表、连接/断开、节点与 Smart/Global 切换（重启）、手动刷新、错误与日志 | A-1…A-7 在真机通过 |
| **A2 加固（1–2 周）** | 进程死亡/撤销/飞行模式、401、Private DNS、热切评估、打包与 GPL 材料 | 真机清单全绿；APK 可分发给内测 |
| **A3 商店（按需）** | Google Play VPN 政策、国内商店资质、商店材料 | 政策核实通过；AAB 可提交（若 A2 后走商店） |

---

## 14. 待核实

| # | 事项 | 何时 |
|---|---|---|
| 1 | libbox 1.14.4 的 Kotlin API 名称与 `PlatformInterface.openTun` 契约 | A0 |
| 2 | Android 14+ 前台服务类型与 Play 声明要求 | A0 |
| 3 | minSdk 与 libbox ABI 覆盖 | A0 |
| 4 | Tauri 2 移动端 Rust↔Kotlin 调用方式与线程模型 | A0 |
| 5 | Private DNS / IPv6 对 TUN 的影响 | A1 |
| 6 | 控制面拉取在隧道内的行为（是否需要 `protect`） | A1 |
| 7 | libbox command server 是否可做热切 | A2 |
| 8 | GPL-3.0 分发合规方式 | 发版前 |
| 9 | applicationId、应用名、图标最终确认 | A0 |
| 10 | Always-on VPN / Lockdown 的产品态度 | A2 |
| 11 | Google Play 对 VPN 类应用的政策与国内商店资质 | A3 / 商店发布前 |
| 12 | 从 PC 复制的模块：以哪次修复后的基线为准，逐条同步 | A1 前 |
| 13 | 内核假死 / 数据面失效的检测（第一版丢弃 `experimental`，没有 Clash 健康通道，只能以服务存活为判据） | A2 |
| 14 | 插件形态（Tauri 插件 crate vs app-local Kotlin）与 `gen/` 重新生成后的恢复策略 | A0 |
| 15 | minSdk 最低版本的真机测试机器 | A1 |

---

## 15. 与 PC 的关系

- 共享：品牌与 logo、配置模型与字段、拉取规则、Smart/Global 算法、错误文案口径；
- 不共享：隧道层（PC 是特权 helper + 自建 sing-box，Android 是 VpnService + libbox）、系统集成（菜单栏/登录项 vs 前台服务/通知）；
- 代码复用：第一版复制 Rust 模块，**以 PC 修复后的版本为基线**（不能把 PC 报告里的刷新竞态、同步错误落盘、secrets 损坏等问题带过来），PC 稳定后再抽 `crates/veyl-client-core`；UI 复制静态资源与样式 token，不共用桌面布局。
