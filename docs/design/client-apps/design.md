# 客户端 · 设计

> 依据：`client/pc/src-tauri/src/{commands,fetch,assemble,connection,proxy_runtime,proxy_ports,speed,store,secrets,autosync,lifecycle}.rs`、
> `crates/veyl-client-core/src/{service,store,fetch,assemble,tunnel,bridge,secrets,models,subscription_url}.rs`、
> `client/iOS/src-tauri/{src,plugins/veyl-tunnel,ios/tunnel}`、`client/Android/src-tauri/{src,plugins/veyl-tunnel}`、
> `client/{pc,iOS,Android}/src`；
> 服务端端点与导出格式归「我的服务器」模块「移动端导出」；桌面导出命令 `commands.md` §7.34（2.71.0）。

## 1. 工程形态

- 三个独立工程、三个独立安装包、三个独立数据目录。各自有自己的 `package.json`、`src-tauri`、bundle id 与版本号：

| 端 | 标识 |
|---|---|
| pc | `veyl-cli` / `org.dessage.veyl-cli`（macOS `org.dessage.veyl-cli.macos`，Windows `org.dessage.veyl-cli.windows`） |
| iOS | 主 App `org.dessage.veyl.ios`，扩展 `org.dessage.veyl.ios.tunnel`，App Group `group.org.dessage.veyl.ios` |
| Android | `org.dessage.veyl.android` |

- 仓库内共享两个 crate：
  - `crates/veyl-tun`：PC 与主客户端共用的 TUN 接管、特权通道与状态机；标识（管道、服务名、安装目录、网段、信任根）由各 App 注入 `Identity`，crate 内不用 `env!`。
  - `crates/veyl-client-core`：iOS 与 Android 共用的订阅解析、拉取、存储、装配、隧道状态机与桥接；**不出现 `cfg(target_os)`**，宿主抽象成 `TunnelHost` / `SecretStore` / `MobileBridge`，平台实现放各端插件。
- PC 不走 `veyl-client-core`：它有文件导入、系统代理、托盘与开机自启等桌面能力，实现留在 `client/pc/src-tauri`，与移动端同口径的规则（拉取上限、状态映射、零节点）各自实现并各自测试。
- UI 不复用主客户端：只复制 logo、颜色 / 字号 / 间距 token 与少量 i18n 基建。移动端不套主 App 契约（`docs/contracts/` 只约束主 App 的 UI↔Host）；两端前端与 Rust 之间的命令是**应用内接口**。

## 2. 数据模型

三端元数据大部分同形（落盘 snake_case，前端 DTO snake_case），平台差异在字段注释里标出：

```ts
type Profile = {
  id: string;
  name: string;                 // 订阅默认 "Veyl"，文件取主名
  source:                       // 移动端 DTO 不返回 source
    | { kind: "subscription"; host: string; secret_ref: string }  // pc 无 secret_ref
    | { kind: "file"; path: string; name: string };               // 仅 pc
  node_count: number;
  last_synced_at: number | null;
  sync_state: "ok" | "failed" | "unauthorized" | "never";
  sync_error: string | null;    // 只放固定短语，不含 URL / 响应体
  created_at: number;
  traffic_scope: "smart" | "global";
  // 移动端：
  selected_node: string | null; // 用户选过的 tag，未连接也保留
  // 仅 pc（以下字段不在移动端模型里）：
  kernel_check: "passed" | "unavailable";
  connect_mode: "tun" | "system_proxy";
  current_node: string | null;  // 最近实际使用的 tag；连接成功或切换后写回
};
```

- 令牌不在模型里：`secret_ref` 只是密钥存储的账号键；明文链接只进系统密钥存储。
- 移动端 `ProfileView` **刻意不含 `source`**：主机名与 `secret_ref` 都不出 Rust。
- 落盘：
  - `<data_dir>/profiles.json`：元数据，原子写（临时文件 + rename）；
  - `<data_dir>/profiles/<id>/profile.json`：原始 sing-box JSON，重新装配的唯一来源；
  - pc 另有 `<data_dir>/profiles/<id>/source.sha256`：导入查重用的来源指纹（文件按内容哈希，订阅按「主机 + 令牌」）。
- 密钥：pc 走 `keyring`（macOS Keychain / Windows 凭据管理器）；iOS 走 Keychain（仅主 App）；Android 走 Keystore 加密后落盘。扩展与前台服务不读取令牌；Android 插件与 `VpnService` 同进程同 UID，技术上能读应用私有目录，但服务层不读。

## 3. 订阅拉取

