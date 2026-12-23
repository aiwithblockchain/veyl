# iOS 客户端技术设计（veyl-ios）

- 日期：2026-12-02，2026-12-03 按独立评审修订
- 状态：设计稿，待评审
- 修订来源：2026-12-03 独立评审（§3.2 标识、§3.3 复制基线、§4.1 零节点、§4.2 授权时序、§4.4 统一切换、§5 校验、§6 状态映射与心跳、§7 存储、§9 拉取、§11 构建、§12 验收、§13 排期、§14 待核实）
- 依赖：
  - 需求：[`client-apps.md`](client-apps.md)（FR-1…FR-16、CA-1…CA-13）
  - 三端总体设计：[`client-apps-technical.md`](client-apps-technical.md)（§5、§6.0、§6.2、§6.3）
- 范围：iOS 第一版。**只做 TUN**，不提供系统代理模式（2026-12-02 拍板）。
- 分发前提：已有 Apple 开发者账号，**不在中国区上架**，按 App Store 其它区域发布；TestFlight 作内测渠道。

---

## 0. 结论摘要

- 工程形态：Tauri 2 iOS 主 App（React UI + Rust 核心）+ `NEPacketTunnelProvider` 扩展（Swift + libbox）。
- 主 App 负责拉取、校验、存储、装配；扩展只做 libbox 宿主，不跑 Tauri、不跑 Rust 业务层。
- 配置通过 App Group 容器交接；主 App 用 `NETunnelProviderManager` 安装/启动/停止隧道。
- 状态分两层：`NEVPNStatus` 提供隧道生命周期；扩展通过 App Group 状态文件回报「就绪 / 首条错误 / 当前节点」，主 App 合成后展示（见 §6）。
- 配置策略与 Android 一致：**原样使用服务端 profile 的 TUN/DNS/分流**，只在内存内改选择器；节点切换优先 `selectOutbound` 热切换（不重启，失败回退重启），Smart/Global 切换采用「改配置 + 重启隧道」。
- 主 App 被系统回收后隧道仍可维持；扩展崩溃或用户删除 VPN 配置会导致断开，不自动重连。
- 令牌只存在主 App 的 Keychain；扩展只读 App Group 里的配置，不接触令牌。

---

## 1. 第一版范围

### 1.1 必做

| # | 能力 | 说明 |
|---|---|---|
| I-1 | 导入订阅链接 | 粘贴 `https://veyl:<token>@主机/v1/mobile/profile` → 拉取校验 → 保存 |
| I-2 | 配置列表 | 多条并存、选中、删除；同名用创建时间区分；重命名可后置 |
| I-3 | 连接 / 断开 | 安装 VPN 配置、系统授权、NE 生命周期、三态可见 |
| I-4 | 节点列表与切换 | 优先热切换（`selectOutbound`），不重启隧道；失败回退重启，不重新导入 |
| I-5 | 智能 / 全局 | 复用 PC 的分流改写算法，切换后重启隧道生效 |
| I-6 | 手动刷新 | 按需重新拉取；失败保留旧配置并标记 |
| I-7 | 错误与日志 | reason / hint 可见；日志可查看；敏感信息打码 |

### 1.2 明确不做（第一版）

系统代理模式、自动定时刷新（仅前台过期刷新）、本地文件导入（FR-2/CA-2 延后到第二版，第一版只做链接）、启动自动连接（FR-9，默认关且第一版不提供）、开机自启、扫码、账号/支付、节点组、流量统计、多语言、always-on VPN、按需连接（on-demand）。**节点测速已实现（2026-12-03）**。

> 桌面专属项：FR-14 / FR-15 / FR-16（菜单栏、关窗后台、无主界面形态）在 iOS 上不适用。文件导入的延后是 2026-12-02 的分期决策，已回写需求文档与总体设计。

---

## 2. 总体架构

```
┌──────────────────────────────────────────────┐
│ 主 App：Tauri 2 + React UI                    │
│  配置列表 / 连接页 / 导入弹层 / 设置与日志     │
└───────────────┬──────────────────────────────┘
                │ invoke / event（Tauri IPC）
┌───────────────▼──────────────────────────────┐
│ Rust 客户端核心（src-tauri）                  │
│  subscription_url / fetch / store / models   │
│  assemble_scope（Smart/Global、节点选择）     │
│  SecretStore（经 Swift 插件写 Keychain）      │
└───────────────┬──────────────────────────────┘
                │ run_mobile_plugin（内存传配置）
┌───────────────▼──────────────────────────────┐
│ Swift 插件 veyl-tunnel（主 App 内）           │
│  NETunnelProviderManager 安装/启动/停止       │
│  写配置到 App Group；监听 NEVPNStatus         │
└───────────────┬──────────────────────────────┘
                │ App Group 容器（config.json）
┌───────────────▼──────────────────────────────┐
│ NEPacketTunnelProvider 扩展（Swift）          │
│  读配置 → libbox 启动 → NEPacketTunnelFlow    │
└───────────────┬──────────────────────────────┘
                │ libbox（Go，xcframework）
┌───────────────▼──────────────────────────────┐
│ sing-box 内核（libbox）                      │
└──────────────────────────────────────────────┘
```

设计原则：

