# 后台助手（TUN helper）权限：状态、入口与收敛模型

> 日期：2026-12-04。状态：**只读梳理，不改代码、不改契约**。以当前工作区代码为准，不采信旧文档的二手描述。
> 2026-12-04：阶段 1a 已落地——`readiness` 成为唯一判定、后端不再打开系统设置、`config_set_mode` 停连前按 readiness 三种拒止；阶段 1b：`runtime_start`（AI `VpnConnect` 共用实现）在目标 Tun 时于停旧连接之前做同一预检。下文 §0 的「5 份判定」与部分行号为梳理时快照，与实现冲突处以代码与 `commands.md` 为准。
> 2026-12-04：阶段 2a 已落地——删除启动模态（启动不再预查、不弹任何后台助手引导）与前端切模式预检（`tunHelperNeedsApproval`），切模式直接调 `config_set_mode` 由后端拒止；§3.1 与 §4.1 第 1 条的「现状」已过时，保留作历史。
> 触发背景：保存的模式是 Tun、助手处于 `requires_approval` 时，用户一启动就看到「回来再点一次 Start VPN」的模态——他在启动时并没有发起任何连接。这说明整条权限链路是分批加出来的，入口、判定、文案与重试各自为政。

---

## 0. 摘要

- 同一件事实（「后台助手现在能不能用」）在代码里有 **5 份判定**：启动预查内联判断、前端 `helperAwaitingApproval`、切模式预查 `tunHelperNeedsApproval`、Rust 服务层 `helper_awaiting_approval`、AI 工具 `is_guideable`。它们对 Windows 的 `stale`、macOS 的 `file_invalid`、查询失败的处理并不完全一致。
- 同一次权限失败有 **3 套重试归属**：macOS 的 UI 路径让用户「回来再点一次」、Windows 的 UI 路径在装好后自动重试、AI 工具路径自己等待并自动重试一次。
- **Connect 路径会在后台先打开一次系统设置**（`ensure_registered` 的 `RequiresApproval` 分支），前端随后又弹一个「打开系统设置」的引导——同一次失败引导两次。
- **启动预查在用户没有发起任何动作时弹模态**，且复用了「连接失败」的文案（「回来再点一次启动 VPN」），与「用户只操作一次」的产品目标不一致。
- 建议把「就绪判定 + 注册」收敛成一个后端只读/只注册的能力，所有入口共用；把「打开系统设置 / 安装 / 更新」只放在引导里；由**发起动作的一方唯一负责一次重试**；启动不再弹模态。

---

## 1. 状态模型

### 1.1 macOS：注册态 × 进程态

`HelperInfo`（`crates/veyl-tun/src/helper_update.rs:64-74`）同时给出两个维度：

| 字段 | 取值 | 含义 |
|---|---|---|
| `registration` | `enabled` / `requires_approval` / `not_registered` / `not_found` / `unsupported` | SMAppService 注册态；只读查询，不触发注册 |
| `state` | `running` / `not_running` / `stale` / `start_failed` / `file_invalid` | 助手进程 / 文件校验状态 |
| `needs_admin_restart` | bool | 下次启动 TUN 时的后台组件重启会弹一次管理员授权（`helper_update.rs:303-311`） |
| `stale` | bool | 运行中的 cdhash 与随包副本不一致 |

组合后的「用户可感知状态」：

| 组合 | 用户含义 | 能否靠「去系统设置允许」修好 |
|---|---|---|
| `enabled` + `running` + `!stale` | 正常 | — |
| `enabled` + `not_running` / `start_failed` | 已批准，但进程没起来 | 不能；连接时会尝试一次管理员重启（`helper_update.rs:548-570`） |
| `enabled` + `stale` | 已批准，但跑的是旧二进制 | 不能；连接时管理员重启换新 |
| `enabled` + `file_invalid` | 已批准，但文件验签失败 | 不能；只能重装 Veyl（`helper_update.rs:541-545`） |
| `requires_approval` + 非 `file_invalid` | 注册成功，等用户在「登录项与扩展」里允许 | 能 |
| `requires_approval` + `file_invalid` | 等批准但文件也坏了 | 授权修不好，只能重装 |
| `not_registered` / `not_found` | 还没注册 | 先注册；注册后可能落到「等批准」 |
| `unsupported` | 系统不支持（macOS < 13） | 不能 |

