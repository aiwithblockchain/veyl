# AI 工具清单（2026-11-29 刷新）

> 日期：2026-11-29
> 基准：`main` @ `c32cdf8`，契约 `tools.md` 3.40.0，注册表 `src-tauri/src/tools/mod.rs::vpn_tools()`。
> 前身：`docs/design/ai-tools-inventory.md`（2026-11-24，`8fbcd77`，43 项快照）。那份的逐工具证据仍有效，但工具面已变，去留以本文为准。
> 方法：只读代码、契约与提示词；不运行应用、不改代码。
>
> **2026-11-29 当天后续：§3.1 的 1–5 与 §3.2 的 6–14 已修，随工具契约 3.41.0 / 3.42.0 落地**——`ConfigDetail` 的 content 补 `config_id` / 来源 / 不可用原因，`HttpCheck` 补 `via`，`NetConfigGet` 补代理指向与 DNS，`DeepseekSetupKey` 补步骤正文，`IssueReport` 收集阶段补目录 / 行号 / 检查项；`JobGet` 补进度、`CatalogRefresh` 补更新状态、`MyServers` 改日价并把 facts 收到 4 行、`RouteGet` 删过时描述、`NodeProbe` 补批量禁令并移出只读名单、三处描述改「后台组件」。
>
> **2026-11-29 再后续（3.43.0）：§3.3 已拍板——删除 `DeepseekSetupKey` 与 `DeepseekSaveKey`，AI 不做任何配置 AI 服务的工具，只指导用户到「设置 → AI → 添加 AI 服务」；工具面从 38 降到 36。** 本文 §0 的 38、§1.8 的两行与 §3.3 的记录是决策前快照，当前以 `tools.md` 3.43.0 为准。
>
> **2026-11-30（3.45.0）：§3.1 第 1 条已落——`config_id` 从 8 个工具入参中全部移除（`ConfigDetail` / `ConfigUpdate` / `NodeSwitch` / `NodeImport` / `VpnConnect` / `RouteGet` / `RouteSetMode` / `ConfigSetMode`），服务层在 `None` 时解析当前激活配置；`ConfigDetail` 的 content 首行也不再带 id。** 本文 §3.1 第 1 条与 §4 第 1 条保留为决策前快照。

---

## 0. 数字

| 口径 | 数量 |
|---|---|
| 注册表条目 | **36**（35 个产品工具 + `AskUserQuestion` 包装；3.43.0 删了两个 DeepSeek 配置工具） |
| 只读 | 18 |
| 写 | 10 |
| 执行（有确认卡/副作用） | 7 |
| 会话（内置包装） | 1 |
| 另加基础文件工具 | 6（`Read` / `Edit` / `Write` / `Bash` / `Glob` / `Grep`，来自 claurst，不占名额） |

---

## 1. 当前工具表

「提示词」列 = 运行期提示词（`resources/prompts/{zh,en}/*.md`）里点名该工具的条数；0 表示只靠工具 description 自解释。

### 1.1 运行时与运行库（5）

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 1 | `RuntimeStatus` | ReadOnly | 运行时快照：状态、版本与来源、出口 IP | 0 |
| 2 | `RuntimeRestart` | Write | 重启运行时（应用新配置 / 恢复异常） | 0 |
| 3 | `RuntimeLogs` | ReadOnly | 最近若干行脱敏日志 | 0 |
| 4 | `CoreListVersions` | ReadOnly | 已安装 / 可安装的运行库版本 | 0 |
| 5 | `CoreUpgrade` | Execute | 检查更新 → 确认卡 → 安装 | 0 |

### 1.2 目录与免费节点（3）

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 6 | `CatalogSearch` | ReadOnly | 远端**共享节点**目录（按地区 / 协议） | 0 |
| 7 | `CatalogRefresh` | Write | 拉取并应用 Veyl 免费节点种子包 | 2 |
| 8 | `DefaultProfileStatus` | ReadOnly | 免费节点缓存 + 试用状态（不联网） | 3 |

### 1.3 配置与节点（6）

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 9 | `ConfigDetail` | ReadOnly | 配置的节点集、DNS、布局（省略 id = 当前配置） | 1 |
| 10 | `ConfigUpdate` | Write | 改名称 / DNS / 节点集（`node_ids` 整体替换） | 0 |
| 11 | `NodeImport` | Write | 三种来源（`url` / `text` / `manual`）导入节点池 | 3 |
| 12 | `NodeSwitch` | Execute | 切换当前节点；已连接走热切 | 0 |
| 13 | `NodeProbe` | Write | 单节点三态延迟（能连 / 连不上 / 没测成） | 1 |
| 14 | `ConfigSetMode` | Execute | 切换接管方式 Tun ↔ Proxy（有确认卡） | 2 |