1. **扩展只做宿主**：appex 内存与依赖受限，不引入 Tauri/Rust 业务层；拉取、装配、存储全部留在主 App。
2. **配置不经过 JS**：Rust 组装后交给 Swift 插件，插件写入 App Group；JS 只拿状态与错误。
3. **令牌不进扩展**：扩展只需要配置；刷新订阅永远在主 App。扩展不代主 App 发任何请求，其网络流量只来自 libbox 自身（连接节点、下载远端规则集，§8.2）。
4. **状态分层**：`NEVPNStatus` 说「隧道在不在」，扩展状态文件说「内核是否就绪、错在哪」；两者冲突时以扩展错误为准（§6）。
5. **单一活动连接**：同一时刻只允许一个配置处于连接态；切换配置需先断开。

---

## 3. 工程与模块

### 3.1 目录

```
client/iOS/
  package.json
  src/                      React UI（Tauri 前端）
  src-tauri/
    Cargo.toml
    src/                    Rust 客户端核心（见 §3.3）
    gen/apple/              Tauri 生成的 Xcode 工程
      veyl.xcodeproj
      veyl/                 主 App target
      veylTunnel/           NEPacketTunnelProvider 扩展 target
      Frameworks/libbox.xcframework
```

### 3.2 标识与平台参数

| 项 | 值（建议，可改） |
|---|---|
| 主 App bundle id | `org.dessage.veyl.ios` |
| 扩展 bundle id | `org.dessage.veyl.ios.tunnel` |
| App Group | `group.org.dessage.veyl.ios` |
| Keychain access group | 不单独申请；使用默认 access group（骨架 entitlements 里没有 `keychain-access-groups`） |
| Keychain service | `org.dessage.veyl.ios`（account = profile id） |
| 应用名 | `veyl` |
| 最低系统版本 | iOS 16（待 I0 按 Tauri 与 libbox 要求锁定） |
| 数据目录 | 沙盒 `Library/Application Support/veyl/`（配置）；App Group 容器 `veyl/`（交接配置与状态） |

> 标识自 2026-12-23 起统一为 `org.dessage.veyl.ios` 前缀（此前为 `xyz.dessage.veyl` 前缀，更早是 GitHub 反域名前缀）；entitlement、provisioning 与 App Group 随之一致。**Keychain 只用默认 access group，不申请 `keychain-access-groups`，扩展不接触 Keychain**——与骨架的 entitlements 保持一致。

### 3.3 Rust 侧模块

与 Android 共用同一套设计（见 [`android-technical.md`](android-technical.md) §3.3）：

| 模块 | 说明 |
|---|---|
| `subscription_url` | 解析、打码、固定路径与令牌形态 |
| `fetch` | Basic 认证、10s/20s、512 KiB、不跟随重定向 |
| `store` | `profiles.json` + `profiles/<id>/profile.json` 原子写 |
| `models` | Profile / SyncState / 节点摘要 |
| `assemble_scope` | Smart/Global 与节点选择器改写 |
| `secrets` | 调 Swift 插件写 Keychain，不落明文 |

> **基线（2026-12-03 更新）**：iOS 第一版最初从 `client/pc` 复制 `subscription_url`、`fetch`、`store`、`models`、`assemble_scope`（`assemble.rs` 的 scope 部分）与原子写；`secrets` 换成 Keychain 实现。**P0 计划把这些模块抽到 `crates/veyl-client-core`**，抽取后作为 iOS 与 Android 的共同基线（当前工作区尚未创建该 crate）。`client/pc` 尚未修复 `client/pc/docs/review-2026-12-02.md` 里的以下 P2，iOS 实现已逐条规避，抽取共享核心时不会再带回来：
>
> - **B1** 刷新与删除/重命名并发：已删配置会被刷新写回。iOS 的刷新在锁内确认配置仍存在，`remove` / `rename` 与刷新串行。
> - **B2** 刷新多文件写入失败不回滚：`profile.json` 已换新，`profiles.json` 与 `node_count` / `sync_state` 仍是旧值。任一文件写失败必须回滚整次提交，至少标记 `failed`。
> - **B4** 启动不回收孤儿目录与 `*.tmp-*`：删除/导入/写入中途失败或进程被杀会留下含节点凭据的目录。启动时按 `profiles.json` 回收多余目录与临时文件。
> - **B5** secrets 损坏后不可恢复：PC 的 `set` 仍先 `read_file()`，文件损坏后连重新导入都永久失败。iOS 的 Keychain 写入必须允许「缺失/损坏时覆盖重建」，并提供显式重置入口。
> - **B6** `sync_error` 落盘服务端原文：非 200 响应正文可能回显 URL 或令牌。落盘与显示前只保留状态码与客户端短语，或按令牌/URL 形态打码。
>
> B3（测速复用别的配置的内核）在 iOS 上不适用：iOS 的测速走扩展内的 libbox command client，不复用别的配置的内核。
>
> **2026-12-03 更新**：iOS 第一版已落地并通过测试，作为共享核心的基线。`crates/veyl-client-core` 现在就从 iOS 这些模块抽取（iOS 保留同名转发层，零行为变化），Android 直接依赖；不再等 PC 稳定后才抽。PC 修复 `review-2026-12-02` 的 B1/B2/B4/B5/B6 后，再以那次提交的 sha 做一次同步；在此之前不把 PC 的未修复实现带回来。