> 开发态（`tauri dev` 的未签名裸二进制）不是 `unsupported`：`SMAppService` 可用，但 bundle 不是 `.app`，`status()` 实测落在 `not_found` / `not_registered`，文件校验则可能是 `file_invalid`。所以开发时看到的是 `unregistered` / `reinstall`，不会因为「平台不支持」被放行。

### 1.2 Windows：服务态

`tun_service_status()`（`src-tauri/src/tun_service.rs:351-366`）只回：

| 组合 | 含义 | 修法 |
|---|---|---|
| `installed=false` | 服务未安装 | `install_tun_service`（UAC） |
| `installed=true` + `running=false` | 已安装但没运行 | 安装命令会启动服务 |
| `installed=true` + `stale=true` | 服务的 exe 与随包 sidecar 不一致 | 安装命令覆盖并重启 |
| `installed=true` + `running=true` + `!stale` | 正常 | — |
| 查询失败 | 按「就绪」放行（`services.rs:5929-5945`、`useVpnSession.ts:216-222`） | 真正启动时再报错 |

Windows 没有 SMAppService 注册态，`registration` 恒为 `unsupported`；AI 的 `tun_helper_prepare` 在 Windows 也恒为 `unsupported`（`docs/contracts/commands.md` §7.8.5）。

---

## 2. 入口 × 状态矩阵

> 阶段 2b 状态注：用户来源（点 Connect / 切接管方式）在弹层内每秒轮询 `readiness`，就绪后自动继续一次；`helper.body` / `helper.body.mode` 已删除，macOS 正文统一 `helper.body.tool`（「允许后会自动继续」）。下表「文案 / 谁重试」列保留梳理时快照。

### 2.1 macOS

| # | 入口 | 前置检查 | 命中状态 | 弹/拦 | 文案 | 谁重试 |
|---|---|---|---|---|---|---|
| 1 | **启动预查**（`src/App.tsx:700-722`） | 首次渲染、`activeConfig.connect_mode===tun` | `requires_approval` 且 `state!=file_invalid` | 弹模态；不拦任何动作 | `helper.body`：「回来再点一次启动 VPN」 | 无：用户自己再点 Connect |
| 2 | **点 Connect**（`App.tsx:2172-2196` → `useVpnSession.start`） | `needsAdminRestart && !file_invalid` 时先显示「正在准备后台组件」 | 后端 `ensure_registered`：`requires_approval` 会**打开系统设置**并返回 `tun_denied`（`privilege/smappservice.rs:163-166`、`:188-195`） | 前端收到 `tun_denied` / `helper_missing`+等批准 → 弹引导；其它错误只报行内错误 | `helper.body`（同启动文案） | Windows 装好后自动重试；macOS 需用户再点一次 |
| 3 | **切接管方式**（`App.tsx:2062-2094`、`:2096-2168`） | 先 `tun_helper_prepare`（只注册、不开设置）→ 再 `helperAwaitingApproval` | `requires_approval` 且非 `file_invalid` | 弹引导、**不切、不断连** | `helper.body.mode`：「回来再点一次 Tun 模式」 | 同上：Windows 自动，macOS 手动 |
| 4 | **AI `ConfigSetMode`**（`tools/config_mode.rs:254-286`） | 服务层在停连前 `privilege::prepare` + `helper_awaiting_approval`（`services.rs:8766-8790`） | `helper_requires_approval` | 工具发 `helper-guide-requested`、等批准，不把失败交给模型 | `helper.body.tool`：「允许后会自动继续」 | **工具自己**等待并重试一次 |
| 5 | **AI `VpnConnect`**（`tools/vpn.rs:57-90`） | 无预检；直接走 `runtime_start` → `ensure_registered` | `tun_denied` / 可引导的 `helper_missing` | 工具发引导、等批准 | `helper.body.tool` | 工具自己 |
| 6 | **设置 › 高级 › 后台组件**（`src/components/TunHelper.tsx:250-465`） | `tun_helper_info` | 见 §2.3 | 不弹模态；行内状态 + 「打开系统设置」/「更新」 | `tunHelper.*` | 用户点按钮（`tun_helper_restart` / `openSettings`） |

### 2.2 Windows

