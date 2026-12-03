# 抽取 proxy 原语层为共享 crate `veyl-proxy`（设计）

日期：2026-12-03
范围：新建 `crates/veyl-proxy`、`src-tauri`（主客户端）、`client/pc/src-tauri`（veyl-cli）

修订记录：
- 2026-12-03 第一轮（独立评审）：看门狗注册各端保留、端口段统一由 identity 持有、行为变化清单补上残留清理
- 2026-12-03 第二轮：主客户端 Windows Proxy 确认为**待补的缺口**（见末节），据此把 Windows 看门狗拉起并入 crate

## 背景

TUN 与提权层此前已抽成 `crates/veyl-tun`，两个 APP 共享。**系统代理（proxy）层没有**：
它是 veyl-cli 落地时（`cc312194`，2026-11-30）从主客户端 `src-tauri/src/proxy/` 复制移植的，
此后各自演进。本次核查的实测现状：

```
文件                 主客户端   CLI     差异
mod.rs                1083     546     大（控制器）
backup.rs              217       -     主独有（SQLite proxy_backup 表）
guard.rs               445     445     0（逐字节相同）
recovery.rs             86      86     0（逐字节相同）
lease.rs               464     494     42 行
macos_wire.rs          404     637     233 行
macos.rs                35      55     trait 实现 vs 自由函数
windows.rs              46      40     主为薄壳，包共享 crate；CLI 包自己的 wire
windows_wire.rs          -     237     CLI 独有
guard_launch.rs        235     165     注册机制不同（见约束）
guard_launch_win.rs      -      94     CLI 独有
```

### 关键发现：分叉的方向与预期相反

**不是 veyl-cli 落后，而是它已经跑到主客户端前面**：

| 能力 | 主客户端 | veyl-cli |
|---|---|---|
| PAC（自动代理）处理 | 全仓 0 处 | `macos_wire.rs` 35 处 + `windows_wire.rs` 4 处 |
| 残留系统代理清理（`clear_stale_endpoints`） | 无此函数 | 有 |
| 租约锁（Windows） | stub：`Err(Unsupported, "flock is not available on this platform")` | 真实现 `LockFileEx` |
| Windows 看门狗拉起 | 无 | `guard_launch_win.rs` |

PAC 优先于手动代理，不临时关掉的话，界面显示「已连接」而流量不走代理——这是真实的用户可见故障。

**现成的重复**：Windows 注册表读写在共享 crate 里已经有一份（`crates/veyl-tun/src/windows/proxy.rs`，220 行），
主客户端 `proxy/windows.rs` 只是包它的薄壳；veyl-cli 却又另写了 `windows_wire.rs`。且该共享模块
在 `veyl-tun` 内部**没有任何使用方**（`veyl-service --uninstall` 那条注释与现状不符）。

所以「抽取」的真实含义是：**把 veyl-cli 已经更完整的那份提上来，两端共用**——
顺带修掉主客户端的 PAC 缺失、残留清理、Windows 租约与看门狗。代价是**主客户端行为会变**，
不再是 M0 抽取 `veyl-tun` 时那种「零行为变化」。

## 目标

- 系统代理的**读写、还原判定、崩溃恢复**三件事，两端只有一份实现。
- 两端继续用各自的身份（数据目录、LaunchAgent 标签、看门狗二进制名、端口段）并存不互扰。
- 消除 Windows 注册表实现的现有重复。
- **补齐主客户端 Windows 的 Proxy 模式**（现状是连不上，见末节）。
- 抽取本身不改变 veyl-cli 的行为；主客户端的行为变化逐条列明并验收（见「主客户端行为变化清单」）。

## 非目标

- 不动控制器（`mod.rs`）的连接状态机与错误类型——**唯一例外**是端口段取值来源（见下）。
- 不动备份存储：主客户端继续用 SQLite `proxy_backup` 表，veyl-cli 继续用租约文件。
- 不动 **macOS** 看门狗的注册机制（见约束 5）。
- 不做 TUN 层的进一步改动（已由 `veyl-tun` 覆盖）。

## 反目标

- **看门狗二进制被拖重**：它是常驻小进程，绝不能链 Tauri，也不该把 `veyl-tun` 的依赖树
  （`zstd` / `tar` / `objc2` / `block2` …）拖进来。抽取后看门狗的体积必须有硬门槛（见验收）。
- **任何身份值有默认回退**：照 `veyl_tun::identity` 的既定原则，漏注入必须编译期或启动期失败，
  不能静默用上另一个 APP 的标签。
- 把「两端应用层的真实差异」硬合（备份存储、错误类型、macOS 看门狗注册机制）。

## 约束

1. 看门狗二进制的运行时代码必须自包含（现用 `#[path]` 直接引源码）。
2. 存活判据是租约文件上的进程锁（Unix `flock` / Windows `LockFileEx`），
   **App 与看门狗必须用同一份实现**。