### 3.4 Swift 插件 `veyl-tunnel`（主 App 内）

对 Rust 暴露的移动端命令：

```
tunnel_start(config: String, profileId: String) -> TunnelStatus
tunnel_stop() -> TunnelStatus
tunnel_status() -> TunnelStatus
secrets_set(account: String, value: String) -> void
secrets_get(account: String) -> String?
secrets_delete(account: String) -> void
```

对 Rust 推送的事件：

```
tunnel-state  { state, substate?, profileId?, node?, since?, code?, message?, reason?, hint? }
```

> Tauri 2 的 Rust↔Swift 调用方式与线程模型以锁定版本为准，I0 验证。**结论**：插件以仓库内的 Tauri 移动端插件形式存在（Rust 薄 wrapper + `gen/apple` 内的 Swift 实现），`gen/` 重新生成后由脚本恢复 Swift 源与扩展 target；退路是 Rust 先把配置写入 App Group、再由 JS 只传 `profileId` 触发启动——配置内容不经过 JS。

---

## 4. 关键流程

### 4.1 导入订阅

与 Android 相同：`parse → fetch → 结构校验 → 保存 → Keychain 写链接 → 命令返回 ProfileView`（没有 `profiles-changed` 事件，前端命令返回后重新 `profiles_list`）。失败不落库。

- **零节点是合法响应**：只有 `direct` / `block` / `dns`、`route.final = direct`、没有 `dns` 的配置必须通过结构校验并保存，导入阶段**不按节点数拒绝**；连接时才返回 `NO_NODES`。与 PC `assemble.rs::validate_structure`（只校验结构，不要求非 direct 出站）和 CA-8 一致。
- 结构校验的完整规则见 §5。

### 4.2 连接

```
React connect(profileId)
  → Rust 读取 profile + token，按当前 scope 组装配置
  → Swift 插件 tunnel_start(config, profileId)
      → 原子写 App Group config.json（0600 / 文件保护）
      → NETunnelProviderManager：加载或新建配置
         （providerBundleIdentifier = 扩展 id；serverAddress 占位）
      → saveToPreferences
         → 系统首次在这里弹出「允许 VPN 配置」授权，
           允许 / 拒绝通过 save 的回调返回
         → 拒绝 → 不调用 startVPNTunnel，报 VPN_PERMISSION_DENIED
      → 授权完成后 startVPNTunnel
  → 扩展 startTunnel：
      → 读 App Group config.json
      → libbox 启动（PlatformInterface.openTun）
      → 成功后回报
  → NEVPNStatus 变化 → 插件事件 → React
```

- **授权时序**：首次授权弹窗由 `saveToPreferences` 触发，不是 `startVPNTunnel`；必须在 save 回调成功之后才启动隧道，不能并发。真机确认项（§14 #21）。
- 零节点不发起连接（导入仍成功并可保存，见 §4.1）。
- 用户拒绝 VPN 配置 → `VPN_PERMISSION_DENIED`，提示是系统授权问题。
- 扩展启动失败 → `TUNNEL_START_FAILED`，附系统错误码或内核首条错误（截断、打码）。

### 4.3 断开

```
React disconnect → Rust → Swift 插件 tunnel_stop
  → connection.stopVPNTunnel()
  → 扩展 stopTunnel → libbox close → cancelTunnelWithError(nil)
  → NEVPNStatus = disconnected → 事件 idle
```

- 用户在系统设置里**关闭 VPN**（配置仍在）→ `NEVPNStatus = disconnected`，上报 `IDLE`，不报错；
- 用户在系统设置里**删除 VPN 配置**（系统里已找不到该配置）→ 上报 `VPN_REVOKED`，清理本地连接状态，下次连接时重新安装；
- 两者不能合并成同一个错误：关闭是正常断开，删除是配置丢失。
- 主 App 被系统回收不影响隧道；下次打开时用 `manager.connection.status` 恢复界面状态。

### 4.4 节点切换

1. Rust 校验 tag 属于当前配置的节点集合；
2. 未连接：只更新 `selected_node`（写入配置元数据，UI 立即生效）；
3. 已连接：优先热切换（详见 `ios-speed-test.md` §3D）：

```
Swift 插件 selectOutbound(selectorTag, tag)
  → 扩展内 LibboxCommandClient.selectOutbound
  → 成功：NE 保持 connected、不重启隧道；已有连接不断，新连接走新节点
  → App 持久化 selected_node
  → 失败（not_ready / not_found / invalid_argument 等）→ 回退下面的重启流程
```

4. 回退重启流程（与 §4.5 的 Smart/Global 切换相同）：

```
stopVPNTunnel
  → 等 NEVPNStatus = disconnected（10 s 超时；超时 → FAILED(SWITCH_FAILED)，并请系统强制停止）
  → 按新 selector 重新装配，原子写入 App Group config.json
  → startVPNTunnel → 等扩展 ready（超时同 §6）
  → 失败 → 用切换前的配置重试一次
  → 仍失败 → 保持断开，报 SWITCH_FAILED
```

5. UI 显示「切换中…」；用户可在失败后重试或回退到原节点。

热切换不重启隧道、已有连接不断（`interrupt_exist_connections` 保持 `false`），新连接走新节点；失败才回退 stop→start。多节点真机验收已通过（2026-12-03，iOS 1.0.2，证据见 §14 #24）。

