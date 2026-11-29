# 界面、对话与设置用例

> 覆盖 FR-1.x（应用外壳）、FR-2.x（AI 对话）、FR-8.x（设置）、FR-9.x（诊断）
> 层：E = E2E，M = 手工
> 归属：Alice

---

## 1. 应用外壳

| ID | 层 | 追溯 | 前置 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|---|
| **TC-SHELL-001** | E | FR-1.1 | 应用已运行 | 1) 再次启动应用 | 不产生第二个窗口/进程；已有窗口被聚焦到前台 | P1 |
| **TC-SHELL-002** | M | FR-1.2 | — | 1) 把窗口缩到最小；2) 观察布局 | 最小尺寸 900×600 生效；窄窗口下状态面板收进顶部条，不出现横向滚动条 | P2 |
| **TC-SHELL-003** | M | FR-1.3 | 托盘可用 | 1) 连接；2) 看托盘图标；3) 用托盘菜单断开 | 图标反映连接状态；菜单三项「连接 / 断开 / 退出」状态互斥（连接时「连接」置灰）；点击断开后状态同步到主窗口 | P1 |
| **TC-SHELL-004** | M | FR-1.5 | — | 1) 打开设置页；2) 对比安装包版本 | 应用版本与安装包一致；运行时版本显示 `sing-box 1.14.4` 或「未安装」 | P1 |
| **TC-SHELL-005** | E | FR-2.5 | 有一次多轮对话 | 1) 退出应用；2) 重新打开 | 会话列表保留；点进去能看到完整历史，包括工具卡片 | P1 |

---

## 2. 对话与工具卡

| ID | 层 | 追溯 | 前置 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|---|
| **TC-CHAT-001** | E | FR-2.1 | mock LLM 返回含代码块的 Markdown | 1) 发送消息 | 流式渲染；Markdown 正确渲染；代码块有等宽字体且可横向滚动；不出现闪烁或整段重排 | P1 |
| **TC-CHAT-002** | E | FR-2.2 | 触发一次工具调用 | 1) 观察工具卡 | 卡片显示：工具名、参数摘要、状态（running → ok）、耗时（毫秒） | P0 |
| **TC-CHAT-003** | E | FR-2.3、9.3 | 工具参数含 `uuid` / `password` | 1) 展开卡片 | 敏感字段显示为 `***`；展开后仍为掩码；**复制卡片内容也拿不到明文** | P0 |
| **TC-CHAT-004** | E | FR-2.4 | 触发 `CoreInstall` | 1) 观察是否弹权限卡；2) 点允许；3) 再次触发安装 | 权限卡内联在对话流中（不是全局模态）；允许后安装继续；**第二次 `CoreInstall` 仍然弹卡**（安装类操作不适用「记住选择」，见 TC-EXC-033） | P0 |
| **TC-CHAT-005** | E | FR-2.6 | 流式输出中 | 1) 点停止 | 停止后 `ai-request-end` 触发，loading 解除；已输出内容保留；可继续发送新消息 | P1 |
| **TC-CHAT-006** | E | FR-2.6 | 上一条失败 | 1) 点重试 | 重试发送的是同一条用户消息；不产生重复的用户气泡 | P2 |
| **TC-CHAT-007** | E | FR-2.2 | 同一请求内连续 3 个工具调用 | 1) 观察渲染性能 | 每个工具卡独立出现，顺序与调用顺序一致；滚动不卡顿（Chrome DevTools 无长任务 > 200ms） | P1 |
| **TC-CHAT-008** | E | 4.3 设计（事件映射） | 构造思考内容 | 1) 发送 | 思考区默认折叠；展开可看；思考内容**不混入**正文气泡 | P2 |
| **TC-CHAT-009** | E | FR-2.6、4.3 设计 | 流式中途停止 | 1) 停止后立即发新消息；2) 观察日志 | 新请求不因悬空 `tool_use` 被模型 API 拒绝（无 400）；日志有 `drop_dangling_tool_use` 或等效记录 | P1 |
| **TC-CHAT-013** | E | contracts/events §4、FR-2.6 | 某次工具失败，返回的 `next_actions` 含「换到新加坡 01」；mock LLM 的 `/__stats` 可读 | 1) 点击该按钮；2) 观察请求计数与工具卡 | 点击**产生一条用户消息**（内容为该意图），不是直接调用工具；随后到达 mock LLM 的请求计数 +1；工具调用由 Agent 发起（`tool-call-start` 出现在一次新的 `request_id` 下）；**不得**出现「点了按钮就冒出一张 running 工具卡」 | P0 |
| **TC-CHAT-014** | E | contracts/events §4、FR-2.4 | `next_actions` 指向 `CoreInstall`（`RUNTIME_NOT_INSTALLED` 场景） | 1) 点击；2) 观察是否先出确认卡 | 点击走「用户消息 → Agent → 审批卡」：**先出现确认卡**，未点「允许」前下载计数为 0；不得因为「用户点了按钮」就跳过审批 | P0 |