### 1.4 分流（2）

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 15 | `RouteGet` | ReadOnly | 读分流模式、生效状态 | 3 |
| 16 | `RouteSetMode` | Execute | 切 `direct` / `proxy_all`，已连接热切 | 4 |

### 1.5 连接（2）

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 17 | `VpnConnect` | Execute | 连接 + 设置系统代理；省略 id = 当前配置 | 2 |
| 18 | `VpnDisconnect` | Write | 断开 + 恢复系统代理；idle 幂等 | 0 |

### 1.6 诊断与网络（4）

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 19 | `DiagRun` | ReadOnly | 一键诊断，逐项 status / detail / action | 3 |
| 20 | `HttpCheck` | ReadOnly | 单个 HTTPS 地址的状态码与 CF 挑战标记 | 0 |
| 21 | `NetConfigGet` | ReadOnly | 逐服务系统代理、DNS、默认路由、回环监听 | 0 |
| 22 | `NetRepair` | Execute | 受限修复：恢复直连 / 刷 DNS / 设清代理 | 0 |

### 1.7 问题报告与问题墙（3）

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 23 | `IssueReport` | Write | 两阶段生成桌面脱敏报告（材料 → 写入） | 0 |
| 24 | `submit_issue_to_public_wall` | Write | 发到公开问题墙（有确认卡） | 0 |
| 25 | `read_public_issue_wall` | ReadOnly | 搜索 / 读取公开问题墙（无需登录） | 0 |

### 1.8 AI 服务商（1）

> 2026-11-29（3.43.0）按产品决定删除 `DeepseekSetupKey` 与 `DeepseekSaveKey`；本节只剩只读的 `LlmProviders`。下面两行保留为决策前快照。

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 26 | `LlmProviders` | ReadOnly | 列出服务商 + 可选测试连接；永不返回 Key | 0 |
| ~~27~~ | ~~`DeepseekSetupKey`~~ | — | ~~给 DeepSeek Key 的获取步骤~~（已删除） | — |
| ~~28~~ | ~~`DeepseekSaveKey`~~ | — | ~~保存 DeepSeek Key 并尽量验证~~（已删除） | — |

### 1.9 我的服务器（4）

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 29 | `MyServers` | ReadOnly | 列表：名称 / 地区 / 状态 / 地址 / 日价 / 流量 / 已付至 | 3 |
| 30 | `MyServerFailure` | ReadOnly | 单台**建机**失败详情与订单事件 | 0 |
| 31 | `MyServerWallet` | ReadOnly | 账户余额快照 | 0 |
| 32 | `NodeRotateCredentials` | Execute | 换某台服务器的连接密码（有确认卡，重启节点） | 0 |

### 1.10 设置、地区与建机舞台（4）

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 33 | `OpenSettings` | ReadOnly | 打开设置并定位到段 / 行，不改值 | 0 |
| 34 | `SetUserRegion` | Write | 记录用户所在地区（只写不读） | 0 |
| 35 | `StageSelect` | Write | 把地区 / 规格选进「新建节点」舞台 | 0 |
| 36 | `ServerOptions` | ReadOnly | 建机目录：地区、规格、日价、月流量 | 3 |

### 1.11 长任务与会话（2）

| # | 工具 | 权限 | 一句话职责 | 提示词 |
|---|---|---|---|---|
| 37 | `JobGet` | ReadOnly | 按 `job_id` 查长任务状态与进度 | 0 |
| 38 | `AskUserQuestion` | None | 内置工具；Veyl 包装补约束、归一化 options | 多处 |

---

## 2. 相对 11-24 盘点已经收敛的

这些条目在那份盘点里是问题，现在已经不是，**不要再重复处理**：