### 4.5 智能 / 全局切换

**以 PC 的 `client/pc/src-tauri/src/assemble.rs`（`scope_support` / `inject_scope`）为规格**，本文只给摘要：

- 支持判定不只「有没有可改写的直连规则」：`route.final` 是 `direct` 或缺失也算支持（靠兜底规则生效）；已存在可复用的 `route-local` / 同名选择器也算支持。
- 注入时优先复用主客户端导出的 `route-local`（若其成员是 direct + proxy），否则新建 `veyl-ios-local`；已有同名 tag 时加后缀。
- 只改写「带 `rule_set` 或 domain 条件、`outbound=direct`、`action=route`」的规则；私网、DNS 控制面（`ip_cidr 223.5.5.5/32`）、进程规则保持直连。
- `route.final` 是 `direct` 或缺失时，在规则末尾追加 `{ "outbound": selector }` 兜底；否则保持 `final` 不变。
- 配置不支持时隐藏控件；已连接时走 §4.4 的重启流程（Smart/Global 改的是配置，不能走 `selectOutbound`），失败回退旧配置并报 `SWITCH_FAILED`；未连接时只记偏好（`traffic_scope` 写入配置元数据）。

### 4.6 手动刷新

- 拉取成功 → 保存 → 更新 `node_count` / `last_synced_at`；
- 已连接不热替换整份配置；提示「配置已更新，重连后生效」；
- 401 → `unauthorized`，保留节点与当前隧道，**停止该配置后续的前台自动刷新**；
- 403 → 账户停用，保留旧配置并标记，文案与 401 区分；
- 429 → 按服务端 `Retry-After` 退避，显示「稍后再试」，不当作令牌失效；
- 5xx / 网络失败 → 保留旧配置并标记 `failed`。

### 4.7 前台过期刷新

进入前台时若 `last_synced_at` 超过 60 分钟，尝试刷新一次；后台不承诺定时（iOS 会挂起主 App），与总体设计 §5.4 一致。

---

## 5. 配置装配

与 Android §5 相同：

| 字段 | 处理 |
|---|---|
| `inbounds` | 原样使用服务端 TUN 入站；接入文件导入时，缺 TUN 则补最小 TUN（第一版仅链接，不触发） |
| `dns` / `route` / `rule_set` / `outbounds` / `http_clients` | 原样保留 |
| `experimental` | 丢弃（第一版不需要 Clash API；见 §8.2 的缓存限制） |
| `log` | 设为 `warn`；libbox 日志走平台接口与共享日志文件 |
| Smart/Global | 注入 `veyl-ios-local` 选择器并改写分流规则 |
| 节点切换 | 改写主选择器默认值 |

**必须原样保留的字段**（2026-12-03 评审补充）：`http_clients`、`route.default_http_client`、`route.default_domain_resolver`。规则集下载与 DNS 解析依赖它们；移除后规则集下载会退化成默认 HTTP 客户端与解析器，而 `sing-box check` 不会报错，问题要到运行期才出现。

**结构校验**（与 PC `assemble.rs::validate_structure` 一致，第一版没有第二道内核校验）：

- `outbounds` 必须是数组；
- `route.final`、`route.rules[].outbound`、`dns.servers[].detour` 必须指向已有出站；
- **不要求存在非 `direct` 出站**：零节点（只有 `direct` / `block` / `dns`、`final = direct`、无 `dns`）是服务端合法响应，必须通过并保存；连接时才返回 `NO_NODES`（CA-8）；
- 移动端不带 `sing-box check`：结构合法但内核不认的配置会在连接时以 `TUNNEL_START_FAILED` 暴露，登记为已知差异（§14 #22）。

---

## 6. 状态机与事件

```
IDLE
  ├─ connect → INSTALLING_PROFILE（首次；connecting 的子状态）
  │                ├─ 拒绝 → FAILED(VPN_PERMISSION_DENIED)
  │                └─ 允许 → CONNECTING
  ├─ CONNECTING → CONNECTED
  │                └─ 失败/扩展崩溃 → FAILED
  ├─ CONNECTED → DISCONNECTING → IDLE
  ├─ CONNECTED → 用户关闭 VPN（配置仍在）→ IDLE
  ├─ CONNECTED → 用户删除 VPN 配置 → FAILED(VPN_REVOKED)
  └─ FAILED → connect（重试）/ disconnect（回 idle）
```