| # | 入口 | 前置检查 | 命中状态 | 弹/拦 | 文案 | 谁重试 |
|---|---|---|---|---|---|---|
| 1 | 启动预查 | `registration==="requires_approval"`（Windows 恒 `unsupported`） | 永不命中 | 无 | — | — |
| 2 | 点 Connect | 无预检 | `runtime_start` 失败 `helper_missing` | `helperAwaitingApproval` 查服务：未装/未运行/过期 → 弹引导 | `helper.win.body` | `onInstalled` 自动重试 Connect |
| 3 | 切接管方式 | `prepare` 恒 `unsupported` → 落到 `helperAwaitingApproval` | 未装/未运行/过期 | 弹引导、不切、不断连 | `helper.body.mode`（正文仍是 Windows 文案） | `onInstalled` 自动重试切模式 |
| 4 | AI `ConfigSetMode` | 服务层 `helper_blocking_reason` 按 `readiness` 判 | `helper_requires_approval`（或 `helper_requires_reinstall` / `helper_registration_failed`） | 事件引导、等待、重试一次；后两者立即失败 | `helper.body.tool` | 工具自己 |
| 5 | AI `VpnConnect` | 无预检 | `runtime_start` → `helper_missing` + 服务不可用 | 事件引导、等待、重试一次 | `helper.body.tool` | 工具自己 |
| 6 | 设置行 | `tunServiceStatus` | 见 §2.3 | 安装/更新按钮 | `tunHelper.win.*` | 用户点按钮 |

### 2.3 设置行逐状态

| 状态 | 状态行文案 | 可用按钮 |
|---|---|---|
| macOS `requires_approval`（非 `file_invalid`） | 等你在系统设置里允许后台助手 | 打开系统设置 |
| macOS `enabled`+`not_running` | 现在没有运行，连接时会自动启动 | 打开系统设置（`TunHelper.tsx:395-404`） |
| macOS `enabled`+`start_failed` | 没有启动成功，连接时会再试一次 | 打开系统设置 |
| macOS `enabled`+`stale` | 有更新，下次连接时自动完成 | 更新（仅 `needsAdminRestart`） |
| macOS `file_invalid` | 文件校验失败，重新安装 Veyl 可以修复 | **无按钮** |
| macOS `running` | 已是最新 / 版本 | — |
| Windows 未安装 / 未运行 / 过期 | 未安装 / 没运行 / 需要更新 | 安装或更新 |
| Windows 正常 | 已安装，运行中 | — |

---

## 3. 端到端时间线

### 3.1 启动（保存的模式是 Tun、助手等批准）

> 已过时（阶段 2a 删除启动模态）：以下为梳理时快照；当前启动不做预查、不弹层。

1. App 首次拿到 `activeConfig`，`startupHelperCheckedRef` 防重入（`App.tsx:703-708`）。
2. 读 `tun_helper_info`；`requires_approval` 且非 `file_invalid` → `setHelperGuideSource("connect")` + 弹层（`App.tsx:712-716`）。
3. 用户此刻没有发起连接，但看到的是「允许后回到这里，再点一次启动 VPN」。
4. 用户点「打开系统设置」→ `onHandoff` 关闭弹层（`App.tsx:3771-3774`），系统设置打开。
5. 用户在系统设置里允许。App **不会感知**，也没有任何重试；用户回来点 Connect 才继续。
6. 若用户点「取消」：弹层关闭，本会话不再弹（`startupHelperCheckedRef`）；第一次 Connect 会再走一遍引导。

### 3.2 用户点 Connect（macOS、等批准）

1. `willCheckHelper` → `helperNeedsAdmin`（`useVpnSession.ts:166-175`）读 `needsAdminRestart`；本例为 false，直接 `runtimeStart`。
2. 后端 `MacXpcBackend::ensure_available` → `ensure_registered`：状态 `RequiresApproval` → **`open_login_items()` 打开系统设置**，返回 `tun_denied`（`privilege/smappservice.rs:163-166`）。
3. 前端 catch：`tun_denied` 属于权限类（`useVpnSession.ts:239-241`）→ `ActionResult{ok:false, reason:"tun_denied"}`；`handleVpnStart` 调 `openHelperGuide("connect")`（`App.tsx:2186-2187`）。
4. 弹层内容：「需要允许后台助手……回来再点一次启动 VPN」。此时系统设置已经被后端打开过，用户再点弹层里的「打开系统设置」会**第二次**打开它。
5. 用户允许 → 关闭弹层 → 再点 Connect → 这次 `ensure_registered` 返回 `Enabled`，开始起 TUN。