| 旧编号 | 旧问题 | 现状 |
|---|---|---|
| — | `RuntimeStart` / `RuntimeStop` 与连接工具重复 | **已删**（3.30.0）；`vpn_connect` / `vpn_disconnect` 是唯一入口，命令层保留 |
| R1 | `ConfigUpdate` 与 `RouteSetMode` 都能改分流 | `ConfigUpdate` 已去掉 `routing_mode`，schema 外键会被 `unknown_update_argument` 拒绝 |
| R2 | `ConfigUpdate.targets` 已废弃仍暴露 | 已删，传了直接报「不支持的参数 targets」 |
| S4 | `RouteTargetsSet` / `CategoryList` / `RulesStatus` 旧能力 | **已删**（3.27.0），Host 命令保留给 UI |
| R9 | 节点写入三条路径 | **已合并**为 `NodeImport`（3.28.0） |
| R8 | 两个 `catalog` 同名 | `CatalogOptions` → `ServerOptions`（3.29.0） |
| G1 | 余额读不到 | `MyServerWallet`（3.31.0） |
| G2 | 试用状态读不到 | `DefaultProfileStatus` 的 content 已答 state + 剩余天数；按决定不新增 `TrialStatus` |
| G8 | 服务商列表 / 测连接无工具 | `LlmProviders`（3.32.0） |
| 横切 | `DiagRun` 的 content 只说「详情见 data.checks」 | 已改为逐项清单（`diag.rs` 注释与实现） |
| 横切 | `NodeImport` 的 content 只有计数 | 已改为逐节点一行 + 跳过原因 |
| S21 | `is_readonly` 漏 `HttpCheck` / `MyServers` | 已补 |
| S24 | `MyServers` 说「月费」 | 见 §3.2 第 5 条：content 已改日价，**description 仍写月费** |

---

## 3. 现在仍然成立的冗余与不合理

按「会不会让模型答错 / 调不动」排序。

### 3.1 P1：会让模型调不动或答反

**1. `config_id` 没有模型可见的来源，但两个工具要求必填（已解决，3.45.0）**
- **3.45.0 落地方案**：`config_id` 从全部 8 个工具入参移除，服务层 `None` 时解析当前激活配置；不再需要模型持有 id。
- 以下为决策前证据，保留备查：
- `ConfigDetail` 的 content 只有配置名与节点行，没有 `config_id`（`configs.rs:40-62`）。
- `ConfigUpdate` 与 `NodeSwitch` 的 schema 把 `config_id` 列为必填（`configs.rs:174`、`configs.rs` 的 `NodeSwitchTool` schema）。
- 其余工具（`ConfigDetail` / `VpnConnect` / `RouteGet` / `RouteSetMode` / `ConfigSetMode`）都接受省略并默认当前配置。
- 产品已收敛为「全局只有一个节点池、一套配置」（`product.md` §2）。在这样的产品里强制 id，是历史遗留：模型要么编一个 id，要么调不动「改名」「换节点」。
- **这不是文档问题，是准入问题。**

**2. `IssueReport` 第一阶段：描述承诺的材料不在 content**
- description：「不带 `report_markdown` 是收集材料（返回脱敏摘要与日志行号）」。
- 实际 content 只有「现场材料已收集，接下来把报告写进同一个文件夹。」（`issue_report.rs:124-128`）。
- `materials`（runtime / checks / logs 行号 / domains）与 `report_dir` 只在 `data`；第二阶段却要求模型按 `日志/<文件>:<行号>` 引用。
- 结果：模型写不出合规的报告正文，只能泛泛描述。

**3. `HttpCheck` 的 content 缺 `via`，而 `via` 决定结论方向**
- 描述与契约都要求「先看 `via` 再解释结果」。
- content 只有「网页返回 {status}」/「没访问成功」（`http_check.rs:673-694`）；`via`（`direct` / `tunnel`）只在 `data`。
- 同一句「状态码 200」，直连返回和走隧道返回意思相反——模型会把「没连 VPN 也能打开」说成「VPN 生效」，或反过来。

**4. `NetConfigGet` 的 content 只有服务数与默认接口**
- `net.rs:88-99` 的 summary 只报数量与接口名；逐服务的系统代理、DNS、路由、监听端口都在 `data`。
- 工具存在的理由（解释「为什么代理没生效」）在 content 里没有材料。

**5. `DeepseekSetupKey` 的 content 不给步骤**
- 工具唯一目的是给步骤，但 `url` 与 `steps` 只在 `data`（`deepseek.rs:33-49`），content 只有「已给出获取 Key 的步骤」。
- 模型实际拿不到步骤，只能凭记忆说 DeepSeek 控制台路径——正是这个工具想避免的。

### 3.2 P2：口径漂移或小缺口