- **对外状态统一为 Android 五态**：`idle / connecting / connected / disconnecting / failed`。`REQUESTING_PERMISSION`（系统授权中）与 `INSTALLING_PROFILE`（安装/保存 VPN 配置）是 `connecting` 的**子状态**，放在事件的 `substate` 字段，不新增顶层状态；拒绝授权或安装失败直接进 `failed`（`VPN_PERMISSION_DENIED` / `VPN_CONFIG_INVALID`），事件形状与 Android §6 一致。
- **`substate` 枚举**：`substate: "requesting_permission" | "installing_profile"`（小写，与 `state` 的取值惯例一致），**仅在 `state = "connecting"` 时出现**，进入其它状态后不再携带。
- `NEVPNStatus = disconnected` 且配置仍在 → `idle`；配置已被删除 → `failed(VPN_REVOKED)`（§4.3）。
- `NEVPNStatus.reasserting` 映射为 `CONNECTING`；
- **分层约定**：
  - `NEVPNStatus` 是生命周期真源：`invalid / disconnected / connecting / connected / disconnecting`；
  - 扩展在 App Group 写 `tunnel-status.json`（原子写）回报 `starting / ready / failed`、当前节点、`since` 与首条错误；启动时先清空；
  - 主 App 在 `NEVPNStatusDidChange`、前台恢复、以及 `CONNECTING` 期间读取状态文件（500 ms 轮询）；扩展在 `starting` 阶段每 2 s 更新 `updated_at`；
  - `NEVPNStatus = connected` 且扩展 `ready` 才算 `CONNECTED`；`CONNECTING` 最多等 60 s，仍无 `ready` → `FAILED(TUNNEL_START_TIMEOUT)`，并请求停止隧道；
  - 扩展报 `failed` 时以其错误为准，即使 NE 仍短暂显示 connected；
  - 扩展在 `ready` 状态下每 30 s 更新一次心跳。判 `TUNNEL_LOST` 前先排除挂起误判：App 回到前台时若 `updated_at` 已过期，**先等一个心跳周期（≥30 s）或主动触发一次探活**（重读状态文件 + 查询 `NEVPNStatus`），仍为 `connected` 且心跳不更新才转 `FAILED(TUNNEL_LOST)`；后台/锁屏时扩展心跳是否继续是 I0/I1 确认项（§14 #23）；
- Rust/React 不自行推断状态，只消费 Swift 插件合成后的事件；
- 事件载荷与 Android 相同（§6），不包含配置、令牌、节点地址；`node` 只放展示名，含 `.` / `:` 的 tag（可能是主机名或 IP）统一下发打码后的文案。

状态文件格式：

```json
{
  "phase": "starting|ready|failed",
  "profileId": "…",
  "node": "节点名或 null",
  "since": "2026-12-02T12:00:00Z",
  "updated_at": "2026-12-02T12:00:01Z",
  "error": { "code": "TUNNEL_START_FAILED", "message": "…", "reason": "…", "hint": "…" }
}
```

---

## 7. 存储与密钥

| 数据 | 位置 | 保护 |
|---|---|---|
| 配置元数据 | App 沙盒 `Library/Application Support/veyl/profiles.json` | Data Protection `completeUntilFirstUserAuthentication`；排除 iCloud 备份 |
| 原始配置 | 沙盒 `Library/Application Support/veyl/profiles/<id>/profile.json` | 含节点凭据，仅 App 可读；同上保护与备份排除 |
| 偏好（`selected_node` / `traffic_scope`） | 随配置元数据存 `profiles.json` | 未连接时也要能显示用户选过的节点与分流 |
| 扩展交接配置 | App Group `Library/veyl/config.json`（1.0.4 及更早为组根 `veyl/config.json`，App 写入或扩展读取时自动迁移） | 原子写；`completeUntilFirstUserAuthentication`，供扩展在锁屏后读取；排除备份 |
| 订阅链接 | Keychain（service = `org.dessage.veyl.ios`，account = profile id） | 默认 access group，不申请 `keychain-access-groups`；`kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`；不进 App Group |
| 日志 | 沙盒 `Library/Logs/veyl/` + App Group `veyl/logs/` | 轮转、打码；扩展日志写 App Group 供主 App 读取 |

- App 不开启 iCloud 备份同步配置与令牌（`isExcludedFromBackup`）。
- 断开后是否删除 App Group 配置：**保留最近一次**，方便快速重连；主 App 连接前会覆盖写入。若安全评审要求，可在断开时删除，代价是下次连接重新写。
- **重装**：iOS 删除 App 会带走沙盒与 App Group，但 Keychain 条目可能保留。首次启动若 `profiles.json` 为空而 Keychain 里还有本 service 的条目，按 service 枚举并清理，避免旧令牌被新配置误用；真机清单加一次「删除→重装」。
- 主 App 只用默认 Keychain access group，不申请 `keychain-access-groups`；扩展不读取 Keychain、不拉订阅、不接触令牌；扩展进程的网络流量只来自 libbox 自身（连接节点、下载远端规则集），不代主 App 发起任何请求（§8.2）。

---

## 8. Network Extension

### 8.1 VPN 配置安装

- 首次连接：`NETunnelProviderManager` 加载已有配置；没有则新建：
  - `NETunnelProviderProtocol.providerBundleIdentifier` = 扩展 id；
  - `serverAddress` 用占位值（如 `veyl`），真实节点在配置里；
  - `providerConfiguration` 只放 `profileId` 与非敏感版本号；
  - `localizedDescription` = `veyl`。
- `saveToPreferences` 是首次授权弹窗的触发点：用户允许/拒绝都通过 save 的回调返回，**必须在回调成功之后才 `startVPNTunnel`**；拒绝时失败并保留可重试状态，不能先启动再等授权。真机确认项（§14 #21）。
- 不启用 `onDemandRules`、`includeAllNetworks`、`excludeLocalNetworks`（第一版）。

### 8.2 扩展启动