3. 新 crate 不依赖 `veyl-tun`（理由见反目标）。
4. 抽取期间不改实现、不调格式；阶段 1、3、4 对 veyl-cli 应做到零行为变化。
5. **macOS 看门狗的注册机制两端不同，不能统一**：
   - 主客户端走 `SMAppService.agent`（`veyl_tun::privilege::agent`，依赖 `objc2-service-management`），
     plist 静态打进 App 包（`Contents/Library/LaunchAgents/`，`BundleProgram` 相对路径），
     归属随 App、需用户在「登录项与扩展」批准，`registration_status()` 喂给 `tools/services.rs` 的 AI 工具；
   - veyl-cli 走运行时 `format!` 拼 plist 写 `~/Library/LaunchAgents` + `launchctl bootstrap`。
   统一到任一方都会改变另一方的注册归属与批准流程，超出本设计的承诺范围。
   注意这条只约束 **macOS**；Windows 没有这个分叉（见边界）。

## 方案

- **A. 全量抽 `crates/veyl-proxy`**：连控制器一起搬。与 `veyl-tun` 对称，但要求主客户端
  交出 SQLite 备份与 `RuntimeError` 映射，改动面最大，且把应用层差异塞进 crate。
- **B. 只抽原语层（选定）**：搬 `wire`（`macos_wire` / `windows_wire`）、`lease`、`guard`、
  `recovery`、看门狗主循环、Windows 拉起，**不含控制器、备份存储、macOS 注册**。
  风险最大的那部分全部共享；主客户端的 SQLite 与错误类型一行不动。
- **C. 不抽**：只加语义对齐的契约测试。最省事，但漂移照旧。

选 **B**：抽取的价值几乎全在「系统代理怎么读写 / 怎么还原 / 崩了怎么恢复」这一层，
正好是 `guard` / `recovery` / `lease` / `wire` 几个文件——它们要么逐字节相同，要么就是 veyl-cli 领先的部分。

## 设计（B）

### 边界

**进 crate**：

| 模块 | 取自 | 说明 |
|---|---|---|
| `lease` | veyl-cli 那份 | 含真 Windows `LockFileEx`；主客户端切过来即修好 Windows 租约 |
| `recovery` | 任一份（逐字节相同） | 纯判定，零依赖 |
| `guard` | 任一份（逐字节相同） | 含 `GuardBackend` trait，单步判定逻辑 |
| `wire::macos` | veyl-cli 那份 | 含 PAC；`networksetup` 读写原语 |
| `wire::windows` | veyl-cli 那份 | 含 PAC；注册表读写，**取代** `veyl_tun::windows::proxy` |
| `guard_run` | 两份合并 | 看门狗主循环与单实例锁（现散在两端 `bin/*/run.rs`） |
| `guard_launch_win` | veyl-cli 那份 | Windows 的拉起（detached 进程 + 登录 `RunOnce`）——**主客户端要从无到有**，两份没有分叉的必要 |

**留原地**：

- `mod.rs`（`ProxyController`）——两端的连接编排各自保留；**只允许改端口段取值来源**（见下）。
- `backup.rs`——主客户端的 SQLite 备份。
- `macos.rs` / `windows.rs`——两端各自的 `PlatformProxy` trait 适配薄壳（35–46 行），
  内部调用 crate 暴露的自由函数。
- `guard_launch.rs`（**macOS 注册**）——留在各端（约束 5）。主客户端继续用
  `veyl_tun::privilege::agent` 与包内静态 plist；veyl-cli 继续用运行时拼 + `launchctl`。
- `veyl_tun::windows::proxy`——在 `veyl-tun` 内无使用方，改为两端统一走本 crate 后删除；
  若届时有使用方，改为从 `veyl-proxy` 重导出。

### 身份参数化

新建 `veyl_proxy::identity`，形态照 `veyl_tun::identity`（`OnceLock` + `install()`，无回退）：

| 字段 | 主客户端 | veyl-cli | 用途 |
|---|---|---|---|
| `data_dir_name` | `.veyl` | `.veyl-cli` | 租约与恢复报告的位置 |
| `mixed_port_range` | `7890..=7899` | `17890..=17899` | 读写与残留清理的作用域 |
| `guard_binary_name` | `veyl-proxy-guard` | `veyl-cli-proxy-guard` | Windows 拉起要按名找可执行文件 |
| `guard_runonce_value` | `VeylProxyGuard` | `veyl-cli-proxy-guard` | Windows 登录自愈的注册值名 |

macOS 的 launchd 标签 / plist 名**不进 crate**——它们只被各端自己的 `guard_launch` 使用。

### 端口段的唯一来源