> **为什么 `next_actions` 不能直连工具**：按钮只是给用户省打字，它不构成一次授权。直连会让「审批」形同虚设——用户点的是「换个节点」，实际执行的是模型决定的那次调用。契约 events §4 明确要求「不直接执行工具」，这条用例就是它的执行性断言。

---

## 3. 事件契约

事件名写错、或者改了常量却没改消费方，**运行时不会报错**——事件只是被静默丢弃，表现为「AI 在回复但界面不动」。所以这一类必须有编译期或 CI 期的机械检查，不能靠人眼。

| ID | 层 | 追溯 | 前置 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|---|
| **TC-CHAT-010** | U | `docs/contracts/events.md` §1、4.3 设计 | 仓库可构建 | 1) 跑 `node tests/contracts/check-contracts.mjs`；2) 跑前端单测 | 三项全部通过：①`AGENT_EVENTS` 的取值集合与契约事件总表**完全相等**（不多不少）；②`AGENT_EVENTS` 的每个取值都被 `src/state/chatStore.ts` 的 switch 处理；③`RuntimeStatus` / `RuntimeSnapshot` 的快照字段不含 `clash_addr` | P0 |
| **TC-CHAT-011** | U | 同上 | 人为把 `AGENT_EVENTS.messageChunk` 改成 `message-chunk-2`（不改 chatStore） | 1) 跑检查 | 检查**必须失败**并指出「chatStore 未处理事件 messageChunk = "message-chunk-2"」。如果它仍然通过，说明这条防线是假的 | P0 |
| **TC-CHAT-012** | E | 2.1 关联键 | 用户点「停止」后立刻发新消息，旧请求的 `ai-request-end` 迟到 | 1) 观察新会话 | 迟到事件按 `request_id` 被过滤，不污染新会话（不追加文本、不改状态）；状态行不被旧请求的 `ai-status` 覆盖 | P1 |

> **实现说明**：`tests/contracts/check-contracts.mjs` 已可用，它直接读契约文档、`src/agent/protocol.ts`、`src/state/chatStore.ts` 与 `src-tauri/src/runtime/manager.rs`，不依赖构建产物，因此可以在 CI 第一步跑。当前它会报出两处真实偏差（见测试计划 §13），这是预期的——偏差要由实现方修，不是把检查放宽。
>
> 前端的 `switch (event.name)` 目前用的是字符串字面量。即便以后改成 `case AGENT_EVENTS.messageChunk:`，本检查同样成立（脚本两种写法都识别）。不过**推荐改为引用常量**：这样改名时 TypeScript 会直接编译失败，比等 CI 更早。

---

## 4. 设置

| ID | 层 | 追溯 | 前置 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|---|
| **TC-SET-001** | E | FR-8.1 | 已保存 Key | 1) 打开设置 | 只显示掩码；不提供「查看明文」入口；重新输入可覆盖 | P0 |
| **TC-SET-002** | E | FR-8.2 | — | 1) 把本地代理端口改为 12081；2) 连接 | 配置与系统代理都使用 12081；旧端口不再监听 | P1 |
| **TC-SET-003** | E | FR-8.2 | 输入非法端口（0、65536、非数字） | 1) 保存 | 拒绝并提示；原值不变 | P2 |
| **TC-SET-004** | E | FR-8.3 | — | 1) 切到 debug；2) 操作一次；3) 切回 info | debug 下日志更详细但**不含** Key / UUID / 密码；切回后不再产生 debug 行 | P1 |
| **TC-SET-005** | M | FR-8.4 | 系统代理处于异常状态 | 1) 点「恢复系统代理」 | 恢复到备份值；若备份不存在则关闭代理；操作后有明确结果提示 | P0 |
| **TC-SET-006** | E | FR-8.5 | 有配置与日志 | 1) 点清除本地数据；2) 选择保留 Key | 配置、日志、缓存被清除；Key 仍保留；会话历史按实现清除并提示 | P1 |
| **TC-SET-007** | E | FR-8.5 | 同上 | 1) 清除时选择删除 Key | 需要二次确认；确认后 Keychain 条目消失 | P1 |

### 4.1 `DeepseekSaveKey`：存下去了，但 Key 不一定能用

> **已退役（3.43.0）**：`DeepseekSaveKey` / `DeepseekSetupKey` 已从 AI 工具集删除，AI 不接收、不保存、不校验 API Key；保存 Key 只走「设置 → AI → 添加 AI 服务」的界面命令。本节 008–012 不再执行，留作历史记录。