- `NEPacketTunnelProvider.startTunnel`：
  1. 从 App Group 读 `config.json`；
  2. 实现 libbox `PlatformInterface`（预期接口，名称以锁定版本为准）：
     - `openTun(options)`：根据 libbox 给出的地址、路由、DNS、MTU 构造 `NEPacketTunnelNetworkSettings`，`setTunnelNetworkSettings` 后返回由 `NEPacketTunnelFlow` 承载的 TunConn；
     - 日志、工作目录、接口监测按需实现，参照官方 SFI（sing-box for iOS）的扩展实现；
  3. `libbox.Setup(...)` → `NewService(config, platform)` → `start()`；
  4. 成功后保持运行并每 30 s 更新状态文件心跳；失败写 `failed` 状态后 `cancelTunnelWithError`。
- **远端规则集**：profile 里的 `rule_set` 是远程引用，libbox 在扩展内下载，这是扩展唯一的对外请求来源。下载失败或超时 → `RULE_SET_DOWNLOAD_FAILED`（对齐 CA-12：可见失败，不静默全局），写状态文件后停止隧道；冷启动耗时在 I0 实测，弱网下的等待与超时策略按实测调整。
- **已知限制（2026-12-03）**：第一版丢弃 `experimental`，因此也不启用 `cache_file`；规则集与部分内核状态没有持久缓存，每次冷启动都要重新下载/解析。弱网下这直接影响首连耗时（CA-12）。若 I1 实测不可接受，再评估只保留 `experimental.cache_file` 的最小注入。
- `stopTunnel`：`service.close()` → 清理 → `cancelTunnelWithError(nil)`。
- 扩展内存有限：不在扩展里保留配置副本以外的数据；规则集加载后的峰值在 I0/I1 真机测量。

### 8.3 进程与系统约束

- 主 App 被挂起/回收：扩展继续运行，隧道不断；状态在主 App 下次前台时读取 `NEVPNStatus`。
- 扩展崩溃：系统是否重启取决于 on-demand（第一版不启用）；未重启则隧道断开，App 上报失败。
- 用户关闭 VPN（配置仍在）：隧道断开，状态回 `IDLE`，不报错；
- 用户删除 VPN 配置：`VPN_REVOKED`，App 清理本地连接状态，不自动重装，用户再点连接时重新安装；
- 扩展被系统挂起/回收：心跳停止但 `NEVPNStatus` 可能仍为 connected，按 §6 的「先等心跳或探活，再判 `TUNNEL_LOST`」处理。
- Always-on / Lockdown 第一版不支持。

---

## 9. 订阅拉取

与 Android 相同（总体设计 §6.2）：`GET /v1/mobile/profile`、Basic 认证、10s/20s、512 KiB、不跟随重定向；同一配置同时只允许一个拉取。

- 401 → `unauthorized`（停止该配置的前台自动刷新，保持当前隧道）；403 → 账户停用；429 → 按服务端 `Retry-After` 退避；5xx / 网络 → `failed`，保留旧配置；
- **隧道运行时主 App 的订阅拉取会经节点出网**：libbox 接管路由后，主 App 的请求同样走 TUN，与 Android §8.2 同口径；第一版不把控制面 socket 绑定物理网卡，也不做 `protect` 等价处理。若实测控制面在隧道内不可达，再单独评估；断网恢复后拉取失败按普通 `NETWORK` 处理，不影响既有隧道。

---

## 10. 错误与日志

| code | 触发 | 界面提示方向 |
|---|---|---|
| `VPN_PERMISSION_DENIED` | 用户拒绝 VPN 配置授权 | 系统设置里允许，或重试 |
| `VPN_CONFIG_INVALID` | 安装/保存 VPN 配置失败 | 重试；反复失败提示重启 App |
| `VPN_REVOKED` | 系统删除/关闭 VPN | 已断开，重新连接 |
| `TUNNEL_START_FAILED` | 扩展/libbox 启动失败 | 附系统错误码或内核首条错误 |
| `TUNNEL_START_TIMEOUT` | 60 s 内未就绪 | 重试；弱网下稍后 |
| `TUNNEL_LOST` | 已连接但扩展失联 | 重新连接 |
| `RULE_SET_DOWNLOAD_FAILED` | 远端规则集下载失败 | 可见失败，检查网络后重试 |
| `CONFIG_INVALID` | 结构校验失败 | 重新导入 |
| `NO_NODES` | 零节点 | 刷新/回桌面检查 |
| `TOKEN_INVALID` | 401 | 重新粘贴链接 |
| `NETWORK` | 拉取失败 | 保留旧配置，重试 |
| `SWITCH_FAILED` | 节点/分流切换后启动失败 | 恢复原选择或重试 |

日志：

- 主 App 日志写沙盒；扩展日志写 App Group 的 `Logs/`（`os_log` + 文件双写）；
- 只记事件、状态、错误码；不写完整 URL、令牌、节点地址与密码；
- 内核日志可能含节点地址，设置页提示「仅本机排障」。

---

## 11. 构建与签名