### 3.3 切接管方式（Proxy → Tun，macOS 等批准）

1. `tunHelperNeedsApproval`（`App.tsx:2062-2094`）先 `tun_helper_prepare`；它只注册、不打开系统设置（`privilege.rs:126-140`）。
2. 返回 `requires_approval` 且 `tun_helper_info().state !== file_invalid` → `openHelperGuide("mode")`，`config_set_mode` **不被调用**；连接保持。
3. 用户点「打开系统设置」→ 关闭弹层；允许后回来再点 Tun。
4. 若 prepare 返回 `unsupported`（Windows / macOS 异常）：落到 `helperAwaitingApproval` 按平台查；Windows 未装/未运行/过期时也会先拦。
5. 若前端预检放行、真正调 `config_set_mode`：服务层在停连前再查一次（`services.rs:8766-8790`），未就绪返回 `helper_requires_approval`，**不停连、不写库**；前端把这个 reason 也映射成引导（`App.tsx:2147-2157`）。

### 3.4 AI 工具（ConfigSetMode / VpnConnect）

1. `ConfigSetMode`：首次 `confirmed=false` 调用在「已连接」时返回 `confirmation_required`，Host 弹确认卡；同意后第二次调用才进入服务层预检。
2. 服务层预检命中 `helper_requires_approval`（macOS 先 `prepare`；Windows 查服务）。
3. 工具 `is_guideable`（`helper_guide.rs:120-132`）→ `start` 登记并发 `helper-guide-requested`（`helper_guide.rs:162-183`）。
4. 前端收到事件：记 id、按 `source` 打开同一个弹层，正文用 `helper.body.tool`（「允许后会自动继续」），`toolOrigin=true`。
5. 用户允许（macOS 打开系统设置）或安装（Windows）→ 工具每秒轮询就绪（`helper_guide.rs:185-215`）→ `approved` → **重试原服务调用一次**；`cancelled` / `timeout` → 返回原权限错误并补一句「没有建立连接 / 接管方式没有改动」。
6. `VpnConnect` 没有服务层预检：第一次 `runtime_start` 就会走 `ensure_registered`，在 macOS 上同样会先打开系统设置，然后工具再发引导（与 3.2 相同的双开问题）。

### 3.5 恢复

- macOS：用户在系统设置里允许后，注册态变为 `enabled`；下一次 Connect / 切模式 / 工具重试即可。
- Windows：安装/更新服务后，`installed=running=true, stale=false`；工具轮询或 `onInstalled` 触发重试。
- 设置行随时可以独立查看状态；它是唯一的「手动修复」入口，但见 §4 的缺口。

---

## 4. 不一致与缺口

### 4.1 必须改

1. **启动预查在用户没有任何动作时弹模态，且文案是「连接失败」的文案** — `src/App.tsx:700-722`、`src/i18n/zh.ts:865-866`
   - **已修（阶段 2a，删除启动模态）。以下为梳理时现状。**
   - 场景：保存的模式是 Tun、助手等批准，用户打开 App 只是想去看看控制台——先被一个模态拦住，内容却要求他「回来再点一次启动 VPN」，而他还没点过。
   - 与产品目标「用户只操作一次」冲突；也与「引导应该由动作触发」的其余三条路径不一致。
   - 建议：删除启动模态（首次 Connect / 切模式 / AI 动作各自触发），或改成连接页上的非模态行内提示。

2. **Connect 路径同一次失败打开两次系统设置** — `crates/veyl-tun/src/privilege/smappservice.rs:163-166`、`:188-195`；`src/App.tsx:2186-2187`；`src/components/HelperPermissionDialog.tsx:96-105`
   - 后端 `ensure_registered` 在 `RequiresApproval` 时自己 `open_login_items()`；前端随后弹的引导又提供「打开系统设置」。用户会看到系统设置已经打开，弹层还在说「打开系统设置」。
   - AI `VpnConnect` 同理：`tools/vpn.rs:57-90` 第一次调用就走到 `ensure_registered`，之后才发事件引导。
   - 建议：后端在「用户动作」路径也不打开系统设置；把「打开设置」统一收口到引导按钮（AI 与 UI 共用）。这也顺带让 Connect 与切模式走同一条预检。