- `GET`，`Authorization: Basic base64("veyl:<token>")`，用户名固定 `veyl`；UA 由各端壳注入（如 `veyl-ios/<版本>`）。
- 连接超时 10 秒、总超时 20 秒；正文上限 512 KiB；**不跟随重定向**（避免把 Authorization 带到别的主机）。
- 移动端解析优先走 DoH（pc 允许但不要求）：向阿里 DoH 的 JSON 接口（`https://223.5.5.5/resolve`，用 IP 直连）查询订阅域名，连接 3 秒；整段解析（A 加可能的 AAAA）总计 4 秒，A 查询失败即回落、不再问 AAAA。拿到地址后用 `resolve_to_addrs` 钉住，SNI 与证书仍按域名。DoH 失败回落系统解析；只解析订阅域名，不接管全局 DNS。
- 传输层失败（超时、连不上、连接中断）允许在同一轮内重试，总共最多尝试 3 次（含首次，即最多重试 2 次；重试前分别等 0.5s、1s），每次尝试仍受上面的超时约束；401/403/429/5xx/结构非法都是服务端的确定答复，不重试。重试复用 DoH 给出的地址，不重复查询。
- 移动端整轮（DoH + 所有尝试）上限 30 秒，到点按超时收尾（保留最近一次失败原因），界面上不能无限转圈。
- 状态映射（返回结构化结果，不抛裸错误）：

| 情况 | 结果 | 行为 |
|---|---|---|
| 2xx | `Ok(body)` | 解析、校验、保存 |
| 401 | `Unauthorized` | `sync_state = unauthorized`，停止自动刷新，保留旧配置与当前隧道 |
| 403 | `Forbidden` | 同上，文案区分「账户已停用」 |
| 429 | `RateLimited { retry_after }` | 标记失败；`retry_after` 只进入用户可见文案，自动重试仍按固定节奏（见下） |
| 5xx / 网络 / 超时 | `Failed(SyncError)` | 标记失败，保留旧配置 |
| 结构非法 | `InvalidConfig` | 保留旧配置，标记失败 |

- 同一配置的并发刷新单飞：后到的调用复用进行中的结果。
- 自动更新节奏：pc 启动后 3 秒一次、之后每 60 分钟；iOS 只在前台、只刷当前配置，且距上次成功同步 ≥60 分钟；Android 手动刷新 + 前台自动刷新：前台每 60 秒检查，距上次成功 ≥60 分钟且状态不是 `unauthorized` / `never` 时刷新当前配置，同一 `id + last_synced_at` 只尝试一次；没有后台刷新。
- `retry_after` 只用于文案（「请求过于频繁，N 秒后重试」），没有调度消费者；触发后的下一次重试仍走上一条的固定节奏。
- 拉取成功后**先保存，下次连接生效**；运行中不整份热替换配置（节点热切只改 selector）。

## 4. 配置装配

### 4.1 pc

输入是服务端 profile 或本地文件，输出运行时配置：

| 字段 | 处理 |
|---|---|
| `outbounds` / `dns` / `route` / `rule_set` / `http_clients` | 原样保留 |
| `route`（仅 Windows TUN） | 在 transport 规则之后、分流规则之前插 `{"ip_version": 6, "action": "reject"}`；注入失败按 `CONFIG_INVALID` 拒绝，不放行 |
| `inbounds` | 重写为单个 TUN：专属网段（Windows 另分配 IPv6 ULA）、`stack: "gvisor"`、`mtu: 9000`、`auto_route: true`、DNS 劫持；Windows 幂等合并固定 IPv6 排除项 |
| `experimental` | 丢弃服务端值，注入自己的 `clash_api`（127.0.0.1 + 动态端口 + 随机 secret）；Proxy 模式另建 mixed 入站 |
| `log` | 统一 `{"level":"warn","timestamp":true}`，写应用私有目录 |

- 两道校验：结构校验（`outbounds` 数组、`route.final` / 规则 outbound / DNS detour 指向存在）；随包内核 `sing-box check`。零节点不在这里拒绝，连接时返回 `NO_NODES`。
- Proxy 模式端口：mixed 固定段 `17890–17899`，Clash 控制口 `15000–25000` 随机试探且避开 mixed 段。

### 4.2 iOS / Android

- 原样保留服务端 profile 的 `inbounds` / `dns` / `route`（与官方客户端同构）；**丢弃 `experimental`**，`log` 固定为 `{"level":"warn"}`。
- 流量范围不是只改默认出站：注入（或复用）一个本地 `selector`（direct + proxy），把可改写的 direct 规则出站换成它；`route.final` 指向 direct 或缺失时补一条兜底规则。没有可改写规则时智能与全局等价。`global` 与 `smart` 的差别只在这个 selector 的默认值。
- 节点选择改写主 selector 的默认节点（`selected_node`）；tag 不在配置里时保持模板默认，不阻断连接。
- 第一版只有链接导入，所以不存在「自备配置缺 TUN 入站」；文件导入启用后按服务端模板补最小 TUN 入站，否则会「已连接但流量为 0」。
- 移动端只有结构校验一道门，没有 `sing-box check`；结构合法但内核不认的配置在连接时以 `TUNNEL_START_FAILED` 暴露。