- Tauri 2 iOS：`npm run tauri ios build`（debug/dev）与 CI release；Xcode 工程由 `gen/apple` 生成后手工/脚本添加扩展 target（I0 验证可重复性）。
- libbox：从锁定 tag（与桌面一致，当前 1.14.4）构建 `libbox.xcframework`，**构建参数固定带 `with_gvisor`**（TUN 栈依赖，漏掉会在扩展内启动即失败）；CI 产出并校验 sha256；扩展 target 链接，主 App 不链。
- 签名与分发：
  - 主 App 与扩展各自的 provisioning profile；需要 `com.apple.developer.networking.networkextension = packet-tunnel-provider` entitlement，**向 Apple 申请并等待批准，是关键路径前置**；
  - App Group 与团队前缀一致；**不申请 `keychain-access-groups`**（Keychain 走默认 access group，仅主 App 使用）；
  - App Store Connect 的 Availability **关闭中国区**，其它区域开放；TestFlight 外部测试需要 Beta 审核，排进 I2；
  - 出口合规：VPN/加密功能需在 App Store Connect 填写出口合规信息（I0/I2 核实）。
- GPL：随包附 sing-box LICENSE 与源码获取说明，关于页标注「与上游无关联」；合规结论按总体设计 §9/§13 待法务确认。

---

## 12. 测试与验收

### 12.1 单元

- Rust：与 Android 共用（URL、拉取、存储、scope 注入）；
- Swift：状态映射（NEVPNStatus ↔ 本地状态）、配置写入/读取、Keychain 封装。

### 12.2 真机

- 首次安装 VPN 配置：`saveToPreferences` 弹窗、允许 / 拒绝 / 重复安装；拒绝后重试仍能弹；
- 连接/断开；主 App 杀掉后隧道保持；扩展崩溃后状态；
- CA-3：连接后系统状态栏出现 VPN 标志，**流量计数非 0**，能打开网页；
- 状态合成：NE connected 但扩展未 ready、60 s 超时、心跳过期（TUNNEL_LOST）；
- 前台恢复：后台超过一个心跳周期再回前台，不立即误判 `TUNNEL_LOST`（先等心跳或探活）；
- 远端规则集：首次下载成功、弱网失败可见（CA-12）、冷启动耗时；
- 删除 App 后重装：Keychain 残留清理、VPN 配置与 App Group 清理；
- 节点切换、Smart/Global 切换；
- 手动刷新；401 保留旧配置与隧道；
- 系统设置里关闭 VPN（回 `IDLE`）与删除 VPN 配置（`VPN_REVOKED`）后的恢复；
- 锁屏后扩展仍能运行（配置可读）；
- 低内存/规则集较多时的扩展内存峰值；
- 兼容：最低支持版本、当前最新两个大版本；模拟器只用于开发，不作为验收。Private DNS 类系统设置不在 iOS 适用。

### 12.3 验收映射与平台适用性

| 需求/验收 | iOS 第一版 |
|---|---|
| FR-2 / CA-2 本地文件导入 | 后续版本；第一版仅链接导入 |
| FR-6 配置重名 | 适用：同名用创建时间区分 |
| FR-9 启动自动连接 | 第一版不做（默认关） |
| FR-13 开机自启 | 移动端不适用 |
| FR-14 / FR-15 / FR-16 菜单栏、关窗后台、无主界面形态 | 桌面专属，N/A |
| CA-1 导入 | 适用 |
| CA-3 连接 | 适用，仅验 TUN |
| CA-4 分流 | 适用 |
| CA-5 节点切换 | 适用（热切换，失败回退重启） |
| CA-6 自动更新 | 受限：仅前台过期刷新，不承诺后台定时 |
| CA-7 令牌轮换 | 适用 |
| CA-8 零节点 | 适用 |
| CA-9 退出 | **平台改写**：App 内断开后隧道关闭；杀死 App 不关闭隧道，需在系统设置或 App 内断开 |
| CA-10 断网恢复 | 第一版不承诺自动恢复；真机验「断网恢复后可一键重连」 |
| CA-11 日志 | 适用 |
| CA-12 冷启动规则集 | 适用：扩展内 libbox 下载，失败可见 |
| CA-13 关窗与唤回 | 桌面专属，N/A |

> iOS（M2）的验收以本表为准，不再按「CA 全项通过」表述；桌面专属项在 iOS 上标记 N/A，受限项按表中的替代口径验收。

---

## 13. 里程碑

| 阶段 | 内容 | 出口条件 |
|---|---|---|
| **E0 前置（1–2 周，iOS 先行）** | 申请 NE entitlement、配置 App Group / provisioning、确认 TestFlight 账号与审核路径 | entitlement 批准；真机可安装带扩展的 debug 包 |
| **I0 spike（3–5 天）** | Tauri iOS 主 App + 扩展 target + App Group + libbox；硬编码配置 | 真机连上并上网；确认 libbox TunFlow 契约、扩展内存、规则集冷启动耗时、授权时序 |
| **I1 产品闭环（3–4 周）** | 导入链接、配置列表、连接/断开、节点与 Smart/Global 切换（重启）、手动刷新、状态文件与错误、日志 | I-1…I-7 在真机通过 |
| **I2 加固（1–2 周）** | 扩展崩溃、删除 VPN 配置、锁屏/后台、401、重装、TestFlight 外部测试、GPL 与出口合规 | 真机清单全绿；TestFlight 可分发给内测 |

> 2026-12-03 排期改为 **iOS 先行**：E0 / I0 先启动（NE entitlement 审批是关键路径），Android 随后接入同一套 Rust 模块。三端总顺序见 `client-apps-technical.md` §12 与 `client-apps.md` §9。