| # | 问题 | 证据 |
|---|---|---|
| 6 | `JobGet` description 要求「说进度」，content 只有 state + `job_id` | `job.rs:70`；`progress` 只在 `data` |
| 7 | `CatalogRefresh` content 只有节点数，模型答不出「这次真更新还是用了缓存」 | `net.rs:230`；`changed` / `offline` 只在 `data` |
| 8 | `ConfigDetail` content 不带 `source` / `unavailable_reason`，而契约要求「节点能不能用以本工具为准」 | `configs.rs:41-59`；`services.rs:4746` 已算出该字段 |
| 9 | `MyServers` description 仍写「月费」，content 打印「每天 X 美元」 | `my_servers.rs:158` 与 content 构造 |
| 10 | `RouteGet` description 仍写「指定服务分类」——产品已无此能力 | `routing.rs:259` |
| 11 | `NodeProbe` description 没有「批量测速在界面，不要循环调用」这句，模型可能循环测几十个节点 | `configs.rs` 的 `NodeProbeTool::description`；契约 §4.28 已禁止 |
| 12 | `NodeProbe` 仍留在 `display::is_readonly` 名单里，失败时 `changed` 被压成 `none`，但探不通时会停运行时 | `display.rs` 的 `is_readonly`；`permission_level` 是 Write |
| 13 | `RuntimeStatus` / `RuntimeLogs` / `CoreListVersions` 的 description 出现 `sing-box`，与系统提示词的禁词规则冲突 | `runtime.rs`、`core.rs` |
| 14 | `MyServers` 构造 8 行 facts，展示层只保留 4 行（只影响界面卡片） | `my_servers.rs:195`；`envelope.rs` 截断 |

### 3.3 唯一剩下的重复候选：DeepSeek 两个工具 vs `LlmProviders`

- 第 5 组给 `LlmProviders` 的理由之一是「**密钥经模型手抄进参数是最不该发生的路径**」，因此拒绝做保存 / 切换。
- 但 `DeepseekSaveKey` 做的正是这件事：模型收 `key` 参数并写进钥匙串。
- 现状能自圆其说的是「首启只有 DeepSeek 一个默认服务商，AI 代存是引导流程的一部分」；但这条例外没有写进任何文档，`LlmProviders` 的描述也没指回这两个工具，模型面前是两套相反的口径。
- **要么**把「首启代存 Key」写成明确例外并让两个工具只在首启上下文出现；**要么**删掉 `DeepseekSaveKey`，统一让用户在设置里填。建议前者（首启体验优先），但必须写进口径。

### 3.4 不是问题、但需要知道的

- **25 / 38 个工具在运行期提示词里 0 次点名。** 这是既有决定（提示词不列工具名，由 description 做选择），不是缺陷；代价是 description 必须承担全部区分职责，所以 §3.2 的措辞修复优先级比看起来高。
- `StageSelect` / `ServerOptions` / `OpenSettings` 是「AI 把界面带到正确位置」的 UI 状态工具，已决定保留，不算重复。
- `DiagRun` / `HttpCheck` / `NodeProbe` / `NetConfigGet` 分属整体诊断 / 单站可达 / 单节点延迟 / 系统设置四层，不合并；只需在描述里把层次写清。
- `CatalogSearch` / `CatalogRefresh` / `ServerOptions` 三个「目录」数据源不同，已改名区分，不合并。

---

## 4. 建议动作

| 优先 | 动作 | 类型 |
|---|---|---|
| 1 | ~~定 `config_id` 去留~~ **已完成（3.45.0）**：8 个工具移除了 `config_id`，改由服务层用当前配置 | 决策 + 契约 |
| 2 | 补 `IssueReport` 一阶段 content（材料摘要 + 日志行号 + 报告目录） | 工具层 |
| 3 | 补 `HttpCheck` content 的 `via` | 工具层 |
| 4 | 补 `NetConfigGet` content（逐服务代理 / DNS / 路由的一句话摘要） | 工具层 |
| 5 | 补 `DeepseekSetupKey` content（url + 步骤） | 工具层 |
| 6 | 修 §3.2 的 6–13 条措辞与名单 | 工具层（可同一批） |
| 7 | 给 DeepSeek 例外定口径，写进 `tools.md` 与 `LlmProviders` 描述 | 决策 + 契约 |

第 2–6 条改的是同一批 `src-tauri/src/tools/*.rs`，建议一个会话一次做完；第 1、7 条先拍板，再随契约版本落地。

---

## 5. 与前身文档的关系

- `ai-tools-inventory.md`（2026-11-24，43 项）：逐工具的入参、content、facts、文档漂移证据仍然有效，**去留与数量以本文为准**。
- `ai-tools-decisions.md`：第 2–5 组的决策与验收，仍是各批的权威记录。
- `ai-tools-boundary-audit.md`（2026-11-25，38 项）：逐工具「最容易被谁混淆」的表格仍是描述修复的输入；其中建议的「改描述」只落了一部分，未落部分即本文 §3.2。
- `ai-tools-group5-gaps.md`：第 5 组补缺口的决策与完成记录。