## 5. 隧道

### 5.1 pc

- TUN：随包 sing-box 子进程 + 特权通道（macOS helper / Windows LocalSystem 服务）；就绪判定 = 进程存活 + Clash API `GET /version` 200（回包后的探测窗口 macOS ≤15 秒、Windows ≤30 秒）。Windows 的 `start` 回复在服务端已等过跨进程 Wintun 适配器锁与内核就绪（回复预算 90 秒，见 `docs/contracts/tun-backend.md` §1.3）。
- Proxy：当前用户跑随包内核，设置系统代理；备份原代理与 PAC，断开时还原并校验。
- 断开：停进程 → 还原 DNS / 路由 / 系统代理 → 校验；进程异常退出转 `failed`，下次启动做残留清理。
- 节点切换：Clash API `PUT /proxies/<selector>` 热切，不重启；未连接只改本地选择。

### 5.2 移动端（共用状态机）

- 状态：`idle → connecting → connected → disconnecting → idle`，失败进 `failed`；`connecting` 可带子状态 `requesting_permission` / `installing_profile` / `starting_service`。
- 错误码（wire）：`unsupported` / `invalid_state` / `start_failed` / `stop_failed` / `switch_failed` / `VPN_PERMISSION_DENIED`（Android 专属：首次连接拒绝系统 VPN 授权，宿主经 bridge 透传；全大写是该组唯一例外）；命令层另映射 `NOT_READY` / `TIMEOUT` / `URLTEST_FAILED`。
- Android：Kotlin `VpnService` + libbox AAR；系统授权 → `startForeground` 常驻通知 → libbox 启动；状态经 channel / 事件回传。进程被杀不自动重连。
- iOS：主 App 写 `Library/veyl/config.json` 到 App Group（1.0.4 及更早写在组根 `veyl/config.json`，App 写入或扩展读取时自动迁移到新位置），`NEVPNManager` 启动扩展；扩展只做 libbox 宿主，写 `veyl/tunnel-status.json`（starting 2 秒刷新、ready 30 秒心跳、原子写）。就绪是**双层**：`NEVPNStatus = connected` 且扩展 `ready`；状态文件还要属于当前 profile 且足够新。
- 同步成功后**暂存配置**：刷新的是当前活动配置时，用最新 body 重新装配（流量范围 + 选中节点）并交宿主持久化，当前未连接也照做；运行中的隧道与运行配置不动，暂存失败静默，不影响同步结果。
- 暂存是给系统侧恢复用的：Android always-on 会在系统侧重新拉起服务，iOS 在扩展进程被系统重启时会重读 App Group 的信封（扩展重启后它是唯一配置来源）；以前落盘的只是手动连接那一刻的配置，服务端改了分流规则后恢复仍用旧规则（Apple 域名 502 的根因之一）。
- 只在同步成功后暂存；应用启动时不按 `profileId` / `last_synced_at` 校验后再重新装配。
- 节点切换：优先 `selectOutbound` 热切；失败回退「改写 selector 默认 + stop → start」，回退成功不写偏好。

### 5.3 状态对账（以服务端快照为准）

三端的「UI 连接状态」都不能由**自己发起的动作**单方面维持；它必须能被服务端确认的状态纠正。共同规则：

- **服务端快照是唯一事实源**：pc 的 TUN 以特权组件 `status` 快照为准（`docs/contracts/tun-backend.md` §2），移动端以隧道扩展 / `VpnService` 的状态回传为准。IPC 失败、问不到不等于断开；后端确认在跑时，本地显示「未连接」也必须纠正。
- **对账时机**：应用启动；收到运行时 `crash` / 异常事件；UI 认为自己连着时每 5–10 秒一次轻量查询（空闲且过了恢复窗口不查，避免常态开销）；读取失败恢复后的 60 秒内强制全量对账。发现分叉时以服务端为准修正 UI（连接中 → 断开；断开展示 → 纠正为连接态）。
- **不引入第二份可写状态**：修正只发生在状态派生 / 同步层（pc 的 `ConnectionManager::reconcile`、主应用 `useVpnSession.reconcile` + `RuntimeAuthority`），UI 只订阅事件与快照。
- **pc 的进程侧兜底**：`TunSession` 自己发现后端消失时通过状态观察者回调（veyl-cli 与主应用都必须安装，并进同一条 `connection-changed` / `runtime-state-changed` 流）；veyl-cli 另有 5 秒健康循环，窗口隐藏、webview 定时器被节流时也照样对账。并发首次 `status` 由会话内锁串行化，输家不得把「在跑」报成未连接。