3. **同一判定有 5 份实现，已经出现口径差异** —
   - 启动内联：`src/App.tsx:712-716`（只看 `registration` + `file_invalid`，不覆盖 Windows）；
   - 前端只读判断：`src/config/useVpnSession.ts:190-233`（macOS `requires_approval && !file_invalid`；Windows `!installed || !running || stale`）；
   - 切模式预查：`src/App.tsx:2062-2094`（prepare + 上述判断）；
   - 服务层：`src-tauri/src/tools/services.rs:5921-5950`（与前端同规则的另一份 Rust）；
   - 工具可选性：`src-tauri/src/tools/helper_guide.rs:120-132`（按 `details.reason` 再加一次 `helper_missing` 的条件）。
   - 后果：Windows 的 `stale` 在启动路径永远看不到；`file_invalid` 在不同路径的排除方式不同；查询失败一处按「就绪」、另一处按「不引导」。
   - 建议：后端提供**一个** `helper_readiness`（只读 + 可选 prepare），返回 `needs: approval|install|update|restart|reinstall|none`；UI 与工具都只消费这一个结论。

### 4.2 建议改

4. **重试归属三套并存** — `src/App.tsx:3761-3800`（Windows `onInstalled` 自动；macOS handoff 手动）、`src-tauri/src/tools/config_mode.rs:254-286` 与 `vpn.rs:57-90`（工具自动）
   - 产品目标「用户只操作一次」目前只在 AI 与 Windows 安装路径成立；macOS 的 Connect / 切模式都要「回来再点一次」。
   - 建议：UI 引导也保留一个 pending 动作，在弹层里轮询就绪（已有 `tun_helper_info`），允许后自动重试一次；或明确把 macOS 定为「手动两步」并统一所有文案——不能两条路各说各话。

5. **UI 引导打开后不观察审批结果** — `src/components/HelperPermissionDialog.tsx:96-107`
   - 用户在系统设置里已经允许，回到 App 仍看到「需要允许后台助手」，必须手动关闭再重新点。
   - AI 路径有轮询、不会出现这个问题；UI 路径没有。属于「已经批准却还弹」的实际表现。

6. **Connect 的预检晚于「停旧连接」** — `src-tauri/src/tools/services.rs:9755-9774`（`connect_inner`：先 `decide_connection` 停旧，再 `connect_body`）
   - 与 `config_set_mode` 的「停连前预检」不同，`vpn_connect` 没有预检。如果旧连接是另一套配置，TUN 起不来时旧连接已经被停掉，然后才弹引导。
   - 建议：给 `vpn_connect` 也加同一条 `helper_requires_approval` 预检（macOS `prepare` + 状态；Windows 服务状态），命中就什么都不停。

7. **设置行对 `enabled`+`not_running` / `start_failed` 给的是「打开系统设置」** — `src/components/TunHelper.tsx:391-404`
   - 这两个状态授权修不好；真正的修复是连接时的管理员重启（`helper_update.rs:548-570`）或「更新」按钮（仅 `needsAdminRestart` 出现）。打开登录项页面对用户是空指路。
   - 建议：对这两个状态给「重启后台组件」入口；`file_invalid` 给「重新安装」说明/链接（当前行内只有一句文案、没有按钮，`i18n:1719`）。

8. **Windows 的 `stale` 在 UI 与 AI 里的语义不一致** — `useVpnSession.ts:207-209`（引导安装）、`TunHelper.tsx:300-305`（行内报「需要更新」+ 更新按钮）、`services.rs:5934-5943`（AI 预检）、启动路径无覆盖
   - 都能修，但入口与文案不同；启动时不会提醒 Windows 用户服务已过期，直到第一次 Connect。

### 4.3 只是文档没写