现状：veyl-cli 的控制器（`proxy/mod.rs`）有 3 处、`windows_wire.rs` 有 1 处引用
`crate::proxy_ports::MIXED_PORT_RANGE`；主客户端没有 `proxy_ports` 模块。

决定：**crate 通过 `identity` 持有端口段这一唯一来源**，veyl-cli 控制器那 3 处改为读 identity
（`windows_wire` 那处随文件进 crate，天然改掉）。这是「不动控制器」的**唯一例外**，
一次性小改，仍属零行为变化（取值不变）。veyl-cli 的 `proxy_ports.rs` 可保留为对 identity 的转发。

### 看门狗二进制的接线改造

现在两端都用 `#[path]` 把源码引进来（为的是不链 Tauri）。抽成 crate 后：

- 看门狗二进制改为**正常依赖 `veyl-proxy`**（它本身不链 Tauri，体积可控），去掉 `#[path]` hack；
- 主循环与单实例锁移进 crate（`guard_run`），二进制退化成「注入身份 + 调 `run()`」的壳，
  与 `veyl-cli-service` / `veyl-helper` 的形态一致；
- 二进制名与各端 **macOS** 注册逻辑保持不变。

### 分阶段

每阶段独立评审、独立验证，前一阶段通过再开下一阶段（沿用本仓既定的派活规矩）。

1. **建 crate + 搬共同件**：`recovery` / `guard` / `lease` 三个纯件 + 身份骨架。
   两端切过去，**零行为变化**。
2. **搬 wire 层并对齐语义**：`macos_wire` / `windows_wire` 采用 veyl-cli 那份。
   此阶段**引入主客户端行为变化**——见「主客户端行为变化清单」，单独真机回归。
3. **收编 Windows 重复 + 补齐主客户端 Windows Proxy**：删 `veyl_tun::windows::proxy`，
   主客户端 `proxy/windows.rs` 改指本 crate；`guard_launch_win` 进 crate 并由主客户端接上，
   让 Windows 上的 Proxy 模式真正可用。
4. **看门狗主循环进 crate**：两端 `run.rs` 收进 crate，二进制变壳；**macOS** 注册逻辑留在各端不动。

### 主客户端行为变化清单（阶段 2/3 引入，逐条验收）

1. 连接期间临时关掉 PAC，断开原样还回；
2. 补上残留系统代理清理（`clear_stale_endpoints`，只清自己写进去的端口段）；
3. Windows 租约锁从 stub 变为真实现（`LockFileEx`）；
4. **Windows 上 Proxy 模式从「连不上」变为可用**（现状：`enable()` 取租约锁即失败，
   报「获取代理租约锁失败：flock is not available on this platform」）。

### 验收

- 主客户端：`cargo test` 全绿 + 桌面真机——TUN 与 Proxy 连接 / 断开还原 / 公司代理原样还回 /
  崩溃恢复 / 上述四条行为变化各验一遍（含 PAC 场景：连接前手工开 PAC → 连接期间被关掉 → 断开原样还回）。
- veyl-cli：`cargo test` 全绿 + macOS 真机照 `client/pc/docs/macos-verification.md` §3（C1–C5）。
- 看门狗体积门槛：两个 guard 二进制**不链 Tauri**（`otool -L` 检查无 `veyl_lib` / Tauri 框架），
  体积与改造前同量级。
- Windows：`scripts/check-windows.sh` 的交叉编译检查；主客户端与 veyl-cli 各按
  `client/pc/docs/windows-verification.md` 跑真机（主客户端 Windows Proxy 为新增能力，需新增验收项）。
- 阶段 1、4 在 veyl-cli 侧零行为变化。

## 遗留数据

主客户端 Windows 的 Proxy 从未成功过（`apply()` 在取锁失败之后，从没执行），
所以**不存在「已生效但结构不同的在途 Windows 备份」**，迁移风险基本为零。
但仍需处理两点：`proxy_backup` 表里可能有 `capture()` 阶段写入的残留行（恢复判定会走
`LeftAlone`，不会误改用户设置，确认即可）；旧的 `veyl_tun::windows::proxy::WinPayload`
（含 `proxy_override`）与新的 `windows_wire::WinPayload` 字段不同，反序列化前需确认向后兼容或忽略未知字段。

## 留给实现者

- crate 名：`veyl-proxy`（与 `veyl-tun` 并列）为宜；如需更窄，`veyl-proxy-wire`。
- 阶段 4 的 `guard_run` 是否需要单独 feature 供两端裁剪。
- 阶段 3 是否需要把「Windows Proxy 新增能力」拆成独立的交付批次（它比其余部分更接近新功能）。

## 已确认

- **主客户端 Windows 的 Proxy 模式是待补的缺口**（2026-12-03），不是有意不做。
  据此：`guard_launch_win` 并入 crate 并由主客户端接上（阶段 3），行为变化清单第 4 条成立。