## 6. 测速与实时速率

- 延迟只走内核：pc 用 Clash `GET /proxies/{tag}/delay`（3 秒探测超时、6 秒请求超时、失败隔 1 秒重试一次）；iOS 由扩展、Android 由插件经 libbox command client 执行 URLTest，结果经 `speedChannel` 推送。
- Android 的 URLTest、热切换与测速快照已入 main；A1-7 与 A1-8 主路径已于 2026-12-04 真机走查（`client/docs/android-plan.md`「A1-9a 真机验收记录」），热切换出口 IP 变化与授权拒绝等边界项待验，未发版。
- 结果三态：`ok` / `unreachable` / `untested`；无延迟数值不算可达。
- 冷启动快照：iOS 把上次结果写 App Group 的 `speeds.json`，Android 写应用私有目录的同名文件；前端先显示缓存并标 `from_cache`。
- 实时速率：轮询控制口 `/connections` 的累计字节，两次采样差值除以时间；pc 2 秒采样。

## 7. 失败路径

| 情况 | 用户可见 | 允许的动作 |
|---|---|---|
| 401 / 令牌轮换 | 「链接已失效」，配置保留但不可更新；隧道保持到用户断开 | pc 在配置的「编辑信息」里换链接（名称与连接偏好保留）/ 重新导入（会多出一条，需手动删旧的）/ 删除配置；移动端重新导入 |
| 403 | 「账户已停用」 | 同上 |
| 429 | 「请求过于频繁，N 秒后重试」 | 等待 / 手动重试 |
| 网络失败 | 「上次同步失败」，旧配置可用 | 重试 / 继续用旧配置 |
| 配置非法 | 拒绝导入，显示结构校验或内核的第一条错误 | 重新导入 |
| 零节点 | 连接按钮不可用，说明没有可用节点 | 刷新 / 回桌面检查服务器 |
| 特权 / 服务未就绪（pc） | 连接失败，给授权或安装服务入口 | 处理后重试 |
| VPN 授权被拒（移动端） | 说明是权限问题，不是网络故障 | 去系统设置 |
| 扩展 / 服务启动失败 | 显示系统错误码 | 重试 / 在系统设置关闭 VPN |

## 8. 存储与生命周期

- pc：配置 JSON 在应用支持目录（Windows `%APPDATA%\veyl-cli`），令牌在系统密钥存储；关窗只隐藏，显式退出先断开；开机自启 macOS 用包内 LaunchAgent，Windows 写 `HKCU\...\Run`。
- iOS：元数据与 profile 在应用沙盒；App Group 只放配置信封、隧道状态、测速缓存，扩展不接触令牌；杀死主 App 不关闭隧道。
- Android：元数据与 profile 在应用私有目录，令牌经 Keystore 加密；连接期间前台服务常驻，停止服务即断开。

## 9. 构建与签名（入口）

- pc：`client/pc/scripts/dev.sh`（开发，自动挑 Developer ID）、`client/pc/scripts/release-dmg.sh`（DMG）；打包脚本把 helper、代理看门狗、LaunchDaemon / LaunchAgent 与随包 runtime 装进包并按嵌套顺序签名。Windows 走 NSIS `currentUser`，首次 TUN 提权安装服务。
- iOS：`client/iOS/scripts/build-libbox.sh` 产出 `Libbox.xcframework`（sing-box v1.14.4），`client/iOS/scripts/regen-ios-project.sh` 从 `client/iOS/src-tauri/ios/project.yml` 生成 Xcode 工程；签名团队唯一来源是 `tauri.conf.json` 的 `bundle.iOS.developmentTeam`。
- Android：`client/Android/scripts/build-libbox-android.sh` 产出 `libbox.aar`（不入库），`npx tauri android init` 生成工程，gradle 构建 APK / AAB。
- 三端内核版本锁定与桌面一致；客户端不单独升级内核，随 App 版本发布。

## 10. 关键不变量

1. 令牌与完整 URL 不进日志、事件、状态文件、界面文本；日志里统一打码。
2. `profiles.json` 不含 URL / 令牌；移动端 DTO 不返回 `source`。
3. 含 `.` / `:` 的节点名在界面与状态里打码为 `***`。
4. 401 / 403 只停更新，不清配置、不断当前隧道。
5. 导入先拉取校验后落库；失败回滚密钥与目录。
6. 零节点导入可过、连接必失败，不建假 VPN。
7. 同一配置同一时刻只有一次拉取；同一条配置同一时刻只有一次连接操作。
8. 三端不共享运行时状态；两套 TUN 只保证标识与网段隔离。