9. `helperGuideSource` 只有 `connect` / `mode`，启动预查复用了 `connect`（`App.tsx:715`）；「启动时的提示」与「连接失败的提示」在类型上不可区分，所以文案只能二选一。
10. 「工具来源不重试、由 settled 收尾」与「UI 来源重试」的边界只写在实现与 `docs/design/helper-guide-tool-wait.md`，没有进入后台助手权限的总体设计（本文件补上）。
11. macOS `stale` 的升级是「等断开 5 秒后静默换新，换不动则下次连接要管理员授权」（`helper_update.rs:584-620`）；设置行文案「下次连接时自动完成」没有说明「可能需要一次管理员授权」。
12. 设置行的代理看门狗注册态（`proxy_guard_registration`）是另一条 SMAppService 链，只有一行提示，与助手链共用「打开系统设置」按钮；文档没有区分。

---

## 5. 收敛后的推荐模型

> 只描述目标形态，不涉及代码。

### 5.1 一个状态源

后端提供一个只读 / 只注册的准备接口（可命名 `helper_prepare`）：

```ts
type HelperReadiness = {
  platform: "macos" | "windows";
  needs:
    | "none" | "approval" | "install" | "update"
    | "restart" | "reinstall" | "unregistered" | "unsupported";
  registration?: ...;   // 诊断用
  service?: ...;        // Windows 诊断用
};
```

- **只读**：不打开系统设置、不弹任何东西；`approval` 需要时由调用方决定。
- **只注册**：`needs==="approval"` 且用户还没批准时，允许调用 `prepare`（现有 `privilege::prepare`，只注册、幂等）；**永远不调用 `open_login_items`**。
- 所有入口（Connect、切模式、AI 工具、设置行、启动）都只消费这一个结论；文案与动作按 `needs` 一一对应。

### 5.2 三个入口，保留两个、合并一个

| 入口 | 保留/合并 | 职责 |
|---|---|---|
| **用户动作引导**（Connect / 切模式共用一个） | 合并 | 动作前先 `ready`；`needs=approval/install/update/restart` 就弹同一个引导；用户完成平台动作后**由这个动作自己重试一次** |
| **AI 工具引导** | 保留 | 事件 + 等待 + 重试；平台动作与文案复用同一套，不另造文案 |
| **启动预查** | 删除（或降级为行内提示） | 不弹模态；首次动作会引导 |
| **设置 › 高级** | 保留为唯一「手动修复」面 | 查看状态；`restart/update/reinstall` 只在这里手动触发 |

### 5.3 唯一重试负责人

- **谁发起动作，谁负责一次重试。**
  - 用户点 Connect → 连接流程负责：弹引导 → 用户在系统设置允许 / 安装后 → 轮询就绪 → 自动重试一次（不再要求「回来再点」）。
  - 用户切模式 → 切模式流程负责同样的闭环。
  - AI 工具 → 工具负责（现状已如此）。
  - 设置行的手动「更新/重启」→ 只更新组件，不重试用户动作（它不知道用户要做什么）。
- 「取消 / 超时」一律回到动作前的状态，并用一句「这次没有改动连接 / 没有建立连接」收尾；不留下半完成状态。
- macOS 的 `onHandoff`（打开系统设置）不再关闭整个引导：保留弹层并轮询就绪，允许后自动继续；用户主动关闭才算取消。这也是「用户只操作一次」的实现方式。

### 5.4 文案矩阵

| `needs` | 文案落点 | 动作 |
|---|---|---|
| `approval` | 「需要允许后台助手」+ 平台操作 | 打开系统设置；允许后自动继续 |
| `install`（Windows） | 「需要安装后台服务」 | 管理员安装；装好后自动继续 |
| `update`（Windows stale / macOS stale） | 「后台组件需要更新」 | 更新；完成后自动继续 |
| `restart`（macOS 已批准但没起） | 「后台组件没有在运行」 | 重启组件；完成后自动继续 |
| `reinstall`（file_invalid） | 「文件校验失败，需要重新安装 Veyl」 | 只给说明与安装包链接，不做自动重试 |
| `unregistered`（not_registered / not_found 且注册失败） | 「后台组件没能注册，可能需要重新安装 Veyl」 | 先试一次只注册；仍失败则给说明，不做自动重试 |
| `unsupported`（macOS < 13 / 查询失败） | 无 | 不拦，交给真实动作报错 |
| `none` | 无 | 直接执行动作 |

所有「回来再点一次」文案只在「动作确实无法自动恢复」时保留（例如 `reinstall`），并需要在设计上明确写出原因。