---

## 14. 待核实

| # | 事项 | 何时 |
|---|---|---|
| 1 | Network Extension entitlement 申请与审批周期 | I0 前 |
| 2 | libbox 1.14.4 的 iOS `PlatformInterface.openTun` / `NEPacketTunnelFlow` 契约 | I0 |
| 3 | 扩展内存上限与规则集峰值 | I0/I1 |
| 4 | Tauri 2 iOS 工程添加扩展 target 的可重复构建方式 | I0 |
| 5 | App Group 的团队前缀与 entitlement 实际可用性（命名已定，见 §3.2；Keychain 用默认 access group，不申请 `keychain-access-groups`） | I0 |
| 6 | 扩展在锁屏下读取 App Group 配置的文件保护级别 | I0 |
| 7 | NEVPNStatus 在 App 挂起期间的送达与恢复 | I1 |
| 8 | libbox command server 热切（`selectOutbound`）已实现；多节点真机验收见 #24 | 已实现，验收通过（2026-12-03） |
| 9 | App Store 对 VPN 类应用的审核材料与出口合规 | I2 |
| 10 | GPL-3.0 分发合规方式 | 发版前 |
| 11 | 扩展崩溃后是否启用 on-demand 自动恢复 | I2 |
| 12 | iOS 与 Android 的 UI 复用边界 | **已定（2026-12-03）**：只复用 `api/` 钩子、`types.ts`、`i18n/zh.ts` 与纯函数；Android 布局与组件按 Material 3 重做，不复用 iOS 组件与样式 |
| 13 | 开发者账号类型（个人/组织）与团队权限是否满足 NE entitlement 申请 | E0 |
| 14 | libbox xcframework 的架构清单与最低 iOS 版本 | E0 |
| 15 | `gen/apple` 添加扩展 target 的可重复方案（脚本生成 vs 检入工程） | E0 |
| 16 | 远端规则集冷启动耗时与超时阈值（依赖 I0 实测） | I0 |
| 17 | TestFlight 外部测试的 Beta 审核周期与材料清单 | I2 |
| 18 | 共享核心基线：**P0 计划**把 iOS 模块抽到 `crates/veyl-client-core` 并作为基线（当前尚未创建）；PC 修复 `review-2026-12-02` 的 B1/B2/B4/B5/B6 后，以该提交 sha 再同步一次 | P0 / PC 修复后 |
| 19 | 内核假死 / 数据面失效的检测（第一版丢弃 `experimental`，只有扩展心跳，没有内核级健康通道） | I2 |
| 20 | 插件形态（Tauri 插件 crate vs app-local Swift）与 `gen/` 重新生成后的恢复策略 | I0 |
| 21 | 首次「允许 VPN 配置」弹窗是否确由 `saveToPreferences` 触发、拒绝回调的形态与重试路径 | I0 |
| 22 | 移动端没有 `sing-box check` 第二道门：结构合法但内核拒绝的配置只能在连接时以 `TUNNEL_START_FAILED` 暴露（已知差异，第一版接受） | 已知，I0 复测 |
| 23 | 扩展在后台 / 锁屏 / 被系统挂起时心跳是否继续、间隔是否漂移（决定 `TUNNEL_LOST` 判定与前台恢复策略） | I0/I1 |
| 24 | **多节点热切换（`selectOutbound`）**：不断流、不重启 NE；切换后 `tunnel-status.json` 的 `node` 同步；「更快：X · 切换」与「忽略」两条交互；连接中刷新后节点集仍为冻结的旧集合 | **已验证（2026-12-03，iOS 1.0.2，iPhone 11 Pro Max）**：旧金山-cheap ↔ 新加坡双向切换，日志 `selectOutbound proxy -> 旧金山-cheap ok` / `-> 新加坡 ok`，区间内无新的 `tunnel ready`；强杀 App 重开后 hero 仍为新加坡、计时器继续（01:52）；「更快」提示正确（460 ms < 539 ms），「切换节点」入口可见；「忽略」与「连接中刷新后节点集冻结」本次未单独取证 |

---

## 15. 与 Android 的差异

| 项 | Android | iOS |
|---|---|---|
| 隧道宿主 | App 进程内 `VpnService` + libbox | 独立 `NEPacketTunnelProvider` 扩展 + libbox |
| App 被杀 | 前台服务通常随之停止，隧道断开 | 扩展继续运行，隧道保持 |
| 配置交接 | 内存传给 Kotlin 插件 | App Group 文件 + NE providerConfiguration 引用 |
| 状态真源 | VpnService + 服务回报 | `NEVPNStatus` + 扩展回报 |
| 系统授权 | `VpnService.prepare` 系统弹窗 | 安装 VPN 配置时系统弹窗 |
| 令牌存储 | Android Keystore | Keychain（主 App） |
| 分发门槛 | APK 侧载 / Play | TestFlight / App Store（NE entitlement） |
| 平台工作量 | 较低 | 较高（扩展进程、签名、entitlement、审核） |

共享：配置模型、拉取规则、Smart/Global 算法、错误文案；**P0 计划**从 iOS 已测实现抽到 `crates/veyl-client-core`（当前尚未创建），抽取后 iOS 与 Android 共用；PC 修复 B1/B2/B4/B5/B6 后按 sha 再同步。