契约 1.0.4 §4.15：`ok: true` 表示 **Key 已写入钥匙串**，能不能用由 `validation` 表达。反过来会诱导 Agent 反复重试、多次写钥匙串。

| 字段 | 取值 |
|---|---|
| `saved` | 恒 `true`；`ok: false` **只**用于钥匙串写入失败 |
| `validation` | `"ok"` / `"invalid"` / `"unverified"` |
| `validation_detail` | `"insufficient_balance"` / `"network"` / `"timeout"` / `null` |

| ID | 层 | 追溯 | 前置 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|---|
| **TC-SET-008** | I + E | FR-8.1、contracts/tools §4.15 | mock LLM 对含 `invalid` 的 Key 返回 401 | 1) 调 `DeepseekSaveKey({"key":"sk-test-invalid"})`；2) 查返回值、钥匙串、界面文案 | `ok=true`、`saved=true`、`validation="invalid"`；Key **已写入钥匙串**；`content` 含「Key 无效」字样；**UI 与 Agent 都必须把 invalid 当警告说出来**，只说「已保存」算失败；不得自动重试保存 | P0 |
| **TC-SET-009** | I | 同上 | LLM 不可达 / 超时 | 1) 保存 | `validation="unverified"`；`validation_detail` 为 `network` 或 `timeout`；`content` 含「未验证」字样；提示可稍后重试验证，不引导换 Key | P1 |
| **TC-SET-010** | I | 同上（1.0.5 定案） | mock 返回 402 余额不足 | 1) 保存 | `validation="ok"`、`validation_detail="insufficient_balance"`——**Key 本身有效、验证是过的**，缺的是余额；`content` 提示去充值，**不得**说「Key 无效」 | P1 |
| **TC-SET-011** | I | 同上 | 模拟钥匙串写入失败 | 1) 保存 | `ok=false`，错误码 `INTERNAL`；界面提示存储失败，而不是 Key 无效 | P1 |
| **TC-SET-012** | I | 同上、9.3 | 上述任一场景之后 | 1) 查 `data` / `content` / 事件 payload / 日志 | Key 明文出现 **0 次**；`content` 与 `validation` **逐场景一致**；`validation_detail` 是枚举，不得透传上游错误原文 | P0 |

> **`content` 必须与 `validation` 一致**，这是最容易漏的一条：`data` 给 UI，`content` 才是模型看到的。两者不一致时会出现「界面写着失败、Agent 对用户说已配置好」——正是系统提示第 1 条禁止的谎报。
>
> **`insufficient_balance` 已定案（契约 1.0.5）**：`validation = "ok"`、`validation_detail = "insufficient_balance"`。语义是「Key 验证通过、余额不足」。实现若写成 `invalid`，Agent 就会引导用户去重新申请 Key——那是在解决一个不存在的问题。

## 5. 诊断

| ID | 层 | 追溯 | 前置 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|---|
| **TC-DIAG-001** | E | FR-9.1 | 已连接 | 1) 打开诊断页 | 显示进程状态、监听端口、配置哈希；哈希与 `active.json` 实际 sha256 一致 | P1 |
| **TC-DIAG-002** | E | FR-9.2、9.3 | 有 50 行以上日志 | 1) 查看日志区；2) grep 内容 | 只显示最近 50 行；Key / UUID / 密码均已脱敏 | P0 |
| **TC-DIAG-003** | E | FR-9.3 | 已连接 | 1) 点「复制诊断信息」；2) 粘贴到文本编辑器检查 | 内容可直接分享；**不含** Key、UUID、密码、设备 token；包含版本、平台、状态、最近错误码 | P0 |
| **TC-DIAG-004** | E | FR-5.5、FR-9.1 | 目录服务不可用 | 1) 打开诊断页 | 明确标出「目录服务不可用 / 使用缓存」及缓存时间 | P1 |

---

## 6. 体验指标（用于 9.5 统计）

| ID | 层 | 追溯 | 采集方式 | 目标 |
|---|---|---|---|---|
| **TC-PERF-001** | E | 9.5 | 结构化日志 `event=connect_start` / `event=connect_done` 的 `duration_ms` | 说「连接」到 running ≤ 15 秒 |
| **TC-PERF-002** | M | 9.5 | dogfood 期间统计首次连接成功数 / 尝试数 | ≥ 90% |
| **TC-PERF-003** | E | 9.5 | 统计 `tool_result.ok=false` 后下一轮是否成功 | 可恢复率 ≥ 80% |
| **TC-PERF-004** | E + M | 9.5 | 全量回归期间统计应用进程异常退出次数 | 0 次 |

> 这四项不是「跑一次」，而是 W5 dogfood 期间的统计口径。采集字段必须在 W1 定好，否则最后无法回溯统计。
