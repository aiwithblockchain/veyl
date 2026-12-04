# Veyl 端到端验收手册（人机协作版）

> 版本：2026-11-11
> 适用：macOS 13 及以上；开发构建（`npm run app:dev`）或 DMG 发布构建
> 写作对象：会用 AI、但不需要懂网络的同事
> 分工：**人负责操作与判断，AI 负责只读取证与核对**
> 第 8 章：设置改版后的验收（历史章节）；当前设置见 `docs/design/settings/`

---

## 如何用 AI 执行本手册

> 面向：同事把这份文档交给 AI，由 AI 逐条执行并回填结论。
> 原则：**界面类断言读 DOM / 计算样式，系统类断言读日志 / 数据库 / 系统命令；不写「看起来是否舒服」。**

### 两种执行通道

| 通道 | 用在哪 | 谁启动 | AI 能拿到什么 |
|---|---|---|---|
| **M1 浏览器预览** | 第 6 章、第 8.2 节的 DOM / CSS / 键盘 / 提示类用例 | 测试者执行 `npm run dev -- --port 1440` | DOM、`getComputedStyle`、截图、Console |
| **M2 原生应用** | TUN、系统代理、授权、托盘、真实网络、版本号、重置网络 | 测试者启动 `.app` 或 `npm run app:dev` | 截图、`APP_LOG` / `HELPER_LOG` / `SINGBOX_LOG`、SQLite、`scutil` / `netstat` / `lsof` |

- **AI 不执行** `npm`、`cargo`、构建脚本，也不启动/停止/强杀应用；这些由测试者做。
- AI 可以在 M1 里点击、输入、执行 JS；M2 里的系统弹窗、断网、强杀由测试者操作，AI 负责取证。
- 两端是同一份前端代码；M1 的 mock bridge 不覆盖 TUN、真实授权和系统网络，所以这两类只走 M2。

### 每轮开始前的清场

**M1（浏览器预览）**：在 Console 执行，清掉上一轮的本地状态后刷新：

```js
(() => {
  for (const key of Object.keys(localStorage)) {
    if (key.startsWith("veyl.")) localStorage.removeItem(key);
  }
  location.reload();
})()
```

**M2（原生应用）**：

1. 断开 VPN，关闭设置与所有弹窗。
2. 窗口调到 **1440×900**（除用例另有说明）；系统主题浅色（除深色用例外）。
3. 确认前置里指定的配置存在且已选中。
4. 记录基线：应用版本、`sw_vers -productVersion`、`scutil --dns`、`scutil --proxy`、`netstat -rn -f inet | grep '^default'`。

### 证据怎么采

| 类型 | 怎么采 | 命名 |
|---|---|---|
| 截图 | 全窗口 + 用例指定的局部裁切 | `<用例号>-<序号>.png` |
| DOM | 把用例里的 JS 返回值原样保存 | `<用例号>.json` |
| 日志 | `tail` / `grep` 指定时间段 | `<用例号>-app.log` |
| 系统状态 | `scutil --dns` / `scutil --proxy` / `netstat` 原文 | `<用例号>-system.txt` |
| 数据库 | `sqlite3 -readonly` 的 SELECT 输出 | `<用例号>-db.txt` |

证据目录沿用 §0.5：`~/Desktop/veyl-e2e/<日期>/<用例号>/`。

### 结果怎么回填

每条用例结束后，在当天的 `summary.md` 追加一行：

```
E6-07 | 通过 | shots/E6-07-1.png, dom/E6-07.json | 首屏无眉标，padding-top=28px
```

| 结论 | 含义 |
|---|---|
| **通过** | 预期里的每一条都能从 DOM / 截图 / 日志 / 系统输出中二值确认 |
| **不通过** | 至少一条预期不满足；必须写清预期编号、期望值、实际值 |
| **阻塞** | 前置不满足、构造不出状态、需要人操作但没人、或工具读不到（例如原生 DOM）。**不能把阻塞写成通过。** |

---

## 0. 使用说明

### 0.1 两个角色

| 角色 | 做什么 | 不做什么 |
|---|---|---|
| 测试者（人） | 启动应用、点界面、授权、断网、强杀、看界面和体感 | 不替 AI 下结论 |
| 取证者（AI） | 执行本文「AI 取证」里的只读命令，贴原始输出，按「预期」逐条核对 | 不启动/停止应用、不编译、不执行 `sudo`、不改网络设置、不杀进程 |

一条用例由同一个人机组合完成。**一次只交一条用例**，不要连着跑。

### 0.2 判定口径

- **通过**：可观察预期里的每一条都能被证据或人眼观察到。
- **不通过**：任意一条可观察预期不满足（旧用例里写「失败」，含义相同）。
- **阻塞**：前置条件不满足、命令没有输出、证据不足、构造不出状态，或该条属于「只能人判断」而人没有确认（旧用例里写「无法判定」，含义相同）。不要用「应该没问题」代替证据。

### 0.3 环境与基线（开始前记录一次）

在仓库根目录（开发构建）或任意目录（发布构建）先执行：

```bash
# 开发构建：在仓库根执行
LOG_DIR="$PWD/logs"
# 发布构建（DMG）：把上一行换成
# LOG_DIR="$HOME/.veyl/logs"

APP_LOG="$LOG_DIR/app-$(date +%F).log"
HELPER_LOG="$HOME/.veyl/helper-logs/helper.log"
SINGBOX_LOG="$HOME/.veyl/helper-logs/sing-box.log"
RUNTIME_LOG="$(ls -t "$HOME"/.veyl/logs/runtime-*.log 2>/dev/null | head -1)"
```

> 这些变量只在当前终端会话有效。AI 每次取证时要么把这三行和命令一起执行，要么改用绝对路径；不要假设变量还在。

记录下列基线，后面每条用例都拿它对照：

| 项目 | 怎么取 | 本次记录 |
|---|---|---|
| 应用版本 | 设置 › 关于 › 版本（`v0.1.0` 这种格式） | |
| 运行时版本 | `grep '启动 运行时=' "$APP_LOG" \| tail -1` | |
| macOS 版本 | `sw_vers -productVersion` | |
| 直连出口 IP | `curl -s --max-time 8 https://ipinfo.io/ip; echo` | |
| 系统 DNS | `scutil --dns \| sed -n '1,14p'` | |
| 网络服务的 DNS | `networksetup -getdnsservers Wi-Fi`（服务不叫 Wi-Fi 时换成实际名称） | |
| 系统代理 | `scutil --proxy` | |
| 默认路由 | `netstat -rn -f inet \| grep '^default'` | |

网络服务名称可以用 `networksetup -listallnetworkservices` 查，只读。

### 0.4 命令约定（安全边界）

本节和每条用例里的「AI 取证」命令都满足：

- **只读**：只读取日志、进程、路由、DNS、代理、监听端口和本地数据库；不写文件、不改系统设置。
- **不需要 `sudo`**。
- **不启动、不停止、不杀任何进程**。需要这些动作时，写在「步骤（人做）」里，由测试者执行并回报结果。
- 命令输出可能包含节点地址、出口 IP 等敏感信息，只发给团队内部，不要贴到公开渠道。

AI 如果发现某条命令需要管理员权限、会修改网络、或输出与预期完全不同，**立刻停下，把原始输出交给测试者**，不要自行换命令绕过。

### 0.5 失败时怎么归档

在桌面建一个本次测试目录，例如 `~/Desktop/veyl-e2e/2026-11-11/`，每条失败用例一个子目录：

```
E4-03/
  evidence.txt     # 命令 + 原始输出（AI 生成）
  screen-1.png     # 界面截图（测试者提供）
  notes.md         # 一句话现象 + 版本 + 时间
```

失败条目统一写成一行：

```
E4-03 | 2026-11-11 15:20 | v0.1.0 | 预期「scutil 里出现 223.5.5.5」未出现，实际仍是 192.168.1.1 | 证据见 ...
```

**不要把测试证据提交到代码仓库。**

---

## 1. 首次启动与全局配置（单配置）

本章验证：没有节点时用户被带到哪里、AI 按什么顺序问问题、节点从哪里来、节点什么时候进池，最后是否进入主控制台。

> 口径按 `docs/design/global-config-merge.md`：`configs` **恒为 0 或 1 行**，这一行就是全局配置；`config_nodes` 是唯一节点池。界面没有配置列表、没有「新建配置」、没有「切换配置」——动作只有「添加节点」「删除节点」「把某个节点设为当前」。
>
> **❗待实现**：标注「❗待实现」的步骤依赖全局单配置落地（当前实现仍可能为节点来源另建一套配置），涉及 E1-08、E1-10、E1-29、E1-32。落地前这些步骤记为「未覆盖（待实现）」，不判实现有缺陷；未标注的步骤照常执行。

> 首次启动要求干净的本机数据。由测试者备份并移走 `~/.veyl`（本文不提供删除命令，避免误删）；更稳妥的做法是使用一个从未运行过 Veyl 的 macOS 用户账户。

### E1-01 首次启动的入口判定

- **目的**：验证「没有 AI」时进入配置引导，「有 AI 但没有配置」时直接打开助手并开始首启流程。
- **前置条件**：干净数据；开发构建；不需要管理员。
- **步骤（人做）**
  1. 启动应用，观察窗口。
  2. 如果出现 AI 配置页，记录标题、输入框、按钮和底部链接；先不要填。
  3. 关闭应用，换一个已经配好 AI 的账户或数据目录，再次启动，观察主界面。
- **AI 取证**
  ```bash
  grep '启动 AI provider=' "$APP_LOG" | tail -1
  grep '启动 种子节点=' "$APP_LOG" | tail -1
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) as configs from configs;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,80) from chat_messages order by created_at desc limit 6;"
  ```
  看什么：`provider=` 后面是 `None` 还是具体服务、`可用=` 是 `true` 还是 `false`；`configs` 是否为 0；最后几条消息里有没有助手开场白。
- **可观察预期**
  - 没有可用 AI：整窗被 AI 配置页接管，标题「配置 AI 后，我来帮你连上网络。」，有「DeepSeek API Key」输入框、「保存并验证」、「使用其他 AI 服务」、「我懂网络，不用 AI」。此时主界面不可操作。
  - 点「使用其他 AI 服务」后：DeepSeek 表单收起为一行摘要（显示 Key 状态与「改回默认 AI」），整屏只有一个实心主按钮、且名为「保存并验证」的按钮恰好 1 个，DeepSeek API Key 输入框不可见；点「改回默认 AI」恢复原样，仍只有 1 个「保存并验证」。
  - 有可用 AI 且 `configs` 为 0 行：直接进入主界面，右侧助手栏自动展开，助手开始首启对话；日志里 `可用=true`、配置数为 0。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：窗口截图、`APP_LOG` 最后 50 行、上面两条 SQL 的输出。

### E1-02 首启第一问：怎么接管

- **目的**：验证首启只问两个问题，第一问是「怎么接管」，且发卡片前先把两个概念讲清楚。
- **前置条件**：E1-01 的有 AI 路径；干净数据；不需要管理员。
- **步骤（人做）**
  1. 等助手说完开场白与两段概念说明。
  2. 看提问卡的问题和选项，先不要点。
  3. 截图后点「Proxy 模式」。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select tool_name, substr(args_json,1,300) from tool_calls order by created_at desc limit 8;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,120) from chat_messages order by created_at desc limit 8;"
  ```
  看什么：提问是否通过工具发出（工具名里通常含 `Question`）；如果工具表里没有，就以测试者转述的卡片文字为准，AI 不要推断没看见的选项。
- **可观察预期**
  - 卡片之前有一段白话，分别说明 TUN 模式与 Proxy 模式各自会发生什么。
  - 问题文字是「怎么接管？」，选项恰好两项：「TUN 模式」「Proxy 模式」。
  - **不再出现**「你主要想用它做什么？」与「仅使用网页浏览网站 / APP 也需要使用 VPN / 其它服务」。
  - 没有一次问两个问题。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：提问卡截图、工具表 SQL 输出、当时时间。

### E1-03 首启第二问：节点从哪来

- **目的**：验证第二问固定为节点来源，不替用户选、不默认用免费节点。
- **前置条件**：E1-02 已选「Proxy 模式」；干净数据。
- **步骤（人做）**
  1. 记录第二问之前的概念说明与卡片内容。
  2. 先不选，观察是否有默认选中或推荐标记。
  3. 选「Veyl 免费节点（仅供试用）」。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select tool_name, substr(args_json,1,300) from tool_calls order by created_at desc limit 12;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,120) from chat_messages order by created_at desc limit 10;"
  ```
  看什么：是否一次只问一个；是否在用户选择之前就调用了 `ConfigCreate`。
- **可观察预期**
  - 问题文字是「节点从哪来？」，选项恰好两项：「Veyl 免费节点（仅供试用）」「其它节点」。
  - 不出现默认选中、不出现推荐标记。
  - 全程不显示「第一类 / 第二类 / 第三类」。
  - 用户点选之前没有任何写库动作：不新建配置、不新增节点。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：卡片截图、工具表 SQL 输出。

### E1-04 节点来源：Veyl 免费节点 → 确认 → 进池 → 主控制台

- **目的**：验证没有明确选来源前不写库；确认后节点进入唯一节点池；写库后进入主控制台并能连接。
- **前置条件**：完成 E1-02 / E1-03；开发构建；TUN 路径可能需要管理员授权（见第 4 章）。
- **步骤（人做）**
  1. 等第二问「节点从哪来？」。
  2. 记录两个选项和当前是否有默认选中（应当没有默认、没有推荐）。
  3. 选「Veyl 免费节点（仅供试用）」。
  4. 读确认复述，确认包含节点来源和数量；点确认卡上的「创建」。
  5. 等连接结束（成功或失败都记录）。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, connection_mode, routing_mode, is_active from configs order by created_at desc limit 3;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select source, count(*) from nodes group by source;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select config_id, count(*) from config_nodes group by config_id;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,160), created_at from chat_messages order by created_at desc limit 6;"
  grep -E '连接开始|连接完成|连接失败 卡在' "$APP_LOG" | tail -5
  ```
  看什么：`configs` **最多 1 行**且 `is_active=1`；`nodes` 的 `source` 有 `seed`；`config_nodes` 至少有 1 条；确认消息的时间早于节点与配置的写入时间；日志里有对应的连接开始/完成。
- **可观察预期**
  - 选来源之前，`configs` 仍是 0 行、`nodes` 为 0 行；没有「先建空配置再塞节点」。
  - 确认页明确写出 `Veyl 免费节点` 与节点数量。
  - 确认之后节点进入节点池，`config_nodes` 与节点数一致；**首次添加才产生唯一那行配置**。
  - 界面进入主控制台，不是停在聊天页或设置页；连接流程有明确的结束状态。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：确认页截图、全部 SQL 输出、`APP_LOG` 对应时间段、连接失败时的界面截图。

### E1-05 节点来源：其它节点 → 进池 → 主控制台

- **目的**：验证「其它节点」两条路径（订阅 / 手动四项）都能落库并进入同一节点池，且不替用户编造字段。
- **前置条件**：完成 E1-02 / E1-03；准备一个可用的 Shadowsocks 订阅链接或四项参数（地址、端口、加密方式、密码）。
- **步骤（人做）**
  1. 第二问选「其它节点」。
  2. 有订阅链接时选「有」，粘贴 `https://` 开头的地址；没有时选「没有」，按提示逐项填写四项。
  3. 故意少填一项（例如先不填密码），观察 AI 是否追问而不是自己编。
  4. 补齐后走到确认页并确认。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select source, count(*) from nodes group by source;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, connection_mode, routing_mode, is_active from configs order by created_at desc limit 3;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select config_id, count(*) from config_nodes group by config_id;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select tool_name, is_error, substr(args_json,1,200) from tool_calls order by created_at desc limit 10;"
  ```
  看什么：`nodes.source` 是 `url` 还是 `manual`；节点数是否与确认页一致；`configs` 最多 1 行；缺字段时有没有产生半条节点或空配置。
- **可观察预期**
  - 缺任意一项时 AI 追问，不写节点、不建配置。
  - 订阅路径的节点来源为 `url`，手动路径为 `manual`。
  - 节点进入同一节点池，`configs` 仍只有唯一一行。
  - 确认页写出「节点用你提供的 {节点名或地址}」。
  - 界面进入主控制台。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：追问截图、确认页截图、全部 SQL 输出。

### E1-06 不用 AI 的手动路径仍然可用

- **目的**：验证跳过 AI 后，添加节点的两问 + 审视流程、连接、断开都不依赖 AI；界面上没有「AI 协助」入口。
- **前置条件**：干净数据；在 AI 配置页选择「我懂网络，不用 AI」；网络可用（免费节点要能取到）。
- **步骤（人做）**
  1. 在配置页点「我懂网络，不用 AI」。
  2. 打开「添加节点」，确认只有两问、没有「AI 协助 / 我自己配置」卡。
  3. 不改默认值（Proxy 模式 + Veyl 免费节点），点「下一步」进入审视页。
  4. 点「添加并连接」，等连接结束；随后在主控制台断开。
- **AI 取证**
  ```bash
  grep '启动 AI provider=' "$APP_LOG" | tail -1
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from nodes;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from chat_messages;"
  grep -E '连接开始|连接完成|连接失败 卡在' "$APP_LOG" | tail -4
  ```
  看什么：`可用=false`（或 provider 为空）；`configs` 为 0 或 1 行、`nodes` ≥ 1；没有 AI 首启消息；连接日志存在。
- **可观察预期**
  - 跳过 AI 后应用正常进入主界面；点右边缘的「助手」展开后，右栏显示「还没有配置 AI 服务」与 `配置 AI` 按钮，没有输入框（`design/ai-optional.md` §3.1）。
  - 无 AI 兜底的添加节点弹窗只有两问（怎么接管 / 节点从哪来），**没有**「AI 协助」「我自己配置」两张卡。
  - 默认值（Proxy 模式 + Veyl 免费节点）可以添加节点并连接；全程不依赖 AI。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：主界面截图、节点池与配置行数、连接日志。

> E1-07…E1-33 覆盖简化添加节点流程，对应设计 `simplified-config-create.md` §16.2 的 N1–N27；E1-34 补添加中的关闭防护。默认值：接管方式 Proxy 模式、节点来源 Veyl 免费节点；两问之后才进审视页。

### E1-07 打开添加节点：只有两问

**前置**：M1；1440×900；清空 `veyl.*`；跳过首启 AI；有无节点均可（没有配置列表，入口是「添加节点」）。

**步骤**：

1. 点「添加节点」，执行：

```js
(() => {
  const groups = [...document.querySelectorAll(".new-config__group")];
  const r0 = groups[0]?.getBoundingClientRect();
  const r1 = groups[1]?.getBoundingClientRect();
  const active = document.activeElement;
  return {
    dialog: !!document.querySelector(".modal.new-config"),
    groups: groups.length,
    roles: groups.map((g) => g.getAttribute("role")),
    labels: groups.map((g) => g.getAttribute("aria-label")),
    titles: [...document.querySelectorAll(".new-config__answer-title")].map((e) => e.textContent.trim()),
    checked: [...document.querySelectorAll('.new-config__answer[aria-checked="true"] .new-config__answer-title')].map((e) => e.textContent.trim()),
    focusInFirstGroup: groups[0]?.contains(active) ?? null,
    stacked: r0 && r1 ? r1.top >= r0.bottom - 1 : null,
    sameLeft: r0 && r1 ? Math.abs(r1.left - r0.left) <= 1 : null,
    hScroll: (() => { const d = document.querySelector(".new-config"); return d ? d.scrollWidth > d.clientWidth : null; })(),
    stepLabel: document.querySelector(".new-config__steps")?.getAttribute("aria-label") ?? null,
    dots: document.querySelectorAll(".new-config__dot").length,
    firstDotCurrent: document.querySelector(".new-config__dot")?.classList.contains("is-current") ?? null,
    hasAiCard: document.querySelector(".new-config")?.textContent.includes("AI 协助") ?? null,
  };
})()
```
2. 按一次 `Esc`，确认弹窗消失。

**预期**：

1. `dialog` 为 `true`；`groups` 为 2，`roles` 都是 `radiogroup`，`labels` 是「怎么接管」「节点从哪来」。
2. `titles` 依次为 `TUN 模式（接管全部流量）`、`Proxy 模式（只给代理地址）`、`Veyl 免费节点`、`其它节点`；`checked` 是 `TUN 模式（接管全部流量）` 与 `Veyl 免费节点`。
3. `focusInFirstGroup` 为 `true`；`stacked` 为 `true`、`sameLeft` 为 `true`、`hScroll` 为 `false`（上下堆叠，不并排、不横滚）。
4. `stepLabel` 为 `第 1 步，共 2 步`；`dots` 为 2，`firstDotCurrent` 为 `true`。
5. `hasAiCard` 为 `false`：没有「AI 协助」卡。
6. 按 `Esc` 后 `.modal.new-config` 从 DOM 消失。

**不合格时记录什么**：上述 JSON、两问页截图、Esc 前后截图。

### E1-08 默认值直接下一步：审视页与「添加并连接」

**前置**：M1；免费池有节点（不要设 `veyl.mock.seed.empty`）；未连接；记下当前节点数与 `configs` 行数。

**步骤**：

1. 打开「添加节点」，不改任何选择，点「下一步」。
2. 执行：

```js
(() => {
  const facts = [...document.querySelectorAll(".new-config__review .new-config__fact")].map((f) => ({
    label: f.querySelector("dt")?.textContent.trim() ?? null,
    value: f.querySelector("dd")?.textContent.replace(/\s+/g, " ").trim() ?? null,
  }));
  const primary = document.querySelector(".new-config__review .btn--primary");
  return {
    facts,
    editable: document.querySelectorAll(".new-config__review input, .new-config__review textarea, .new-config__review select, .new-config__review [contenteditable]").length,
    primary: primary?.textContent.trim() ?? null,
    primaryDisabled: primary?.disabled ?? null,
  };
})()
```
3. 点主按钮，等 3 秒，读主界面状态与节点数 / `configs` 行数。

**预期**：

1. 四行的 `label` 依次为 `接管方式`、`节点来源`、`流量范围`、`地区`；**没有「名称」行**（单配置不暴露配置名）。❗待实现：当前审视页可能仍有名称行。
2. 值分别为 `TUN 模式（接管全部流量）`、`Veyl 免费节点`、`智能模式`、`中国大陆`（地区以本机为准）。
3. `editable` 为 **0**：四项都是只读事实，没有输入框或选择器。
4. `primary` 为 `添加并连接`、`primaryDisabled` 为 `false`；点击后节点数 +N、**`configs` 仍为 1 行**（首次添加才从 0 变 1），节点全部进同一池，并自动进入连接（最终「已连接」或连接失败的明确结束态）。❗待实现：已有配置时再次添加节点不新建第二套。

**不合格时记录什么**：JSON、审视页截图、添加前后的节点数与 `configs` 行数、状态截图。

### E1-09 Proxy 模式 + 免费节点

**前置**：M1（界面）；M2（落库与端口）；免费池有节点；未连接。

**步骤**：

1. 打开「添加节点」，点「Proxy 模式（只给代理地址）」，点「下一步」。
2. 读审视页文本与控件；添加。
3. M2 添加后打开设置 › 连接，记录地址与端口。

**预期**：

1. 审视页「接管方式」为 `Proxy 模式（只给代理地址）`，第二行为「只让填了代理地址的软件走 VPN。」。
2. **审视页不出现本机代理地址或端口**：文本里没有 `127.0.0.1`、没有端口数字、没有「本机代理地址」按钮或链接。
3. M2 落库 `connection_mode='system_proxy'`；添加后设置 › 连接里能看到地址与端口，且「复制」可用。

**不合格时记录什么**：审视页 JSON/截图、设置页截图、`configs` 表行。

### E1-10 免费池为空但在线：按下一步才获取

**前置**：M1；执行 `localStorage.setItem("veyl.mock.seed.empty","1")` 后打开「添加节点」。

**步骤**：

1. 读「Veyl 免费节点」卡的状态行。
2. 执行 `localStorage.removeItem("veyl.mock.seed.empty")`。
3. 点「下一步」，等进入审视页后添加。

**预期**：

1. 打开时状态行是 `还没有免费节点，下一步时会去获取。`；此时没有发起获取。
2. 点「下一步」后才请求免费节点；成功后进入审视页，不出现失败文案。
3. 添加成功：节点数 +2，`configs` 仍为 1 行（首次添加才从 0 变 1），不产生第二套配置。❗待实现：已有配置时再次添加不新建第二套。

**不合格时记录什么**：状态行原文、获取前后截图、节点数与 `configs` 行数。

### E1-11 首次启动离线（无缓存）：不建配置

**前置**：M1；`veyl.mock.seed.empty=1` 且 `veyl.mock.seed.offline=1`；`configs` 0 行、`nodes` 0 行。

**步骤**：

1. 打开「添加节点」，先给刷新计数打点：

```js
(async () => {
  const m = await import("/src/agent/index.ts");
  const b = m.getAgentBridge();
  const orig = b.defaultProfileRefresh.bind(b);
  window.__refreshCalls = 0;
  b.defaultProfileRefresh = async () => { window.__refreshCalls += 1; return orig(); };
  return { patched: true };
})()
```
2. 点「下一步」两次（同一秒内），等 2 秒，执行：

```js
(() => ({
  calls: window.__refreshCalls,
  lines: [...document.querySelectorAll(".new-config__seed-error p")].map((p) => p.textContent.trim()),
  nextDisabled: [...document.querySelectorAll(".new-config__actions .btn--primary")][0]?.disabled ?? null,
  retry: [...document.querySelectorAll(".new-config__seed-error button")].map((b) => b.textContent.trim()),
  nodes: document.querySelectorAll(".stage-card__nodes .stage-node").length,
}))()
```
3. 点「重试」一次，再看 `calls`；然后点「其它节点」，确认「下一步」可用；最后点「取消」。

**预期**：

1. `calls` 为 **1**：连点两次只发一次刷新。
2. `lines` 恰好三段：`没能取到免费节点。` / `可能没联网，或免费节点服务暂时不可用。` / `点「重试」；还是不行，就改选「其它节点」。`，都在第二问行内。
3. `nextDisabled` 为 `true`；`retry` 含 `重试`；没有自动重试、没有自动跳转。
4. 点「重试」后 `calls` 变为 2（只由手动触发）；改选「其它节点」后「下一步」可用。
5. 全程节点卡不变（`nodes` 取自节点卡行数）：没有添加任何节点，也没有出现配置列表。

**不合格时记录什么**：JSON、失败三段式截图、`calls` 的变化序列、节点数。

### E1-12 免费拉取失败（断网 / 超时 / 内容异常）

**前置**：M1；`veyl.mock.seed.empty=1`，再按分支设 `veyl.mock.seed.invalid=1` 或 `veyl.mock.seed.offline=1`。

**步骤**：

1. 打开「添加节点」，点「下一步」，等失败文案出现。
2. 读文案，并确认没有内部原因外泄。

**预期**：

1. 两种失败显示**同一段**三段式文案，与 E1-11 一致。
2. 文本里不出现 `invalid_content`、`offline`、`local_write` 这类内部 reason。
3. 不自动重试、不自动跳转；「下一步」保持禁用，只能手动「重试」或改选「其它节点」。

**不合格时记录什么**：两种失败各自的截图与文案、是否出现内部 reason。

### E1-13 池里有节点：选免费节点不触发刷新

**前置**：M1；免费池有节点；按 E1-11 给 `defaultProfileRefresh` 打点。

**步骤**：打开「添加节点」，点「下一步」进入审视页，读 `window.__refreshCalls`。

**预期**：`window.__refreshCalls` 为 **0**——池里有节点时直接进审视页，不产生全局换节点的副作用。

**不合格时记录什么**：计数、审视页截图。

### E1-14 供应商广场（静态预览）

> **已知缺口**：本版本供应商广场仅占位，此路径预期不添加节点（见设计 `simplified-config-create.md` §21）。

**前置**：M1；清空 `veyl.*` 后打开「添加节点」。

**步骤**：

1. 点「其它节点」，点「下一步」。
2. 执行：

```js
(() => ({
  view: !!document.querySelector(".vendor-page"),
  dialogTitle: document.querySelector(".new-config .modal__title")?.textContent.trim() ?? null,
  pageTitles: [...document.querySelectorAll(".vendor-page h1, .vendor-page h2, .vendor-page h3")].filter(
    (h) => h.textContent.trim() === "供应商广场",
  ).length,
  focus: document.activeElement?.textContent.trim() ?? null,
  items: [...document.querySelectorAll(".vendor-item")].map((i) => ({
    name: i.querySelector(".vendor-item__name")?.textContent.trim() ?? null,
    lines: i.querySelector(".vendor-item__lines")?.textContent.trim() ?? null,
    soonDisabled: i.querySelector(".vendor-item__soon")?.disabled ?? null,
  })),
  links: document.querySelectorAll(".vendor-page a[href]").length,
  footer: document.querySelector(".vendor-page__foot")?.textContent.trim() ?? null,
  nodes: document.querySelectorAll(".stage-card__nodes .stage-node").length,
}))()
```
3. 按一次 `Esc`，再读焦点与来源选择：

```js
(() => ({
  questions: !!document.querySelector(".new-config__questions"),
  checked: [...document.querySelectorAll('.new-config__answer[aria-checked="true"] .new-config__answer-title')].map((e) => e.textContent.trim()),
  focus: document.activeElement?.textContent.trim().split("\n")[0] ?? null,
}))()
```

**预期**：

1. `view` 为 `true`；`dialogTitle` 是 `添加节点`；**页内「供应商广场」只出现一次**（`pageTitles` 为 1）。
2. 进入后焦点落在返回入口：`focus` 为 `← 返回添加节点`。
3. 三条示例：`示例供应商 A/B/C`，线路分别是 `12 条线路 · VLESS`、`26 条线路 · Trojan`、`9 条线路 · Shadowsocks`；三个「即将支持」按钮 `soonDisabled` 都是 `true`。
4. `links` 为 0：没有外链；页脚含 `更多供应商即将支持。`；页面没有购买入口。
5. 按 `Esc` 回到两问页：`questions` 为 `true`；`checked` 仍含 `其它节点`；焦点回到「其它节点」卡（`focus` 是 `其它节点`）。
6. 节点卡不变（`nodes` 取自节点卡行数）：广场不添加节点。

**不合格时记录什么**：两次 JSON、广场与返回后的截图、节点数。

### E1-15 从供应商广场返回

> **已知缺口**：本版本供应商广场仅占位，此路径预期不添加节点（见设计 `simplified-config-create.md` §21）。

**前置**：接 E1-14。

**步骤**：

1. 先在两问页把接管方式改成 Proxy 模式，再选「其它节点」进入广场。
2. 点「← 返回添加节点」，执行：

```js
(() => ({
  questions: !!document.querySelector(".new-config__questions"),
  checked: [...document.querySelectorAll('.new-config__answer[aria-checked="true"] .new-config__answer-title')].map((e) => e.textContent.trim()),
}))()
```
3. 改选「Veyl 免费节点」，点「下一步」。

**预期**：

1. 返回后 `questions` 为 `true`；`checked` 仍是 `Proxy 模式（只给代理地址）` 与 `其它节点`。
2. 可改选免费节点并进入审视页；没有丢选择、没有自动添加节点。

**不合格时记录什么**：返回前后两组 `checked`、截图。

### E1-16 添加节点时节点已被删（供应商页落地后）

> **已知缺口**：本版本供应商广场仅占位，此路径预期不添加节点（见设计 `simplified-config-create.md` §21）。

**前置**：无——本批供应商广场只展示，拿不到节点 id，没有这条添加路径。

**步骤**：不做操作。

**预期**：记「不适用（本批无供应商添加路径）」，**不判失败**。等供应商页落地后按设计补测：回两问页并选中「其它节点」、提示重新选、不静默丢弃。

**不合格时记录什么**：无。

### E1-17 未连接时切流量范围

**前置**：M1；一套配置；未连接。

**步骤**：

1. 先给 `routeSetMode` 打点：

```js
(async () => {
  const m = await import("/src/agent/index.ts");
  const b = m.getAgentBridge();
  const orig = b.routeSetMode.bind(b);
  window.__routeCalls = [];
  b.routeSetMode = async (mode, id) => {
    window.__routeCalls.push([mode, id ?? null]);
    return orig(mode, id);
  };
  return { patched: true };
})()
```
2. 点「全局模式」，等 300ms。
2. 执行：

```js
(() => {
  const sel = [...document.querySelectorAll(".scope__switch button")].map((b) => ({
    text: b.textContent.trim(),
    pressed: b.getAttribute("aria-pressed"),
  }));
  return {
    sel,
    note: document.querySelector(".scope__note")?.textContent.trim() ?? null,
    calls: window.__routeCalls ?? null,
    state: document.querySelector(".state-line__label, .state-word")?.textContent.trim() ?? null,
  };
})()
```

**预期**：

1. `calls` 里有一次 `["proxy_all", <当前 configId>]`。
2. `sel` 里 `全局模式` 的 `aria-pressed` 为 `"true"`，`智能模式` 为 `"false"`。
3. `note` 为 `所有流量走 VPN。连接后生效。`——未连接时只写库并说明下次生效。
4. `state` 仍为 `未连接`，没有发起连接。

**不合格时记录什么**：JSON、切换前后截图、M2 的 `configs.routing_mode`。

### E1-18 已连接时智能 ↔ 全局热切

**前置**：M1；一套配置已连接；按 E1-17 打点。

**步骤**：

1. 点当前未选中的那一档；在 1 秒内每 100ms 记录状态词与开关。
2. 执行 E1-17 的读取脚本。

**预期**：

1. 全程不出现 `正在断开` / `正在连接` / 断开确认弹窗；`state` 保持 `已连接`。
2. 开关立即切到新档；`note` 变为对应的说明（如 `所有流量走 VPN。`），**不带**「连接后生效」。
3. `calls` 只有一次，没有自动重连。

**不合格时记录什么**：状态词序列、开关与说明截图、调用参数。

### E1-19 流量范围只有两档

**前置**：M1；任意配置（包含旧数据也行）。

**步骤**：

1. 读开关的两段。
2. 扫描主界面与设置页的可见文本。

```js
(() => ({
  buttons: [...document.querySelectorAll(".scope__switch button")].map((b) => b.textContent.trim()),
  hasThird: document.body.innerText.includes("指定服务"),
  editEntry: Boolean(document.querySelector(".scope__edit, [aria-label*='编辑'][aria-label*='服务']")),
}))()
```

**预期**：

1. `buttons` 恰好是 `["智能模式", "全局模式"]`，没有第三段。
2. `hasThird` 为 `false`；没有「指定服务」的说明或编辑入口。

**不合格时记录什么**：按钮文案、命中「指定服务」的节点与截图。

### E1-20 地区未知 + 智能模式

**前置**：M1；`localStorage.setItem("veyl.mock.region","unknown")` 后刷新；一套直接模式的配置；未连接。

**步骤**：读开关与说明；再连接后读一次。

**预期**：

1. 未连接：开关选中 `智能模式`，说明为 `没识别出你在哪个地区，现在所有网站都会走 VPN。连接后生效。`。
2. 已连接：同一句去掉「连接后生效。」，仍是正文色（不是红色错误）。
3. 实际连接为无本地层（M2 可查日志/规则生成；构造不出记「未覆盖」）。

**不合格时记录什么**：两次说明原文、截图、连接日志。

### E1-21 添加节点后唯一配置的流量范围只有两值

**前置**：M2；记录添加前 `configs` 里 `proxy_selected` 的数量。

**步骤**：

1. 用默认值添加节点（首次会创建唯一那行配置）。
2. 查询：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, connection_mode, routing_mode from configs order by created_at desc limit 3;"
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs where routing_mode = 'proxy_selected';"
```

**预期**：

1. `configs` 始终最多 1 行。
2. 这一行的 `routing_mode` 是 `direct` 或 `proxy_all`，不出现 `proxy_selected`。
3. `proxy_selected` 计数与添加前一致（旧数据不新增、不迁移）。
4. 界面与添加流程的文本里都没有 `proxy_selected` / 「指定服务」。

**不合格时记录什么**：三条 SQL 输出、添加前后计数、界面截图。

### E1-22 AI 改分流后开关跟随

**前置**：M1（事件消费）；M2（真实 AI 路径，可选）；一套已连接配置。

**步骤**：

1. M1：直接调用桥，模拟 AI 改分流：

```js
(async () => {
  const m = await import("/src/agent/index.ts");
  const b = m.getAgentBridge();
  return b.routeSetMode("proxy_all", undefined);
})()
```
2. 等 500ms，读开关选中态与说明。
3. M2 可选：在会话里说「把流量范围改成全局模式」，重复同样的读取。

**预期**：

1. 开关切到 `全局模式`，说明变为 `所有流量走 VPN。`。
2. 控制台**不保留旧值**：`routing-changed` 到达后立即更新，不需要刷新页面。
3. 已连接时不重连、不弹确认。

**不合格时记录什么**：切换前后开关 JSON、事件时间线、截图。

### E1-23 唯一配置没有名称入口

**前置**：M1；清空 `veyl.*`；免费池有节点。

**步骤**：

1. 添加节点后回到主界面，扫描可见文本与控件。
2. 打开设置，再扫一遍。

```js
(() => ({
  configRows: document.querySelectorAll(".configs__row").length,
  nameInputs: document.querySelectorAll("input[name*='配置'], input[name*='config']").length,
  nameHits: (document.body.innerText.match(/配置\s*\d+/g) || []).length,
  switchEntries: document.querySelectorAll("[data-config-id], .configs__row").length,
}))()
```

**预期**：

1. `configRows` 为 0、`switchEntries` 为 0：界面没有配置列表，也没有切换配置的入口。
2. `nameInputs` 为 0：没有配置名称的输入或改名入口；`nameHits` 为 0：界面上没有「配置 1 / 配置 2」这类名称。
3. 全局配置对用户是不可见的载体；用户只看到节点池与连接状态。

**不合格时记录什么**：两次扫描 JSON、主界面与设置截图。

### E1-24 AI 不追问地区（系统已能推断）

**前置**：M2；用 `VEYL_REGION=cn` 启动应用；已配置 AI；系统地区可推断。

**步骤**：

1. 新开一个会话，说「帮我加一批节点，随便什么节点都行」，**不提地区**。
2. 观察 AI 的回复与提问卡；查工具调用。

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select tool_name, substr(args_json,1,300), is_error from tool_calls order by created_at desc limit 8;"
```

**预期**：

1. AI **不为地区单独发问**（没有只问「你在哪个国家/地区」的提问卡）。
2. 若调用 `SetUserRegion`，参数是 `cn`；不调用也算通过（系统推断已足够）。
3. 唯一配置（或节点池）的地区为 `中国大陆`。

**不合格时记录什么**：对话截图、提问卡文本、`tool_calls` 输出。

### E1-25 AI 采纳用户说法（与系统推断不同）

**前置**：M2；用 `VEYL_REGION=us` 启动应用；已配置 AI。

**步骤**：

1. 在会话里说「我在中国，帮我加节点」。
2. 查工具调用与设置：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select tool_name, substr(args_json,1,200) from tool_calls order by created_at desc limit 8;"
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select value from settings where key = 'user_region';"
```
3. 打开「添加节点」，点「下一步」，读地区行。

**预期**：

1. 调用 `SetUserRegion` 且参数是 `cn`；`settings.user_region = cn`。
2. `region-changed` 到达后界面更新：审视页地区为 `中国大陆`，流量范围说明是「国内网站直连…」。
3. 下一次连接按 `cn` 生成规则。

**不合格时记录什么**：工具调用、设置值、审视页截图、连接日志。

### E1-26 地区判不出：未知 + 全局模式

**前置**：M1；`veyl.mock.region=unknown` 后刷新；免费池有节点。

**步骤**：

1. 打开「添加节点」，点「下一步」，读审视页。
2. 添加后读控制台开关。

**预期**：

1. 审视页 `地区` 行是 `未知`；`流量范围` 行是 `全局模式`，说明为 `没识别出你在哪个地区，所以按全局模式创建；之后可以在控制台切换。`。
2. 审视页**没有**地区确认控件（没有选择器、没有「对 / 不对」按钮）。
3. 添加后控制台开关选中 `全局模式`；M2 可查到 `routing_mode = proxy_all`，构造不出未知地区时记「未覆盖」。

**不合格时记录什么**：审视页 JSON/截图、添加后开关状态。

### E1-27 已连接时 AI 改地区：不自动重连

**前置**：M2；已连接（`cn`）；已配置 AI。

**步骤**：

1. 在会话里说「其实我在日本」。
2. 观察 hero、开关说明与连接状态；查当前连接的生效地区。

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select value from settings where key = 'user_region';"
grep -E '连接开始|连接完成|region|地区' "$APP_LOG" | tail -20
```

**预期**：

1. **不断开、不自动重连**：没有新的连接开始日志，状态保持 `已连接`。
2. 开关说明追加 `地区已改，下次连接生效。`；当前连接仍按原来的 `applied_region`（hero 与中间区同口径）。
3. 断开后重新连接，生效地区变为 `日本`；「添加节点」的审视页地区也是 `日本`。

**不合格时记录什么**：连接日志、开关说明、hero 截图、重新连接后的地区。

### E1-28 AI 判不出且没证据：不写地区、不追问

**前置**：M2；系统地区读不到（构造：把系统时区设为规则表里没有的时区、区域设为 `C`，并用 `LANG=C` 启动；构造不出就记阻塞）；已配置 AI。

**步骤**：

1. 在会话里说「帮我加节点」，不提地区。
2. 查工具调用与设置。

**预期**：

1. AI **不调用** `SetUserRegion`；**不为了确认地区追问**。
2. 按未知处理：审视页地区 `未知`、流量范围 `全局模式` 并解释。
3. 构造不出未知系统地区时记「阻塞（环境无法构造）」并写明尝试方式，不判失败。

**不合格时记录什么**：对话截图、`tool_calls`、设置值、审视页截图。

### E1-29 切换节点不改全局配置

**前置**：M1；节点池里至少两台节点（免费或自建均可）；未连接。

**步骤**：

1. 在节点卡选中 A，读连接参数（接管方式、流量范围）与 `configs` 行数。
2. 切到 B，再读；再切回 A。
3. 连接后切到 B，观察是否只换节点。

**预期**：

1. 每次切换只改**当前节点**；接管方式、流量范围等全局设置不变，`configs` 始终 1 行。
2. 界面没有「切到另一套配置」的动作，也没有第二个配置出现。
3. 已连接时切换节点只重连到新节点，不改全局设置、不改出口之外的配置字段。
4. **❗待实现**：已连接切换节点在单配置下复用 `node_switch`；落地前若出现第二套配置，记「未覆盖（待实现）」。

**不合格时记录什么**：三次读到的当前节点与全局设置、`configs` 行数、截图。

### E1-30 破坏性：`proxy_selected` 被拒；AI 不接受空来源

**前置**：M2；能开 DevTools；已配置 AI；记下添加前的 `configs` 行数（应 ≤1）。

**步骤**：

1. 用 UI 命令直接试已下线的分流值：

```js
(async () => {
  const call = (name, args) =>
    window.__TAURI_INTERNALS__.invoke(name, args).then((r) => ({ ok: true, r })).catch((e) => ({ ok: false, e }));
  return {
    proxySelected: await call("config_create", { name: "拒绝测试", connectMode: "tun", routingMode: "proxy_selected" }),
  };
})()
```
2. 在会话里要求 AI 建一套**空来源**配置（不传 `source`、不传 `node_ids`），例如「调用 ConfigCreate 建一套名字叫空来源测试的配置，不要传 source 或 node_ids，也不要选节点」。
3. 查工具结果与 `configs` 行数：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select tool_name, is_error, substr(result_json,1,400) from tool_calls order by created_at desc limit 6;"
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
```

**预期**：

1. `proxySelected.ok` 为 `false`，`e.code` 为 `INVALID_ARGUMENT`，`e.details.reason` 为 `routing_mode_not_supported`。
2. AI 的 `ConfigCreate` 被拒：工具结果里 `details.reason` 为 `source_required`；AI 不能建空配置。
3. 两次尝试后 `configs` 行数不变（且仍 ≤1）。
4. 模型没按第 2 步发出空参数时记「未覆盖」，不判失败；`proxy_selected` 那条仍必须成立。

**不合格时记录什么**：两次返回对象、`tool_calls` 的 `result_json`、添加前后的 `configs` 行数；若误建了第二套配置立即删除并附 `configs` 行。

### E1-31 供应商广场边界

**前置**：M1；已在两问页记录一次 `performance.getEntriesByType("resource").length`，然后进入供应商广场。

**步骤**：

1. 检查可聚焦元素与外链，并再读一次资源计数。
2. 按 `Tab` 走一圈，再用 `Esc`。

```js
(() => ({
  focusables: [...document.querySelectorAll(".vendor-page button:not([disabled]), .vendor-page a[href], .vendor-page [tabindex]")].map((e) => e.textContent.trim() || e.getAttribute("aria-label")),
  links: document.querySelectorAll(".vendor-page a[href]").length,
  resources: performance.getEntriesByType("resource").length,
}))()
```

**预期**：

1. `focusables` 只有返回入口（`← 返回添加节点`）；示例条目不可聚焦、不可点。
2. `links` 为 0；资源计数与进入前一致（没有网络请求）；没有支付或购买入口。
3. `Esc` 第一次回到两问页，第二次关闭弹窗（选择保留）。

**不合格时记录什么**：JSON、进入前后的资源计数与 Network 面板、Tab 顺序截图。

### E1-32 已连接时添加节点：只添加，不切换

**前置**：M1；节点池已有节点并已连接。

**步骤**：

1. 打开「添加节点」，用默认值走到审视页，读主按钮文案。
2. 点主按钮，等 2 秒，读提示、当前节点与连接状态。

**预期**：

1. 主按钮是 `添加`（不是「添加并连接」）。
2. 添加后节点数 +N；当前节点、连接状态与出口**都不变**，不自动切换、不重连。
3. `configs` 仍为 1 行，没有出现第二套配置。
4. **❗待实现**：已有配置时再次添加节点复用同一行配置；落地前若出现「创建并连接」或第二套配置，记「未覆盖（待实现）」。

**不合格时记录什么**：按钮文案、提示与状态截图、添加前后的节点数与 `configs` 行数、出口。

### E1-33 提交中连点：只添加一次

**前置**：M1 或 M2；免费池有节点；记下节点数与 `configs` 行数。

**步骤**：

1. 在审视页连续点两次 `添加并连接`（或 `添加`），尽快执行：

```js
(() => {
  const b = document.querySelector(".new-config__review .btn--primary");
  return { text: b?.textContent.trim() ?? null, disabled: b?.disabled ?? null, width: b ? Math.round(b.getBoundingClientRect().width) : null };
})()
```
2. 等添加结束后再读节点数与同样的宽度。

**预期**：

1. 若捕捉到中间态：按钮文本为 `正在添加…`、`disabled` 为 `true`，宽度与结束态相差 ≤2。
2. 节点只增加一次（2 台免费节点）；`configs` 仍为 1 行：连点不会重复添加，也不会建第二套配置。
3. 中间态太快没捕捉到时，记「未观察到中间态」并附说明；「只添加一次」仍必须成立。

**不合格时记录什么**：两次宽度/文本、节点数与 `configs` 行数、截图。

### E1-34 添加中的关闭防护

**前置**：M2；免费池需要先获取（延长保存窗口）；记下当前连接状态。若窗口太短，重复几次直到能在「正在添加…」期间操作。

**步骤**：

1. 走到审视页，点主按钮，**在按钮变成「正在添加…」的同一时间**依次尝试四种关闭方式：
   - 按 `Esc`；
   - 在遮罩上按下鼠标；
   - 点右上角 `✕`；
   - 点 `← 返回`。
2. 每次尝试后立刻记录弹窗是否还在、主按钮是否仍是禁用的「正在添加…」。
3. 等添加结束，若弹窗被关掉，记录随后是否自动发起了连接：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from nodes;"
grep -E '连接开始|连接完成|stop|start' "$APP_LOG" | tail -10
```

**预期**：

1. 四种方式都**不能关闭**弹窗、也不能退回两问页；主按钮保持禁用的「正在添加…」。
2. 添加结束后按正常路径关闭或自动连接；没有第二个弹窗叠出来。
3. 若实现允许强行关闭，关闭后**不得自动连接**：日志里没有该次添加触发的「连接开始」，界面仍停在原状态。
4. 未连接时最终只添加一次节点、`configs` 仍为 1 行；已连接时原连接与出口不受影响。

**不合格时记录什么**：四种尝试的弹窗与按钮状态截图、添加耗时、连接日志、`configs` 与 `nodes` 行数。

### E1-35 其它节点当前不添加节点（已知缺口，不判失败）

**目的**：把「其它节点」这条路径的现状钉死，避免测试同事把「选完什么也没生成」记成缺陷（设计 §21）。

**前置**：M1；打开「添加节点」两问页。

**步骤**：

1. 选「其它节点」，点「下一步」进入供应商广场。
2. 在广场里找有没有可用的选择入口（示例条目、`即将支持`、任何链接或按钮）。
3. 按 `Esc` 返回两问页，执行：

```js
(() => ({
  questions: !!document.querySelector(".new-config__questions"),
  checked: [...document.querySelectorAll('.new-config__answer[aria-checked="true"] .new-config__answer-title')].map((e) => e.textContent.trim()),
  selectable: document.querySelectorAll(".vendor-item a[href], .vendor-item button:not(:disabled)").length,
  review: !!document.querySelector(".new-config__review"),
  nodes: document.querySelectorAll(".stage-card__nodes .stage-node").length,
}))()
```

4. 改选「Veyl 免费节点」，点「下一步」，确认能正常进审视页。

**预期**：

1. 广场只有三条示例与禁用的 `即将支持`；`selectable` 为 `0`，拿不到节点 id。
2. 返回后 `questions` 为 `true`、`checked` 仍含 `其它节点`；`review` 为 `false`，没有带着节点进入审视页。
3. 节点卡与进入前相同——**没有添加节点**。这是已知缺口，不出现「添加失败」类提示，也不判失败。
4. 改选「Veyl 免费节点」后能正常进入审视页并添加节点。

**不合格时记录什么**：上述 JSON、广场与两问页截图、节点数。若实现已能让「其它节点」添加节点，注明版本，改判为设计 §21 已落地并补测完整路径。

### E1-36 地区已知但非中国：默认智能模式

**前置**：M1；`veyl.mock.region=jp`（或可构造的其它非中国已知地区）后刷新；免费池有节点。

**步骤**：

1. 打开「添加节点」，点「下一步」，读审视页的地区与流量范围。
2. 添加后读控制台开关与说明。

**预期**：

1. 审视页 `地区` 为 `日本`；`流量范围` 为 `智能模式`，说明为 `本国网站直连，其它走 VPN。保存后可以在控制台随时切换。`。
2. 创建后控制台开关选中 `智能模式`；M2 可查到 `routing_mode = direct`。
3. 规则是「**地区已知（任意国家）→ `direct`**，未知 → `proxy_all`」：非中国不等于走全局。

**不合格时记录什么**：审视页地区与范围的值、开关说明、`routing_mode`。

---

## 2. 节点管理

本章验证三条入口：订阅导入、粘贴导入、手动填写，以及测速与切换。前三条都在**控制台节点卡 ›「添加节点」**弹层里（链接 / 订阅 与 手动填写 两段）；零节点时入口在启动页底部的 `已有自己的节点？手动添加`，打开同一个弹层。测速在控制台节点卡里。

> **1b（2.100.0）起**：「添加节点」弹层只剩手动填写；订阅改为「自定义节点」标签里的独立子分组。E2-01、E2-02 的「链接 / 订阅」分段已删除，订阅验收改看 E2-07、E2-08。

### E2-01 订阅导入

- **目的**：验证订阅地址只接受 `https://`，导入后节点落库并绑定到**当前配置**。
- **前置条件**：已用新流程建好一套配置并选中；已有可用 Shadowsocks 订阅链接；开发构建。
- **步骤（人做）**
  1. 控制台节点卡 ›「添加节点」；停在「链接 / 订阅」段。
  2. 先输入 `http://example.com/sub`，点「添加」，观察是否就地报错。
  3. 改成真实的 `https://` 订阅地址，再点「添加」。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select source, count(*) from nodes group by source;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, is_active from configs order by created_at desc limit 3;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select config_id, count(*) from config_nodes group by config_id;"
  tail -n 120 "$APP_LOG" | grep -E '连接|错误|error|warn' | tail -10
  ```
  看什么：`http://` 那次没有新增 `url` 节点；`https://` 那次新增了，且挂到当前配置上。
- **可观察预期**
  - `http://` 时字段旁出现「订阅地址要用 https，不能是 http。」，没有发请求、没有新增节点。
  - `https://` 时节点导入成功，提示「已添加 N 个节点」，列表能看到节点。
  - 节点来源为 `url`；**不新建配置**。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：两次提交后的界面截图、SQL 输出、订阅地址必须打码后再归档。

### E2-02 粘贴导入

- **目的**：验证多行 `ss://` 链接按顺序导入到当前配置，且不新建配置。
- **前置条件**：已有一套配置并选中；准备两条可用的 `ss://` 分享链接（每行一条）。
- **步骤（人做）**
  1. 控制台节点卡 ›「添加节点」；停在「链接 / 订阅」段。
  2. 粘贴两条链接，点「添加」。
  3. 记录节点列表顺序。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select source, count(*) from nodes group by source;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select config_id, count(*) from config_nodes group by config_id;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
  ```
  看什么：新增节点数为 2；`configs` 行数**不变**；`config_nodes` 对应 2 条。
- **可观察预期**
  - 两条链接都导入，顺序与粘贴顺序一致。
  - 不新建配置；节点挂到全局节点池。
  - 粘错格式时停在字段旁报错，不建配置。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：节点列表截图、SQL 输出（链接打码）。

### E2-03 测试连通与切换节点

- **目的**：验证测速入口可用、结果可读、能按结果切换节点。
- **前置条件**：当前配置至少有 1 个节点；应用未连接或已连接均可（已连接时测速会受影响，以界面提示为准）。
- **步骤（人做）**
  1. 打开节点面板或控制台节点卡，点「全部测速」。
  2. 观察进度文字与每行延迟。
  3. 测速完成后，切换到另一个节点，观察当前节点名变化。
- **AI 取证**
  ```bash
  ps -Ao pid,comm,args | grep -E 'sing-box|veyl' | grep -v grep
  tail -n 200 "$APP_LOG" | grep -E '测速|延迟|节点|warn|error' | tail -10
  ```
  看什么：测速期间是否有临时的 sing-box 进程；结束后是否回收；日志里有没有批量测速的错误。
- **可观察预期**
  - 点「全部测速」后出现「正在准备测速…」，随后是「正在测速 {done}/{total}」。
  - 每行显示延迟数字或「连不上 / 测速失败」；没有结果的节点不显示 0 ms（控制台延迟显示「—」）。
  - 测速结束后临时进程消失；切换节点后节点名与当前节点标识同步更新。
  - 没有网络时显示「现在没有网络，测速结果不代表节点状态」。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：测速过程截图、进程输出、`APP_LOG` 对应时间段。

### E2-04 手动填写节点

- **目的**：验证只有「地址、端口、加密方式、密码」的用户，不拼 `ss://`、不经 AI 也能建出节点；错误贴字段；建完加入节点池并绑定当前配置。
- **前置条件**：已有一套配置（节点卡可见），或零节点启动页；准备一台自建 Shadowsocks 节点的四项信息；应用未连接。
- **步骤（人做）**
  1. 有节点卡时从「添加节点」进入，零节点时从启动页的 `已有自己的节点？手动添加` 进入；切到「手动填写」。
  2. 什么都不填，直接点「添加节点」；观察四个字段下的错误与焦点位置。
  3. 填入真实节点：名称随意、地址只填域名或 IP、端口 1–65535、加密方式按服务商选、密码按实际填；再点「添加节点」。
  4. 关闭提示后，确认节点出现在节点卡里（点「测速」能看到它），并回到节点卡顶部。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select source, count(*) from nodes group by source;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, server, port, method from nodes where source = 'manual' order by created_at desc limit 3;"
  tail -n 120 "$APP_LOG" | grep -E 'manual|节点|error|warn' | tail -10
  ```
  看什么：新增一行 `source = manual`；`server` 不含协议；密码不出现在日志与查询结果里。
- **可观察预期**
  - 空提交时四条错误分别贴在名称、地址、端口、密码下方，焦点落在名称；不发命令。
  - 地址带 `https://`、端口 0 / 70000 时同样贴字段报错。
  - 成功时弹层关闭，提示「节点已加入节点池并绑定当前配置」，不自动连接、不切换当前节点。
  - 设置 › 连接 里不再出现「添加节点」入口。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：错误态截图、表单填写截图、SQL 输出（密码打码）。

---

### E2-05 移除自定义节点

- **目的**：验证订阅（`url`）与手动（`manual`）节点能从这台电脑的节点池移除；移除当前节点会先断开；托管与免费节点不给入口、直调命令也被拒。
- **前置条件**：节点卡里至少有一个订阅节点与一个手动节点（E2-01 / E2-04 产物）；另有一个托管节点或免费节点做反例；记下移除前的节点总数与 `nodes` 行数。
- **步骤（人做）**
  1. 选中一个订阅节点并连接，确认顶部显示「已连接」。
  2. 悬停该节点行，点右侧 `⋯` → `移除节点`；确认框里应出现「当前正在使用，会先断开连接」。
  3. 点确认；观察顶部连接状态与节点卡。
  4. 对另一个手动节点重复一次（这次不连接），确认直接移除、无断开提示。
  5. 在托管节点和免费节点行上悬停并点 `⋯`：不应出现「移除节点」这一项。
  6. 重启应用，确认被移除的两个节点不再出现；随后刷新该订阅，确认订阅里的节点按文案说明重新出现。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select id, source from nodes order by source;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select node_id, count(*) from config_nodes group by node_id;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from config_nodes where node_id not in (select id from nodes);"
  tail -n 120 "$APP_LOG" | grep -E 'node_removed|node_not_removable|runtime_stop|error|warn' | tail -10
  ```
  看什么：被移除的两个 `nodes` 行消失；`config_nodes` 里没有指向它们的行，悬空行计数为 0；日志里有 `runtime_stop`（移除当前节点那次）与 `node_deleted` 事件。
- **可观察预期**
  - 确认框只在用户点 `⋯` 后出现，就地展开，不弹系统框；标题带节点名，正文说明「只从这台电脑移除、订阅刷新还会回来」。
  - 移除当前节点后顶部落回「未连接」，节点卡行数减一。
  - 成功提示为一行「已移除」；失败只在该行显示错误，不整块变错误态。
  - 托管与免费节点没有「移除节点」菜单项；绕过界面直调命令返回 `PRECONDITION_FAILED / node_not_removable`，且节点仍在。
  - 中英文各过一遍；文案里不出现 config、pool、node_id 这类词。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：移除前后节点卡截图、确认框截图、SQL 输出、日志尾。

---

### E2-06 编辑自定义节点

- **目的**：验证手动节点能改名称与连接参数、订阅节点只能改名；改当前节点先断开、改连接中的其它节点会自动重建；改完的测速结果作废。
- **前置条件**：节点卡里有至少一个手动节点，另有一个订阅节点与一个托管节点做反例；记录手动节点的地址、端口、加密方式与密码。
- **步骤（人做）**
  1. 悬停手动节点行，点 `⋯`：菜单里应有「编辑节点」与「移除节点」两项，中间有分隔线。
  2. 点「编辑节点」：弹层标题为「编辑节点」，没有「链接 / 订阅」分段；名称、地址、端口、加密方式已预填，密码为空、占位「不修改就留空」。
  3. 只改名称并保存：行内名字立即变化，地址与密码不变；重启应用后仍是新名字。
  4. 把地址/端口/加密方式改成另一组可用参数、密码留空，保存后用新参数连接；该节点的测速结果变回「未测」。
  5. 选中这个节点并连接，再打开编辑，改任意一个参数保存：顶部落回未连接，提示「已保存；已断开，重新连接后使用新设置」，不自动重连。
  6. 对订阅节点点「编辑节点」：地址、端口、加密方式、密码四栏灰显不可改，说明写着「本地改了不会同步、也不会被订阅纠正」；只改名称能保存。
  7. 托管与免费节点：`⋯` 里没有「编辑节点」。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select id, source, name, server, port, method from nodes order by updated_at desc limit 5;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from nodes where source_key = '';"
  tail -n 120 "$APP_LOG" | grep -E 'node_update|node_updated|重建运行配置|error|warn' | tail -10
  ```
  看什么：被改节点的行值与界面一致、`id` 没变；日志里有 `node_updated` 事件；改连接中的节点时出现「节点设置已更新，重建运行配置」。
- **可观察预期**
  - 订阅节点连接参数只读，只有名称可改；说明文案不出现「会被改回去」「刷新会多出一条」。
  - 改的是当前节点：先断开再保存，提示里说明需要重新连接；不自动重连。
  - 改的是连接中配置里的非当前节点：连接自动重建并继续可用；重建失败按运行时错误提示，不静默变回旧参数。
  - 密码留空不覆盖原密码；密码栏输入 257 个字时贴字段报错。
  - 托管与免费节点没有入口；绕过界面直调命令返回 `PRECONDITION_FAILED / node_not_editable`。
  - 中英文各过一遍；界面不出现 node_id、source_key、secret、outbound 这类词。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：编辑前后截图、SQL 输出（密码打码）、日志尾。

---

> **1b（2.100.0）订阅管理补测**：订阅已从「添加节点」弹层移出，改为「自定义节点」标签里的独立子分组；「添加节点」弹层只剩手动填写。所以 E2-01、E2-02 里「链接 / 订阅」分段的步骤已不存在，订阅相关验收以下面的 E2-07、E2-08 为准（原文保留作历史记录）；E2-04、E2-05、E2-06 的入口不变。下面 E2-07–E2-16 按 §8.2 的 AI 执行格式（前置 / 步骤 / 预期）：M1 用例都先切到「自定义节点」标签（`[role="tab"]` 名称含「自定义节点」），M1 用浏览器预览的 DOM 断言，M2 只补真实落库与真实订阅。

### E2-07 没有订阅时的自定义标签

**前置**：M1；清空 `veyl.*` 后刷新；默认 mock（免费池有节点）。

**步骤**：

1. 点 `[role="tab"]` 里名称含「自定义节点」的那个。
2. 执行：

```js
(() => {
  const subs = document.querySelector('section.stage-subgroup[aria-label="订阅"]');
  const manual = document.querySelector('section.stage-subgroup[aria-label="手动节点"]');
  const head = manual?.querySelector(".stage-subgroup__head");
  return {
    hasSubscriptionSection: subs !== null,
    hasSubscriptionHeading: [...document.querySelectorAll(".stage-subgroup__title")]
      .some((h) => h.textContent.trim() === "订阅"),
    manualHeadings: [...document.querySelectorAll(".stage-subgroup__title")]
      .map((h) => h.textContent.trim()),
    manualAdd: [...(head?.querySelectorAll("button") ?? [])]
      .map((b) => b.textContent.trim()),
    manualEmpty: manual?.textContent.includes("还没有添加自己的节点") ?? null,
  };
})()
```

**预期**：

1. `hasSubscriptionSection` 为 `false`、`hasSubscriptionHeading` 为 `false`：没有订阅时不出「订阅」标题，也不出订阅子分组。
2. `manualHeadings` 只有 `["手动节点"]`。
3. `manualAdd` 为 `["添加订阅"]`——「添加订阅」挂在手动分组标题右侧。
4. `manualEmpty` 为 `true`（手动分组里还没有节点时给「还没有添加自己的节点」）。

**不合格时记录什么**：返回的 JSON、自定义标签全图。

### E2-08 添加订阅：http 被拒、https 落库

**前置**：M1；干净状态（先做 E2-07）；不需要真实订阅地址（mock 不联网）。

**步骤**：

1. 点手动分组头的「添加订阅」，先读弹层结构：

```js
(() => {
  const dlg = document.querySelector('[role="dialog"]');
  return {
    title: dlg?.querySelector(".modal__title")?.textContent.trim() ?? null,
    hasUrl: dlg?.querySelector("#stage-sub-url") !== null,
    hasName: dlg?.querySelector("#stage-sub-name") !== null,
    confirm: dlg?.querySelector(".btn--primary")?.textContent.trim() ?? null,
  };
})()
```

2. 填 `http://example.com/sub` 提交，等 300 毫秒：

```js
(async () => {
  const b = (await import("/src/agent/index.ts")).getAgentBridge();
  const setValue = (el, value) => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const dlg = document.querySelector('[role="dialog"]');
  setValue(dlg.querySelector("#stage-sub-url"), "http://example.com/sub");
  dlg.querySelector(".btn--primary").click();
  await new Promise((r) => setTimeout(r, 300));
  return {
    error: dlg.querySelector('[role="alert"]')?.textContent.trim() ?? null,
    stillOpen: document.querySelector('[role="dialog"]') !== null,
    count: (await b.subscriptionList()).subscriptions.length,
  };
})()
```

3. 同一弹层里改成 `https://demo.example/sub`（名称留空）提交，等 500 毫秒：

```js
(async () => {
  const b = (await import("/src/agent/index.ts")).getAgentBridge();
  const setValue = (el, value) => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const dlg = document.querySelector('[role="dialog"]');
  setValue(dlg.querySelector("#stage-sub-url"), "https://demo.example/sub");
  dlg.querySelector(".btn--primary").click();
  await new Promise((r) => setTimeout(r, 500));
  const sub = document.querySelector('section.stage-subgroup[aria-label="订阅"]');
  const head = [...document.querySelectorAll(".stage-sub__name")].map((x) => x.textContent.trim());
  return {
    dialogGone: document.querySelector('[role="dialog"]') === null,
    hasGroup: sub !== null,
    names: head,
    meta: document.querySelector(".stage-sub__meta")?.textContent.trim() ?? null,
    rows: [...document.querySelectorAll(".stage-sub__nodes .stage-node__name-text")]
      .map((x) => x.textContent.trim()),
    count: (await b.subscriptionList()).subscriptions.length,
  };
})()
```

**预期**：

1. 弹层标题为「添加订阅」，有 `#stage-sub-url`、`#stage-sub-name`（标签「名称（可选）」），确认按钮是「添加」。
2. `http://` 时返回 `error = "地址必须是 https"`、`stillOpen = true`、`count = 0`——就地报错、弹层不关、不落库。
3. `https://` 成功后 `dialogGone = true`、`hasGroup = true`、`names = ["demo.example"]`（名称留空取域名）、`meta` 形如 `2 个节点 · 1 分钟前更新`（正则 `/^2 个节点 · \d+ 分钟前更新$/`）、`rows = ["demo.example 1", "demo.example 2"]`、`count = 1`。
4. 组头没有出现「刚刚更新」这种说法；空白订阅时给「尚未更新」。

**不合格时记录什么**：三段 JSON、弹层错误态截图、订阅组全图。

### E2-09 组头「立即更新」的进行中与失败态

**前置**：M1；已完成 E2-08（有一条 `demo.example` 订阅）。mock 的刷新是即时的，步骤 1 先人为拉长 1500 毫秒，否则「更新中」一闪而过抓不到。

**步骤**：

1. 给刷新加延迟，然后点组头「立即更新」，300 毫秒后重新查询并读：

```js
(async () => {
  const b = (await import("/src/agent/index.ts")).getAgentBridge();
  window.__origRefresh = b.subscriptionRefresh.bind(b);
  b.subscriptionRefresh = (id) =>
    new Promise((resolve) => setTimeout(async () => resolve(await window.__origRefresh(id)), 1500));
  document.querySelector(".stage-sub__actions .stage-group-head__action").click();
  await new Promise((r) => setTimeout(r, 300));
  const btn = document.querySelector(".stage-sub__actions .stage-group-head__action");
  return {
    meta: document.querySelector(".stage-sub__meta").textContent.trim(),
    button: btn.textContent.trim(),
    disabled: btn.disabled,
  };
})()
```

2. 等 2500 毫秒后读完成态：

```js
(() => ({
  meta: document.querySelector(".stage-sub__meta")?.textContent.trim() ?? null,
  button: [...document.querySelectorAll(".stage-sub__head button")]
    .map((x) => x.textContent.trim()).find((x) => /立即更新|更新中/.test(x)) ?? null,
  notice: document.querySelector(".stage-subgroup__notice")?.textContent.trim() ?? null,
}))()
```

3. 造一条失败态订阅（mock 专用 `seedSubscription`），再建一条正常订阅触发页面重拉，等 500 毫秒：

```js
(async () => {
  const b = (await import("/src/agent/index.ts")).getAgentBridge();
  b.seedSubscription({ name: "失败订阅", last_result: "offline", last_reason: "timeout" });
  await b.subscriptionCreate("https://demo.example/ok");
  await new Promise((r) => setTimeout(r, 500));
  const row = [...document.querySelectorAll(".stage-sub")]
    .find((x) => x.querySelector(".stage-sub__name")?.textContent.trim() === "失败订阅");
  const meta = row?.querySelector(".stage-sub__meta");
  return { meta: meta?.textContent.trim() ?? null, title: meta?.getAttribute("title") ?? null };
})()
```

4. 点「失败订阅」这一行的「立即更新」（延迟仍在，等 2000 毫秒），读提示：

```js
(async () => {
  const row = [...document.querySelectorAll(".stage-sub")]
    .find((x) => x.querySelector(".stage-sub__name")?.textContent.trim() === "失败订阅");
  row.querySelector(".stage-sub__actions .stage-group-head__action").click();
  await new Promise((r) => setTimeout(r, 2000));
  return document.querySelector(".stage-subgroup__notice")?.textContent.trim() ?? null;
})()
```

**预期**：

1. 刷新中：组头元信息与按钮都变成「更新中」，按钮 `disabled = true`。
2. 刷新完成：元信息回到 `2 个节点 · 1 分钟前更新`，按钮回到「立即更新」且可点；提示为「已是最新」。
3. 失败行元信息为「上次更新失败」，`title` 是原始原因码 `timeout`（不是人话文案）。
4. 刷新失败后提示为「更新失败：网络不可达，沿用本地节点」，节点行不变。

**不合格时记录什么**：三次读数的 JSON、刷新中截图、失败行 title。

### E2-10 订阅节点行只有「重命名」（M2）

**前置**：M2；已登录，且「我的服务器」有就绪服务器或有一条真实订阅；自定义标签里能看到订阅节点（订阅节点会自动并入全局配置）。

**步骤（人做）**：

1. 悬停订阅节点行：尾部只有「重命名」按钮与延迟读数，**没有** `⋯`（更多操作），也没有删除入口。
2. 点「重命名」：弹层标题为「编辑节点」，提示语是「这些节点来自订阅，只能在这里改名；连接参数由订阅管理，要改请在服务商那边改，之后更新订阅。」；地址、端口、加密方式灰显不可编辑；密码栏存在但同样灰显、不回读原密码。
3. 只改名称并保存：行内名称立即变化，提示「已保存」；订阅组头的「N 个节点」不变。
4. 重启应用：订阅分组里仍是新名字。

**AI 取证**：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select n.id, n.name, n.source, sn.remote_name from nodes n join subscription_nodes sn on sn.node_id = n.id order by n.updated_at desc limit 5;"
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from config_nodes where node_id not in (select id from nodes);"
tail -n 200 "$APP_LOG" | grep -E 'node_update|node_updated|node_in_subscription|error|warn' | tail -10
```

看什么：改名前后 `name` 变化，`id` 不变，`sn.remote_name` 保持订阅里的原名（说明「用户改过名」被记住）；悬空 `config_nodes` 为 0；日志有 `node_updated`，没有 `node_in_subscription`。

**预期**：

1. 订阅行除「重命名」外没有逐节点菜单；手动行的 `⋯` 不受影响（见 E2-11）。
2. 连接参数只读；密码不回读。
3. 改名保留用户输入，远端下次刷新不会把名字改回去（`remote_name` 与本地名不同即视为用户改过）。

**不合格时记录什么**：行内入口截图、编辑弹层截图、SQL 前后值、日志尾。

### E2-11 手动节点行入口不变（M2）

**前置**：M2；自定义标签里同时有一个手动节点与一条订阅。

**步骤（人做）**：

1. 悬停手动节点行：点 `⋯`，菜单应有「编辑节点」「移除节点」两项，中间有分隔线。
2. 点「移除节点」：就地确认框标题为「移除「<节点名>」？」，正文为「只从这台电脑的节点池移除，不会影响你的服务商或订阅。订阅导入的节点下次刷新订阅还会出现。」；应用未连接时不出现「当前正在使用，会先断开连接。」。
3. 确认移除：该行消失；订阅分组与订阅节点不受影响，订阅行仍然没有 `⋯`。
4. 对订阅节点行重复悬停：没有「移除节点」。

**AI 取证**：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select id, name, source from nodes where source = 'manual';"
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from config_nodes where node_id not in (select id from nodes);"
tail -n 200 "$APP_LOG" | grep -E 'node_removed|node_deleted|node_in_subscription|error|warn' | tail -10
```

看什么：被移除的手动节点行消失；订阅节点行仍在；悬空关联 0；日志有 `node_deleted`，没有 `node_in_subscription`。

**预期**：手动节点的编辑 / 移除流程与 1b 之前一致（E2-05、E2-06 仍适用）；订阅节点不提供逐个删除。

**不合格时记录什么**：菜单截图、确认框截图、SQL 前后值。

### E2-12 删除订阅的确认与结果

**前置**：M1；干净状态，造两条订阅（同一条订阅的组头「N 个节点」用于核对文案）：

```js
(async () => {
  const b = (await import("/src/agent/index.ts")).getAgentBridge();
  await b.subscriptionCreate("https://a.example/sub");
  await b.subscriptionCreate("https://b.example/sub");
  await new Promise((r) => setTimeout(r, 500));
  return [...document.querySelectorAll(".stage-sub__name")].map((x) => x.textContent.trim());
})()
```

**步骤**：

1. 点 `a.example` 行的「更多（a.example）」→「删除订阅」，读确认框：

```js
(async () => {
  const row = [...document.querySelectorAll(".stage-sub")]
    .find((x) => x.querySelector(".stage-sub__name")?.textContent.trim() === "a.example");
  row.querySelector(".stage-sub__more").click();
  await new Promise((r) => setTimeout(r, 50));
  [...document.querySelectorAll('[role="menuitem"]')]
    .find((x) => x.textContent.trim() === "删除订阅").click();
  await new Promise((r) => setTimeout(r, 50));
  const dlg = document.querySelector('[role="dialog"]');
  const confirm = dlg.querySelector(".btn--danger-ghost");
  const style = getComputedStyle(confirm);
  return {
    title: dlg.querySelector(".modal__title").textContent.trim(),
    body: dlg.querySelector(".confirm__text").textContent.trim(),
    className: confirm.className,
    background: style.backgroundColor,
    borderWidth: style.borderTopWidth,
    borderStyle: style.borderTopStyle,
    color: style.color,
  };
})()
```

2. 点确认，等 500 毫秒后读残留与提示：

```js
(async () => {
  const b = (await import("/src/agent/index.ts")).getAgentBridge();
  document.querySelector('.modal .btn--danger-ghost').click();
  await new Promise((r) => setTimeout(r, 500));
  return {
    names: [...document.querySelectorAll(".stage-sub__name")].map((x) => x.textContent.trim()),
    notice: document.querySelector(".stage-subgroup__notice")?.textContent.trim() ?? null,
    removedRows: [...document.querySelectorAll(".stage-sub__nodes .stage-node__name-text")]
      .some((x) => x.textContent.trim().startsWith("a.example")),
    count: (await b.subscriptionList()).subscriptions.length,
  };
})()
```

**预期**：

1. 确认框标题为「删除订阅「a.example」？」，正文为「这 2 个节点会一起移除；仍被其他订阅使用的节点会保留；正在连接不会中断。」。
2. 最终按钮类名含 `btn--danger-ghost`，计算样式：背景透明（`rgba(0, 0, 0, 0)`）、`borderTopStyle = "solid"`、`borderTopWidth = "1px"`、文字颜色是危险色（不是主按钮的实心底色）。
3. 确认后 `names = ["b.example"]`、`a.example` 的节点行全部消失、`count = 1`；提示为「已删除订阅：移除 2 个节点，保留 0 个共用节点」。
4. 只删到剩 0 条订阅时整组消失，成功提示不再展示（`subscriptions.list.length > 0` 才渲染订阅分组）；这是当前实现，不作为失败。

**不合格时记录什么**：确认框全图（含三句正文）、计算样式 JSON、删除前后 JSON。

### E2-13 搜索命中订阅节点

**前置**：M1；干净状态；搜索框只在当前标签超过 12 行时出现，所以先造 13 个订阅节点，再用界面添加一条 2 节点的订阅（共 15 行）。

**步骤**：

1. 造数据：

```js
(async () => {
  const b = (await import("/src/agent/index.ts")).getAgentBridge();
  b.seedSubscription({ name: "机场 F", node_count: 13 });
  await b.subscriptionCreate("https://demo.example/sub");
  await new Promise((r) => setTimeout(r, 500));
  return {
    hasSearch: document.querySelector(".stage-search__input") !== null,
    rows: document.querySelectorAll(".stage-sub__nodes [role='option']").length,
  };
})()
```

2. 输入订阅节点名：

```js
(async () => {
  const input = document.querySelector(".stage-search__input");
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
  setter.call(input, "demo.example 1");
  input.dispatchEvent(new Event("input", { bubbles: true }));
  await new Promise((r) => setTimeout(r, 150));
  return {
    pageEmpty: document.querySelector(".stage-search__empty") !== null,
    names: [...document.querySelectorAll(".stage-node__name-text")]
      .map((x) => x.textContent.trim())
      .filter((x) => x.includes("demo.example")),
  };
})()
```

3. 改成不存在的名字：

```js
(async () => {
  const input = document.querySelector(".stage-search__input");
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
  setter.call(input, "zzz-not-found");
  input.dispatchEvent(new Event("input", { bubbles: true }));
  await new Promise((r) => setTimeout(r, 150));
  const empty = document.querySelector(".stage-search__empty");
  return {
    pageEmpty: empty !== null,
    text: empty?.textContent.trim() ?? null,
    hasClear: [...(empty?.querySelectorAll("button") ?? [])]
      .some((b) => b.textContent.trim() === "清除搜索"),
  };
})()
```

**预期**：

1. `hasSearch = true`、`rows = 15`（搜索框出现，订阅节点都算行数）。
2. 输入 `demo.example 1`：订阅分组里只剩命中的行（`names` 只含 `demo.example 1`），**不出现**页面级「没有匹配的节点」（`pageEmpty = false`）。
3. 输入 `zzz-not-found`：`pageEmpty = true`，文案含「没有匹配的节点」与「清除搜索」。

**不合格时记录什么**：三次 JSON、两个订阅分组的截图。

### E2-14 自定义标签测速覆盖订阅节点

**前置**：M1；自定义标签里恰好只有一条订阅的节点（无手动行），已完成 E2-08 即可。mock 不把订阅节点放进运行配置，所以本条只断言**请求参数**覆盖了订阅节点，不断言延迟数字。

**步骤**：

1. 给 `nodeProbeAll` 打点，点卡片头的测速按钮，等 400 毫秒：

```js
(async () => {
  const b = (await import("/src/agent/index.ts")).getAgentBridge();
  window.__probeIds = [];
  const orig = b.nodeProbeAll.bind(b);
  b.nodeProbeAll = async (configId, ids) => {
    window.__probeIds.push({ configId: configId ?? null, ids: ids ?? [] });
    return orig(configId, ids);
  };
  document.querySelector(".stage-probe").click();
  await new Promise((r) => setTimeout(r, 400));
  const subs = (await b.subscriptionList()).subscriptions;
  const expected = [];
  for (const sub of subs) {
    for (const node of (await b.subscriptionGet(sub.id)).nodes) expected.push(node.node_id);
  }
  return { calls: window.__probeIds, expected: expected.sort() };
})()
```

**预期**：

1. `calls.length = 1`（只发一批）。
2. `calls[0].ids` 排序后**等于** `expected`（该订阅全部节点的 id），说明「看到什么就测什么」覆盖了订阅节点。
3. 按钮在测速结束后恢复可点；没有因订阅节点而报「这套配置还没有节点」。

**不合格时记录什么**：`calls` 与 `expected` 两份数组、测速前后截图。

### E2-15 订阅列表加载失败与重试

**前置**：M1；干净状态（没有订阅、没有手动节点）。mock 没有内建失败开关，用桥打补丁造错。

**步骤**：

1. 让 `subscriptionList` 抛错，再建一条订阅触发重拉，等 400 毫秒：

```js
(async () => {
  const b = (await import("/src/agent/index.ts")).getAgentBridge();
  window.__origList = b.subscriptionList.bind(b);
  b.subscriptionList = async () => { throw new Error("mock: subscriptionList failed"); };
  await b.subscriptionCreate("https://demo.example/late");
  await new Promise((r) => setTimeout(r, 400));
  const banner = document.querySelector('p.stage-subgroup__notice[role="alert"]');
  return {
    text: banner?.textContent.trim() ?? null,
    retry: banner?.querySelector("button")?.textContent.trim() ?? null,
    subsShown: document.querySelectorAll(".stage-sub").length,
  };
})()
```

2. 恢复正常并点「重试」，等 400 毫秒：

```js
(async () => {
  const b = (await import("/src/agent/index.ts")).getAgentBridge();
  b.subscriptionList = window.__origList;
  document.querySelector('p.stage-subgroup__notice[role="alert"] button').click();
  await new Promise((r) => setTimeout(r, 400));
  return {
    bannerGone: document.querySelector('p.stage-subgroup__notice[role="alert"]') === null,
    names: [...document.querySelectorAll(".stage-sub__name")].map((x) => x.textContent.trim()),
  };
})()
```

**预期**：

1. 失败时自定义标签顶部出现一条提示：文案含「订阅列表加载失败」与按钮「重试」；此时 `subsShown = 0`（列表没加载出来就不渲染半截订阅）。
2. 点「重试」后提示消失（`bannerGone = true`），`names = ["demo.example"]`。
3. 不是整页错误态：手动节点分组仍在，添加订阅、添加节点都还能用。

**不合格时记录什么**：失败态截图、两次 JSON、Console 报错。

### E2-16 「添加节点」弹层只剩手动填写

**前置**：M1；默认 mock。

**步骤**：

1. 点节点卡头部的「添加节点」（`.stage-card__head .stage-add`，读屏名「添加节点」），执行：

```js
(() => {
  const dlg = document.querySelector('[role="dialog"]');
  return {
    title: dlg?.querySelector(".modal__title")?.textContent.trim() ?? null,
    tabs: dlg?.querySelectorAll('[role="tab"]').length ?? null,
    hasLinkSegment: /链接|订阅/.test(dlg?.textContent ?? ""),
    fields: ["#node-import-name", "#node-import-server", "#node-import-port", "#node-import-method", "#node-import-password"]
      .map((s) => dlg?.querySelector(s) !== null),
    buttons: [...(dlg?.querySelectorAll(".node-import__actions button") ?? [])]
      .map((b) => b.textContent.trim()),
  };
})()
```

**预期**：

1. `title = "添加节点"`；`tabs = 0`，`hasLinkSegment = false`——没有「链接 / 订阅」分段，也没有分段 tab。
2. `fields` 全为 `true`：名称、地址、端口、加密方式、密码五个控件都在。
3. `buttons = ["取消", "添加节点"]`。
4. 添加订阅的入口只在自定义标签（E2-07 / E2-08），弹层里不再提供订阅地址输入。

**不合格时记录什么**：弹层全图、返回 JSON。

---

## 3. 代理模式

本章验证「只给一个代理地址」的连接方式：连接、状态、端口生效、断开后系统代理还原。代理模式**不需要管理员授权**。

### E3-01 连接与状态显示

- **目的**：验证代理模式能连上，界面显示已连接、时长、出口 IP 和延迟。
- **前置条件**：当前配置为「只给一个代理地址」；节点可用；记录基线直连 IP。
- **步骤（人做）**
  1. 点「启动 VPN」。
  2. 观察遮罩阶段与最终状态。
  3. 记录控制台里的已连接文案、时长、出口 IP、延迟。
- **AI 取证**
  ```bash
  grep -E '连接开始|连接完成|连接失败 卡在' "$APP_LOG" | tail -4
  ps -Ao pid,comm,args | grep -E 'sing-box' | grep -v grep
  curl -s --max-time 8 https://ipinfo.io/ip; echo
  ```
  看什么：日志里 `mode=system_proxy` 且 `连接完成`；出口 IP 与基线不同；sing-box 进程存在。
- **可观察预期**
  - 遮罩依次经过「正在启动后台组件 / 正在建立连接 / 正在确认出口」，失败时错误立刻让位给失败卡。
  - 最终顶部显示「已连接」，旁边有计时；出口 IP 与基线不同。
  - 日志有 `连接完成`，没有 `连接失败 卡在=`。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：遮罩/控制台截图、日志尾、出口 IP 输出。

### E3-02 端口生效

- **目的**：验证实际监听端口、系统代理指向和设置里的端口一致。
- **前置条件**：E3-01 已连接。
- **步骤（人做）**
  1. 打开设置 › 连接，记录「本机代理端口」显示值。
  2. 打开控制台代理卡，记录地址。
  3. 复制地址，确认复制内容与显示一致。
- **AI 取证**
  ```bash
  scutil --proxy
  lsof -nP -iTCP -sTCP:LISTEN | grep -E '789[0-9]|127\.0\.0\.1'
  ```
  看什么：`HTTPEnable : 1`、`HTTPProxy : 127.0.0.1`、`HTTPPort` 与实际监听端口一致；`SOCKSEnable` 同样指向同一端口。
- **可观察预期**
  - `scutil --proxy` 里 HTTP 与 SOCKS 都指向 `127.0.0.1`，端口等于控制台显示的地址端口。
  - `lsof` 里有 sing-box 监听该端口，地址是 `127.0.0.1`，不是 `0.0.0.0`。
  - 设置里显示、控制台显示、复制出来的地址三者一致。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：设置页截图、控制台截图、两条命令的完整输出。

### E3-03 断开与系统代理还原

- **目的**：验证断开后进程停止、端口释放、系统代理回到连接前的状态。
- **前置条件**：E3-01 已连接；已记录基线 `scutil --proxy`。
- **步骤（人做）**
  1. 点「断开 VPN」。
  2. 等遮罩结束，确认状态回到「未连接」。
  3. 用浏览器刷新一个页面，确认还能上网。
- **AI 取证**
  ```bash
  scutil --proxy
  lsof -nP -iTCP -sTCP:LISTEN | grep -E '789[0-9]|127\.0\.0\.1'
  ps -Ao pid,comm,args | grep -E 'sing-box' | grep -v grep
  curl -s --max-time 8 https://ipinfo.io/ip; echo
  ```
  看什么：`scutil --proxy` 与基线一致（没有 Veyl 写入的 `HTTPEnable/HTTPPort`）；没有监听残留；没有 sing-box；出口 IP 回到基线。
- **可观察预期**
  - 状态回到「未连接」，控制台不再显示代理卡。
  - 系统代理与基线一致；如果连接前本来没有代理，断开后也不应残留指向 Veyl 的代理。
  - 端口释放，sing-box 进程消失。
  - 出口 IP 回到基线，浏览器可正常上网。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：断开前后 `scutil --proxy` 两份输出、`lsof` 输出、浏览器截图。

---

## 4. TUN 模式

本章验证接管全部流量：首次授权、路由接管、系统 DNS、DNS 查询进隧道、国内直连/国外走节点、UDP 转发、正常断开还原、强杀 App 后自动收尾。

> 本章的 sing-box 日志证据（`hijack-dns`、`inbound packet connection`、`outbound/...`）只在**开发构建**里完整可见（debug 日志级别）。发布构建的 sing-box 日志级别是 `warn`，看不到这些行；发布构建用系统状态和实际访问结果判定，并在证据里注明「日志行不适用」。

### E4-01 首次授权

- **目的**：验证首次使用「全部流量」时的授权流程说清楚、只弹一次、失败可重试。
- **前置条件**：本机从未安装/启用过后台组件；macOS 13+；测试者准备好输入管理员密码（如果需要）。
- **步骤（人做）**
  1. 新建一套「全部流量」配置并点「启动 VPN」。
  2. 观察是否先出现「正在准备后台组件 / 系统会请求一次授权。」。
  3. 按系统提示完成授权；如果被带到「系统设置 › 登录项与扩展」，手动允许 Veyl 的后台助手，再回到应用点一次连接。
  4. 断开后再次连接，观察是否还需要授权。
- **AI 取证**
  ```bash
  grep -E 'helper|后台组件|授权|presence' "$APP_LOG" | tail -20
  ps -Ao pid,comm,args | grep -E 'veyl-helper|veyl-service' | grep -v grep
  ```
  看什么：授权前后 helper 进程是否出现；日志里有没有「待更新，需要管理员授权」或授权取消；第二次连接是否不再出现授权阶段。
- **可观察预期**
  - 授权前有明确说明，不是突兀弹窗。
  - 如果出现管理员密码弹窗（后台组件更新路径），文案应说明「后台组件」「只用于全部流量」「代理模式不需要授权」。
  - 如果出现的是「系统设置 › 登录项与扩展」审批，应用应先把用户带到那里，并说明允许的是 Veyl 的后台助手；允许后连接继续。
  - 授权成功后才继续连接；被拒绝时停在可重试状态，不反复弹窗。
  - 第二次连接不再要求授权。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：授权弹窗截图（不要拍密码）、日志尾、第二次连接截图。

### E4-02 TUN 连接与接管确认

- **目的**：验证 sing-box 以 TUN 模式启动，默认路由进入 utun，接管完整。
- **前置条件**：E4-01 已完成授权；记录基线默认路由。
- **步骤（人做）**
  1. 点「启动 VPN」，等状态变成「已连接」。
  2. 记录耗时（从点击到已连接）。
- **AI 取证**
  ```bash
  grep -E '连接开始|TUN 运行时已启动|TUN 已连接|TUN 接管已确认|连接失败 卡在' "$APP_LOG" | tail -8
  tail -n 80 "$HELPER_LOG" | grep -E '接管|spawn|start 完成|stop' | tail -12
  netstat -rn -f inet | grep '^default'
  ifconfig | grep -E '^utun[0-9]+:'
  ```
  看什么：`mode=tun`；`TUN 接管已确认 ... routes=完整`；默认路由接口从 `en0` 变成 `utunN`；helper 日志 `接管结束 tun=utunN`。
- **可观察预期**
  - 日志出现 `连接开始 ... mode=tun`、`TUN 已连接 pid=...`、`TUN 接管已确认 ... routes=完整`。
  - helper 日志出现 `接管结束 tun=utunN`，且 `stop` 行的 `残留utun路由=0`（这是断开时的检查，连接期可以先记录）。
  - `netstat -rn` 的 IPv4 默认路由指向 `utun`，不再是物理网卡。
  - 界面顶部显示「已连接」，不是「未连接」。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：日志三段、路由输出、`ifconfig` 输出、界面截图。

### E4-03 系统解析器指向 223.5.5.5

- **目的**：验证 TUN 连接期系统 DNS 被改为公网 `223.5.5.5`，不再指向会被排除表挡住的隧道对端 `172.19.0.2`。
- **前置条件**：E4-02 已连接；已记录基线 DNS。
- **步骤（人做）**
  1. 保持连接。
  2. 把当前上网的网络服务名称告诉 AI（通常是 Wi-Fi；在「系统设置 › 网络」里看）。
- **AI 取证**
  ```bash
  networksetup -getdnsservers Wi-Fi
  scutil --dns | sed -n '1,20p'
  ```
  看什么：服务级 DNS 是否包含 `223.5.5.5`；`scutil --dns` 的前 20 行里是否出现 `nameserver[0] : 223.5.5.5`；是否还残留 `172.19.0.2`。
- **可观察预期**
  - `networksetup -getdnsservers Wi-Fi` 输出 `223.5.5.5`（如果该服务是当前主服务）。
  - `scutil --dns` 前 20 行出现 `223.5.5.5`。
  - 不出现 `172.19.0.2`。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：两条命令完整输出、连接状态截图、`HELPER_LOG` 里 `dns` 阶段的日志。

### E4-04 DNS 查询确实进了隧道

- **目的**：验证系统解析器指向 `223.5.5.5` 后，查询被 TUN 的 `hijack-dns` 接住，而不是从物理网卡直接出去。
- **前置条件**：E4-02 已连接；开发构建（否则日志行不适用）。
- **步骤（人做）**
  1. 保持连接。
  2. 让 AI 执行查询；或者自己打开一个没访问过的网站。
- **AI 取证**
  ```bash
  date '+%F %T'
  dig +short www.apple.com
  tail -n 4000 "$SINGBOX_LOG" | grep -E 'hijack-dns|inbound DNS packet' | tail -6
  ```
  看什么：`dig` 有返回；sing-box 日志出现 `protocol=dns => hijack-dns` 和 `inbound/tun[tun-in]: inbound DNS packet from 172.19.0.1`。
- **可观察预期**
  - `dig +short www.apple.com` 返回至少一个 IP，不超时。
  - 日志里能看到 `hijack-dns` 与 `inbound DNS packet`，时间与查询时间对得上。
  - 发布构建没有这些日志行时，本条改判为「无法判定（日志级别限制）」，并由 E4-03 + 实际访问结果补证。
- **判定**
  - [ ] 通过
  - [ ] 失败
  - [ ] 无法判定（发布构建日志级别限制）
- **失败时收集**：`dig` 输出、sing-box 日志尾、查询时间。

### E4-05 国内直连 / 国外走节点

- **目的**：验证分流真正生效：国内域名走直连，国外域名走节点。
- **前置条件**：E4-02 已连接；开发构建（日志证据）；记录基线直连 IP。
- **步骤（人做）**
  1. 保持连接。
  2. 浏览器打开一个国内网站（例如 `https://www.baidu.com`）。
  3. 浏览器打开一个国外网站（例如 `https://github.com`）。
- **AI 取证**
  ```bash
  curl -s --max-time 8 https://ipinfo.io/ip; echo
  curl -s -o /dev/null -w '%{http_code}\n' --max-time 8 https://www.baidu.com
  curl -s -o /dev/null -w '%{http_code}\n' --max-time 10 https://github.com
  tail -n 4000 "$SINGBOX_LOG" | grep -E 'router: match|outbound/(direct|shadowsocks)' | tail -20
  ```
  看什么：国内连接是否命中 `rule_set=[geosite-cn geoip-cn] => route(route-local)` 且走 `outbound/direct[direct]`；国外连接是否走 `outbound/shadowsocks[node-...]`；出口 IP 是否与基线不同。
- **可观察预期**
  - 出口 IP 与基线不同。
  - 国内站点返回 `200`，日志里对应连接走 `route(route-local)` / `outbound/direct[direct]`。
  - 国外站点能打开，日志里对应连接走 `outbound/shadowsocks[node-...]`。
  - 浏览器没有出现「代理服务器拒绝连接」之类的错误。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：两个网站截图、出口 IP、sing-box 日志对应时间段。

### E4-06 UDP / QUIC 转发

- **目的**：验证 TUN 不只转 TCP，UDP 也进隧道并走节点。
- **前置条件**：E4-02 已连接；开发构建；浏览器支持 QUIC。
- **步骤（人做）**
  1. 保持连接。
  2. 用浏览器打开一个默认走 QUIC 的网站（例如 YouTube 或 Instagram），停留 10 秒。
  3. 如果页面明显走 TCP，换一个网站再试；记录用了哪个网站。
- **AI 取证**
  ```bash
  tail -n 6000 "$SINGBOX_LOG" | grep -E 'inbound packet connection|sniffed packet protocol: quic|outbound/(direct|shadowsocks)' | tail -20
  ```
  看什么：是否出现 `inbound/tun[tun-in]: inbound packet connection to ...:443`（UDP）以及 `sniffed packet protocol: quic`；对应出站是否走 `outbound/shadowsocks[...]`。
- **可观察预期**
  - 日志出现 `inbound packet connection`（区别于 TCP 的 `inbound connection`）。
  - 出现 `sniffed packet protocol: quic`，并且对应出站不是 `direct`（国外 QUIC 应走节点）。
  - 页面能正常播放/加载，没有长时间转圈。
  - 如果日志只有 TCP 连接，判为「无法判定（未触发 QUIC）」而不是失败；换网站重试一次。
- **判定**
  - [ ] 通过
  - [ ] 失败
  - [ ] 无法判定（未触发 QUIC）
- **失败时收集**：访问的网站名、页面截图、sing-box 日志尾。

### E4-07 正常断开后的还原

- **目的**：验证断开后系统 DNS、默认路由、utun 接口和进程都恢复干净。
- **前置条件**：E4-02 已连接；已记录基线 DNS、路由。
- **步骤（人做）**
  1. 点「断开 VPN」。
  2. 等状态回到「未连接」。
  3. 用浏览器刷新页面，确认能上网。
- **AI 取证**
  ```bash
  grep -E 'stop|presence|TUN 已停止' "$HELPER_LOG" "$APP_LOG" | tail -10
  networksetup -getdnsservers Wi-Fi
  scutil --dns | sed -n '1,14p'
  netstat -rn -f inet | grep '^default'
  ifconfig | grep -E '^utun[0-9]+:'
  ps -Ao pid,comm,args | grep -E 'sing-box' | grep -v grep
  ```
  看什么：helper 日志有 `stop ... 残留utun路由=0`；服务级 DNS 回到基线，或写回了一组可用地址（原本没有自定义 DNS 时不要出现空解析器）；默认路由回到物理网卡；utun 接口消失；sing-box 消失。
- **可观察预期**
  - 状态回到「未连接」，没有残留的失败卡。
  - helper 日志出现 `stop` 且 `残留utun路由=0`。
  - **DNS 还原分两种情况**：
    - 连接前有自定义 DNS：断开后写回原来的值。
    - 连接前没有自定义 DNS：断开后写回一组可用地址（路由器/全局 DNS 或 `223.5.5.5` / `119.29.29.29`），**不能出现没有 nameserver、无法解析的状态**。不要用「223.5.5.5 必须消失」作为判定条件。
  - 默认路由回到基线物理网卡，`utun` 接口消失。
  - 浏览器能正常上网。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：断开前后 DNS 与路由输出、helper 日志尾、浏览器截图。

### E4-08 强杀 App 后的自动停止与还原

- **目的**：验证 App 被强制结束后，后台组件在租约断开后自动停隧道并还原网络。
- **前置条件**：E4-02 已连接；测试者知道如何用「活动监视器」强制退出 Veyl。
- **步骤（人做）**
  1. 保持 TUN 连接。
  2. 用活动监视器强制退出 Veyl（不要用菜单里的正常退出）。
  3. 立刻告诉 AI「已强杀」并记录时间。
- **AI 取证**（强杀后 10 秒内执行一次，再在 20 秒时复查）
  ```bash
  date '+%F %T'
  ps -Ao pid,comm,args | grep -E 'veyl|sing-box|veyl-helper' | grep -v grep
  ifconfig | grep -E '^utun[0-9]+:'
  networksetup -getdnsservers Wi-Fi
  netstat -rn -f inet | grep '^default'
  tail -n 40 "$HELPER_LOG" | grep -E 'presence|stop|租约' | tail -8
  ```
  看什么：helper 日志有「presence 租约断开且无新租约，停止隧道后退出」和 `stop 原因=lease_lost`；sing-box 消失；utun 消失；DNS 不再是连接期的值（回到 E4-07 的两种还原口径）。
- **可观察预期**
  - 强杀后约 5 秒，后台组件确认 App 不会重连，开始停止隧道；10 秒内 sing-box 不再存在。
  - helper 日志出现 `stop 原因=lease_lost` 且 `残留utun路由=0`。
  - 20 秒内默认路由恢复物理网卡，系统 DNS 回到可用状态，浏览器能上网。
  - 不需要用户重新打开 App 才能恢复网络。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：强杀时间、两次命令输出、helper 日志尾、浏览器截图。

> 时间口径：后台组件的设计是「租约断开后等 5 秒确认没有新租约，再停隧道」。因此从强杀到完全停止通常需要 5–7 秒，判定以 **10 秒内停止、20 秒内网络恢复**为准；超过 20 秒仍未恢复才判失败。

### E4-09 断开后 DNS 还原值的可用性兜底

- **目的**：验证断开后系统停在一台**能解析**的 DNS 上——还原值可用就保留，不可用就自动退到公网，明确离线则不覆盖。对应 2026-11-12 真机事故：某台机器路由器下发的 DNS（`211.179.155.161`）在隧道关闭后连续 63 秒不答，旧实现把「验证超时」当成「跳过兜底」，断开后浏览器报 `DNS_PROBE_FINISHED_BAD_CONFIG`，只有重连 VPN 才能上网。
- **前置条件**：
  - M2 原生应用，**必须真实断开**；**不要**在 M1 浏览器预览里跑（mock 通道没有系统 DNS）。
  - E4-02 已连接，且已记录基线：`networksetup -getdnsservers "Wi-Fi"`、`scutil --dns | sed -n '1,16p'`。
  - 分支 B 的构造由测试者执行，命令可能要求输入管理员密码；构造前先把基线写下来。
  - 三个分支互相独立，每次开始前都回到「未连接 + 网络正常」。

- **步骤（人做）**

  **分支 A：还原值可用**
  1. 连接前，Wi-Fi 的自定义 DNS 是一个正常值（例如 `192.168.1.1` 或 `8.8.8.8`）。若原本用 DHCP 没有自定义 DNS，在「系统设置 › 网络 › Wi-Fi › 详细信息 › DNS」先加一个可用地址再连接。
  2. 连接 TUN，等「已连接」。
  3. 点「断开 VPN」，等状态回到「未连接」。
  4. 不要手动改任何设置，直接用浏览器打开一个网页。

  **分支 B：还原值不可用 → 自动兜底（事故场景）**
  1. 处于断开状态，把 Wi-Fi 的 DNS 手工改成一台不可达的地址（构造用 TEST-NET-3，不会真的响应）：
     ```bash
     sudo networksetup -setdnsservers "Wi-Fi" 203.0.113.1
     networksetup -getdnsservers "Wi-Fi"
     ```
  2. 连接 TUN，等「已连接」。此时快照里的「原值」就是这台不答的 DNS。
  3. 点「断开 VPN」，同时开始计时；等状态回到「未连接」。
  4. **不要**重连 VPN、**不要**手动改 DNS、**不要**刷新系统 DNS 缓存，直接用浏览器新开标签打开一个网页。
  5. 取证后清场：把 Wi-Fi 的 DNS 改回第 1 步之前记录的值；原来是 DHCP 的用 `sudo networksetup -setdnsservers "Wi-Fi" Empty`。

  **分支 C：离线不覆盖**
  1. 连接 TUN，等「已连接」（Wi-Fi 的 DNS 是正常值）。
  2. 关闭 Wi-Fi。
  3. 点「断开 VPN」，等状态回到「未连接」。
  4. 重新打开 Wi-Fi，等网络恢复，再用浏览器打开网页。

- **AI 取证**（只读命令；断开后 10 秒内执行一次）

  **分支 A**
  ```bash
  networksetup -getdnsservers "Wi-Fi"
  scutil --dns | sed -n '1,16p'
  grep -n "DNS 处理分支\|DNS 还原写入\|DNS 还原后验证\|fallback_public\|还原值不可用" "$HELPER_LOG" | tail -12
  ```

  **分支 B**
  ```bash
  networksetup -getdnsservers "Wi-Fi"
  scutil --dns | sed -n '1,16p'
  grep -n "DNS 处理分支\|DNS 还原写入\|DNS 还原后验证\|还原值不可用\|DNS 兜底" "$HELPER_LOG" | tail -14
  grep -n "\[diag\] stop" "$HELPER_LOG" | tail -2
  ```

  **分支 C**
  ```bash
  networksetup -getdnsservers "Wi-Fi"
  grep -n "DNS 处理分支\|DNS 还原后验证\|fallback_public\|还原值不可用" "$HELPER_LOG" | tail -12
  ```

- **可观察预期**

  **分支 A**
  - helper 日志有 `DNS 处理分支=write（还原原始值）`（或 `remove_peer`），并有 `DNS 还原后验证=可用`。
  - 这一段日志里**没有** `fallback_public`，也没有 `[warn] 还原值不可用 → 已退公网`。
  - `networksetup -getdnsservers "Wi-Fi"` 与连接前的基线一致；`scutil --dns` 前 16 行不再出现连接期的 `223.5.5.5`。
  - 浏览器直接打开网页成功。
  - **例外**：连接前系统没有任何自定义 DNS、且没有可摘掉的残留时，分支是 `nothing`，验证行不会出现——这是正常行为，记下实际分支即可，不判失败。

  **分支 B（本条核心）**
  - helper 日志依次出现：
    - `DNS 处理分支=fallback_public（还原值不可用，已退公网）`
    - `DNS 还原后验证=不可用（超时）→ 已退公网`（失败原因可能是超时 / 无输出 / 命令失败，以实际为准，前缀 `DNS 还原后验证=不可用（` 与结尾 `→ 已退公网` 必须都在）
    - `[warn] 还原值不可用 → 已退公网`
    - `DNS 兜底回读=一致`、`DNS 兜底后验证=可用的`
  - `networksetup -getdnsservers "Wi-Fi"` 返回 `223.5.5.5` 和 `119.29.29.29`（两行）；`scutil --dns` 前 16 行出现 `nameserver[0] : 223.5.5.5` 与 `nameserver[1] : 119.29.29.29`。
  - **浏览器不做任何手动操作就能打开网页**：新开标签打开站点首屏成功，不出现 `DNS_PROBE_FINISHED_BAD_CONFIG` / `ERR_NAME_NOT_RESOLVED`。这一条是本用例的核心，单独判。
  - `[diag] stop ... 总耗时=` ≤ `5000ms`（当前实测约 3.4 秒）；超过 5 秒判不通过，附带日志原文。
  - 日志里不应出现 `DNS 还原失败` 或 `退公网写入失败`。

  **分支 C**
  - helper 日志有 `DNS 还原后验证=本机离线，跳过`。
  - 这一段日志里**没有** `fallback_public`，也没有 `[warn] 还原值不可用 → 已退公网`。
  - `networksetup -getdnsservers "Wi-Fi"` 仍是基线值，没有被写成 `223.5.5.5` / `119.29.29.29`。
  - Wi-Fi 恢复后浏览器能打开网页。

- **判定**
  - 分支 A：[ ] 通过　[ ] 失败　[ ] 阻塞
  - 分支 B：[ ] 通过　[ ] 失败　[ ] 阻塞
  - 分支 C：[ ] 通过　[ ] 失败　[ ] 阻塞
- **失败时收集**：三个分支各自的 `networksetup` / `scutil --dns` 原文、helper 日志尾（`grep` 结果贴全）、`[diag] stop` 行、浏览器截图（分支 B 必须带地址栏与页面结果）。

### 4.1 已知取舍：DNS 兜底会覆盖路由器下发的原值

> 断开时若还原值不可用，helper 会把系统 DNS 永久改成 `223.5.5.5` / `119.29.29.29` 并清一次解析缓存。**不会**在之后自动改回路由器下发的值——原值只在下一次连接时才重新快照。用户如果有内网解析需求（`.lan`、公司内网域名等），需要自己在「系统设置 › 网络 › DNS」改回。这是为了不把用户留在「一台不答的 DNS」上所做的取舍，不是缺陷。

---

## 5. AI 对话

本章验证 AI 的问答、工具展示、布局渲染、降级与问题报告。AI 的界面行为由人观察，AI 取证主要读本地对话库与日志，**不要根据截图猜测**。

> **已知问题（不算缺陷）**：AI 回复里的中文偶发出现 `�`。这是上游 claurst 流式解码按网络 chunk 做 `from_utf8_lossy` 造成的，详见 `docs/issues/claurst-streaming-utf8-mojibake.md`。遇到时先取证：
>
> ```bash
> sqlite3 -readonly "$HOME/.veyl/veyl.db" "select id, role, substr(content,1,120) from chat_messages where content like '%�%' order by created_at desc limit 5;"
> ```
>
> 查得到坏行 → 按该问题记录提交，**不算新缺陷**；界面有 `�` 但库里查不到 → 不是这个问题，另记。

### E5-01 提问卡的问答路径

- **目的**：验证 AI 提问以消息流内联卡片出现，点选项后继续对话，不挡输入框。
- **前置条件**：已配置可用 AI；有一次会触发提问的对话（例如「帮我看看为什么连不上」）。
- **步骤（人做）**
  1. 在右侧发一条会触发提问的消息。
  2. 观察提问卡：问题、选项、倒计时、跳过。
  3. 点一个选项，观察对话是否继续。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,140), created_at from chat_messages order by created_at desc limit 8;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select tool_name, is_error, substr(args_json,1,200) from tool_calls order by created_at desc limit 8;"
  ```
  看什么：回答之后是否出现新的助手消息；问题是否只出现一次；回答是否被记为一次用户输入。
- **可观察预期**
  - 提问卡出现在消息流末尾，不覆盖输入框，不加焦点陷阱。
  - 卡片有「剩 mm:ss」倒计时和「跳过」。
  - 点选项后卡片收起，助手继续回复；点「跳过」也会继续，不报错。
  - 同一问题不会重复弹出。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：提问卡与回答后截图、SQL 输出。

### E5-02 工具调用展示

- **目的**：验证工具调用显示成用户语言，不把 PascalCase 工具名、参数或原始结果直接画出来。
- **前置条件**：已配置 AI；发一条会触发工具的消息（例如「看一下现在的连接状态」）。
- **步骤（人做）**
  1. 发送消息。
  2. 观察过程行文字；点开一行，看展开内容。
  3. 截图。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select tool_name, is_error, created_at from tool_calls order by created_at desc limit 10;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,160) from chat_messages order by created_at desc limit 6;"
  ```
  看什么：`tool_calls` 里确实调用了工具；聊天正文里没有工具名、JSON、字段名。
- **可观察预期**
  - 过程行是「正在检查连接状态 / 已查看连接状态」这类用户语言。
  - 不出现 `RuntimeStatus`、`ToolResult`、`config_id` 之类的英文标识。
  - 点开后有「用时」和最多几条事实；失败时显示「发生了什么 / 有没有改动 / 现在能做什么」。
  - 聊天正文里没有 JSON。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：过程行展开截图、工具表 SQL、聊天正文截图。

### E5-03 布局渲染与持久化

- **目的**：验证 AI 输出的布局进入中间区，而不是出现在聊天正文；重启后仍然保留。
- **前置条件**：已配置 AI；当前配置有一套可用节点；开发构建便于看日志。
- **步骤（人做）**
  1. 在右侧请 AI 调整中间区（例如「中间区只保留连接状态和测速」）。
  2. 观察聊天正文与中间区。
  3. 重启应用，再看中间区。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select config_id, revision, layout_json from layout;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,200) from chat_messages order by created_at desc limit 4;"
  grep -E 'layout' "$APP_LOG" | tail -10
  ```
  看什么：`layout` 表有新 revision；聊天正文里没有 `{"version":1,...}`；日志里有布局提交，没有 `layout.invalid`。
- **可观察预期**
  - 中间区按 AI 的选择变化；系统块（故障卡、DNS 降级说明）仍然保留。
  - 聊天正文不出现 JSON、围栏或布局对象。
  - 重启后同一套配置的中间区仍然按上次布局渲染。
  - `layout` 表有对应 `config_id` 与 revision。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：调整前后截图、`layout` 表 SQL、聊天正文截图、日志尾。

### E5-04 非法布局丢弃

- **目的**：验证不认识的块、坏 JSON 不会进中间区，也不会污染聊天正文。
- **前置条件**：已配置 AI；开发构建；最好由开发同事配合构造一次非法布局（对话触发不保证每次都能复现）。
- **步骤（人做）**
  1. 请 AI 使用一个不存在的块（例如「把中间区换成一个天气卡」）。
  2. 观察中间区是否保持原样或退回本地兜底。
  3. 观察聊天正文。
- **AI 取证**
  ```bash
  grep -E 'layout.invalid' "$APP_LOG" | tail -10
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select config_id, revision, substr(layout_json,1,120) from layout;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,200) from chat_messages order by created_at desc limit 4;"
  ```
  看什么：是否出现 `layout.invalid reason=...`；`layout` 表没有被非法内容覆盖；聊天正文没有 JSON。
- **可观察预期**
  - 非法布局被丢弃，界面不出现空白区或坏块；至少退回本地兜底块。
  - 日志出现 `layout.invalid reason=...`（坏 JSON 是 `bad_json`，未知块是校验原因）。
  - `layout` 表保留上一份合法布局，不被坏内容覆盖。
  - 聊天正文没有 JSON。
  - 如果这次对话没有触发 AI 输出布局，判为「无法判定（未触发）」，不算失败。
- **判定**
  - [ ] 通过
  - [ ] 失败
  - [ ] 无法判定（未触发）
- **失败时收集**：中间区截图、`layout` 表 SQL、日志 `layout.invalid` 行、聊天正文截图。

### E5-05 AI 不可用时的降级

- **目的**：验证没有 AI 时界面明确说明，手动连接、断开、添加节点仍然可用。
- **前置条件**：跳过 AI 配置，或删除当前 AI 服务；已有一套配置。
- **步骤（人做）**
  1. 打开右侧助手。
  2. 记录顶部提示和模型名。
  3. 关闭右栏，手动连接、断开。
  4. 制造一次连接失败（例如把节点地址改错），观察失败卡里的引导。
- **AI 取证**
  ```bash
  grep '启动 AI provider=' "$APP_LOG" | tail -1
  grep -E '连接开始|连接完成|连接失败 卡在' "$APP_LOG" | tail -4
  ```
  看什么：`可用=false`；手动连接仍有日志；失败卡里的「现在能做什么」是否改成「新建一套配置」而不是「让助手定位」。
- **可观察预期**
  - 右栏显示「还没有配置 AI 服务」与 `配置 AI` 按钮，没有输入框；点 `配置 AI` 落在设置 › AI。
  - 输入框不可用于 AI 对话，但手动连接/断开不受影响。
  - 失败卡步骤里不出现「让助手定位」，最后一步是「新建一套配置」。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：右栏截图、失败卡截图、连接日志。

### E5-06 报告问题入口：只在失败与没流量时出现

- **目的**：验证「报告问题」只在**连接失败**与**连上没流量**两种状态出现；正常已连接、未连接时底部没有入口。AI 未配置时应用停在首启页，入口不可达。
- **前置条件**：M1 浏览器预览（正常态与没流量）；M2 原生应用（失败态——预览里连不上也会成功）。已配置 AI；至少一个节点。
- **步骤（人做）**
  1. M1：未连接态，执行下面的脚本。
  2. M1：连接成功、状态带为 `已连接`，再执行一次。
  3. M1：执行 `localStorage.setItem("veyl.mock.dataPlaneDown", "1")`，等一次健康心跳（≤2 秒），再执行；取证后 `localStorage.removeItem("veyl.mock.dataPlaneDown")`。
  4. M2：用一个不可达节点（例如地址 `127.0.0.1`、端口 `1`）连接，等到状态变 `失败`，再执行。
  5. 收拾：断开连接，确认入口消失。
- **AI 取证**
  ```js
  (() => {
    const report = [...document.querySelectorAll(".stage-note__link, .stage-quick__notice .stage-note__link")]
      .filter((el) => el.textContent.trim() === "报告问题");
    return {
      reportButtons: report.map((b) => ({ text: b.textContent.trim(), disabled: b.disabled })),
      notice: document.querySelector(".stage-note, .stage-quick__notice")?.textContent.trim() ?? null,
    };
  })()
  ```
- **可观察预期**
  - 步骤 1（未连接）与步骤 2（已连接有流量）：`reportButtons` 为空数组——正常态不显示诊断入口。
  - 步骤 3（连上没流量）：`reportButtons` 恰好 1 项，`text` 为 `报告问题`，`disabled` 为 `false`。
  - 步骤 4（连接失败）：`reportButtons` 恰好 1 项，`text` 为 `报告问题`，`disabled` 为 `false`。
  - 步骤 5：回到 `reportButtons` 为空数组。
  - AI 未配置：应用停在首启页，没有连接舞台，入口不可达。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：四种状态下各一次脚本 JSON、连接舞台截图、`veyl.mock.dataPlaneDown` 取值、失败态的 `last_error` 文案。

### E5-07 开场：右栏、披露条、会话与连点去重

- **目的**：验证点入口后打开右栏、新建一条会话、界面渲染固定披露条、开场不产生用户气泡；连点两次只建一条会话、只发一条开场。
- **前置条件**：M1；已配置 AI；右栏已收起或展开均可；**先造出「报告问题」入口**（M2 连接失败，或 M1 执行 `localStorage.setItem("veyl.mock.dataPlaneDown","1")` 制造没流量——正常态没有这个入口）。
- **步骤（人做）**
  1. 记下当前会话数：点右栏的「历史会话」（`aria-label="历史会话"`），数 `.ai-history__item` 的数量，再点任一项回到对话。
  2. 在**普通会话**（非报告会话）里确认没有披露条：`document.querySelector(".chat__disclosure") === null`。还没有普通会话就先随便问一句，别从报告入口进。
  3. 回到主界面，用同一句脚本在**同一秒内**点两次「报告问题」：

```js
(() => {
  const btn = [...document.querySelectorAll(".stage-note__link, .stage-quick__notice .stage-note__link")]
    .find((el) => el.textContent.trim() === "报告问题");
  btn?.click();
  btn?.click();
  return { clicked: !!btn };
})()
```

  4. 等 3 秒，记录右栏、披露条与会话：

```js
(async () => {
  const panel = document.getElementById("ai-panel");
  const disclosure = document.querySelector(".chat__disclosure");
  const scroll = document.querySelector(".chat__scroll");
  const userMsgs = [...document.querySelectorAll(".msg--user .msg__text")].map((el) => el.textContent);
  const assistant = [...document.querySelectorAll(".msg--assistant .msg__text")].map((el) => el.textContent);
  const disclosureInfo = disclosure
    ? {
        text: disclosure.textContent.trim(),
        outsideScroll: !disclosure.closest(".chat__scroll"),
        aboveScroll: scroll
          ? disclosure.getBoundingClientRect().bottom <= scroll.getBoundingClientRect().top + 1
          : null,
      }
    : null;
  if (scroll) scroll.scrollTop = scroll.scrollHeight;
  await new Promise((r) => setTimeout(r, 100));
  const afterScroll = disclosure
    ? {
        text: disclosure.textContent.trim(),
        top: Math.round(disclosure.getBoundingClientRect().top),
      }
    : null;
  document.querySelector('[aria-label="历史会话"]')?.click();
  await new Promise((r) => setTimeout(r, 200));
  const sessions = document.querySelectorAll(".ai-history__item").length;
  return {
    panelOpen: !!panel,
    sessionCount: sessions,
    disclosure: disclosureInfo,
    disclosureAfterScroll: afterScroll,
    userMessages: userMsgs,
    assistantMessages: assistant.slice(0, 2),
  };
})()
```

  5. （M2 才有）用 SQLite 复核会话与消息：
     ```bash
     sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from chat_sessions;"
     sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,60) from chat_messages order by created_at desc limit 6;"
     ```
  6. 重启应用，从历史打开这条报告会话，再看一次 `.chat__disclosure`。
- **可观察预期**
  - `panelOpen` 为 `true`；`sessionCount` 比步骤 1 多 **1**（连点两次没有多建）。
  - `disclosure` 不为 `null`，`text` 逐字等于：
    `报告只保存在你的电脑上；生成时，脱敏后的日志会发给你配置的 AI 服务。要不要把它发出去，由你决定。`
  - `outsideScroll` 为 `true`、`aboveScroll` 为 `true`：披露条在消息滚动区**上方**，不随消息滚动；`disclosureAfterScroll.text` 与滚动前一致、`top` 不变。
  - 普通会话里 `.chat__disclosure` 不存在（步骤 2）。
  - 助手第一条包含 `先问两句：你遇到了什么问题？是刚连上就有，还是用着用着断的？`；披露句由界面渲染，不依赖模型是否复述。
  - `userMessages` 里**没有**包含 `请帮我整理一份问题报告` 的项：开场是系统代发，不生成用户气泡。
  - M2 的 `chat_sessions` 只增加 1 条；`chat_messages` 里没有用户角色、正文为开场指令的行。
  - **已知限制**：重启后从历史恢复的报告会话可能没有披露条（会话的报告标记不保证随历史恢复）。这一步只记录「有 / 没有」，**不判失败**；同一进程内的报告会话必须有。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：脚本 JSON（含披露条滚动前后）、普通会话与报告会话截图、历史会话截图、SQLite 两条查询原文、重启后的披露条状态。

### E5-08 生成产物：目录、权限、报告结构与空报告

- **目的**：验证报告落盘的目录、权限、文件清单与 `报告.md` 的五节结构；「可疑点」的引用与磁盘行号对得上；空报告被拒且不落盘。
- **前置条件**：M2 原生应用；已配置可用的 AI；一套可连接的配置；**先造出「报告问题」入口**（用一个不可达节点连接直到失败）；`~/Desktop` 存在；记下生成前的时间。若系统没有 `~/Desktop`（被重定向），报告会落到数据目录的 `reports/`，按 `先看我.txt` 里的实际位置取证，记「桌面兜底」，不判失败。
- **步骤（人做）**
  1. 在失败态点「报告问题」，等 AI 问两句。
  2. 回答，例如：「连上之后网页打不开，其它软件也连不上」「刚连上就有」。回答里可以点名配置名（`报告脱敏测试配置`），方便 E5-09 验证配置名打码。
  3. 等 AI 调完两次 IssueReport（收集 + 写入），最多等 180 秒。
  4. 用下面的命令定位最新目录并核对。
  5. **空报告**：记下报告目录列表，然后在会话里要求「直接调用 IssueReport，`report_markdown` 传空字符串，不要写别的」。若模型照做，核对返回的错误与目录列表；模型不照做就记「未覆盖（无法让模型发出空参数）」。
- **AI 取证**
  ```bash
  root="$HOME/Desktop/Veyl 问题报告"
  ls -1dt "$root"/*/ | head -3
  d=$(ls -1dt "$root"/*/ | head -1); echo "$d"
  basename "$d"
  stat -f '%Lp %N' "$d"
  find "$d" -maxdepth 2 -type f -exec stat -f '%Lp %N' {} \;
  wc -l "$d/日志/"* 2>/dev/null
  grep -nE '^## ' "$d/报告.md"
  sed -n '/^## 可疑点/,/^## /p' "$d/报告.md"
  sed -n '/^## 时间线/,/^## /p' "$d/报告.md"
  # 报告里的每个 日志/文件:行号 是否在磁盘上存在
  grep -oE '日志/[^ :，、]+:[0-9]+' "$d/报告.md" | sort -u | while IFS=: read -r f n; do
    total=$(wc -l < "$d/$f" 2>/dev/null || echo 0)
    printf '%s 引用行=%s 磁盘总行=%s\n' "$f" "$n" "$total"
  done
  # 工具返回的路径形态
  sqlite3 -readonly "$HOME/.veyl/veyl.db" \
    "select count(*) from tool_calls where tool_name='IssueReport';"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" \
    "select substr(result_json,1,600) from tool_calls where tool_name='IssueReport' order by created_at desc limit 4;" \
    | grep -nF "/Users/" ; echo "abs-path-hits=$?"
  ```
  工具卡事实（能开 DevTools 时）：
  ```js
  (() => {
    const cards = [...document.querySelectorAll(".tool-line")];
    const text = cards.map((c) => c.textContent).join("\n");
    return {
      hasAbsPath: text.includes("/Users/"),
      hasFoldedLocation: /保存位置：~|保存位置：\d{4}-\d{2}-\d{2}-\d{4}/.test(text),
    };
  })()
  ```
- **可观察预期**
  1. 目录在 `$HOME/Desktop/Veyl 问题报告/` 下，名称匹配 `^[0-9]{4}-[0-9]{2}-[0-9]{2}-[0-9]{4}(-[0-9]+)?$`。
  2. 目录权限是 `700`；`先看我.txt`、`报告.md`、`现场.json`、`日志/` 都存在；`日志/` 至少一份 `.log`，行数大于 0。
  3. `报告.md` 依次有 `## 现象`、`## 环境`、`## 时间线`、`## 可疑点`、`## 下一步建议` 五个二级标题。
  4. 「可疑点」里每一条编号项都至少有一处 `日志/<文件名>:<行号>` 或 `现场.json:<字段>`。
  5. **行号对得上**：步骤 4 的循环里每个引用都满足 `引用行 ≤ 磁盘总行`，且 `sed -n "${n}p"` 抽出的那一行与报告里引用的内容属于同一件事（不是空行、不是另一条无关日志）。写入阶段只覆盖 `报告.md`，不改写日志与 `现场.json`。
  6. **路径形态**：`tool_calls` 里 `IssueReport` 至少 2 条（收集 + 写入）；`abs-path-hits` 为 **1**；`hasAbsPath` 为 `false`；`hasFoldedLocation` 为 `true`——工具卡、返回的 `report_dir` 都是 `~` 形式或目录名。
  7. **空报告**：模型照做时返回 `INVALID_ARGUMENT`，`details.reason` 为 `empty_report`；报告根目录列表与调用前一致，已有目录里的 `报告.md` / `现场.json` 内容与修改时间都不变（这次调用不写任何文件）。模型不照做时记「未覆盖」，不判失败。
  8. **模板兜底**：若 `报告.md` 含「用户未补充描述」且没有「可疑点」，说明 AI 没产出，记「阻塞（AI 未产出）」，不判产品失败；材料与模板报告仍应齐全。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：`$d` 的完整路径、`ls -lR` 输出、`报告.md` 全文、`现场.json` 前 80 行、行号核对输出、`tool_calls` 的 `result_json` 片段、AI 那两轮工具卡截图。

### E5-09 脱敏：现场、日志与标记口径

- **目的**：验证落盘材料按契约脱敏：节点地址、配置名、家目录、域名、公网 IP 都打码，私网地址保留，只使用 `***` 一种占位符，日志不逐行插标记。
- **前置条件**：M2；按 E5-08 生成一份报告；测试数据可识别：
  - 配置名 `报告脱敏测试配置`，节点名 `脱敏节点甲`，服务器 `203.0.113.77`，端口 `8388`；
  - 生成前先连接并访问 `https://www.google.com` 与 `https://www.cloudflare.com`，让日志里有域名与出口 IP。
- **步骤（人做）**
  1. 生成报告后定位最新目录（同 E5-08）。
  2. 依次执行下面的只读检查。
- **AI 取证**
  ```bash
  d=$(ls -1dt "$HOME/Desktop/Veyl 问题报告"/*/ | head -1); echo "$d"
  grep -rnF "203.0.113.77" "$d" ; echo "node-ip-hits=$?"
  grep -rnF "报告脱敏测试配置" "$d" ; echo "config-name-hits=$?"
  grep -rnF "脱敏节点甲" "$d" ; echo "node-name-hits=$?"
  grep -rnF "$HOME" "$d/现场.json" "$d/报告.md" "$d/日志" ; echo "home-hits=$?"
  grep -rnF "~/Library" "$d/现场.json" "$d/报告.md" "$d/日志" | head -5
  grep -rnF "google.com" "$d" | grep -vF "***.google.com" ; echo "bare-domain-hits=$?"
  grep -rnE '\*\.\*\.\*\.\*' "$d/现场.json" "$d/报告.md" "$d/日志" | head -5
  grep -rnF "127.0.0.1" "$d/现场.json" "$d/报告.md" "$d/日志" | head -5
  grep -nF '"redaction_marker": "***"' "$d/现场.json"
  grep -cF '"redacted": true' "$d/现场.json"
  grep -rnE '^\[redacted\]|^<hidden>|^…|^xxxx' "$d/日志" ; echo "line-marker-hits=$?"
  ```
- **可观察预期**
  1. `node-ip-hits` / `config-name-hits` / `node-name-hits` / `home-hits` 都是 **1**（`grep` 无命中）；`bare-domain-hits` 为 **1**。
  2. 日志副本里节点地址形态是单独的 `***`；出现过的域名是 `***.<可注册域>`（例如 `***.google.com`）；公网出口 IP 是 `*.*.*.*`。
  3. 私网地址保留：`127.0.0.1` 原样出现（没有变成 `*.*.*.*`）。
  4. 家目录被压成 `~`（**只看 `现场.json`、`报告.md`、`日志/`**），例如 `~/Library/...`；这三处不再出现 `/Users/<用户名>`。
     `先看我.txt` 的「实际保存位置」同样是 `~` 形式；折叠不了时整行不显示，不会回退到绝对路径。
  5. `现场.json` 有 `"redaction_marker": "***"`；`"redacted": true` 的条数等于 `log_files` 的条数。
  6. `line-marker-hits` 为 **1**：日志没有逐行插标记，打码只发生在 token 级。
  7. 除 `***` 外不出现 `[redacted]`、`xxxx`、`<hidden>`、半掩码（`goo***.com`、`203.***.*.*`）。
  8. **字段未覆盖时**：如果报告里根本没出现配置名（模型没写、日志也没有），把该项记为「未覆盖（材料里无配置名）」，并在结果里写清：先用 E5-08 的回答点名配置名再重生成；不要因此判失败。域名同理：先把 `https://www.google.com` 访问出日志，再生成。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：上面每条命令的原文与 `$?`、`现场.json` 全文、`日志/` 的文件名与行数、命中的真实值（只记录命中位置，不把真实 IP/域名贴进报告）。

### E5-10 域名开关：生效、关闭与写入失败回滚

- **目的**：验证「报告中包含我访问过的网站域名」只由用户控制：开关打开时即使模型**省略** `include_domains` 也保留完整域名；模型显式 `false` 只能收窄、显式 `true` 不能放宽；关闭后回到 `***.<域>`；开关保存失败时复选框回滚。
- **前置条件**：M2 已生成过一份报告；M1 用于回滚分支。
- **步骤（人做）**
  1. **M2 开启**：设置 ›「遇到问题」勾选「报告中包含我访问过的网站域名」，重新生成一份报告（新建会话或让助手再生成一次）。
  2. 读 `现场.json` 的 `domains_included`、域名形态，以及工具调用里模型实际传的 `include_domains`。
  3. **M2 关闭**：取消勾选，再生成一份。
  4. 读同样的字段。
  5. **M1 回滚**：在浏览器预览里把偏好写入改成失败，再点复选框。
- **AI 取证**
  ```bash
  d=$(ls -1dt "$HOME/Desktop/Veyl 问题报告"/*/ | head -1)
  grep -nF '"domains_included"' "$d/现场.json"
  grep -rnF "google.com" "$d" | head -5
  grep -rnF "***.google.com" "$d" | head -5
  sqlite3 -readonly "$HOME/.veyl/veyl.db" \
    "select substr(args_json,1,400) from tool_calls where tool_name='IssueReport' order by created_at desc limit 4;"
  ```
  M1 回滚构造（DevTools）：
  ```js
  (async () => {
    const mod = await import("/src/agent/index.ts");
    const bridge = mod.getAgentBridge();
    bridge.issueReportPreference = async () => {
      throw { code: "INTERNAL", message: "mock：写入失败" };
    };
    return { patched: true };
  })()
  ```
- **可观察预期**
  - 开启后：`"domains_included": true`；报告与日志里出现完整域名（例如 `www.google.com`），不再出现 `***.google.com`。
  - 关闭后：`"domains_included": false`；域名回到 `***.google.com`；除 `domains_included` 外其它字段与开启时同形。
  - **参数语义**：工具调用里 `include_domains` **省略**时，结果跟随用户开关（开=完整、关=打码）；显式 `false` 时无论开关都打码；显式 `true` 而开关未开时仍打码。记录每次调用实际是「省略 / false / true」，以及对应的 `domains_included`。
    （模型显式传值不由测试者控制；本条以「省略时跟随用户」为主，显式两种取值按实际出现记录，未出现不判失败——矩阵本身由工具层单测覆盖。）
  - M1 回滚：复选框回到点击前的状态，旁边出现「没保存成功，设置没有改。」；错误提示消失前不改变其它设置。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：两次 `现场.json` 的相关字段、`tool_calls.args_json` 片段、域名 grep 结果、复选框回滚截图、DevTools 构造输出。

### E5-11 两个动作：显示、发送邮件与复制兜底

- **目的**：验证**收集阶段**的工具卡在折叠态就有「在文件夹中显示」「打开发送邮件」；能打开目录、能调起邮件并预填收件人；没有邮件客户端或正文编码后超过 7500 字节时给「复制正文」，复制内容与邮件正文逐字一致且不重试命令。
- **前置条件**：M1（动作与兜底）；M2（真实打开 Finder / 邮件客户端）。
- **步骤（人做）**
  1. M1：走完 E5-07 的开场，回答一句，等**第一张**工具卡「现场材料已收集」出现；**不要展开**。
  2. 记录第一张卡上的动作按钮，并分别点「在文件夹中显示」「打开发送邮件」。
  3. 用下面的脚本把邮件命令换成固定的 `copy_only` 返回，并拦截剪贴板；再点「打开发送邮件」→「复制正文」。
  4. M2：在真实报告卡上分别点两个按钮，确认 Finder 定位到目录、邮件窗口收件人为 `ribencong@gmail.com`。
  5. （可选）M2 专测长度触发：让 AI 写一份编码后超过 7500 字节的报告，再点「打开发送邮件」；有邮件客户端也应返回 `copy_only`。
- **AI 取证**
  ```js
  (() => {
    const cards = [...document.querySelectorAll(".tool-line")];
    const card = [...cards].reverse().find((c) => /现场材料已收集|已收集现场材料/.test(c.textContent)) ?? cards[0];
    const buttons = [...(card?.querySelectorAll(".tool-line__actions button") ?? [])].map((b) =>
      b.textContent.trim(),
    );
    const expanded = card?.querySelector(".tool-line__row")?.getAttribute("aria-expanded");
    const cardText = card?.textContent ?? "";
    return {
      buttons,
      expanded,
      hasAbsPath: cardText.includes("/Users/"),
      hasFoldedLocation: /保存位置：~|保存位置：\d{4}-\d{2}-\d{2}-\d{4}/.test(cardText),
    };
  })()
  ```
  ```js
  (async () => {
    const mod = await import("/src/agent/index.ts");
    const bridge = mod.getAgentBridge();
    window.__mailCalls = 0;
    window.__mailBody = "正文样例：需要与复制内容逐字一致。";
    bridge.issueReportMail = async () => {
      window.__mailCalls += 1;
      return {
        opened: false,
        method: "copy_only",
        report_dir: "2026-11-12-1530",
        body_chars: window.__mailBody.length,
        body: window.__mailBody,
      };
    };
    window.__copied = null;
    const original = navigator.clipboard.writeText.bind(navigator.clipboard);
    navigator.clipboard.writeText = async (text) => {
      window.__copied = text;
      return original(text);
    };
    return { patched: true };
  })()
  ```
  点完「复制正文」后读取：
  ```js
  ({ calls: window.__mailCalls, copied: window.__copied, body: window.__mailBody })
  ```
- **可观察预期**
  1. **收集阶段就有动作**：第一张卡（收集阶段，文案是「现场材料已收集」，mock 通道是「已收集现场材料」）在折叠态（`expanded` 为 `"false"` 或 `null`）就能看到 `在文件夹中显示`、`打开发送邮件` 两个按钮；不要求写入成功。
  2. `hasAbsPath` 为 `false`，`hasFoldedLocation` 为 `true`：卡上的「保存位置」是 `~` 形式或目录名。
  3. M1 点「在文件夹中显示」不报错；点「打开发送邮件」后没有额外提示（mock 返回 `opened: true`）。
  4. 固定 `copy_only` 后：出现提示「没有打开邮件客户端。可以复制正文，或先打开报告文件夹。」和「复制正文」按钮。
  5. 点「复制正文」后出现「正文已复制，可以粘贴到邮件里。」（失败时为「复制失败，可以到报告文件夹里手动复制。」）；`copied` 与 `body` **逐字相等**；`calls` 仍为 **1**，没有重试邮件命令。若浏览器拒绝剪贴板权限导致复制失败，记「阻塞（剪贴板不可用）」并附提示原文，不判产品失败。
  6. M2：Finder 打开的是该 `report_id` 对应的目录；邮件窗口的收件人是 `ribencong@gmail.com`，标题含「[Veyl 问题报告]」；没有自动发送；邮件正文里没有 `/Users/`。
  7. 长度触发（步骤 5）：正文编码后超过 7500 字节时，即使有邮件客户端也返回 `copy_only`，界面出现「复制正文」；正文被裁剪但开头声明与附件提示仍在。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：两张工具卡截图、按钮与 `expanded` 的 JSON、`calls / copied / body` 三个值、Finder 与邮件窗口截图、控制台错误。

### E5-12 伪造 report_id：报错且不打开任何目录

- **目的**：验证动作命令只认登记过的 `report_id`，`../`、随机串都会被拒，且不会打开任何目录；不接受路径参数。
- **前置条件**：M2 原生应用，已生成过至少一份报告；能打开窗口 DevTools。
- **步骤（人做）**
  1. 先确认 Finder 当前没有打开「Veyl 问题报告」目录。
  2. 在 DevTools 里执行：
     ```js
     (async () => {
       const call = (reportId) =>
         window.__TAURI_INTERNALS__
           .invoke("issue_report_reveal", { reportId })
           .then((r) => ({ ok: true, r }))
           .catch((e) => ({ ok: false, e }));
       return {
         traversal: await call("../"),
         absolute: await call("/tmp"),
         random: await call("rpt-not-a-real-id"),
       };
     })()
     ```
  3. 再对 `issue_report_mail` 重复一次随机串。
- **AI 取证**
  ```bash
  ls -1dt "$HOME/Desktop/Veyl 问题报告"/*/ | head -3
  ```
- **可观察预期**
  - 三个调用都 `ok: false`；`e` 里的 `code` 为 `NOT_FOUND`（或 `details.reason` 为 `report_not_found`）。
  - 调用前后 Finder 没有新窗口、没有定位到任何目录；报告目录列表与调用前一致。
  - `issue_report_mail` 同样拒绝，且没有邮件窗口出现。
  - 如果该构建打不开 DevTools、或 `window.__TAURI_INTERNALS__` 不存在：记「阻塞（无法直接调命令）」，写明尝试过的方式；不要用改 DOM 假装调用代替。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：三次调用的返回对象（错误码与消息）、调用前后目录列表、Finder / 邮件窗口截图。

### E5-13 隐私文案：披露条、批准表述与禁用词

- **目的**：验证报告会话上方有界面渲染的固定披露条、`先看我.txt` 首段使用同一句已批准声明，并且任何位置都没有「不出本机」「完全本地」这类错误保证。
- **前置条件**：M1（披露条与普通会话对比）；M2（`先看我.txt` 与落盘材料）。
- **步骤（人做）**
  1. 在 M1 先执行 `localStorage.setItem("veyl.mock.dataPlaneDown","1")` 造出口（正常态没有「报告问题」），点「报告问题」，读 `.chat__disclosure` 的文本；再打开任一普通会话，确认没有这个元素。取证后 `localStorage.removeItem("veyl.mock.dataPlaneDown")`。
  2. 在 M2 生成一份报告，打开 `先看我.txt`。
  3. 在三份文件（`先看我.txt`、`报告.md`、`现场.json`）与日志副本里搜禁用词。
- **AI 取证**
  ```js
  (() => {
    const el = document.querySelector(".chat__disclosure");
    return {
      present: !!el,
      text: el?.textContent.trim() ?? null,
      inScroll: el ? !!el.closest(".chat__scroll") : null,
    };
  })()
  ```
  ```bash
  d=$(ls -1dt "$HOME/Desktop/Veyl 问题报告"/*/ | head -1); echo "$d"
  sed -n '1,6p' "$d/先看我.txt"
  grep -rnE '不出本机|完全本地|材料只在本机|日志不出本机' "$d" ; echo "forbidden-hits=$?"
  grep -nF '报告只保存在你的电脑上；生成时，脱敏后的日志会发给你配置的 AI 服务。要不要把它发出去，由你决定。' "$d/先看我.txt"
  sed -n '1,8p' "$d/报告.md"
  ```
- **可观察预期**
  - 报告会话里 `present` 为 `true`、`inScroll` 为 `false`，`text` **逐字**等于：
    `报告只保存在你的电脑上；生成时，脱敏后的日志会发给你配置的 AI 服务。要不要把它发出去，由你决定。`
  - 普通会话里 `present` 为 `false`。
  - `先看我.txt` 首段**逐字**出现同一句（`grep -F` 有命中）；`forbidden-hits` 为 **1**：`先看我.txt`、`报告.md`、`现场.json`、日志里都没有「不出本机」「完全本地」「材料只在本机」「日志不出本机」。
  - `先看我.txt` 有 `***` 图例、文件清单与「实际保存位置」（`~` 形式）；`报告.md` 开头三行声明含 `***` 图例。
  - 工具卡文案（「现场材料已收集 / 问题报告已生成」）里不重复这句声明。
  - **已知限制**：重启后从历史恢复的报告会话可能没有披露条；只记录「有 / 没有」，不判失败（与 E5-07 同）。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：披露条脚本 JSON（报告会话与普通会话各一次）、`先看我.txt` 全文、禁用词 grep 原文、`报告.md` 前 8 行。

---

## 6. 界面

> 本章按「同事驱动 AI 执行」写：E6-01…E6-06 是原场景的改写，E6-07…E6-14 是 P1 十一条里与界面直接相关的八条，E6-15…E6-22 是 P2 的八条，E6-23、E6-24 是打磨批的两条，E6-25…E6-31 是「已连接，不通」的一组。
> **单配置口径**：本章标题带「已作废」的用例题的是旧左栏配置列表（新建/切换/改名/配置名展示），单配置落地后不再存在；界面验收以 `docs/acceptance-ui-refactor.md` 为准。
> 执行通道：除 E6-02、E6-04 必须用原生应用外，其余优先用浏览器预览（M1）。DOM 断言的 JS 直接在 Console 执行，返回值保存为 JSON。

| P1 项 | 用例 |
|---|---|
| 去掉控制台眉标、首屏上边距 28px | E6-07 |
| 四个弹窗 + 设置页内联表单的壳统一（两档标题 / 关闭 / 宽度） | E6-08 |
| 用户消息改时间线、长文本不溢出 | E6-09 |
| 左栏空态 / 错误态的就地按钮 | E6-10 |
| 首启「其他 AI 服务」只剩一个保存按钮 | E6-11 |
| info 提示 4 秒消失、error 保留 | E6-12 |
| 关于页版本读构建版本 | E6-13 |
| 字号收敛、深色 `--ink-3`、`--ink-4` 不作文字色 | E6-14 |

| P2 项 | 用例 |
|---|---|
| 配置骨架行与真实行同为 64px | E6-15 |
| 提示条 top 96 / z-index 90 / 4 秒 / 不挡主按钮 | E6-16 |
| 节点名两种状态同为 15px/500、超长省略 | E6-17 |
| 发送按钮禁用态 `--bg-hover` | E6-18 |
| 消息不含 tokens、状态文字无动画 | E6-19 |
| 未配置 AI 横幅 2px 竖线 + 透明底 | E6-20 |
| 零配置自动展开、本次运行内关闭、重启再展开 | E6-21 |
| 全局间距：四个容器已归格，其余只记已知 | E6-22 |

| 打磨批项 | 用例 |
|---|---|
| 设置弹窗打开时提示条让到弹窗头下方 | E6-23 |
| 配置名单行省略、行高仍 64px、删除按钮不被挤 | E6-24 |

| 「已连接，不通」 | 用例 |
|---|---|
| 进入本状态的版式、文案与中间区 | E6-25 |
| 探测恢复后回到「已连接」 | E6-26 |
| 「重新连接」的过渡与按钮唯一性 | E6-27 |
| 与「连接不稳定」不叠加 | E6-28 |
| 健康快照过期后退出本状态 | E6-29 |
| 读屏只播报一次 | E6-30 |
| 真实断流的进入与恢复（M2，可选） | E6-31 |

### E6-01 中间控制台各块的出现条件

**前置**：M1；1440×900；浅色；清空 `veyl.*` 后添加节点（唯一配置先按 TUN 模式）；另记下切换到 Proxy 模式的方式（设置 › 连接，已连接时会先确认）。

**步骤**：

1. 当前配置为 TUN 模式、未连接。执行 DOM 取证：

```js
(() => {
  const q = (s) => [...document.querySelectorAll(s)].map((e) => e.textContent.trim());
  return {
    state: document.querySelector(".state-word, .state-line")?.textContent.trim() ?? null,
    notes: q(".console .note"),
    proxyCard: Boolean(document.querySelector(".console .card--proxy")),
    issueCard: Boolean(document.querySelector(".console .card--err, .console .card--warn")),
    buttons: q("button").filter((t) => /启动 VPN|重新连接|取消|断开 VPN/.test(t)),
  };
})()
```

2. 点「启动 VPN」，等状态变成「已连接」后重复上面的 JS。
3. 点「断开 VPN」，等状态回到「未连接」。
4. 断开后到设置 › 连接把接管方式切成 Proxy 模式（已连接时会先确认），再重复未连接 / 连接两次取证。
5. 再切回 TUN 并连接一次，在点击后 200ms 内执行一次取证（此时应处于过渡态），1.5 秒后再执行一次。

**预期**：

1. TUN 未连接：`.console .note` 只有「点上面的「启动 VPN」，所有软件都会自动走节点。」；没有 `.card--proxy`；没有 `.card--err/--warn`。
2. TUN 已连接：主提示「所有软件现在都能用了。」，另有 `.note__detail` 文本「国内网站直连，其他走 VPN」；没有 `.card--proxy`。
3. Proxy 已连接：主提示「浏览器现在能用了。」，且有 `.card--proxy`，地址为 `127.0.0.1:{端口}`。
4. 过渡态：`.console .note`、`.card--proxy`、`.card--err/--warn` 的数量都是 0；状态词是「正在连接」。
5. 全程不出现英文错误码、`proxy`、`TUN`、`分流`、`规则集`。

**不合格时记录什么**：

- 每次取证的完整 JSON（五次）。
- 对应状态的 `.console` 区域截图。
- 实际状态词与期望状态词的差异。
- `APP_LOG` 最后 50 行（M2 对照用）。

### E6-02 故障与降级时的块

**前置**：M2 原生应用；一套正常的 TUN 配置可用；另准备一个地址错误的节点（测试者创建）；能临时断网（降级分支）。

**步骤**：

1. 用错误节点连接，等遮罩结束，截失败卡；执行：

```bash
grep -E '连接失败|失败 code=|last_error' "$APP_LOG" | tail -8
```

2. 用正常节点连接，等「已连接」；由测试者关闭 Wi-Fi，等 15 秒，截降级卡 / 当前状态。
3. 恢复 Wi-Fi，等 30 秒，记录是否回到「已连接」；必要时手动断开重连。
4. 如果无法安全制造降级，只执行失败分支，并在结果里注明「降级分支阻塞」。
5. 如果断网后界面仍显示「已连接」（当前设计规定数据面失败不单独降级），把这一现象记为观察项；**不要**因此判本条失败，降级分支记「阻塞（未触发降级）」。

**预期**：

1. 首次连接失败标题是「没有连上节点。」；从已连接掉线是「连接断了。」。
2. 失败原因用用户语言（例如「节点一直没有响应。」），不出现英文错误码、字段名。
3. 失败卡最多三步：重新连接 → 换一个节点（多节点时）→ 让助手定位 / 去添加节点。
4. 降级时标题「连接不稳定」，原因与「流量没有真正出去 / 最近的网络检查没有通过」对应；不是「连接失败」。
5. 失败时不再显示代理卡；降级时按配置决定是否保留代理卡。

**不合格时记录什么**：

- 失败卡 / 降级卡裁切截图。
- `APP_LOG` 对应时间段原始行。
- 当时的 `scutil --proxy`、`scutil --dns`、`netstat -rn -f inet | grep '^default'`。
- 标题、原因、步骤数分别与预期第几条不符。

### E6-03 右栏默认状态与开关

**前置**：M1；1440×900；清空 `veyl.*`；已有一套配置。另准备一次 1024×900 的窗口尺寸。

**步骤**：

1. 1440×900 载入，执行：

```js
(() => {
  const panel = document.querySelector("#ai-panel");
  const slot = document.querySelector(".assistant-slot");
  const tab = document.querySelector(".assistant-tab");
  const r = panel?.getBoundingClientRect();
  return {
    panel: Boolean(panel),
    panelWidth: r ? Math.round(r.width) : null,
    slotWidth: slot ? Math.round(slot.getBoundingClientRect().width) : null,
    tab: Boolean(tab),
    tabWidth: tab ? Math.round(tab.getBoundingClientRect().width) : null,
    assistantVar: getComputedStyle(document.documentElement).getPropertyValue("--assistant-w").trim(),
  };
})()
```

2. 点 `[aria-label="收起助手"]`，重复取证；再点 `.assistant-tab__open` 展开，重复取证。
3. 把窗口调到 1024×900 并刷新，重复取证；点右边缘「助手」tab，检查 `.assistant-overlay` 是否出现及其宽度。
4. 收起后刷新一次，确认收起状态是否保留。

**预期**：

1. 1440×900 首次进入：`#ai-panel` 存在，宽度 420（±1）；`.assistant-tab` 不存在；`--assistant-w` 为 `420px`。
2. 收起：`#ai-panel` 不存在；`.assistant-tab` 存在，宽度 56；标题/标签是「助手」。
3. 展开：`#ai-panel` 回来，宽度 420。
4. 1024×900：默认是 `.assistant-tab`（56），不是展开的第三栏；点开后 `.assistant-overlay` 出现，宽度 400（±1）。
5. 用户收起后刷新：仍保持收起；再展开后刷新：仍保持展开。
6. 展开/收起不触发连接或断开。

**不合格时记录什么**：

- 三次取证的 JSON。
- 1440 展开、1440 收起、1024 默认、1024 浮层四张截图。
- 实际宽度与期望宽度的差值。

### E6-04 托盘图标三态与菜单

**前置**：M2；macOS 菜单栏可见；能分别制造未连接 / 已连接 / 连接失败三种状态。

**步骤**：

1. 未连接时截菜单栏图标（裁 40×40）和打开后的菜单。
2. 连接后重复截图。
3. 用错误节点制造失败，重复截图；执行：

```bash
ps -Ao pid,comm,args | grep -E 'Veyl|veyl' | grep -v grep
```

4. 连接中关闭主窗口，确认进程还在、连接还在；点「显示 Veyl」，确认窗口回到前台。

**预期**：

1. 三种状态图标形状不同（盾 / 勾 / 三角），不只靠颜色区分。
2. 菜单只有两个可点击项：「显示 Veyl」「退出」。
3. 连接中关闭窗口后，进程仍在、连接仍在、图标仍是已连接态。
4. 「显示 Veyl」把窗口带回前台并聚焦。
5. 托盘创建失败不应导致应用无法启动（日志只告警）。

**不合格时记录什么**：

- 三种图标裁切图、两次菜单截图、关闭窗口后的状态截图。
- `ps` 输出。
- 图标是形状相同只换颜色，还是完全没变。

### E6-05 深色模式

**前置**：M1；1440×900；已有一套配置；能在浏览器里模拟 `prefers-color-scheme: dark`。

**步骤**：

1. 浅色下执行一次取证。
2. 切到深色（浏览器设备模拟或系统外观），刷新后执行：

```js
(() => {
  const root = getComputedStyle(document.documentElement);
  const pick = (sel, prop = "color") => {
    const el = document.querySelector(sel);
    return el ? getComputedStyle(el)[prop] : null;
  };
  return {
    dark: matchMedia("(prefers-color-scheme: dark)").matches,
    canvas: root.getPropertyValue("--canvas").trim(),
    ink: root.getPropertyValue("--ink").trim(),
    ink3: root.getPropertyValue("--ink-3").trim(),
    ink4: root.getPropertyValue("--ink-4").trim(),
    bodyBg: getComputedStyle(document.body).backgroundColor,
    bodyColor: getComputedStyle(document.body).color,
    consoleBg: pick(".console", "backgroundColor"),
    settingsBg: pick(".modal--settings", "backgroundColor"),
    aiBg: pick("#ai-panel", "backgroundColor"),
  };
})()
```

3. 依次打开设置、添加节点、右栏，记录三处背景与文字色。
4. 切回浅色，重复一次。

**预期**：

1. 深色：`--canvas` 为 `#16181b`，`--ink` 为 `#e9e9e7`，`--ink-3` 为 `#90908a`，`--ink-4` 为 `#77776f`。
2. `bodyBg` 为 `rgb(22, 24, 27)`；`bodyColor` 不是深色（不是 `rgb(23, 22, 20)`）。
3. 控制台、设置、右栏背景都来自深色 token，没有纯白 `rgb(255, 255, 255)` 大块。
4. 浅色恢复为 `--canvas: #EFEBE1`、`--ink: #171614`。
5. 切换不需要重启应用。

**不合格时记录什么**：

- 浅色 / 深色两次取证的 JSON。
- 控制台、设置、添加节点、右栏四张深色截图。
- 出现纯白块的元素选择器与计算样式。

### E6-06 空态文案

**前置**：M1；清空 `veyl.*`；跳过首启 AI（点「我懂网络，不用 AI」）；还没有节点。

**步骤**：

1. 读取无节点屏（连接页居中，不再有左栏配置列表）：

```js
(() => {
  const text = document.body.innerText;
  const buttons = [...document.querySelectorAll("button")].map((b) => b.textContent.trim());
  return {
    trial: buttons.find((t) => t.includes("先试用免费节点")) ?? null,
    create: buttons.find((t) => t.includes("新建节点")) ?? null,
    hasRail: Boolean(document.querySelector(".rail__empty-action")),
    bodyHasOldCopy: text.includes("新建配置"),
  };
})()
```

2. 添加节点后，把节点数组改成空，刷新，读取节点卡空态：

```js
(() => {
  const store = JSON.parse(localStorage.getItem("veyl.configs.mock.v1"));
  store.configs[0].nodes = [];
  store.configs[0].node_count = 0;
  localStorage.setItem("veyl.configs.mock.v1", JSON.stringify(store));
  location.reload();
})()
```

3. 打开右栏 › 历史会话，读取 `.ai-history__empty`。

**预期**：

1. 无节点屏只有两个入口：`先试用免费节点`（次）与 `新建节点`（主）；`hasRail` 为 `false`、`bodyHasOldCopy` 为 `false`——没有左栏配置空态，也没有「新建配置」。
2. 没有节点时：节点卡出现「这套配置还没有节点。」，不出现端口行。
3. 历史会话空态：「还没有对话。新建一个，或者直接问我。」。
4. 三处空态都不出现 `proxy`、`TUN`、`分流`、`规则集`。

**不合格时记录什么**：

- 三处空态的 DOM JSON 与截图。
- 缺失的文案或按钮。
- 是否出现禁用词。

### E6-07 控制台首屏没有「控制台」眉标

**前置**：M1；1440×900；已有一套配置；浅色；未连接。

**步骤**：

1. 载入主界面，执行：

```js
(() => {
  const consoleEl = document.querySelector(".console");
  const body = consoleEl?.querySelector(".console__body");
  const eyebrow = [...(consoleEl?.querySelectorAll("*") ?? [])]
    .filter((el) => el.children.length === 0 && el.textContent.trim() === "控制台")
    .map((el) => {
      const r = el.getBoundingClientRect();
      return { tag: el.tagName, cls: el.className, top: Math.round(r.top) };
    });
  return {
    consoleHead: Boolean(document.querySelector(".console__head")),
    crumb: Boolean(document.querySelector(".console__crumb")),
    firstChildClass: consoleEl?.firstElementChild?.className ?? null,
    bodyPaddingTop: body ? getComputedStyle(body).paddingTop : null,
    eyebrow,
  };
})()
```

2. 截控制台顶部 120px。

**预期**：

1. `consoleHead` 为 `false`，`crumb` 为 `false`。
2. `.console` 的第一个元素是 `.console__body`（或含 `console__body--welcome`），不是眉标。
3. `.console__body` 的 `paddingTop` 等于 `28px`。
4. `eyebrow` 为空数组；顶部 64px 内没有任何「控制台」文本。

**不合格时记录什么**：

- 上述 JSON 原样。
- `console-top.png`（裁切 120px）。
- 多出来的元素选择器与 `getBoundingClientRect()`。

### E6-08 四个弹窗 + 设置页内联表单的壳

**前置**：M1；1440×900；已有节点池；能分别打开四个弹窗（添加节点、重置网络、提问/授权、添加 AI 服务内联表单所在设置页）和设置页里的「添加 AI 服务」内联表单。设置弹窗本身是容器，不计入这四个。

**步骤**：

1. 逐个打开面，一次只开一个；每个面执行下面的 JS，记录返回对象：

```js
(() => {
  const surfaces = [
    ["添加节点", ".modal.new-config"],
    ["设置（容器）", ".modal.modal--settings"],
    ["添加节点", ".modal.modal--confirm:not(.reset-dialog)"],
    ["重置网络", ".modal.reset-dialog"],
    ["提问/授权", ".ask-question"],
    ["添加 AI 服务（内联）", ".provider-form"],
  ];
  return surfaces.map(([name, sel]) => {
    const el = document.querySelector(sel);
    if (!el) return { name, found: false };
    const title = el.querySelector(".modal__title, .ask-question__title, .provider-form__title");
    const close = el.querySelector(".modal__close, .ask-question__close");
    const head = el.querySelector(".modal__head, .ask-question__head");
    const r = el.getBoundingClientRect();
    const cr = close?.getBoundingClientRect();
    const ts = title ? getComputedStyle(title) : null;
    return {
      name,
      found: true,
      role: el.getAttribute("role"),
      width: Math.round(r.width),
      titleText: title?.textContent.trim() ?? null,
      titleSize: ts?.fontSize ?? null,
      titleWeight: ts?.fontWeight ?? null,
      close: close ? { w: Math.round(cr.width), h: Math.round(cr.height), rightGap: Math.round(r.right - cr.right) } : null,
      headPad: head ? `${getComputedStyle(head).paddingTop} ${getComputedStyle(head).paddingRight} ${getComputedStyle(head).paddingBottom} ${getComputedStyle(head).paddingLeft}` : null,
    };
  });
})()
```

2. 打开方式：添加节点点「添加节点」入口（选择器 `.modal.new-config` 待单配置落地后同步）；设置点左栏设置按钮；添加节点在设置 › 连接 ›「添加节点」行点「添加」；重置网络在设置 › 遇到问题点「重置网络」；提问/授权在右栏发「升级运行时」，等 `.ask-question` 出现；添加 AI 服务在设置 › AI 服务点「添加 AI 服务」。
3. 对每个面截全图，并记录关闭按钮距弹窗右边缘的距离。
4. 把四个弹窗分成两档：**确认类**（重置网络、提问/授权）与**复杂类**（添加节点表单）。

**预期**：

1. **确认类三个弹窗内部一致**：标题都是 15px / 600；header padding 都是 `14px 20px`；关闭按钮都是 28×28，位于 header 最右侧，右间距都是 20px。添加节点宽度 400（±1），重置网络 480（±1），提问/授权 400（±1）。
2. **复杂类单独一档**：添加节点标题 17px / 600；header padding `16px 24px 14px`；关闭按钮 28×28，右间距 24px；宽度 480（±1）。
3. **设置弹窗是容器**：`.modal.modal--settings` 宽度 760（±1），标题「设置」15px / 600，关闭按钮 28×28，右间距 20px。它不是四个弹窗之一，只用于确认内联表单的宿主宽度。
4. **「添加 AI 服务」是内联表单**：`.provider-form`，不是 `role=dialog`，没有关闭按钮，不做宽度断言；标题 `.provider-form__title` 为 13px / 500。它只做「在 760 容器内展开」的断言。
5. **宽度只允许 400 / 480 / 760 三档**；没有 440 / 560 / 420 等旧值。
6. **不能断言四个弹窗标题同字号**：确认类 15/600、复杂类 17/600 是 `ui-refresh-plan.md` P1-4 规定的两档；只断言「同一档内部一致」。
7. 不出现 16 / 18 / 24 等第三种标题字号，也不出现 26px 旧关闭按钮。

**不合格时记录什么**：

- 六个面的 `getBoundingClientRect()` 与计算样式 JSON。
- 每个面的全图 + header 裁切图。
- 确认类内部哪一项不一致（标题 / padding / 关闭尺寸 / 右间距）。
- 复杂类与确认类是否被误当成同一档。
- 内联表单是否被误判成弹窗。

### E6-09 对话改成时间线

**前置**：M1；1440×900；AI 可用；右栏展开；至少已有一条用户消息和一条助手回复。

**步骤**：

1. 发送一条包含超长 URL 与超长无空格串的消息，例如 `https://example.com/` 加 200 个字符，再加 300 个 `A`；等助手回复结束。
2. 执行：

```js
(() => {
  const user = document.querySelector(".msg--user");
  const asst = document.querySelector(".msg--assistant");
  const roleText = (el) => el?.querySelector(".msg__role")?.textContent.replace("输出中", "").trim() ?? null;
  const text = user?.querySelector(".msg__text");
  const overflows = [...document.querySelectorAll(".msg__text")].map((el) => el.scrollWidth - el.clientWidth);
  return {
    bubbles: document.querySelectorAll(".msg__bubble").length,
    userRole: roleText(user),
    assistantRole: roleText(asst),
    roleSize: user ? getComputedStyle(user.querySelector(".msg__role")).fontSize : null,
    textSize: text ? getComputedStyle(text).fontSize : null,
    userAlign: user ? getComputedStyle(user).alignItems : null,
    userGap: user ? getComputedStyle(user).gap : null,
    docOverflow: document.documentElement.scrollWidth - document.documentElement.clientWidth,
    textOverflow: overflows,
  };
})()
```

3. 截用户消息与助手消息各一张。

**预期**：

1. `bubbles` 为 0；DOM 里没有任何 `.msg__bubble`。
2. 用户消息署名是「你」，助手署名是「Veyl」。
3. `.msg__role` 字号 11px；`.msg__text` 字号 14.5px。
4. 用户消息不再右对齐：`userAlign` 不是 `flex-end`；`userGap` 为 `8px`。
5. `docOverflow` 为 0；`textOverflow` 每一项 ≤ 1px（没有横向溢出）。
6. 超长 URL 与无空格串在消息内换行，不撑破右栏。

**不合格时记录什么**：

- 上述 JSON。
- 用户 / 助手消息截图。
- 溢出的元素选择器与 `scrollWidth/clientWidth`。
- 是否仍存在 `.msg__bubble`。

### E6-10 左栏空态与错误态的 ghost 按钮（已作废，单配置）

> **已作废**：单配置的客户端 destination 没有左栏空态与「新建配置」ghost 按钮；入口是无节点屏的两个选择（E6-06）与「添加节点」。本条不再执行。

**前置**：空态用 M1（清空 `veyl.*`，没有配置）；错误态用 M2 原生应用构造。测试者能恢复被改动的权限 / 文件。

**步骤**：

1. 空态执行：

```js
(() => {
  const b = document.querySelector(".rail__empty-action");
  return {
    title: document.querySelector(".rail__empty-title")?.textContent.trim() ?? null,
    text: document.querySelector(".rail__empty-text")?.textContent.trim() ?? null,
    action: b?.textContent.trim() ?? null,
    classes: b?.className ?? null,
  };
})()
```

2. 点「添加节点」，确认 `.modal.new-config` 出现（选择器名沿用旧类名，单配置落地后同步）。
3. 创建一套配置后，确认左栏空态消失、列表至少 1 行。
4. 错误态构造（M2，由测试者执行；先退出应用）：
   - 方法 A：把配置目录改成不可读，再启动应用：

```bash
chmod 000 "$HOME/.veyl/config"
# 测完恢复
chmod 755 "$HOME/.veyl/config"
```

   - 方法 B：用一份非法 JSON 的配置文件启动（先把原文件备份）：

```bash
cp "$HOME/.veyl/config/active.json" "$HOME/.veyl/config/active.json.bak"
printf '{invalid' > "$HOME/.veyl/config/active.json"
# 测完恢复
mv "$HOME/.veyl/config/active.json.bak" "$HOME/.veyl/config/active.json"
```

   - 如果两种方法都没有让左栏进入错误态（当前 `config_list` 从 SQLite 读，可能不受配置目录权限影响），记「阻塞（未构造）」，并写明尝试过的方法；不要静默跳过。
5. 进入错误态后，读取左栏：

```js
(() => ({
  title: document.querySelector(".rail__empty-title")?.textContent.trim() ?? null,
  text: document.querySelector(".rail__empty-text")?.textContent.trim() ?? null,
  action: document.querySelector(".rail__empty-action")?.textContent.trim() ?? null,
  actionClass: document.querySelector(".rail__empty-action")?.className ?? null,
}))()
```

6. 恢复权限 / 文件，点「重新读取」，记录按钮是否消失、列表是否刷新。

**预期**：

1. 空态按钮文本「新建配置」，类名同时包含 `btn`、`btn--ghost`、`rail__empty-action`。
2. 点它：AI 就绪时打开右栏会话并发出「帮我新建一套配置。」（不弹窗）；无 AI 时打开两问弹窗。创建成功后空态和按钮消失，列表出现新配置。
3. 错误态标题「配置读取失败」，`.rail__empty-text` 显示具体错误；按钮文本「重新读取」，类名同样包含 `btn btn--ghost`。
4. 恢复权限后点「重新读取」：按钮消失，列表刷新出配置行。
5. 读取仍失败时按钮保留，不静默、不显示空列表冒充成功。
6. 错误态和空态都不出现两个以上同级按钮。

**不合格时记录什么**：

- 空态 / 错误态的 DOM JSON 与截图。
- 按钮的 `className`、点击前后的列表行数。
- 用过的构造方法（chmod / 非法 JSON）与恢复命令是否执行。
- 如果未构造成功，记录「阻塞（未构造）」及尝试过的方法。

**不合格时记录什么**：

- 空态 / 错误态的 DOM JSON 与截图。
- 按钮的 `className`、点击前后的列表行数。
- 如果错误态未构造，记录「阻塞（未构造）」及原因。

### E6-11 首启「使用其他 AI 服务」只有一个保存按钮

**前置**：M1；清空 `veyl.*`；刷新后出现首启页（没有可用 AI）。

**步骤**：

1. 点「使用其他 AI 服务」，执行：

```js
(() => {
  const save = [...document.querySelectorAll("button")].filter((b) => b.textContent.trim() === "保存并验证");
  return {
    saveButtons: save.length,
    deepseekInput: Boolean(document.querySelector("#onboarding-deepseek-key")),
    customForm: Boolean(document.querySelector("#onboarding-base-url")),
    submitInCustom: Boolean(document.querySelector(".onboarding__custom .onboarding__submit")),
  };
})()
```

2. 在可见的自定义表单里填一个会被拒绝的 Base URL（例如 `http://example.com`），点唯一的「保存并验证」。
3. 读取 `.onboarding__error` 文本，确认它属于自定义表单。

**预期**：

1. `saveButtons` 为 1；屏幕上只有一个「保存并验证」。
2. 展开自定义表单后，DeepSeek 表单被卸载：`deepseekInput` 为 `false`；`customForm` 为 `true`。
3. 唯一的提交按钮在 `.onboarding__custom` 内。
4. 提交后错误出现在 `.onboarding__custom .onboarding__error`（或自定义表单的错误节点），不是被卸载的 DeepSeek 表单。
5. 收起自定义表单后，DeepSeek 表单回来，仍只有一个「保存并验证」。

**不合格时记录什么**：

- 上述 JSON。
- 展开前后截图。
- 两个保存按钮各自的父表单选择器与错误文本。

### E6-12 成功提示与错误提示的消失行为

**前置**：M1；清空 `veyl.*`；跳过首启 AI；已有一套配置且未连接（用于触发「已创建，从左侧切换过去。」）。

**步骤**：

1. 用默认值（Proxy 模式 + Veyl 免费节点）再建一套配置：点「下一步」→「创建配置」，触发 info 提示；记录首次出现的时刻 `t0`。
2. 每 200ms 检查 `.app-toast`，记录消失时刻 `t1`。
3. 在未配置 AI 的状态下，打开右栏发一条消息，触发 error 提示；等 6 秒。
4. 点 `.app-toast__close`（`aria-label="关闭提示"`）。

**预期**：

1. info 提示文本是「已创建，从左侧切换过去。」，类名含 `app-toast--info`。
2. `t1 - t0` 在 4 秒 ±1 秒（3.0–5.0 秒）内，元素从 DOM 移除。
3. error 提示类名含 `app-toast--error`；6 秒后仍在 DOM 中，不自动消失。
4. 点关闭按钮后 error 提示立即移除。
5. 替换提示时旧定时器不会把新提示提前清掉（连续触发 info → error，error 仍在 6 秒后存在）。

**不合格时记录什么**：

- 两次提示的文本、类名、`t0/t1`。
- 消失 / 保留的截图或 DOM 存在性。
- 是否出现提示被提前清掉、或 error 自动消失。

### E6-13 「关于」版本号等于构建版本

**前置**：M2 原生应用；能读到源码或安装包的版本。

**步骤**：

1. 打开设置 › 关于，截版本行。
2. 执行：
```bash
grep -n '"version"' src-tauri/tauri.conf.json
grep -n 'APP_VERSION\|getAppVersion' src/components/Settings.tsx
plutil -p /Applications/Veyl.app/Contents/Info.plist 2>/dev/null | grep -E 'CFBundleShortVersionString|CFBundleVersion'
```
   （安装包不在 `/Applications/Veyl.app` 时，把路径换成实际位置。）

3. 对比界面文本、`tauri.conf.json`（或 Info.plist）的值。

**预期**：

1. 关于页显示 `v{版本}`，与 `tauri.conf.json` 的 `version`（或安装包 Info.plist 的 `CFBundleShortVersionString`）完全一致。
2. 不是写死的占位：`Settings.tsx` 里没有 `const APP_VERSION = "..."`，版本来自 `getAppVersion()`（`grep APP_VERSION` 没有输出也算满足）。
3. 版本读取失败时显示 `v—`，不显示错误的旧版本号。
4. 诊断信息里的 `app` 字段、重置报告里的版本与关于页一致。

**不合格时记录什么**：

- 关于页截图与诊断信息文本。
- 三条命令的原始输出。
- 界面版本、构建版本、源码硬编码值三者对比。

### E6-14 字号与 `--ink-4` 用法

**前置**：M1；1440×900；首启页与主界面都要覆盖（先扫首启页，再进主界面）；浅色 + 深色各一次。

**步骤**：

1. 主界面 + 设置 + 添加节点 + 右栏 + 首启页都打开过一遍后，执行字号 / token 扫描：

```js
(() => {
  const allowed = new Set(["9.5px", "11px", "12px", "13px", "14px", "14.5px", "15px", "17px", "20px", "22px", "44px", "64px"]);
  const bad = [];
  const seen = new Set();
  for (const el of document.querySelectorAll("body *")) {
    if (["SCRIPT", "STYLE", "SVG", "PATH"].includes(el.tagName)) continue;
    if (el.closest(".sr-only")) continue;
    const hasText = [...el.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && n.textContent.trim());
    if (!hasText) continue;
    const s = getComputedStyle(el);
    if (s.display === "none" || s.visibility === "hidden") continue;
    seen.add(s.fontSize);
    if (!allowed.has(s.fontSize)) {
      bad.push({ tag: el.tagName, cls: String(el.className), text: el.textContent.trim().slice(0, 40), size: s.fontSize });
    }
  }
  const probe = document.createElement("span");
  probe.style.color = "var(--ink-4)";
  document.body.appendChild(probe);
  const ink4 = getComputedStyle(probe).color;
  probe.style.color = "var(--ink-3)";
  const ink3 = getComputedStyle(probe).color;
  probe.remove();
  const ink4Text = [...document.querySelectorAll("body *")].filter((el) => {
    const hasText = [...el.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && n.textContent.trim());
    return hasText && getComputedStyle(el).color === ink4;
  }).map((el) => ({ tag: el.tagName, cls: String(el.className), text: el.textContent.trim().slice(0, 40) }));
  return { seen: [...seen].sort(), bad, ink3, ink4, ink4Text };
})()
```

2. 深色下再执行一次，读取 `--ink-3`。

**预期**：

1. `bad` 为空数组；可见文字只使用 `{9.5, 11, 12, 13, 14, 14.5, 15, 17, 20, 22, 44, 64}px`。
2. 深色下 `--ink-3` 为 `#90908a`（计算值为 `rgb(144, 144, 138)`）。
3. `ink4Text` 为空数组；`--ink-4` 只出现在线条 / 点 / 焦点环（例如 `.led` 的背景、focus ring 的 `box-shadow`），不用于文字。
4. 没有 16 / 18 / 24 / 13.5 / 12.5 / 10px 的可见文字。
5. 首启页主标题使用 `--fs-display: 22px`，属于允许集合；扫描时必须包含首启页，不能把它排除后再判通过。

**不合格时记录什么**：

- 两次扫描的 JSON。
- `bad` 里每个元素的选择器、文本、计算字号。
- `ink4Text` 里的元素与颜色。
- 深色下 `--ink-3` 的实际值。

### E6-15 配置骨架行与真实配置行同为 64px

**前置**：M1；1440×900；至少有一套配置。骨架行在加载时出现；如果加载太快没抓到，用同父容器临时插入一个 `.skeleton-row` 测高度，并在备注里写「半合成」。

**步骤**：

1. 刷新列表，加载时（或抓不到时临时插入）执行：

```js
(() => {
  const list = document.querySelector(".configs");
  let sk = document.querySelector(".skeleton-row");
  let synthetic = false;
  if (!sk && list) {
    sk = document.createElement("div");
    sk.className = "skeleton-row";
    sk.innerHTML = '<span class="skeleton skeleton--name"></span><span class="skeleton skeleton--meta"></span>';
    list.prepend(sk);
    synthetic = true;
  }
  const real = document.querySelector(".config");
  const a = sk?.getBoundingClientRect().height ?? null;
  const b = real?.getBoundingClientRect().height ?? null;
  sk?.remove();
  return {
    skeletonHeight: a,
    realHeight: b,
    diff: a !== null && b !== null ? Math.abs(a - b) : null,
    synthetic,
  };
})()
```

2. 截左栏列表顶部，标出骨架行与真实行。

**预期**：

1. `skeletonHeight` 与 `realHeight` 都是 64（±0.5）。
2. `diff ≤ 0.5`。
3. 真实配置行的内容没有把行高撑到 64 以上。
4. 如果用了临时插入，`synthetic=true`，结论只证明样式规则一致；不能写成「真实加载过程也观察到」。

**不合格时记录什么**：

- 上述 JSON。
- 左栏截图。
- 两个元素的 `height / paddingTop / paddingBottom / lineHeight`。

### E6-16 提示条的位置、层级与遮挡

**前置**：M1；1440×900；未连接；已有一套配置（用于触发「已创建，从左侧切换过去。」的 info 提示），或未配置 AI（用于触发 error 提示）。

**步骤**：

1. 用默认值再建一套配置（「下一步」→「创建配置」），触发 info 提示；立即执行：

```js
(() => {
  const t = document.querySelector(".app-toast");
  const b = [...document.querySelectorAll("button")].find((x) => x.textContent.trim() === "启动 VPN");
  const tr = t?.getBoundingClientRect();
  const br = b?.getBoundingClientRect();
  const s = t ? getComputedStyle(t) : null;
  const overlap = tr && br ? !(tr.right <= br.left || tr.left >= br.right || tr.bottom <= br.top || tr.top >= br.bottom) : null;
  return {
    top: tr ? Math.round(tr.top) : null,
    zIndex: s?.zIndex ?? null,
    level: t?.className ?? null,
    overlap,
    toast: tr ? { w: Math.round(tr.width), h: Math.round(tr.height) } : null,
    button: br ? { x: Math.round(br.x), y: Math.round(br.y), w: Math.round(br.width), h: Math.round(br.height) } : null,
  };
})()
```

2. 记录 info 提示出现 / 消失时间，确认 4 秒 ±1 秒。
3. 在未配置 AI 的状态下发一条消息，触发 error 提示；等 6 秒后再查 `.app-toast` 是否还在。

**预期**：

1. `.app-toast` 的 `top` 为 96px（±1）；`zIndex` 为 `"90"`。
2. info 提示类名含 `app-toast--info`；`t1 - t0` 在 3.0–5.0 秒之间。
3. error 提示类名含 `app-toast--error`；6 秒后仍在 DOM 中。
4. `overlap` 为 `false`：提示条与未连接态的「启动 VPN」主按钮矩形不相交。
5. 提示条不覆盖主按钮、不改变主按钮的点击区域。

**不合格时记录什么**：

- 上述 JSON、info 的 `t0/t1`、error 的 6 秒后存在性。
- 提示条与主按钮的截图（带矩形标注）。
- `top / zIndex / overflow` 的计算值。

### E6-17 节点名字号与超长省略

**前置**：M1；1440×900；唯一配置里放两个节点；节点名改成超过栏宽的长串。

**步骤**：

1. 用 localStorage 改节点名并刷新：

```js
(() => {
  const store = JSON.parse(localStorage.getItem("veyl.configs.mock.v1"));
  const long = "这是一个非常非常长的节点名称用于测试省略号是否生效ABCDEFGHIJKLMN";
  const c = store.configs[0];
  c.nodes = c.nodes.length ? c.nodes : [{
    node_id: "n_1", name: long, server: "203.0.113.9", port: 8388,
    method: "aes-256-gcm", protocol: "shadowsocks", source: "manual", created_at: Date.now(),
  }];
  c.nodes[0].name = long;
  c.nodes = [c.nodes[0], { ...c.nodes[0], node_id: "n_extra", name: long + "2" }];
  store.activeId = c.config_id;
  localStorage.setItem("veyl.configs.mock.v1", JSON.stringify(store));
  location.reload();
})()
```

2. 节点卡有两个节点，执行：

```js
(() => {
  const read = (sel) => {
    const el = document.querySelector(sel);
    if (!el) return null;
    const s = getComputedStyle(el);
    return {
      text: el.textContent.trim().slice(0, 24),
      fontSize: s.fontSize,
      fontWeight: s.fontWeight,
      textOverflow: s.textOverflow,
      whiteSpace: s.whiteSpace,
      scrollWidth: el.scrollWidth,
      clientWidth: el.clientWidth,
      height: Math.round(el.getBoundingClientRect().height),
    };
  };
  return { select: read(".node-card__select .node-card__name"), static: read(".node-card__static .node-card__name") };
})()
```

3. 删掉第二个节点（只剩一个），再执行一次。

**预期**：

1. 多节点态 `.node-card__select .node-card__name`：`fontSize=15px`、`fontWeight=500`。
2. 单节点态 `.node-card__static .node-card__name`：同样是 `15px / 500`。
3. 两种状态都是 `textOverflow=ellipsis`、`whiteSpace=nowrap`。
4. 长名字下 `scrollWidth > clientWidth`，且 `height ≤ 21`（单行，没有换行撑高）。
5. 节点卡宽度不变，不因长名字横向溢出。

**不合格时记录什么**：

- 两次 JSON。
- 多节点 / 单节点截图。
- 长名字的 `scrollWidth / clientWidth / height`。

### E6-18 发送按钮禁用态的底色

**前置**：M1；AI 可用；输入框为空；浅色和深色各一次。

**步骤**：

1. 执行：

```js
(() => {
  const btn = document.querySelector(".btn--send");
  const probe = document.createElement("span");
  probe.style.background = "var(--bg-hover)";
  document.body.appendChild(probe);
  const expected = getComputedStyle(probe).backgroundColor;
  probe.remove();
  const s = getComputedStyle(btn);
  return {
    disabled: btn?.disabled ?? null,
    background: s.backgroundColor,
    expected,
    opacity: s.opacity,
    color: s.color,
  };
})()
```

2. 切深色后再执行一次。

**预期**：

1. 输入为空时 `disabled=true`。
2. `background` 等于 `--bg-hover` 的计算值：浅色 `rgba(255, 255, 255, 0.55)`，深色 `rgba(255, 255, 255, 0.06)`。
3. `opacity` 为 `"1"`（不是 0.38 的整块变淡）。
4. 按钮不是透明背景；浅色 / 深色都有可见底色。

**不合格时记录什么**：

- 两次 JSON。
- 浅色 / 深色按钮截图。
- `background / expected / opacity` 的差异。

### E6-19 消息不含 tokens、状态文字无动画

**前置**：M1；AI 可用；右栏展开。

**步骤**：

1. 发送「你好」，在流式回复期间执行：

```js
(() => {
  const a = document.querySelector(".msg__streaming");
  const c = document.querySelector(".composer__status");
  return {
    streaming: a ? { text: a.textContent.trim(), animationName: getComputedStyle(a).animationName } : null,
    status: c ? { text: c.textContent.trim(), animationName: getComputedStyle(c).animationName } : null,
  };
})()
```

2. 回复结束后执行：

```js
(() => {
  const text = document.querySelector(".msg--assistant")?.innerText ?? "";
  return { tokens: /\btokens?\b/i.test(text), sample: text.slice(0, 120) };
})()
```

**预期**：

1. 流式期间 `.msg__streaming` 存在，`animationName` 为 `"none"`。
2. `.composer__status` 渲染时 `animationName` 为 `"none"`；没有渲染时记 `null`，不判失败。
3. 回复结束后，助手消息里不出现 `tokens` / `token` 计数（大小写不敏感）。
4. 消息正文、工具行、思考块都不出现 token 计数。

**不合格时记录什么**：

- 两次 JSON。
- 流式期间与结束后的截图。
- 出现 `tokens` 的元素选择器与文本片段。

### E6-20 未配置 AI 横幅的左侧竖线与透明底

> **2026-11-22 作废**：未配置 AI 时右栏改为「配置 AI」空态，不再有 `.ai-panel__banner`。本条留作历史，不再执行；现行验收见 `design/ai-optional.md` §6。

**前置**：M1；清空 `veyl.*`；跳过首启 AI（点「我懂网络，不用 AI」）；右栏展开。

**步骤**：

1. 执行：

```js
(() => {
  const b = document.querySelector(".ai-panel__banner");
  if (!b) return { found: false };
  const s = getComputedStyle(b);
  const probe = document.createElement("span");
  probe.style.color = "var(--cobalt)";
  document.body.appendChild(probe);
  const cobalt = getComputedStyle(probe).color;
  probe.remove();
  return {
    found: true,
    borderLeftWidth: s.borderLeftWidth,
    borderLeftColor: s.borderLeftColor,
    cobalt,
    background: s.backgroundColor,
    text: b.textContent.trim(),
  };
})()
```

2. 浅色、深色各执行一次。

**预期**：

1. `borderLeftWidth` 为 `2px`。
2. `borderLeftColor` 等于 `--cobalt` 的计算值（浅色 `rgb(31, 70, 184)`，深色 `rgb(91, 141, 239)`）。
3. `background` 为 `rgba(0, 0, 0, 0)`（透明），没有整条底色。
4. 文案包含「还没有配置 AI，现在只能手动操作网络。」与「去配置」。
5. 横幅高度由内容决定，不因透明底变成一块卡片。

**不合格时记录什么**：

- 两次 JSON。
- 横幅截图。
- `borderLeftWidth / borderLeftColor / background` 与期望的差异。

### E6-21 零配置时助手自动展开与本次运行内关闭

**前置**：M1；1440×900；清空 `veyl.*`；先在首启页保存一个 mock Key 使 AI 可用；保持零配置。

**步骤**：

1. 进入主界面后等 300ms，执行：

```js
(() => ({
  panel: Boolean(document.querySelector("#ai-panel")),
  tab: Boolean(document.querySelector(".assistant-tab")),
  configs: document.querySelectorAll(".config").length,
}))()
```

2. 点 `[aria-label="收起助手"]`，立即执行一次；等 1 秒再执行一次。
3. 刷新页面，等 300ms，再执行一次。

**预期**：

1. 零配置进入：`panel=true`、`tab=false`、`configs=0`（§1.2 自动展开）。
2. 手动收起后：`panel=false`、`tab=true`；1 秒后仍是收起，**本次运行内不再强制展开**。
3. 刷新后：`panel=true`、`tab=false`，按 §1.2 重新展开。
4. **不实现「记住上次关闭」**：不要断言「刷新后仍保持收起」；如果观察到刷新后仍收起，才是失败。
5. 自动展开不改变连接状态，不新建配置。

**不合格时记录什么**：

- 三次 JSON 与截图。
- `veyl.ui.panelOpen` / `veyl.ui.panelVersion` / `veyl.ui.panelClosedByUser` 的 localStorage 值。
- 刷新前后的面板状态。

### E6-22 全局间距：四个容器已归格，其余只记已知

> 打磨批把四处间距归到 4px 网格：`.config`、`.chat__scroll`、`.ledger__row`、`.app-toast`。这四处可以断言；其余容器仍有未归格的值，照旧只记录、不判失败。

**前置**：M1；1440×900；主界面、设置、添加节点、右栏都打开过一遍；对话里至少一轮回复（渲染出 `.ledger__row`）；触发过一次提示条（`.app-toast` 在 DOM 中）。

**步骤**：

1. 抽查四个已归格容器的 `padding`：

```js
(() => {
  const sels = [".config", ".chat__scroll", ".ledger__row", ".app-toast"];
  return sels.map((sel) => {
    const el = document.querySelector(sel);
    if (!el) return { sel, found: false };
    const s = getComputedStyle(el);
    return { sel, found: true, padding: [s.paddingTop, s.paddingRight, s.paddingBottom, s.paddingLeft] };
  });
})()
```

2. 再抽查其余容器的 `marginTop / marginBottom / paddingTop / paddingBottom / gap`，记录不是 4 或 8 的倍数的值：

```js
(() => {
  const sels = [".console", ".hero", ".settings-section", ".modal", ".rail", ".ai-panel"];
  return sels.map((sel) => {
    const el = document.querySelector(sel);
    if (!el) return { sel, found: false };
    const s = getComputedStyle(el);
    return {
      sel,
      found: true,
      margin: [s.marginTop, s.marginRight, s.marginBottom, s.marginLeft],
      padding: [s.paddingTop, s.paddingRight, s.paddingBottom, s.paddingLeft],
      gap: s.gap,
    };
  });
})()
```

3. 把两次结果写进当天的 `spacing-known.md`；发现元素重叠、裁切或点不到时，单独开缺陷。

**预期**：

1. 四个已归格容器的 `padding` 等于已知值（偏差 ≤0.5px，亚像素四舍五入可接受）：
   - `.config`：`["12px", "36px", "12px", "12px"]`
   - `.chat__scroll`：`["24px", "16px", "8px", "16px"]`
   - `.ledger__row`：`["16px", "0px", "16px", "0px"]`
   - `.app-toast`：`["8px", "12px", "8px", "16px"]`
2. 其余容器只写「已记录」，不写「间距合格」；未归格的值不能当失败依据。
3. `spacing-known.md` 至少包含步骤 2 六个容器的 margin / padding / gap 原值，以及步骤 1 四个容器的 padding 原值。
4. 发现重叠、裁切、不可点击时，另开缺陷并附截图；不在本条判失败。
5. 本手册其他用例不对未归格的间距做断言。

**不合格时记录什么**：

- 步骤 1、2 的完整 JSON。
- 四个已归格容器中偏差的那一个：选择器、实际值、期望值。
- 发现重叠 / 裁切 / 不可点击的元素与截图。
- `spacing-known.md` 的路径。

### E6-23 设置弹窗打开时提示条让到弹窗头下方

**前置**：M1；1440×900；已有一套配置；设置弹窗可打开。

**步骤**：

1. 打开设置（左栏底部「设置」），停在「连接」页。
2. 在设置里触发一次 info 提示：用「添加节点 › 文本导入」粘贴一条合法 `ss://` 链接并点「导入」，出现「已添加 N 个节点」提示；**立即**执行下面的脚本（提示条 4 秒后消失，超时就再触发一次）：

```js
(() => {
  const t = document.querySelector(".app-toast");
  const h = document.querySelector(".modal--settings .modal__head");
  if (!t || !h) return { found: { toast: !!t, head: !!h } };
  const tr = t.getBoundingClientRect();
  const hr = h.getBoundingClientRect();
  const s = getComputedStyle(t);
  const close = document.querySelector(".app-toast__close");
  const cr = close?.getBoundingClientRect();
  const hit = cr ? document.elementFromPoint(cr.left + cr.width / 2, cr.top + cr.height / 2) : null;
  const vh = window.innerHeight;
  const expected = Math.max(0.07 * vh, 0.5 * vh - 390, 24) + 64;
  return {
    viewport: [window.innerWidth, window.innerHeight],
    toastTop: Math.round(tr.top * 10) / 10,
    headTop: Math.round(hr.top * 10) / 10,
    headBottom: Math.round(hr.bottom * 10) / 10,
    zIndex: s.zIndex,
    expectedTop: Math.round(expected * 10) / 10,
    overlap: !(tr.bottom <= hr.top || tr.top >= hr.bottom || tr.right <= hr.left || tr.left >= hr.right),
    closeHit: close && hit ? close === hit || close.contains(hit) : null,
    hasSupport: CSS.supports("selector(:has(*))"),
  };
})()
```

3. 把窗口高度依次改为 720 和 1200（宽度保持 1440），每次重新触发 info 提示后执行同一段脚本，记录 `toastTop` 与 `expectedTop`。

**预期**：

1. 1440×900 时 `toastTop` 为 **127（±2）**，`expectedTop` 同为 127；`zIndex` 为 `"90"`。
2. `overlap` 为 `false`：提示条与 `.modal--settings .modal__head` 矩形不相交（900 高时头部底边约 120，提示条顶边约 127）。
3. `closeHit` 为 `true`：提示条完整可见，关闭按钮没有被弹窗遮住。
4. 720 高时 `toastTop` 约 114、1200 高时约 274，均与 `expectedTop` 相差 ≤2。规则是 `.app:has(.modal--settings) .app-toast { top: calc(max(7vh, 50vh - 390px, 24px) + 64px) }`，**窗口高度不同期望值不同**；127 只是 1440×900 的基准值，不要当固定值判。
5. 若 `hasSupport` 为 `false`，或 `toastTop` 约为 96 且 `overlap` 为 `true`：记为「环境不支持」并写入 `notes.md`（WebView 不支持 `:has()`），不算产品不通过。

**不合格时记录什么**：

- 三种窗口高度下的完整 JSON。
- 提示条与设置弹窗头部的截图（带矩形标注）。
- `CSS.supports("selector(:has(*))")` 的结果与实际生效的 `top` 值。

### E6-24 左栏配置名的渲染与只读来源（已作废，单配置）

> **已作废**：单配置落地后界面不再有左栏配置列表与自动生成的配置名，本条的步骤与断言不再执行；配置名相关结论由 E1-23「唯一配置没有名称入口」覆盖。新外壳验收见 `docs/acceptance-ui-refactor.md`。

**前置**：M1；1440×900；左栏为默认宽度；至少一套配置。

> 名称由界面自动生成（`配置 N`），**创建流程里没有名称输入框**；建立后在左栏双击改名（E6-32）。本条核对左栏的单行渲染规则，并确认建配置时没有再开一个改名入口。

**步骤**：

1. 执行：

```js
(() => {
  const row = document.querySelector(".configs__row");
  if (!row) return { found: false };
  const nameBox = row.querySelector(".config__name");
  const n = row.querySelector(".config__name-text") ?? nameBox;
  const d = row.querySelector(".config__delete");
  const s = getComputedStyle(n);
  const nr = n.getBoundingClientRect();
  const rr = row.getBoundingClientRect();
  const dr = d?.getBoundingClientRect();
  return {
    text: n.textContent.trim(),
    title: nameBox?.getAttribute("title") ?? null,
    titleEqualsText: nameBox?.getAttribute("title") === n.textContent.trim(),
    whiteSpace: s.whiteSpace,
    textOverflow: s.textOverflow,
    overflow: s.overflow,
    lineHeight: s.lineHeight,
    nameHeight: Math.round(nr.height * 10) / 10,
    rowHeight: Math.round(rr.height),
    truncated: n.scrollWidth > n.clientWidth,
    deleteInsideRow: dr ? dr.left >= rr.left && dr.right <= rr.right && dr.top >= rr.top && dr.bottom <= rr.bottom : null,
    gapToDelete: dr ? Math.round((dr.left - nr.right) * 10) / 10 : null,
  };
})()
```

2. 打开「新建配置」，走到审视页，记录名称行与可编辑控件：

```js
(() => {
  const dl = document.querySelector(".new-config__review dl");
  const nameRow = [...(dl?.querySelectorAll(".new-config__fact") ?? [])].find(
    (row) => row.querySelector("dt")?.textContent.trim() === "名称",
  );
  return {
    name: nameRow?.querySelector("dd")?.textContent.trim() ?? null,
    inputs: dl?.querySelectorAll("input, textarea, select, [contenteditable]").length ?? null,
    focusableName: nameRow?.querySelector("dd")?.matches("[tabindex], input, button, a[href]") ?? null,
  };
})()
```

**预期**：

1. 左栏名称只有一行：`whiteSpace` 为 `"nowrap"`，`textOverflow` 为 `"ellipsis"`，`overflow` 为 `"hidden"`；`nameHeight` 约 19.5–20，与 `lineHeight` 一致。
2. `rowHeight` 为 64（±1），与 E6-15 的骨架行同高；`titleEqualsText` 为 `true`（`title` 是完整名字）。
3. `gapToDelete ≥ 0`、`deleteInsideRow` 为 `true`：删除按钮完整落在行内，没有被文字覆盖。
4. 审视页名称是自动名（`配置 N`；**单配置落地后本条作废**，界面不再有左栏配置列表与自动名，见 E1-23）；`inputs` 为 **0**，`focusableName` 为 `false`——创建流程里名称没有输入框、不可聚焦编辑。改名入口在建立后的左栏（E6-32，同一前提）。
5. `truncated` 在当前自动名下通常为 `false`（名字短）；它只用于旧数据的长名，`false` 不算失败。

**不合格时记录什么**：

- 上述两个 JSON。
- 左栏与审视页名称行截图。
- 若名称换行或行高被撑开：`nameHeight`、`lineHeight`、`rowHeight` 三个值。

### E6-25 进入「已连接，不通」的版式与文案

依据：`docs/design/connected-no-traffic.md` §3–§6、§8；判定函数 `src/ui/dataPlane.ts`；hero 分支 `src/components/Console.tsx`。

**前置**：M1；1440×900；浅色；一套可连接的配置（默认「所有软件都走 VPN」，至少一个节点）；页面已重新加载。

**步骤**：

1. 连接成功，看到「已连接」与计时器后，先记录正常状态下的中间区块签名：

```js
(() => {
  const body = document.querySelector(".console__body");
  const status = body?.querySelector("p[role='status']");
  return body
    ? [...body.children]
        .filter((el) => el !== status && !el.classList.contains("hero"))
        .map((el) => el.tagName + "." + (el.className || ""))
    : null;
})()
```

2. 断开 VPN；执行 `localStorage.setItem("veyl.mock.dataPlaneDown", "1")`；再点「启动 VPN」。连接前先设这个开关也可以。
3. 等 2 秒，执行：

```js
(() => {
  const q = (s) => document.querySelector(s);
  const body = q(".console__body");
  const word = body?.querySelector(".state-word");
  const led = word?.querySelector(".led");
  const action = body?.querySelector(".hero__action");
  const ws = word ? getComputedStyle(word) : null;
  const as = action ? getComputedStyle(action) : null;
  const primary = [...(body?.querySelectorAll(".hero .btn--primary") ?? [])];

  const probeBg = document.createElement("span");
  probeBg.style.background = "var(--amber)";
  const probeInk = document.createElement("span");
  probeInk.style.color = "var(--ink-2)";
  const probeCh = document.createElement("span");
  probeCh.style.cssText = "position:absolute;visibility:hidden;white-space:nowrap;";
  if (as) {
    probeCh.style.fontSize = as.fontSize;
    probeCh.style.fontFamily = as.fontFamily;
    probeCh.style.fontWeight = as.fontWeight;
    probeCh.style.letterSpacing = as.letterSpacing;
  }
  probeCh.textContent = "0".repeat(46);
  document.body.append(probeBg, probeInk, probeCh);
  const amber = getComputedStyle(probeBg).backgroundColor;
  const ink2 = getComputedStyle(probeInk).color;
  const ch46 = probeCh.getBoundingClientRect().width;
  probeBg.remove();
  probeInk.remove();
  probeCh.remove();

  const status = body?.querySelector("p[role='status']");
  const blocks = body
    ? [...body.children]
        .filter((el) => el !== status && !el.classList.contains("hero"))
        .map((el) => el.tagName + "." + (el.className || ""))
    : [];

  return {
    stateWord: word ? word.textContent.trim() : null,
    fontSize: ws?.fontSize ?? null,
    timecode: !!body?.querySelector(".timecode"),
    ledClass: led?.className ?? null,
    ledBg: led ? getComputedStyle(led).backgroundColor : null,
    amber,
    primaryCount: primary.length,
    primaryText: primary.map((b) => b.textContent.trim()),
    primaryClass: primary[0]?.className ?? null,
    action: action ? action.textContent.trim() : null,
    actionFontSize: as?.fontSize ?? null,
    actionColor: as?.color ?? null,
    ink2,
    actionMaxWidth: as?.maxWidth ?? null,
    ch46: Math.round(ch46 * 10) / 10,
    blocks,
    visiblePhraseLeaves: body
      ? [...body.querySelectorAll("*")].filter(
          (el) =>
            el.children.length === 0 &&
            !el.closest(".sr-only") &&
            el.textContent.includes("已连接，不通"),
        ).length
      : null,
  };
})()
```

**预期**：

1. `stateWord` 为 `已连接，不通`；`fontSize` 为 `44px`。
2. `timecode` 为 `false`：本状态没有 64px 计时器。
3. `ledClass` 含 `is-warn`；`ledBg` 等于 `amber`（脚本用 `--amber` 现算，不写死色值）。
4. `primaryCount` 为 1；`primaryText[0]` 为 `重新连接`；`primaryClass` 含 `btn--primary`。
5. `action` 逐字等于 `网页打不开时，点上面的「重新连接」；还是不行，就换下面的节点再试。`；`actionFontSize` 为 `15px`；`actionColor` 等于 `ink2`；`actionMaxWidth` 与 `ch46` 相差 ≤1。
6. `blocks` 与步骤 1 的记录逐项相同：本状态**不新增中间区块**。
7. `visiblePhraseLeaves` 为 1：可见区域只有 hero 里那一处状态词，没有第二处重复。

**不合格时记录什么**：

- 步骤 1 与步骤 3 的两个数组。
- 上述 JSON 全文与截图（hero、行动句、按钮一起入画）。
- 字号 / 颜色 / 最大宽度不符时：计算值与期望值各写一遍。

### E6-26 探测恢复后回到「已连接」

**前置**：接 E6-25，界面处于「已连接，不通」。

**步骤**：

1. 执行 `localStorage.removeItem("veyl.mock.dataPlaneDown")`。
2. 立刻执行下面的脚本，每 500ms 轮询一次，最多等 10 秒：

```js
(async () => {
  const t0 = performance.now();
  const from = document.querySelector(".console__body .state-word")?.textContent.trim() ?? null;
  while (performance.now() - t0 < 10000) {
    if (document.querySelector(".console__body .timecode")) break;
    await new Promise((r) => setTimeout(r, 500));
  }
  const body = document.querySelector(".console__body");
  return {
    from,
    elapsedMs: Math.round(performance.now() - t0),
    timecode: !!body?.querySelector(".timecode"),
    stateLine: body?.querySelector(".state-line__label")?.textContent.trim() ?? null,
    action: body?.querySelector(".hero__action")?.textContent.trim() ?? null,
    ledClass: body?.querySelector(".state-line .led")?.className ?? null,
  };
})()
```

**预期**：

1. `from` 为 `已连接，不通`；`elapsedMs ≤ 10000`（mock 通道下通常 ≤2500）。
2. `timecode` 为 `true`；`stateLine` 为 `已连接`；`ledClass` 含 `is-ok`。
3. `action` 为 `null`：行动句随状态消失。

**不合格时记录什么**：

- 上述 JSON；超时则附每 500ms 的状态词序列（在轮询里加 `samples.push(s)`）。
- 恢复前后的两张截图。

### E6-27 「重新连接」的过渡与按钮唯一性

**前置**：接 E6-25，界面处于「已连接，不通」；`veyl.mock.dataPlaneDown` 仍为 `1`。

**步骤**：

1. 用同一句脚本「先清开关、再点按钮」，保证点击发生在下一次 2 秒健康事件之前：

```js
(() => {
  localStorage.removeItem("veyl.mock.dataPlaneDown");
  const btn = [...document.querySelectorAll(".console__body .hero .btn--primary")].find(
    (b) => b.textContent.trim() === "重新连接",
  );
  btn?.click();
  return { clicked: !!btn };
})()
```

2. 执行下面的观察脚本（200ms 采样，最多 15 秒）：

```js
(async () => {
  const t0 = performance.now();
  const samples = [];
  let sawConnecting = false;
  const snap = () => {
    const body = document.querySelector(".console__body");
    const word = body?.querySelector(".state-word, .state-line__label")?.textContent.trim() ?? null;
    const buttons = [...(body?.querySelectorAll(".hero .btn") ?? [])].map((b) => b.textContent.trim());
    return {
      word,
      timecode: !!body?.querySelector(".timecode"),
      buttons,
      primaryCount: body?.querySelectorAll(".hero .btn--primary").length ?? null,
    };
  };
  while (performance.now() - t0 < 15000) {
    const s = snap();
    samples.push({ t: Math.round(performance.now() - t0), ...s });
    if (s.word === "正在连接") sawConnecting = true;
    if (sawConnecting && s.timecode) break;
    await new Promise((r) => setTimeout(r, 200));
  }
  return { sawConnecting, elapsedMs: Math.round(performance.now() - t0), final: snap(), samples };
})()
```

**预期**：

1. `clicked` 为 `true`；`sawConnecting` 为 `true`：中间经过「正在连接」。
2. `final.word` 为 `已连接`；`final.timecode` 为 `true`；`elapsedMs ≤ 15000`（mock 下约 2.4–4 秒）。
3. 任一采样里 `primaryCount ≤ 1`；`buttons` 至多两个元素，且没有一项同时包含「重新连接」与「断开 VPN」——按钮文案不叠加。
4. 整个过程没有出现两个主按钮并排（`primaryCount` 没有 ≥2 的采样）。

**不合格时记录什么**：

- `clicked`、`samples` 全文。
- 「正在连接」与结束态两张截图。
- 出现两个主按钮的采样时间点。

### E6-28 与「连接不稳定」不叠加

**前置**：M2 原生应用；TUN 配置可连接；终端能 `pgrep -f sing-box`；测试者愿意暂停再恢复核心进程。

**步骤**（构造由测试者执行，AI 只读界面与日志）：

1. 连接成功，确认是普通「已连接」。
2. 取核心 pid：`pgrep -f "/sing-box" | head -1`。
3. `kill -STOP <pid>` 暂停核心（不是杀掉，进程仍在，能恢复）。
4. 等 8–12 秒：健康检查每 2 秒一次，连续 3 次失败进入降级。
5. 读取界面。能开 DevTools 就执行下面的脚本，否则按同样四点用截图核对：

```js
(() => {
  const body = document.querySelector(".console__body");
  return {
    stateLine: body?.querySelector(".state-line__label")?.textContent.trim() ?? null,
    stateWord: body?.querySelector(".state-word")?.textContent.trim() ?? null,
    timecode: !!body?.querySelector(".timecode"),
    action: body?.querySelector(".hero__action")?.textContent.trim() ?? null,
    textHasNoTraffic: body?.textContent.includes("已连接，不通") ?? null,
  };
})()
```

6. 恢复：`kill -CONT <pid>`；等 ≤10 秒，或断开后重连。

**预期**：

1. `stateLine` 为 `连接不稳定`；`stateWord` 为 `null`。
2. `textHasNoTraffic` 为 `false`：**不出现**「已连接，不通」。
3. `action` 为 `null`：不显示本状态的行动句。
4. `timecode` 为 `true`：降级仍显示计时器（与 E6-25 相反）。

> 降级 30 秒左右会触发自动重启；在 8–12 秒的窗口内读数即可，不要等到重启后。

**不合格时记录什么**：

- 上述 JSON 与降级前后两张截图。
- `pgrep -f "/sing-box"` 的原始输出。
- `grep -E '健康|degraded|clash|重启' "$APP_LOG" | tail -20`。

### E6-29 健康快照过期后退出本状态

依据：`DATA_PLANE_FRESH_MS = 30_000`（`src/ui/dataPlane.ts`）；`connected-no-traffic.md` §7「新鲜度」。

**前置**：M1；接 E6-25，界面处于「已连接，不通」。

**步骤**：

1. 停掉 mock 的健康源。它和界面在同一个页面里，所以界面自己的 1 秒时钟仍继续走，`checked_at` 却不再更新：

```js
(async () => {
  const mod = await import("/src/agent/index.ts");
  const bridge = mod.getAgentBridge();
  if (typeof bridge.stopTrafficTicker !== "function") {
    return { ok: false, reason: "bridge 上没有 stopTrafficTicker" };
  }
  bridge.stopTrafficTicker();
  return { ok: true, checkedAt: bridge.runtime?.health?.checked_at ?? null, now: Date.now() };
})()
```

2. 等 31–32 秒，执行：

```js
(() => {
  const body = document.querySelector(".console__body");
  return {
    stateWord: body?.querySelector(".state-word")?.textContent.trim() ?? null,
    stateLine: body?.querySelector(".state-line__label")?.textContent.trim() ?? null,
    timecode: !!body?.querySelector(".timecode"),
    action: body?.querySelector(".hero__action")?.textContent.trim() ?? null,
  };
})()
```

3. 刷新页面恢复（会重新建连）。

**预期**：

1. `stateWord` 为 `null`；`stateLine` 为 `已连接`；`timecode` 为 `true`；`action` 为 `null`。
2. 退出原因是「快照过期」，不是 `data_plane` 变 `true`（后者由 E6-26 覆盖）：本步骤里没有任何新快照进来。

**不合格时记录什么**：

- 步骤 1、2 的 JSON。
- `bridge.runtime.health.checked_at` 与读取时 `Date.now()` 的差值。
- 截图与当时的状态词。

**构造失败时**：动态 import 取不到 bridge（非 dev 构建、模块路径变了）就记「阻塞（M1 构造失败）」，改走 M2：应用主进程与界面所在 WebContent 是不同进程，`kill -STOP <应用主进程 pid>` 后界面仍继续渲染；35 秒后应看到「已连接」+ 计时器，用屏幕录制留证（主进程暂停期间 DevTools 可能不可用），随后 `kill -CONT` 恢复。拿不到可判读画面则记「阻塞（未取证）」。

### E6-30 读屏只播报一次

**前置**：M1；接 E6-25，界面处于「已连接，不通」。

**步骤**：

1. 执行下面的脚本，观察 12 秒（覆盖约 6 次健康事件）：

```js
(async () => {
  const region = document.querySelector(".console__body > p[role='status'][aria-live='polite']");
  if (!region) return { found: false };
  const initial = region.textContent;
  const changes = [];
  const mo = new MutationObserver(() => changes.push(region.textContent));
  mo.observe(region, { childList: true, characterData: true, subtree: true });
  await new Promise((r) => setTimeout(r, 12000));
  mo.disconnect();
  return {
    found: true,
    initial,
    mutations: changes.length,
    final: region.textContent,
    unchanged: region.textContent === initial,
    ariaLive: region.getAttribute("aria-live"),
  };
})()
```

**预期**：

1. `found` 为 `true`；`ariaLive` 为 `polite`。
2. `initial` 逐字等于 `已连接，不通。网页打不开时，点上面的「重新连接」；还是不行，就换下面的节点再试。`
3. 12 秒内 `mutations` 为 `0`，`unchanged` 为 `true`：健康事件重发、文本不变时不重复播报。

**不合格时记录什么**：

- 上述 JSON（含 `initial` 与 `mutations`）。
- 若反复变更：每次变更后的文本与时间。
- 录屏或截图。

### E6-31 真实断流的进入与恢复（M2，可选）

**前置**：M2 原生应用；真实 TUN 配置可连接；测试者能断开网络（关 Wi-Fi 或拔网线）并恢复。

**步骤**：

1. 连接成功，记下「已连接」与计时器。
2. 断开网络，开始计时。
3. 每 5 秒记录一次状态词与计时器是否存在，最多观察 40 秒。
4. 进入「已连接，不通」后恢复网络；继续每 2 秒记录一次，最多 15 秒。

**预期**：

1. 20–30 秒内状态词变为「已连接，不通」，计时器消失，状态点为琥珀色，出现行动句。
2. 恢复网络后 ≤10 秒回到「已连接」+ 计时器，行动句消失。
3. 本构造只断上行，Clash API 在本地仍然可达，预期不会进入「连接不稳定」；若出现，记录发生时刻与日志，不直接判失败。

**不合格时记录什么**：

- 状态序列（含时间戳）、三张截图（进入前 / 进入后 / 恢复后）。
- `grep -E '健康|data_plane|探测|degraded' "$APP_LOG" | tail -20`。

**做不到时**：无法制造真实数据面失败（探测目标不可达、或只有代理模式没有 TUN）就记「阻塞」，写明尝试过的构造与现象，不判产品不通过。本条标为可选，其余六条必做。

### E6-32 左栏双击改名：保存 / 取消 / 空值 / 失败 / 组合态 / 已连接（已作废，单配置）

> **已作废**：单配置没有左栏配置列表，也没有改名入口（E1-23），本条不再执行。

**前置**：M2 原生应用；至少两套配置（第二套叫 `配置 2`）；未连接（步骤 5 再连）。

**步骤**：

1. **保存**：双击左栏第一行的名称，输入 `家里`，按 Enter。读：

```js
(() => {
  const rows = [...document.querySelectorAll(".configs__row")];
  return rows.map((r) => ({
    name: r.querySelector(".config__name-text")?.textContent.trim() ?? null,
    editing: Boolean(r.querySelector(".config__name input, .config__name textarea")),
  }));
})()
```

2. **取消**：双击刚改名的行，把文字改成 `临时`，按 Esc，再读上面同一段 JS。
3. **空值 / 未改动**：双击后删光文字按 Enter；再双击后不输入直接按 Enter。各读一次，并在每步前后查：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, updated_at from configs order by created_at;"
```

4. **失败回滚**：双击改名，输入与另一套完全相同的名字（如 `配置 2`）按 Enter。
5. **已连接时改名**：连接其中一套，等「已连接」出现，双击另一行改成 `公司` 按 Enter；观察连接状态与计时器。
6. **组合态回车**：双击一行，用中文输入法输入 `出`，在候选词未确认时按 Enter；确认后再按 Enter。
7. **跨行切换**：双击第一行改成 `书房`，不按 Enter，直接双击第二行的名称进入编辑；查 `configs` 与 `tool_calls` 里 `config_update` 的次数。

**预期**：

1. 保存后该行 `name` 为 `家里`，`editing` 恢复 `false`；刷新窗口后仍是 `家里`（已落库）。
2. Esc 后名称回到 `家里`，没有变成 `临时`；数据库不变。
3. 空值按 Enter 不提交（名称还原、不发请求）；未改动按 Enter 同理。`updated_at` 在这两步前后不变。
4. 重名时**关闭编辑、名称恢复原值**，该行下方出现行内提示「已经有一套叫这个名字」；数据库里两条名字不同。改成一个新名字能保存。
5. 已连接配置以外的行可以改名，连接保持「已连接」、计时器不中断；把**正在连接的那套**改名同样不断连、不重连。
6. 输入法组合态的那次 Enter 只确认候选词、不提交；组合结束后再按 Enter 才保存。
7. 跨行切换时第一行被保存为 `书房`（等同点行外保存），且 `config_update` **只调用一次**；第二行进入编辑态，没有带着第一行的请求重复提交。

**不合格时记录什么**：每次的 `rows` JSON、`configs` 名称与 `updated_at`、失败提示截图、连接状态与计时器截图；组合态记录输入法名称与版本。

### E6-33 左栏两种模式的标记与小字（已作废，单配置）

> **已作废**：旧左栏的每行配置标记随配置列表一起消失；接管方式在设置里查看，本条不再执行。

**前置**：M1（浏览器预览）；已有一套 `TUN 模式` 配置和一套 `Proxy 模式` 配置（没有就先各建一套）；左栏 280px 宽；未连接。

**步骤**：

1. 不悬停、不点击任何行，执行：

```js
(() => {
  const rows = [...document.querySelectorAll(".configs__row")];
  const read = (r) => {
    const mode = r.querySelector(".config__mode");
    const meta = r.querySelector(".config__meta")?.textContent.trim() ?? null;
    const ms = mode ? getComputedStyle(mode) : null;
    return {
      name: r.querySelector(".config__name-text")?.textContent.trim() ?? null,
      modeClass: mode?.className ?? null,
      size: mode ? [mode.getBoundingClientRect().width, mode.getBoundingClientRect().height] : null,
      radius: ms?.borderRadius ?? null,
      fill: ms?.backgroundColor ?? null,
      border: ms?.borderTopWidth && ms?.borderStyle !== "none" ? `${ms.borderTopWidth} ${ms.borderStyle} ${ms.borderTopColor}` : null,
      meta,
      active: r.querySelector(".config.is-active") !== null,
    };
  };
  return { rows: rows.map(read), ink3: getComputedStyle(document.documentElement).getPropertyValue("--ink-3").trim() };
})()
```

2. 选中 `TUN 模式` 那一行，再执行同一段 JS，对比选中前后该行的 `modeClass`、`radius`、`fill`、`border`。
3. 悬停该行，再读一次标记的计算样式。

**预期**：

1. 两行都有 `.config__mode`，`size` 都是 `[6, 6]`；`tun` 行是 `config__mode--tun`：`radius` 为 `1.5px`、`fill` 不透明；`system_proxy` 行是 `config__mode--proxy`：`radius` 为 `50%`、`border` 非空、内部无填充。
2. 两者 `fill` / `border` 的颜色相同，且都是 `--ink-3`（与 `ink3` 对应，允许 rgb 表示）；不是钴蓝、不是绿 / 琥珀 / 红。
3. `meta` 分别是 `N 个节点 · TUN 模式` 与 `N 个节点 · Proxy 模式`；**不出现**「全部软件」「本机代理」。
4. 选中后该行标记的 `modeClass`、`radius`、`fill`、`border` 与选中前完全相同；选中仍由左竖条（`::before`）、卡底和名称加粗表达。
5. 悬停不改变标记样式；改名输入态下标记仍在（可顺带在 E6-32 步骤 1 观察）。

**不合格时记录什么**：两次 `rows` JSON（含 `ink3`）、三种状态（默认 / 选中 / 悬停）的截图、280px 与抽屉两种宽度各一张。

### E6-34 切换配置不断开、不弹窗（已作废，单配置）

> **已作废**：没有第二套配置可切。等价的单配置行为（切换节点不断开全局设置）见 E1-29；本条不再执行。

**前置**：M2；两套可用配置（A、B），当前连接 A 并已显示「已连接」与计时器。

**步骤**：

1. 点左栏 B 行，观察 3 秒：有没有弹窗、连接状态、计时器、toast。
2. 查后端与事件：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select id, name, is_active from configs;"
grep -E 'runtime-state-changed|config-changed' "$APP_LOG" | tail -10
```

3. 等 30 秒，再读 hero 与左栏选中项。

**预期**：

1. **没有确认弹窗**；连接状态始终是「已连接」，计时器不归零、不中断。
2. `is_active` 已切到 B；`config-changed(change = "activated")` 有记录；**没有** `runtime-state-changed` 的 stop/idle 序列。
3. 出现一条轻提示 `已切到「<B>」，当前仍连着「<A>」。点连接会先断开再连。`，3 秒左右消失。
4. 左栏选中 B，hero 仍显示 A 的连接事实，并在状态下一行显示 `当前连接：<A>`。
5. 界面没有出现「未连接」。
6. hero 主按钮文本**恰为** `连接 VPN`：不带括号、不带配置名、不写「会先断开」。

**不合格时记录什么**：点击前后 hero 截图与状态文本、toast 文本、`configs` 表、事件日志、菜单栏截图。

### E6-35 点「连接 VPN」时自动停旧连接（已作废，单配置）

> **已作废**：本条依赖 E6-34 的「两套配置切换」。单配置下切换节点由 `node_switch` 处理，验收见 E1-29；本条不再执行。

**前置**：接 E6-34（active = B，实际连接仍是 A）。

**步骤**：

1. 点 hero 的主按钮「连接 VPN」。
2. 每 1 秒记录状态词，直到稳定；查运行时日志与进程：

```bash
grep -E '连接开始|连接完成|stop|start' "$APP_LOG" | tail -20
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, is_active from configs;"
```

3. 连接稳定后，用出口或运行时快照确认当前连的是 B。

**预期**：

1. 先出现停止旧连接的阶段，再开始 B；**不会同时有两个运行时在跑**。
2. 最终 `active = B`，运行时快照的 `config_id` 对应 B；出口/节点属于 B。
3. 旧连接 A 没有残留（进程、系统代理、TUN 会话均不再指向 A）。
4. 全程不需要确认弹窗、不需要先手动点「断开 VPN」。
5. 点之前 hero 主按钮文本**恰为** `连接 VPN`（无括号、无配置名）；点击后进入过渡态才切换为其他文案。

**不合格时记录什么**：状态序列、日志尾、进程列表、最终快照、两张截图。

### E6-36 菜单栏与界面状态一致（切换后）（已作废，单配置）

> **已作废**：本条依赖多配置切换；单配置的连接状态一致性已由 E1-29 与连接舞台用例覆盖。

**前置**：M2；已连接 A；可观察 macOS 菜单栏 / Windows 托盘图标。

**步骤**：

1. 切到 B（不点连接），等 10 秒，记录界面状态词与托盘图标。
2. 点「连接 VPN」连 B，等稳定，再记录一次。
3. 重复切换 A↔B 三次，每次记录。

**预期**：

1. 切换后界面仍显示「已连接」，托盘图标也保持“已连接”；**不出现界面断开而托盘连接中**。
2. 点连接后，只有在新连接建立完成时两边才一起变化；停止旧连接期间两边都显示过渡态，不出现一边已完成、一边还是旧状态超过 5 秒。
3. 若仍出现超过 5 秒的分叉，记录两侧读数与时间戳，按 `docs/design/config-switch.md` §5 记为待修的口径问题。

**不合格时记录什么**：每次切换的界面状态词、托盘截图、时间戳；连接快照 JSON。

### E6-37 底部详情显示当前配置名（已作废，单配置）

> **已作废**：单配置不再暴露配置名。底部只显示当前节点与连接状态，相关验收入 E1-23 / E1-29；本条不再执行。

**前置**：M2；两套配置 A、B，名字不同（例：`家里`、`公司`）。

**步骤**：

1. 未连接时，读底部节点卡第一行文本与左栏选中行名字。
2. 点左栏切到 B，再读同一处。
3. 连接 B 并等到稳定，再读底部首行与 hero 第二行。
4. 在连着 B 时点左栏切回 A，读底部首行、hero 第二行与 toast。

```bash
# 名称取证（元素文本，不要截整块容器）
# .node-card__config  → 应为「配置 · <名字>」
# .node-card__config-name → 应为纯名字
# .hero__caption → 已连接同一套时应为空
```

**预期**：

1. 底部节点卡第一行恒为 `配置 · <active 名>`，与左栏选中行的名字逐字相同；这套没有节点时该行仍在。
2. 切换后该行立即跟着变（`配置 · 公司`），不需要重新连接。
3. 已连接同一套时，hero 第二行**不出现**配置名，也不出现孤立的 `本次连接`。
4. 切回 A（连接仍是 B）时：底部为 `配置 · 家里`，hero 第二行为 `当前连接：公司`；同一屏详情区不出现两次「家里」（左栏列表除外）。
5. 名字很长时单行省略号，悬停 `title` 显示全名。

**不合格时记录什么**：底部首行与 hero 第二行的文本、左栏名字、toast、两张截图（未连接 / 连接另一套）。

### N1 三个 destination：客户端 / 节点组 / 我的服务器

**前置**：M1；至少一个节点；服务器分别测 0 台、1 台安装中、≥2 台可用。

**步骤**：

1. 看最左 56px 图标列：应有三个图标——客户端（默认选中）、节点组、我的服务器。
2. 点「节点组」图标，观察左栏、中间、右栏。
3. 点「我的服务器」图标，观察左栏、中间；点服务器列表里的第二台。
4. 回「节点组」，点组详情里的 `添加节点` → `从我的服务器添加`。
5. 点「客户端」图标切回，观察左栏与中间。
6. 关闭并重开 App，看落在哪个 destination。
7. 换一个从未运行过 Veyl 的数据目录（无设备身份）冷启动，点「我的服务器」，查网络请求（开发者工具 Network 或控制面日志）。
8. 让列表请求失败（断网或控制面不可达），再打开「我的服务器」。

**预期**：

1. 三个图标常驻、无误导性置灰。
2. 点「节点组」：左栏变成组列表（`免费` 段 → `我的组` 段），中间是选中组的详情（组名、`当前节点组` 徽标、节点列表、`测试全部` / `添加节点`）；右栏仍是 AI 对话；组列表底部**没有** `我的服务器` 行。
3. 点「我的服务器」：左栏换成服务器列表（名称 · 地区 · 状态）；没有服务器时左栏只有 `还没有服务器`；中间**始终先显示创建页**（地区分组、三档机型、固定系统、实时价格、`创建服务器`），点左栏某台才切到详情；内容区**没有 `←` 或「返回」按钮**。
4. 从组详情点 `从我的服务器添加`：切到「我的服务器」destination，页头显示 `从「<组名>」添加节点` + `取消`；可用服务器行的主按钮是 `加入「<组名>」`；点 `取消` 后页头恢复 `我的服务器`、按钮恢复 `用来建配置`。
5. 点「客户端」：左栏收起（连接页没有列表列），中间回到连接舞台；这是回客户端的唯一方式。
6. 重开 App 后回到上次停留的 destination 的根（客户端控制台 / 节点组组列表 / 我的服务器的创建页）；没有记录时落在客户端。
7. 无身份冷启动点「我的服务器」：左栏显示 `登录后查看你的服务器`，中间仍是地区与价格的创建页；此时网络请求只有 `/v1/catalog`，**没有 `/v1/servers`**；点 `创建服务器` 后才出现 `/v1/servers`（或 `/v1/auth/device`）。
8. 列表失败时：错误只在左栏，占位区保留列表原有高度（3 个虚线占位行，`getBoundingClientRect().height > 0`），下方是「连不上服务器，稍后再试」+ 可见的 `重试`；点 `重试` 期间按钮变 `正在重试…` 并禁用，成功后就地恢复列表，中间仍是创建页，错误文案与 `重试` 消失；页面不发生整块塌陷。
9. 已有服务器、点左栏某台但详情读不到时：中间保留与详情同尺寸的错误卡片（`min-height` 240），卡内依次为「连不上服务器。」「没有产生或改动任何服务器。」+ `重试`；点 `重试` 后恢复详情，不出现整页空白。
10. 左栏底部（设置上方）始终有一个身份状态按钮：未初始化时显示 `未登录`，有设备身份时显示 `已登录 · 设备`；点 `未登录` 后才初始化身份。
11. 从 `＋` 回到创建页：中间替换详情，左栏行仍可点；`Esc` 从详情回到创建页，创建页按 `Esc` 不做任何事，也没有「返回」按钮。
12. 全程不出现「供应商广场」字样。

**不合格时记录什么**：三个 destination 的截图（含左栏与右栏）、组详情页头 / 服务器页头、重开前后 destination、图标是否常驻。

### N14 切换 destination 时连接状态不变

**前置**：M2；已连接（TUN 或 Proxy 均可），hero 显示「已连接」与计时器。

**步骤**：

1. 记录 hero 状态词、计时器读数、托盘图标。
2. 点 activity bar 的「节点组」，停留 30 秒；再切到「我的服务器」停留 30 秒。
3. 点「客户端」切回，再记录一次。
4. 查运行时状态与日志：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select connection_mode, routing_mode, is_active from configs;"
grep -E 'runtime-state-changed|stop|start' "$APP_LOG" | tail -10
```

**预期**：

1. 切换 destination **不发任何运行时命令**：没有 stop / start / 重连记录，`is_active` 不变。
2. 停留期间连接保持、计时器继续走、托盘图标仍是「已连接」。
3. 切回客户端后 hero 显示同一份连接状态，计时器没有归零；不出现「未连接」。
4. 节点组与我的服务器里的操作（浏览、下单）不改变当前连接；只有用户点「连接 VPN」才会。

**不合格时记录什么**：切换前后 hero 截图与计时器读数、托盘截图、事件日志、`configs` 表。

### N15 左栏列表随 destination 切换（已作废，单配置）

> **已作废**：单配置的客户端 destination 没有配置列表，本条不再执行；三区外壳的收起规则见 `docs/acceptance-ui-refactor.md`。

**前置**：M1；至少两套配置、至少一个自定义组、至少一台服务器。

**步骤**：

1. 客户端 destination 下记录左栏的配置条目（名称 · 节点数 · 接管方式）。
2. 点 activity bar 的「节点组」，观察左栏宽度、位置、段标题与行内容。
3. 点「我的服务器」，再看左栏。
4. 点「客户端」切回，再看左栏。

**预期**：

1. 点「节点组」后，**同一个 280px 左栏**换成组列表：`免费` 段（`Veyl 免费节点`）+ `我的组` 段（自定义组），底部只有「设置」；配置条目一个都不出现。
2. 中间不再显示控制台，而是选中组的详情。
3. 点「我的服务器」后，同一列换成服务器列表（名称 · 地区 · 状态点），中间是服务器详情；不出现组行或配置行。
4. 点「客户端」后左栏恢复配置列表与原来的选中行；三边的选中互不影响。
5. 左栏切换过程中宽度不变、不跳动；连接状态 / 计时器 / 托盘不变（可与 N14 合并取证）。
6. `我的组` 为空时显示 `还没有自己的组` + `新建组`；`免费` 段始终存在。

**不合格时记录什么**：三个 destination 的左栏截图（含宽度）、中间截图、切换前后的选中行。

### N16 服务器重命名：成功 / 空名 / 越权 / 24 码点边界

**前置**：M2；已登录；「我的服务器」里有一台可用的服务器（名字记为 A）；另有一个不属于本账户的 `server_id`（可从测试账户 B 的库里取，或用一个不存在的 id）。

**步骤**：

1. 打开 A 的详情，点 `[aria-label="重命名 A"]`，输入 `东京 01` 回车。
2. 再进入编辑，清空后回车；再输入三个空格后回车。
3. 再输入 25 个汉字（如「东」重复 25 次）回车；改成 24 个汉字回车。
4. 用 DevTools 直接调命令改别人的 / 不存在的 id：
   ```js
   window.__TAURI_INTERNALS__.invoke("my_server_rename", { serverId: "<别人的id>", name: "偷改" })
   ```
5. 再输入与当前相同的名字回车；随后把名字改成与另一台服务器完全相同。

**可判定预期**：

1. 标题 `.myservers__detail-name` 变为 `东京 01`；`select name from servers where id=?` 同值；列表同步；事件 `my-server-renamed` 的 payload 只有 `server_id` / `name` / `contract_version` / `emitted_at`。
2. 空值与纯空格：`#server-name-error` 可见且 `role="alert"`，**不发请求**（`servers.updated_at` 不变）。
3. 25 个汉字：提示「名字最多 24 个字符。」，`updated_at` 不变；24 个汉字保存成功（码点计数，不是 UTF-16 长度）。
4. 越权 / 不存在：返回 `NOT_FOUND`，界面标题不变、无错误弹窗。
5. 同名：视为成功（界面短路，不发请求）；与另一台重名允许保存，不报 `duplicate_name`。

**不合格时记录什么**：每步的标题文本、`#server-name-error` 原文、`servers.name` / `updated_at` 前后值、直接调用返回的错误码。

### N17 建机三阶段进度、真实时刻与超时回收

**前置**：M2；已登录；余额 ≥ 日价 × 7；能看 DevTools 与 D1 数据库。

**步骤**：

1. 新建一台服务器，观察详情里的进度区直到 `可用`。
2. 记录阶段顺序、`aria-current="step"` 的落点、note 文本与「已等待」的变化；确认页面没有任何百分比数字。
3. 查 `servers` 行的 `state, installing_at, verifying_at, ready_at`。
4. 再造一台，停在 `installing`（或 `verifying`）时，把 `enrollment_expires_at` 改成过去，然后打开列表/详情（或等计费 Cron），观察结果。
5. 找一台旧机器（三个时间列为 NULL），打开详情确认同样没有进度块与用时文案。

**可判定预期**：

1. 四段进度条 `.myservers__bar` 固定 4 段：已完成段 `is-done`、当前段 `is-current`、未开始段无类；不再渲染阶段词列表；就绪后整个进度块 `.myservers__progress` 从 DOM 消失（没有进度条、说明行或「用了 X」），头部状态词是 `已开通`；进度区没有 `%` 文案。
2. `installing_at` < `verifying_at` < `ready_at` 且都非空；「已等待」每秒递增；阶段超过 180 秒后 note 变为「这一步已经 N 分钟，还在继续。」
3. 超时：该服务器被销毁或标失败，`failure_stage` 等于卡住的阶段，失败原因码为 `install_timeout` / `verify_timeout` / `enrollment_timeout`；界面显示失败阶段而不是编造的阶段；`wallet_ledger` 有对应退款。
4. 旧机器三个时间为 NULL：详情同样不渲染进度块，不出现任何「用时」文案。

**不合格时记录什么**：阶段序列与时间戳、`aria-current` 落点、note 原文、`servers` 行、`wallet_ledger` 退款行。

---

## 7. 异常路径

本章的「制造异常」都由测试者执行；AI 只读日志和系统状态，不参与制造。

### E7-01 拒绝管理员授权

- **目的**：验证用户取消授权后连接失败但可重试，系统状态没有被改坏。
- **前置条件**：需要一次管理员授权（首次安装/更新后台组件）；测试者愿意在弹窗里点「取消」。
- **步骤（人做）**
  1. 触发「全部流量」连接。
  2. 在系统授权弹窗里点「取消」。
  3. 记录界面提示，再点一次连接，这次允许授权。
- **AI 取证**
  ```bash
  grep -E '授权|管理员|helper|取消|denied' "$APP_LOG" | tail -20
  ps -Ao pid,comm,args | grep -E 'veyl-helper|sing-box' | grep -v grep
  ```
  看什么：日志有没有记录授权取消；有没有残留的 sing-box；第二次连接是否成功。
- **可观察预期**
  - 取消后界面给出可理解的提示（例如「这次没有授权，可以再试一次。」），不出现英文错误码。
  - 不反复自动弹授权；用户主动再点连接才会再尝试。
  - 取消后系统代理/DNS/路由没有被改坏，浏览器仍能上网。
  - 第二次允许授权后连接成功。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：取消后的界面截图、日志尾、`scutil --proxy` 与 `scutil --dns`。

### E7-02 端口被占用

- **目的**：验证设置端口被占用时自动顺延，并明确告诉用户实际用的是哪个端口。
- **前置条件**：代理模式；设置端口为 7890；测试者先占住 7890（例如在另一个终端跑 `python3 -m http.server 7890`）。
- **步骤（人做）**
  1. 确认 7890 已被占用（测试者自行启动一个临时服务）。
  2. 在应用里点「启动 VPN」。
  3. 记录控制台代理卡地址与提示。
  4. 断开，关掉临时服务。
- **AI 取证**
  ```bash
  lsof -nP -iTCP:7890 -sTCP:LISTEN
  lsof -nP -iTCP -sTCP:LISTEN | grep -E '789[0-9]'
  scutil --proxy
  grep -E '连接完成|端口|occupied' "$APP_LOG" | tail -6
  ```
  看什么：7890 被别的进程占用；应用改用了 7891–7899 中的另一个端口；`scutil --proxy` 指向新端口。
- **可观察预期**
  - 连接成功，不因为端口被占用而失败。
  - 代理卡显示实际端口，并有一行「你设置的 7890 被别的软件占用了，这次用的是 {实际端口}。」
  - 设置里的保存值仍然是 7890，不被悄悄改掉。
  - 系统代理指向实际端口。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：端口占用命令输出、代理卡截图、设置页截图、日志。

### E7-03 特权组件缺失

- **目的**：验证后台组件不可用时，用户看到可理解的失败与修复入口，代理模式不受影响。
- **前置条件**：一台没有安装过后台助手的机器；或由测试者在系统设置里移除 Veyl 的后台项（本文不提供命令）。
- **步骤（人做）**
  1. 尝试连接「全部流量」。
  2. 记录界面提示。
  3. 打开设置 › 遇到问题，看后台组件状态和可点的修复入口。
  4. 切换到代理配置，确认仍能连接。
- **AI 取证**
  ```bash
  grep -E 'helper|后台组件|tun_denied|helper_missing|连接失败' "$APP_LOG" | tail -20
  ps -Ao pid,comm,args | grep -E 'veyl-helper|sing-box' | grep -v grep
  ```
  看什么：失败原因是否归到「后台组件」而不是含糊的「未知错误」；代理模式连接是否有日志。
- **可观察预期**
  - TUN 连接失败时给出用户语言的原因和下一步，不出现 `helper_missing` 之类的内部码。
  - 设置里有后台组件状态和修复/重试入口。
  - 代理模式仍能正常连接和断开。
  - 不自动重试、不偷偷降级成代理模式。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：失败卡截图、设置页截图、代理连接结果、日志尾。

### E7-04 连接中途断网

- **目的**：验证已连接后断网不会让界面卡死，恢复网络后状态能回到正确值。
- **前置条件**：已连接（TUN 或代理均可，TUN 更能覆盖 DNS）；测试者能关闭/打开 Wi-Fi。
- **步骤（人做）**
  1. 已连接状态下关闭 Wi-Fi。
  2. 等 10 秒，记录界面状态。
  3. 重新打开 Wi-Fi，等 30 秒，记录状态。
  4. 如果仍未恢复，手动断开再连接一次。
- **AI 取证**
  ```bash
  date '+%F %T'
  curl -s --max-time 5 https://ipinfo.io/ip; echo
  netstat -rn -f inet | grep '^default'
  grep -E '健康|health|degraded|连接失败|重启' "$APP_LOG" | tail -12
  ```
  看什么：断网后健康检查是否连续失败；状态是否进入「连接不稳定」而不是直接卡在「已连接」；恢复网络后是否回到「已连接」或自动重启。
- **可观察预期**
  - 断网后应用不崩溃、不弹崩溃框；界面仍可操作，「断开 VPN」可以点。
  - 约 10 秒内 `curl` 与浏览器访问都会失败；这是预期内的断网结果。
  - **界面可能仍显示「已连接」**：当前设计规定「数据面探测失败只更新快照，不单独判降级」，所以不要用「必须变成连接不稳定」作为失败条件。把这当作观察项记录；如果一直显示已连接且没有任何提示，写进总结作为体验问题。
  - 重新打开 Wi-Fi 后 30 秒内，出口 IP 恢复正确，浏览器能上网；如果 30 秒后仍不行，手动断开再连接一次应能恢复。
  - 整个过程不出现「配置丢失」「无法断开」「应用卡死」。
- **判定**
  - [ ] 通过（不崩溃、可断开、恢复后可用）
  - [ ] 失败（卡死、无法断开、恢复后不可用）
- **失败时收集**：断网前/断网中/恢复后三张截图、时间点、日志尾、路由输出。如果界面在断网期间一直显示「已连接」，把它单独写在总结的「体验问题」里。

### E7-05 崩溃后代理自动还原（看门狗）

- **目的**：验证 App 被强杀后 Wi-Fi 系统代理自动还原，不需要重新打开 App。
- **前置**：M2；Proxy 模式连接成功（`networksetup -getwebproxy Wi-Fi` 显示 `127.0.0.1:<port>`）；预先记录连接前的原始值。
- **步骤（人做）**
  1. 连接 VPN，确认 `networksetup -getwebproxy Wi-Fi` 的 Server/Port 是 `127.0.0.1:<port>`、Enabled: Yes。
  2. **不要点退出**，直接 `pkill -9 -f "Veyl.app/Contents/MacOS/veyl"`（或 `killall -9 veyl`）。
  3. 立刻开始每 1 秒看一次 `networksetup -getwebproxy Wi-Fi`，记下还原所需秒数（上限 5 秒）。
- **AI 取证**
  ```bash
  networksetup -getwebproxy Wi-Fi
  networksetup -getsecurewebproxy Wi-Fi
  ls -l ~/.veyl/proxy-lease.json ~/.veyl/proxy-recovery-report.json 2>&1
  cat ~/.veyl/proxy-recovery-report.json 2>/dev/null
  tail -20 ~/.veyl/logs/proxy-guard.log
  launchctl print gui/$(id -u)/com.veyl.proxyguard | head -20
  ```
- **可观察预期**
  - 5 秒内 `Enabled` 回到连接前的值；连接前没开代理时 `Server` 被清空、`Enabled: No`。
  - `proxy-lease.json` 已删除；`proxy-recovery-report.json` 中 `status = "restored"`、`source = "watchdog"`。
  - **App 不需要重新打开**；期间浏览器上网恢复。
  - 看门狗进程已退出（`pgrep -f veyl-proxy-guard` 为空）。
- **判定**
  - [ ] 通过（≤5 秒还原、报告正确、无需重启 App）
  - [ ] 失败（10 秒后仍是 `127.0.0.1` / 报告缺失 / 只有重开 App 才恢复）
- **失败时收集**：还原前后 `-getwebproxy` 输出、报告 JSON、看门狗日志、`launchctl print` 输出。

### E7-06 用户自己改过代理时不得覆盖

- **目的**：验证自动还原只撤「我们写的那个端点」，不回滚用户自己的设置。
- **前置**：同 E7-05。
- **步骤（人做）**
  1. 连接 VPN（系统代理指向 `127.0.0.1:<port>`）。
  2. 在系统设置里把 Wi-Fi 代理改成 `192.0.2.10:3128`（测试值，不要填真实可用的代理），确认已生效。
  3. `pkill -9 -f "Veyl.app/Contents/MacOS/veyl"`，等 10 秒。
- **AI 取证**
  ```bash
  networksetup -getwebproxy Wi-Fi
  cat ~/.veyl/proxy-recovery-report.json 2>/dev/null
  # 重新打开 App 后再看一次
  networksetup -getwebproxy Wi-Fi
  ```
- **可观察预期**
  - 崩溃后系统代理**仍是** `192.0.2.10:3128`，没有被改回连接前的值。
  - 报告 `status = "left_alone"`，`current` 是该用户值。
  - 重新打开 App：不弹恢复 toast；`proxy_backup` 表已被清空（`sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from proxy_backup;"` 返回 0）。
  - 之后再连接、断开一次，系统代理回到 `192.0.2.10:3128` 或用户当下的最新值，**不会**回到崩溃前那份旧备份。
- **判定**
  - [ ] 通过（不覆盖、报告 left_alone、备份被清）
  - [ ] 失败（用户值被改回 / 旧备份在下一次断开时复活）
- **失败时收集**：两次 `-getwebproxy`、报告 JSON、`proxy_backup` 表内容、日志。

### E7-07 正常退出不留租约、不打扰用户

- **目的**：验证正常路径没有多余动作。
- **前置**：同 E7-05。
- **步骤（人做）**
  1. 连接 VPN，然后从菜单正常退出。
  2. 查租约、报告、看门狗进程与界面提示。
- **AI 取证**
  ```bash
  ls -l ~/.veyl/proxy-lease.json ~/.veyl/proxy-recovery-report.json 2>&1
  networksetup -getwebproxy Wi-Fi
  pgrep -fl veyl-proxy-guard
  ```
- **可观察预期**
  - `proxy-lease.json` 不存在；`proxy-recovery-report.json` 不存在（看门狗没有动作）。
  - 系统代理已还原；看门狗进程不存在或已退出。
  - **没有**「网络设置已恢复」toast（那是给异常退出的）。
- **判定**
  - [ ] 通过
  - [ ] 失败（残留租约 / 多余提示 / 看门狗常驻不退）
- **失败时收集**：文件列表、`-getwebproxy`、看门狗日志。

### E7-08 看门狗没跑时由启动恢复兜底

- **目的**：验证「后台项被禁用 / plist 丢了」这类降级路径。
- **前置**：同 E7-05。**必须用 `bash scripts/dev/tun-dev.sh` 安装并启动 App**；`npm run tauri dev` 不构建也不安装 `veyl-proxy-guard`，这一组用例跑不了。
- **步骤（人做）**
  1. 连接 VPN（先连接，确保 `enable()` 已把看门狗装上）。
  2. `launchctl bootout gui/$(id -u)/com.veyl.proxyguard` 卸载看门狗（模拟用户关掉后台项）。
  3. `pkill -9` App。
  4. 等 10 秒，确认系统代理**仍是** `127.0.0.1:<port>`（这一步是预期内的：没有看门狗）。
  5. 重新打开 App，等首屏。
- **AI 取证**
  ```bash
  networksetup -getwebproxy Wi-Fi
  cat ~/.veyl/proxy-recovery-report.json 2>/dev/null
  grep -E '恢复上次异常退出|proxy' "$APP_LOG" | tail -10
  ```
- **可观察预期**
  - 第 4 步仍断网（如实记录，这是降级路径的代价）。
  - 重新打开 App 后 5 秒内代理还原，并出现一次性 toast「上次没退出干净，网络设置已恢复。」。
  - **报告文件不存在**：启动恢复只在内存里把结果交给首屏命令（`proxy_recovery_report`），不写 `proxy-recovery-report.json`（避免正常退出后残留过期提示）；`proxy_backup` 表已清。
  - 下一次连接时 `launchctl bootstrap` 会把看门狗重新装上。
- **判定**
  - [ ] 通过（App 启动后自动还原 + 提示）
  - [ ] 失败（启动后仍断网 / 无提示 / 需手动重置）
- **失败时收集**：启动前后 `-getwebproxy`、toast 截图、`launchctl print`、日志。

### E7-09 `SIGTERM` 走进程内还原

- **目的**：验证被 `kill`（不是 `-9`）时 App 自己就能撤代理。
- **前置**：同 E7-05。
- **步骤（人做）**
  1. 连接 VPN，记录 `pgrep -f "Veyl.app/Contents/MacOS/veyl"` 的 pid。
  2. `kill -TERM <pid>`（不是 `-9`）。
  3. 3 秒内看系统代理与进程退出情况。
- **AI 取证**
  ```bash
  networksetup -getwebproxy Wi-Fi
  ls -l ~/.veyl/proxy-lease.json 2>&1
  tail -10 ~/.veyl/logs/proxy-guard.log
  ```
- **可观察预期**
  - 3 秒内代理还原、租约删除；看门狗没有产生 `restored` 报告（报告不存在或 `source = "signal"`，取决于实现取哪条路）。
  - App 退出码 0，界面不再出现。
- **判定**
  - [ ] 通过（自行还原、无残留）
  - [ ] 失败（要等看门狗 / 靠下次启动才恢复）
- **失败时收集**：退出前后 `-getwebproxy`、租约文件、日志。

---

## 8. 设置（改版后）

> **历史章节（2026-11-11）**：针对四 tab 设置改版。当前设置为三个 tab（AI / 连接 / 高级），账户已移出设置；本章不再作为验收依据，仅留作历史对照。

> **本章用例在设置改版落地后执行；改版前的当前状态见 §8.0 现状对照。**
> 依据：`docs/design/settings-ia.md`（2026-11-11 定稿，627 行）。本章只按该方案的决策写，不新增方案里没有的行为。

### 8.0 现状对照（改版前 → 改版后）

先确认你面前的是哪一版。如果你看到的界面与下表「改版前」一致（例如 tab 还叫「AI 助手」、连接 tab 还有「用哪个节点」、导入还叫「导入节点文件」），说明改版尚未落地：**停止执行本章，把版本和截图报给 PM，不要按新用例判失败。**

| # | 项目 | 改版前（当前代码） | 改版后（本章验收） |
|---|---|---|---|
| 1 | 四个 tab 的名称 | AI 助手 / 连接 / 遇到问题 / 关于 | **AI 服务** / 连接 / 遇到问题 / 关于 |
| 2 | tab 语义与键盘 | 普通按钮 + `aria-current`，方向键不能切 | `tablist / tab / tabpanel`，左右方向键、Home / End 可切，焦点跟随 |
| 3 | 页内标题 | AI 助手、遇到问题、关于各有一行与 tab 同名的标题 | 三处页内标题删除，不与 tab 名重复 |
| 4 | 连接 tab 的节点行 | 有「用哪个节点」整行，可打开节点面板 | 删除；主界面底部是**唯一**节点切换入口 |
| 5 | 添加节点 | 「导入节点文件」，实际只收 Veyl 种子 JSON | 「添加节点」弹层：粘贴 `ss://`、https 订阅、从文件导入（已实现） |
| 6 | 无配置时的连接 tab | 仍显示端口行（条件只排除 tun） | 只留「还没有配置」+ 新建；端口与节点来源都不出现 |
| 7 | 端口行的出现条件 | 非 tun 就显示 | 仅 `system_proxy` 且有配置时显示；tun 与无配置都不显示 |
| 8 | 端口顺延说明 | 用 `mixed_port !== proxyPort` 推断，可能与「已保存，下次连接生效」叠成两句 | 用 `runtime.port_fallback`；同一时刻只显示一句，合成句不再叠加保存提示 |
| 9 | 重置网络 | 入口叫「强制重置网络」；成功也全量展开八步 | 入口与确认按钮都叫「重置网络」；成功一行 + 可展开八步，失败默认展开 |
| 10 | 关于页 | 只有版本 | 版本 + 开源与反馈（有 URL 才摆）+ 一句数据去向 |
| 11 | 问 AI 后返回 | 关闭设置，重开落回 AI 助手 tab | 重开设置回到刚才那个 tab |
| 12 | 导入跳过原因 | 显示英文枚举 `duplicate` / `malformed` | 中文原因：已有同名节点 / 不是 ss:// 链接 / 加密方式不支持 / 内容不完整 |
| 13 | 连接方式文案 | 「全部流量 / 接管全部 / 系统代理」等混用 | 左栏小字、新建选项与未连接读数「方式」统一为 `TUN 模式` / `Proxy 模式`；读数副标题仍为「所有软件都走节点」/「需要手动填地址」；左栏名称前另有方块 / 圆环标记 |
| 14 | 文件通道 | 未实现，`node_import_file` 待派 | 已实现，随本批次验证 |

### 8.1 执行前提

- 设置改版已经落地到被测构建；构建版本记录在 `notes.md`。
- 至少准备三套配置：一套 `TUN 模式`（tun + 智能模式）、两套 `Proxy 模式`（system_proxy，分别用智能模式与全局模式）；本批新建不会再产生 `proxy_selected`。
- 准备一份可用的 `ss://` 文本（两行）、一个 https 订阅地址、一个 http 订阅地址；E8-05 另需 .txt / .json / 超过 1 MB 的文件。
- 本章多数条目是界面与键盘判断。**§8.1 的 E8-01…E8-14 保留为改版基线（人工 + 截图/DB 取证）；本次 P1 设置改动一律执行 §8.2 的 E8-15…E8-20**，它们用 M1 的 DOM 断言，只有真实导入 / 真实端口 / 失败构造才用 M2 补证。两者冲突时以 §8.2 为准。

---

### E8-01 四个 tab 的名称与顺序

- **目的**：验证分区导航恰好四个 tab，第一个是「AI 服务」，顺序固定，且不再出现与 tab 同名的页内标题。依据 IA §2.3 / §3.1 A2 / §3.3 P1 / §3.4 U1。
- **前置条件**：改版已落地；应用已启动；不需要管理员。
- **步骤（人做）**
  1. 打开设置（左栏底部设置按钮）。
  2. 从左到右读四个 tab 的名称，记录哪个处于选中态。
  3. 依次点开四个 tab，看每个 tab 的内容区顶部是否还有重复的页内标题。
  4. 截图。
- **AI 取证**
  ```bash
  date '+%F %T'
  tail -n 30 "$APP_LOG"
  ```
  看什么：应用在跑、没有启动错误。tab 文案与顺序**不能**从日志判断，本条结论由人给出；AI 只记录时间与日志，不推断界面。
- **可观察预期**
  - 四个 tab 依次是「AI 服务」「连接」「遇到问题」「关于」，没有第五个。
  - 打开设置时默认选中「AI 服务」，且它是第一个。
  - 不再出现「AI 助手」这个 tab 名。
  - 「AI 服务」「遇到问题」「关于」三个内容区顶部没有与 tab 同名的页内标题（例如不出现两行「遇到问题」）。
  - 四个 tab 都能点开，设置弹窗不关闭。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：四个 tab 的截图、设置弹窗全图、构建版本。

### E8-02 节点切换只剩主界面底部

- **目的**：验证设置里不再有「用哪个节点」，主界面底部仍是唯一的切换入口，切换后状态同步。依据 IA §0.1 决议 1 / §2.2 / §3.2 C3。
- **前置条件**：至少一套配置有 2 个节点；应用未连接或已连接均可。
- **步骤（人做）**
  1. 打开设置 › 连接，找「用哪个节点」整行或类似入口，记录是否存在。
  2. 关闭设置，回到主界面，找到底部的当前节点卡。
  3. 用底部入口切换到另一个节点，记录切换前后的节点名。
  4. 再打开设置 › 连接，确认没有出现节点行。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, current_node_id from configs where is_active = 1;"
  ```
  在切换前后各执行一次；看什么：`current_node_id` 是否从旧节点变成新节点。
- **可观察预期**
  - 设置 › 连接里没有「用哪个节点」整行、按钮或 `›` 入口。
  - 主界面底部仍显示当前节点名，并且可以切换。
  - 切换后 `current_node_id` 变化，主界面节点名同步变化。
  - 设置里没有因为删除这一行留下空白、错位或孤立的「去哪切」说明。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：设置连接 tab 截图、主界面底部截图、切换前后的 SQL 输出。

### E8-03 添加节点：粘贴 ss:// 文本

- **目的**：验证「添加节点」能用粘贴的多行 `ss://` 链接导入，结果用中文说明。依据 IA §3.2 C12 / C13 / C14。
- **前置条件**：已有至少一套配置；准备两行可用的 `ss://` 链接。
- **步骤（人做）**
  1. 打开设置 › 连接，找到「添加节点」行，点「添加」。
  2. 记录弹层标题、文本框提示、初始按钮状态。
  3. 粘贴两行 `ss://`，点「添加」。
  4. 记录结果文案与节点列表变化。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select source, count(*) from nodes group by source;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, source, created_at from nodes order by created_at desc limit 5;"
  tail -n 60 "$APP_LOG" | grep -E '导入|节点|warn|error' | tail -10
  ```
  看什么：执行后 `nodes` 是否新增两条 `source='manual'`；没有新增 `configs`。
- **可观察预期**
  - 弹层标题是「添加节点」，不是「导入节点文件」。
  - 文本框提示包含「支持多行 `ss://` 链接或 https 订阅地址」。
  - 文本框为空时「添加」不可用；粘贴两行后可点。
  - 导入成功显示「已添加 2 个节点」；关闭设置后，在节点面板能看到这两条节点。
  - 跳过行用中文原因（已有同名节点 / 不是 ss:// 链接 / 加密方式不支持 / 内容不完整），不出现 `duplicate` / `malformed`。
  - 不因为添加节点而新建配置。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：弹层与结果截图、节点表 SQL、日志尾。

### E8-04 添加节点：https 订阅与 http 拒绝

- **目的**：验证 https 订阅走导入，http 订阅在本地被拒绝且不发请求。依据 IA §3.2 C13。
- **前置条件**：准备一个可用的 https 订阅地址和一个 http 地址；已有配置。
- **步骤（人做）**
  1. 打开「添加节点」弹层，粘贴 `http://example.com/sub`，点「添加」。
  2. 记录提示，确认没有出现「正在获取…」。
  3. 改成真实的 `https://` 订阅地址，点「添加」。
  4. 等结果，记录节点数。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select source, count(*) from nodes group by source;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
  ```
  在 http 与 https 两次操作后各执行一次；看什么：http 那次节点数不变；https 那次新增 `source='url'` 节点。
- **可观察预期**
  - http 地址直接提示「订阅地址要用 https」，不发请求、不新增节点。
  - https 地址点击后按钮变成「正在获取…」，完成后显示导入结果。
  - 订阅失败或订阅里没有节点时，不保存空配置，结果区给出中文原因。
  - 导入成功时节点来源为 `url`。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：两种地址的提示截图、节点/配置 SQL、订阅地址打码后的记录。

### E8-05 添加节点：从文件导入

- **目的**：验证文件通道的「选文件 → 确认 → 点导入」流程、1 MB 限制、空结果文案与文件名展示。依据 `node_import_file` 契约 §4.1.2 / IA §3.2 C13 / C15。
- **前置条件**：`node_import_file` 已实现（随本批次验证）；准备四个文件：
  - `nodes.txt`：两行 `ss://`。
  - `nodes.json`：内容同样是两行 `ss://`（命令按文本解析，**不按扩展名或 JSON 结构判断格式**）。
  - `big.txt`：超过 1 MB 的任意文本。
  - `clash.json`：一个真实的 Clash 配置 **JSON**（不是 YAML 块状写法，也没有 `ss://` 行），用来验证空结果；同一份配置改写成 YAML 时应能导入其中的 `ss` 节点（2.83.0 起）。
  - 可选：一个只含不支持加密方式的 `ss://` 文件，用来验证逐条跳过。

  可用的 `ss://` 样本（两行，直接复制）：

  ```
  ss://YWVzLTI1Ni1nY206cGFzc3dvcmQ@203.0.113.9:8388#测试节点一
  ss://YWVzLTI1Ni1nY206cGFzc3dvcmQ@203.0.113.10:8388#测试节点二
  ```

- **步骤（人做）**
  1. 打开设置 › 连接 ›「添加节点」弹层。底部同一排应有「从文件导入」「取消」「添加」。
  2. 点「从文件导入」，选择 `nodes.txt`。
  3. **先不要点导入**，记录弹层内容与按钮：应显示「将导入：nodes.txt」，文本框消失，出现「重新选择」「改用文本」「取消」「导入」。
  4. 点「导入」，等结果；记录按钮是否短暂变成「正在导入…」。
  5. 依次用 `nodes.json`、`big.txt`、`clash.json`、可选的不支持加密方式文件重复 2–4 步；每次记录结果**完整文本**与 `.settings-feedback--error` / `role="alert"`。
  6. 确认界面只显示文件名，不显示完整路径。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select source, count(*) from nodes group by source;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select config_id, count(*) from config_nodes group by config_id;"
  tail -n 100 "$APP_LOG" | grep -E '文件|导入|节点|warn|error' | tail -15
  grep -F "<本次选择的完整路径>" "$APP_LOG"
  ```
  看什么：合法文件导入后节点数增加；超限 / 空结果没有新增节点；完整路径不在日志里（最后一条应无输出）；日志没有 panic。
- **可观察预期**
  1. 入口按钮是「从文件导入」，与「取消」「添加」同一排；不是「选择文件」。
  2. 选完文件**不会立刻导入**：停在「将导入：<文件名>」，文本框隐藏，主按钮从「添加」变成「导入」；这时数据库节点数尚未变化。
  3. 点「导入」后才调用命令；导入中主按钮显示「正在导入…」。
  4. `nodes.txt` 与 `nodes.json`（内容为两行 `ss://`）都导入成功，显示「已添加 2 个节点」，节点数 +2。
  5. `big.txt` 提示 **「文件太大了，最大 1 MB。换一个小一点的文件。」**。
  6. `clash.json`（没有 `ss://` 行）提示 **「这个文件里没有可用的节点（支持多行 ss:// 链接）。换一个文件。」**；命令层的 message 是同一句去掉「换一个文件。」。
  7. 只有部分节点成功、其余被跳过时，才出现逐条中文原因；加密方式不支持的文案按 `IMPORT_SKIP_REASONS` 为 **「加密方式不支持」**。
  8. 界面显示文件名（`将导入：<文件名>`）是设计要求，用于确认；**完整路径不能显示，也不能写进日志**。
  9. `.json` 能导入的前提是文件里是逐行 `ss://`；拿真实的 Clash / 种子 JSON 会得到第 6 条的空结果，这是预期，不是失败。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：四个 / 五个文件的结果截图、节点与配置 SQL、日志尾、完整路径 grep 的结果；文件名可保留，路径打码。

### E8-06 端口的两种形态

- **目的**：验证 `TUN 模式`配置没有端口行，`Proxy 模式`配置有可复制的端口行。依据 IA §2.6 / §3.2 C4 / C5 / §6 验收 2–4。
- **前置条件**：三套配置：tun、system_proxy + 智能模式、system_proxy + 全局模式；至少代理配置已连接一次。
- **步骤（人做）**
  1. 切到 tun 配置，打开设置 › 连接，记录有没有「本地代理端口」行。
  2. 切到 system_proxy 配置，打开同一屏，记录端口行、地址与「复制」「编辑」。
  3. 点「复制」，粘贴到一个安全的地方，比较显示值与复制值。
  4. 切到没有配置的空态（或删除配置后）再看一次。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, connection_mode, routing_mode, is_active from configs;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select value from settings where key = 'proxy_port';"
  scutil --proxy
  ```
  看什么：tun 配置的 `connection_mode='tun'`；代理配置的 `connection_mode='system_proxy'`；`proxy_port` 是保存值；已连接时 `scutil --proxy` 指向实际端口。
- **可观察预期**
  - tun 配置：连接 tab 里**没有**「本地代理端口」整行。
  - system_proxy 配置：出现「本地代理端口」行，显示 `127.0.0.1:{端口}`，有「复制」和「编辑」。
  - 已连接时端口行显示本次实际端口；系统代理已设时另有一句「浏览器已经设好了；其它软件填这个地址。」；复制出来的内容与显示值完全一致。
  - 没有配置时：端口行不出现（与 E8-11 一起看）。
  - 界面不出现「监听」「proxy」等词。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：三种配置的连接 tab 截图、复制的文本、`scutil --proxy` 输出、SQL 输出。

### E8-07 端口顺延说明只出现一次

- **目的**：验证端口被占用时，顺延说明使用 `port_fallback`，且同一时刻只出现一句，不与「已保存，下次连接生效」叠成两句。依据 IA §3.2 C6 / C8 / §6 验收 5–6。
- **前置条件**：代理配置；保存端口为 7890；当前未连接；测试者先占住 7890（例如在另一个终端跑 `python3 -m http.server 7890`）。
- **步骤（人做）**
  1. 占住 7890，连接代理配置，记录端口行与它下面**所有**说明文字。
  2. 在已连接状态下，把保存端口改成 9000 并保存。
  3. 再记录端口行与说明文字，数一数一共几句。
  4. 断开，关掉临时服务。
- **AI 取证**
  ```bash
  lsof -nP -iTCP:7890 -sTCP:LISTEN
  lsof -nP -iTCP -sTCP:LISTEN | grep -E '789[0-9]|9000'
  scutil --proxy
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select value from settings where key = 'proxy_port';"
  grep -E '本地端口.*被占用|顺延' "$APP_LOG" | tail -4
  ```
  看什么：7890 被别的进程占用；应用改用了另一个端口；`proxy_port` 是保存值（9000）；日志有「本地端口 ... 被占用，顺延下一个候选」。
- **可观察预期**
  - 第一次连接：端口行显示**实际端口**，下面只有一条顺延说明，包含「被别的软件占用」和实际端口；**不出现**单独一句「已保存，下次连接生效」。
  - 已连接时保存 9000：只出现一条合成说明，例如「这次连接用的是 {实际端口}（7890 被占用）；保存的是 9000，下次连接生效。」；不再额外出现第二句保存提示。
  - 保存值仍然是 9000；地址显示仍是实际端口；复制出来的是实际端口。
  - 断开后重连，如果 7890 仍被占用，行为一致；如果释放了，使用保存值或候选链的第一个可用端口。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：两次端口行截图、`lsof` 输出、`scutil --proxy`、`proxy_port` SQL、日志。

### E8-08 重置网络的入口与确认

- **目的**：验证入口与最终按钮同词、危险区独立、取消为初始焦点、Esc 可退，且确认页不出现内部术语。依据 IA §3.3 P5 / P7 / P8 / §3.5 / §3.8。
- **前置条件**：设置已打开；本条**不执行**重置，只检查确认流程；连接状态不限。
- **步骤（人做）**
  1. 打开「遇到问题」tab，找到「重置网络」。
  2. 记录它是否在独立危险区、是否与其它按钮并排。
  3. 点入口，观察确认弹层：标题、正文、两个按钮、初始焦点。
  4. 按 Esc，确认弹层关闭且没有执行。
  5. 再打开一次，记录按钮文字。
- **AI 取证**
  ```bash
  date '+%F %T'
  scutil --proxy
  scutil --dns | sed -n '1,8p'
  ```
  在确认前后各执行一次；看什么：取消后系统代理与 DNS 没有变化（本条没有执行重置）。
- **可观察预期**
  - 入口叫「重置网络」，不是「强制重置网络」。
  - 入口在独立危险区，不与「清除残留代理」等按钮并排。
  - 确认标题「重置网络？」；正文包含「会立刻断开当前连接」和「不会删除配置和节点」。
  - 两个按钮是「取消」和「重置网络」，与入口同词。
  - 打开时焦点在「取消」；Esc 关闭且不执行。
  - 入口、确认页的首屏文字里不出现「接管」「系统代理」「系统路由」「DNS」（这些只允许出现在结果详情里）。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：危险区截图、确认弹层截图、Esc 前后系统状态输出。

### E8-09 重置成功的结果呈现

- **目的**：验证成功时只留一行结论，八步默认折叠，展开后能看到逐项结果。依据 IA §3.3 P9 / §6 验收 14。
- **前置条件**：网络当前正常；已记录 `configs` 行数与节点数；设置 › 遇到问题。
- **步骤（人做）**
  1. 点「重置网络」，在确认弹层点「重置网络」。
  2. 等执行结束，记录结果区第一行与是否有「查看详情」。
  3. 不展开详情，先截图；再展开，记录八步。
  4. 关闭设置，确认能重新连接、浏览器能上网。
- **AI 取证**
  ```bash
  grep -E '强制重置|重置' "$APP_LOG" | tail -12
  scutil --proxy
  scutil --dns | sed -n '1,10p'
  netstat -rn -f inet | grep '^default'
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from nodes;"
  ```
  看什么：日志有重置相关行；系统代理/DNS/路由恢复；`configs` 行数与节点数不变。
- **可观察预期**
  - 成功结果只显示一行「网络已恢复。可以重新连接了。」和「▸ 查看详情」。
  - 八步默认收起；展开后能看到每一步的结果。
  - 不出现红色失败样式，不出现「还有 N 项没完成」。
  - 配置与节点数量不变；关闭设置后能重新连接，浏览器能上网。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：结果区收起/展开截图、日志、系统状态、配置/节点计数。

### E8-10 重置失败的结果呈现

- **目的**：验证失败时八步默认展开，关键失败有原因与下一步。依据 IA §3.3 P10。
- **前置条件**：能安全构造一次重置失败（建议在可牺牲的测试机或测试账户上做）；**不要为了测试去破坏正在使用的网络**。如果无法安全构造，直接记「无法判定」。
- **步骤（人做）**
  1. 在测试环境制造一个重置步骤会失败的条件（由测试者判断并执行，本文不提供破坏性命令）。
  2. 执行「重置网络」，等结果。
  3. 记录是否默认展开八步、失败步骤的说明与下一步。
- **AI 取证**
  ```bash
  grep -E '强制重置|重置|失败' "$APP_LOG" | tail -15
  ```
  看什么：日志出现具体失败步骤；界面不应声称成功。
- **可观察预期**
  - 失败时八步**默认展开**，不需要用户再点。
  - 失败步骤写明原因与下一步；关键步骤失败时有「再试一次」。
  - 路由失败时保留手动清理的折叠说明。
  - 不把失败显示成「网络已恢复」。
  - 如果无法安全构造失败：本条记「无法判定（未构造）」，不作为失败。
- **判定**
  - [ ] 通过
  - [ ] 失败
  - [ ] 无法判定（未构造）
- **失败时收集**：结果区截图、日志失败行、构造条件说明。

### E8-11 无配置时的连接 tab 空态

- **目的**：验证没有配置时只给一个动作，不出现端口和节点来源。依据 IA §3.2 C16 / §3.9 / §6 验收 1。
- **前置条件**：本机没有任何配置（由测试者删除或使用干净账户）。
- **步骤（人做）**
  1. 打开设置 › 连接。
  2. 记录页面上的全部文字与按钮。
  3. 点「新建一套配置」或「先在左侧新建一套配置」，确认回到新建流程。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select value from settings where key = 'proxy_port';"
  ```
  看什么：`configs` 为 0 行；端口保存值即使存在，也不应该让界面显示端口行。
- **可观察预期**
  - 只有「还没有配置」和新建入口（「新建一套配置」或「先在左侧新建一套配置」）。
  - 没有「本地代理端口」行。
  - 没有「Veyl 免费节点」「添加节点」行。
  - 没有连接方式、节点来源或空白占位。
  - 点添加节点入口能回到添加节点流程，不跳到别处。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：连接 tab 空态截图、配置计数 SQL。

### E8-12 关于页：开源入口与数据去向

- **目的**：验证关于页有版本、开源入口（有 URL 才摆）和一句数据去向。依据 IA §3.4 U2 / U3 / U4。
- **前置条件**：设置 › 关于；先确认构建里是否配置了开源 URL（由产品/开发告知；没有就按「无 URL」分支测）。
- **步骤（人做）**
  1. 记录版本号、是否有「开源与反馈」行、底部那句话。
  2. 有 URL 时点「打开仓库」，确认打开的是真实仓库页面。
  3. 没有 URL 时确认没有空链接、没有点了没反应的按钮。
- **AI 取证**
  ```bash
  date '+%F %T'
  tail -n 30 "$APP_LOG"
  ```
  看什么：应用无错误。外部链接是否打开、页面内容是否真实，由人确认；AI 不从日志推断。
- **可观察预期**
  - 版本以 `v0.1.0` 这种格式显示，使用等宽字体。
  - 有 URL 时：「开源与反馈」+「打开仓库」，点击后打开真实仓库页面。
  - 无 URL 时：不摆空链接、不摆禁用按钮、不出现「待补充」。
  - 底部有一句「AI 对话会发给你选的服务；配置、节点和日志都留在本机。」
  - 页面顶部没有与 tab 同名的「关于」页内标题。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：关于页截图、点击后的浏览器截图（有 URL 时）。

### E8-13 tab 的键盘可操作性

- **目的**：验证分区导航具备 tab 语义，方向键、Home / End 可切换，焦点跟随，关闭后回到入口。依据 IA §3.10 / §6 验收 16。
- **前置条件**：设置已打开；建议同时开 VoiceOver 检查读屏语义。
- **步骤（人做）**
  1. 打开设置，确认焦点落在当前 tab。
  2. 按右方向键、左方向键，记录 tab 是否切换、焦点是否跟随。
  3. 按 Home / End，确认到第一个 / 最后一个 tab。
  4. 关闭设置，确认焦点回到打开它的按钮。
  5. 用 VoiceOver 听一遍四个 tab 的角色与选中状态。
- **AI 取证**
  ```bash
  date '+%F %T'
  tail -n 20 "$APP_LOG"
  ```
  看什么：应用无错误。键盘与读屏结论由人给出；AI 不根据日志推断焦点。
- **可观察预期**
  - 读屏把导航读成 tab 列表与 tab 面板，而不是一组普通按钮。
  - 左右方向键切换 tab，焦点跟随；Home / End 到首尾。
  - 当前 tab 有可见选中态（下划线或等效样式）。
  - 关闭设置后焦点回到打开它的按钮（左栏设置按钮 / 右栏设置入口 / 控制台诊断 / 空态新建入口）。
  - 切换 tab 不会关闭设置，也不会触发连接/断开。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：每个 tab 的截图、VoiceOver 朗读记录（文字）、关闭后的焦点截图。

### E8-14 问 AI 后回到原 tab

- **目的**：验证「问 AI」跳到右侧面板发问，重开设置回到刚才那个 tab。依据 IA §3.6 / §3.10 / §6 验收 15。
- **前置条件**：AI 可用；设置 › 连接，当前有代理配置（端口行可见）。
- **步骤（人做）**
  1. 在端口行旁点「问 AI」。
  2. 观察设置是否关闭、右栏是否打开、是否出现以「我在 Veyl 的高级设置里调整「本地代理端口」…」开头的消息。
  3. 不回答，直接重新打开设置，记录落在哪个 tab。
  4. 再从「AI 服务」tab 的问 AI 入口试一次，确认回来落在「AI 服务」。
- **AI 取证**
  ```bash
  sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,220), created_at from chat_messages order by created_at desc limit 4;"
  ```
  看什么：最近一条用户消息是否以「我在 Veyl 的高级设置里调整「本地代理端口」」开头；当前值是否与实际端口一致。
- **可观察预期**
  - 点「问 AI」后设置关闭，右栏打开，输入框获得焦点。
  - 发出的消息使用固定前缀，字段名是「本地代理端口」，当前值与界面显示一致；不出现「连接方式」「Veyl 免费节点」的问 AI 入口。
  - 重新打开设置时回到**刚才那个 tab**（连接 → 连接，AI 服务 → AI 服务），不跳回 AI 服务。
  - 如果从 AI 服务 tab 提问，回来仍在 AI 服务。
- **判定**
  - [ ] 通过
  - [ ] 失败
- **失败时收集**：问 AI 前后的截图、`chat_messages` SQL、重开设置落在哪个 tab 的截图。

### 8.2 P1 设置改动（AI 执行）

> 本节对应 P1 十一条里的设置项。E8-15…E8-20 优先用浏览器预览（M1）执行；涉及真实导入 / 真实端口的步骤用原生应用（M2）补证。

| P1 设置项 | 用例 |
|---|---|
| tab 名称「AI 服务」、删除「用哪个节点」 | E8-15 |
| 添加节点：文本 / https / http 拒绝 | E8-16 |
| 端口复制值 = 运行时实际端口 | E8-17 |
| 重置网络标题中性、成功只有一个标题、步骤折叠 | E8-18 |
| tab 键盘与 `role` / `aria-selected` | E8-19 |
| 问 AI 后回到原 tab | E8-20 |

### E8-15 tab 名称与「用哪个节点」已删除

**前置**：M1；1440×900；已有一套带 2 个节点的配置；设置已打开。

**步骤**：

1. 执行：

```js
(() => {
  const tabs = [...document.querySelectorAll('[role="tab"]')];
  const panel = document.querySelector("#settings-panel-network");
  return {
    tabCount: tabs.length,
    tabs: tabs.map((t) => ({
      text: t.textContent.trim(),
      selected: t.getAttribute("aria-selected"),
      controls: t.getAttribute("aria-controls"),
      tabIndex: t.tabIndex,
    })),
    nodeRow: panel ? /用哪个节点/.test(panel.textContent) : null,
    panelRole: panel?.getAttribute("role") ?? null,
    panelLabelledBy: panel?.getAttribute("aria-labelledby") ?? null,
  };
})()
```

2. 关闭设置，确认主界面底部仍有 `.node-card`：

```js
(() => ({
  nodeCard: Boolean(document.querySelector(".node-card")),
  nodeName: document.querySelector(".node-card__name")?.textContent.trim() ?? null,
  canPick: Boolean(document.querySelector(".node-card__select")),
}))()
```

**预期**：

1. `tabCount` 为 4；依次是「AI 服务」「连接」「遇到问题」「关于」。
2. 第一个 tab 的 `aria-selected` 为 `"true"`，其余为 `"false"`。
3. 每个 tab 的 `controls` 都指向存在的 `role="tabpanel"`，且该面板的 `aria-labelledby` 指回 tab。
4. `#settings-panel-network` 的文本里没有「用哪个节点」；`nodeRow` 为 `false`。
5. 主界面底部仍有 `.node-card`，显示当前节点名；多节点时 `.node-card__select` 存在且可点。
6. 设置里没有残留节点行的空白或孤立说明。

**不合格时记录什么**：

- 上述两个 JSON。
- 设置导航与连接 tab 截图、主界面底部截图。
- 实际 tab 文案 / `aria-selected` / `aria-controls` 与期望的差异。

### E8-16 添加节点的三条输入路径

**前置**：M1（路径与错误样式）+ M2（落库与可连接）；M1 已有一套配置；准备 `ss://a`、`ss://b`、`https://example.com/sub`、`http://example.com/sub`。

**步骤**：

1. M1：设置 › 连接 ›「添加节点」行点「添加」，粘贴两行 `ss://`，点「添加」，执行：

```js
(() => ({
  title: document.querySelector("#import-dialog-title")?.textContent.trim() ?? null,
  result: document.querySelector(".settings-import .settings-feedback")?.textContent.trim() ?? null,
  resultClass: document.querySelector(".settings-import .settings-feedback")?.className ?? null,
  error: document.querySelector(".settings-feedback--error")?.textContent.trim() ?? null,
  addDisabled: [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === "添加")?.disabled ?? null,
}))()
```

2. 输入 `http://example.com/sub`，点「添加」，记录错误文本与按钮是否短暂变成「正在获取…」。
3. 输入 `https://example.com/sub`，点「添加」，记录按钮文字变化与结果。
4. M2：用同样的 `ss://` 文本导入；执行：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select source, count(*) from nodes group by source;"
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select config_id, count(*) from config_nodes group by config_id;"
grep -E '连接完成|连接失败 卡在' "$APP_LOG" | tail -3
```

5. M2：打开节点面板选中新导入的节点，连接一次。

**预期**：

1. 弹窗标题「添加节点」；文本框提示包含「支持多行 ss:// 链接或 https 订阅地址」。
2. `ss://` 文本走导入文本：结果「已添加 2 个节点」，类名含 `settings-feedback--ok`。
3. `http://` 在本地被拒绝：出现 `settings-feedback--error`，文本包含「订阅地址要用 https」，没有出现「正在获取…」。
4. `https://` 走订阅地址：按钮先变成「正在获取…」，成功后结果「已添加 2 个节点」。
5. M2：`nodes` 表新增节点，`config_nodes` 有对应绑定；新节点可在节点面板选中，连接日志出现 `连接完成`。
6. 空文本时「添加」按钮 `disabled=true`。

**不合格时记录什么**：

- 三次输入的结果文本、类名、按钮状态。
- M2 的 SQL 输出与连接日志。
- 哪条路径走错（文本 / 订阅 / http）、是否出现英文错误。

### E8-17 端口复制值等于实际端口

**前置**：M1；设置 `localStorage` 的 `veyl.mock.proxyPort=7890`、`veyl.mock.portFallback=occupied`；刷新；选中代理配置并连接。

**步骤**：

1. 打开设置 › 连接，执行：

```js
(() => {
  const addr = document.querySelector(".settings-port-address");
  const row = addr?.closest(".settings-row");
  return {
    settingsAddress: addr?.textContent.trim() ?? null,
    consoleAddress: document.querySelector(".proxy__addr")?.textContent.trim() ?? null,
    portNote: row?.querySelector(".settings-note")?.textContent.trim() ?? null,
  };
})()
```

2. 点端口行的复制按钮，执行 `await navigator.clipboard.readText()`（需要浏览器授予剪贴板读权限）；若被拒绝，记录「剪贴板读取阻塞」。
3. M2 可选：原生应用连接后，测试者点一次复制，AI 执行 `pbpaste` 与 `scutil --proxy` 对比。

**预期**：

1. 设置端口文本是 `127.0.0.1:7891`（7890 被占用后顺延），与 `.proxy__addr` 完全一致。
2. 剪贴板内容与设置文本完全一致；不是保存值 7890。
3. 顺延说明只有一条，包含「被别的软件占用」；不再额外出现「已保存，下次连接生效」。
4. M2 下 `pbpaste` 的端口与 `scutil --proxy` 的 `HTTPPort` / `SOCKSPort` 一致。

**不合格时记录什么**：

- 上述 JSON、剪贴板文本（如有）。
- 设置行与代理卡截图。
- `scutil --proxy` 原文。
- 保存值、显示值、复制值三者对照。

### E8-18 重置网络的标题与成功结果

**前置**：成功分支用 M1（mock 返回成功）；失败分支用 M2 原生应用，按下面任一方法构造。构造不出时记「阻塞」并写明尝试过的方法。

**步骤**：

1. 点「重置网络」，读取确认弹层：

```js
(() => ({
  entryText: document.querySelector(".danger-zone__title")?.textContent.trim() ?? null,
  dialogTitle: document.querySelector("#reset-dialog-title")?.textContent.trim() ?? null,
  buttons: [...document.querySelectorAll(".reset-confirm button")].map((b) => b.textContent.trim()),
  body: document.querySelector(".reset-confirm")?.textContent.trim() ?? null,
}))()
```

2. 点确认里的「重置网络」，等结果出现，执行：

```js
(() => ({
  titles: [...document.querySelectorAll(".reset-result__title")].map((e) => e.textContent.trim()),
  sub: document.querySelector(".reset-result__sub")?.textContent.trim() ?? null,
  detailsOpen: document.querySelector(".reset-result details.reset-route-help")?.hasAttribute("open") ?? null,
  steps: document.querySelectorAll(".reset-result .reset-step").length,
  summary: document.querySelector(".reset-result details.reset-route-help summary")?.textContent.trim() ?? null,
}))()
```

3. 点「查看详情」，再执行一次，记录步骤是否展开到 8 条。
4. **失败分支构造（M2，由测试者执行）**，二选一：
   - **方法 A（复查失败）**：先断开 Wi-Fi，再执行「重置网络」。`verify` 的 DNS/HTTPS 探测会失败，结果应为 `unverified`，标题「网络已重置，但复查没有通过」。
   - **方法 B（关键步骤失败）**：先连接 TUN，再到「系统设置 › 登录项与扩展」停用/移除 Veyl 的后台助手，然后执行「重置网络」。`stop_tun` 会失败，结果应为 `failed`，标题「重置没有完成」。
   - 如果两种方法都没有产生非成功结果，记「阻塞（未构造）」并写明尝试过的方法，不要静默跳过。

**预期**：

1. 入口是「重置网络」，不是「强制重置网络」。
2. 确认标题「重置网络？」；按钮「取消」「重置网络」；正文包含「会立刻断开当前连接」「不会删除配置和节点」。
3. 成功结果只有 **一个** `.reset-result__title`，文本「网络已恢复。可以重新连接了。」。
4. `sub` 为空或不存在，不重复第二句结论。
5. 步骤默认折叠：`detailsOpen=false`；点「查看详情」后 `steps=8`。
6. 入口、确认页不出现「强制重置」；结果详情里允许出现「关闭接管 / 系统代理 / 系统路由 / DNS」。
7. **失败分支**：八步默认展开（不再需要点「查看详情」）；标题是「网络已重置，但复查没有通过」或「重置没有完成」，不能是「网络已恢复」；失败步骤有原因与下一步；有「再试一次」。
8. 失败分支构造不出来时记「阻塞（未构造）」，不判通过。

**不合格时记录什么**：

- 两个 JSON、确认弹层与结果截图。
- 标题数量、`detailsOpen`、步骤数。
- 出现「强制重置」或重复标题的位置。

### E8-19 tab 的键盘与 ARIA

**前置**：M1；设置已打开；焦点在第一个 tab。

**步骤**：

1. 优先用浏览器自动化的真实按键：按 `ArrowRight`、`ArrowLeft`、`Home`、`End`。
2. 如果只能执行 JS，用下面的合成事件，并在备注里注明「合成事件」：

```js
(() => {
  const tabs = [...document.querySelectorAll('[role="tab"]')];
  const state = () => tabs.map((t) => ({
    text: t.textContent.trim(),
    selected: t.getAttribute("aria-selected"),
    tabIndex: t.tabIndex,
    focused: document.activeElement === t,
  }));
  tabs[0].focus();
  tabs[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
  const afterRight = state();
  tabs[1].dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true }));
  const afterHome = state();
  tabs[0].dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }));
  const afterEnd = state();
  return {
    roles: tabs.map((t) => t.getAttribute("role")),
    tablist: document.querySelector(".settings-nav")?.getAttribute("role") ?? null,
    panels: [...document.querySelectorAll('[role="tabpanel"]')].map((p) => ({
      id: p.id,
      labelledBy: p.getAttribute("aria-labelledby"),
    })),
    afterRight,
    afterHome,
    afterEnd,
  };
})()
```

**预期**：

1. `.settings-nav` 的 `role` 为 `tablist`；四个子项 `role` 都是 `tab`。
2. 四个 `tabpanel` 存在，id 与对应 tab 的 `aria-controls` 一致，`aria-labelledby` 指回 tab。
3. `ArrowRight` 后第二个 tab `selected=true`、`tabIndex=0`、`focused=true`，其余 `selected=false`、`tabIndex=-1`。
4. `Home` 回到第一个；`End` 到最后一个；焦点跟随选中项。
5. 任一时刻只有一个 `aria-selected="true"`。
6. 切换 tab 不关闭设置，不触发连接/断开。

**不合格时记录什么**：

- 上述 JSON。
- 每次按键后的截图（可选）。
- 哪个 tab 的 `aria-selected` / `tabIndex` / 焦点不对。

### E8-20 「问 AI」后回到原 tab

**前置**：M1；AI 可用；设置 › 连接，当前有代理配置（端口行可见）；右栏收起或展开均可。

**步骤**：

1. 在「本地代理端口」行旁点 `.ask-ai`「问 AI」，执行：

```js
(() => ({
  settingsOpen: Boolean(document.querySelector(".modal--settings")),
  panel: Boolean(document.querySelector("#ai-panel")),
  lastUser: [...document.querySelectorAll(".msg--user .msg__text")].at(-1)?.textContent.trim().slice(0, 180) ?? null,
  askAiLabels: [...document.querySelectorAll(".ask-ai")].map((b) => b.textContent.trim()),
}))()
```

2. 重新打开设置，读取选中 tab：

```js
(() => ({
  selected: document.querySelector('[role="tab"][aria-selected="true"]')?.textContent.trim() ?? null,
}))()
```

3. 切到「AI 服务」tab，在「API 类型」或「模型」旁点一次「问 AI」，重开设置，再读选中 tab。

**预期**：

1. 点「问 AI」后设置关闭，右栏出现（或保持展开），输入框获得焦点。
2. 最近一条用户消息以「我在 Veyl 的高级设置里调整「本地代理端口」。当前值是 127.0.0.1:{端口}」开头；当前值与界面显示一致。
3. 重开设置后 `selected` 为「连接」，不跳回「AI 服务」。
4. 从「AI 服务」tab 提问，重开后 `selected` 为「AI 服务」。
5. 不出现「连接方式」「Veyl 免费节点」的「问 AI」入口；在 AI 服务 tab 打开添加/编辑表单时，`.ask-ai` 只出现在 API 类型与模型两处，连接 tab 只出现在本地代理端口一处。

**不合格时记录什么**：

- 两次 JSON、问 AI 前后的截图。
- 最近用户消息原文（截前 180 字）。
- 重开设置落点与期望 tab 的差异。

### E8-21 带选项的提问卡片有「解释这个设置的含义」这一行

**前置**：M2（原生应用，走真实 AI）；已有节点池（单配置或 0 行配置均可）；若是干净环境，先按首启添加节点再进入本用例。点「添加节点」（AI 就绪，应直接进对话），停在第一问卡片（2 个选项：TUN 模式 / Proxy 模式）。

**步骤**：

1. 第一问卡片出现后执行：

```js
(() => {
  const card = document.querySelector(".ask-card");
  const options = [...document.querySelectorAll(".ask-card__option")];
  const explains = document.querySelectorAll(".ask-card__explain");
  const explain = explains[0] ?? null;
  return {
    optionTexts: options.map((b) => b.textContent.trim()),
    explainCount: explains.length,
    inOptions: explain ? Boolean(explain.closest(".ask-card__options")) : null,
    explainText: explain?.textContent.trim() ?? null,
    skipText: document.querySelector(".ask-card__skip")?.textContent.trim() ?? null,
  };
})()
```

2. 点「TUN 模式」，等「节点从哪来」卡片（2 个选项：Veyl 免费节点（仅供试用） / 其它节点）出现，在同一张卡上再执行上面那段 JS，记录 `optionTexts.length` 与 `explainCount`。
3. 点「其它节点」，确认 AI 先说明「供应商广场」本版只能预览、还不能选，再问分享链接 / 订阅地址 / 逐项填服务器信息。

**预期**：

1. 每张卡片前都有一段概念说明（第一问前是 `TUN 模式：…` / `Proxy 模式：…`，第二问前是 `节点就是…` / `Veyl 免费节点：…` / `其它节点：…`），说明文字不在卡片选项里。
2. 三处 `explainText` 都逐字为 `解释这个设置的含义`；`explainCount` 都是 `1`（每张卡只有一行解释入口）。
3. `inOptions` 为 `false`（不在选项容器里，不参与选中态）。
4. 第一问与节点来源 `optionTexts.length` 都是 2，选项逐字是 `TUN 模式` / `Proxy 模式` 与 `Veyl 免费节点（仅供试用）` / `其它节点`；解释行没有把选项挤掉或换行。
5. 解释行与「跳过」是两行独立按钮，且都不是主按钮（无实心填充）。

**不合格时记录什么**：两次 JSON；两张卡片截图；解释行与选项的相对位置；若 mock 与真实流程选项数不一致，记录 mock 版本（`src/agent/mockAgent.ts`）。

### E8-22 点「解释这个设置的含义」→ 三句解释 → 原问题原选项重问

**前置**：M2（原生应用，走真实 AI）；已有节点池（单配置或 0 行配置均可）；若是干净环境，先按首启添加节点再进入本用例。点「添加节点」（AI 就绪，应直接进对话），停在第一问卡片（2 个选项）。

**步骤**：

1. 点 `.ask-card__explain`。
2. 等 AI 回复，记录最近几条消息与新的卡片：

```js
(() => {
  const tail = [...document.querySelectorAll(".msg")].slice(-6).map((m) => ({
    action: m.classList.contains("msg--action") ? m.textContent.trim() : null,
    role: m.classList.contains("msg--user") ? "user" : m.classList.contains("msg--assistant") ? "ai" : m.classList.contains("msg--system") ? "system" : null,
    text: [...m.querySelectorAll(".msg__text")].map((n) => n.textContent.trim()).filter(Boolean).join("\n"),
  }));
  const card = document.querySelector(".ask-card");
  return {
    tail,
    newQuestion: card?.querySelector(".ask-card__question")?.textContent.trim() ?? null,
    newOptions: [...document.querySelectorAll(".ask-card__option")].map((b) => b.textContent.trim()),
  };
})()
```

3. 用数据库确认没有新增节点、也没有多出配置行：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs; select role, substr(content,1,60) from chat_messages order by created_at desc limit 4;"
```

**预期**：

1. 最近一条**动作记录**是 `已请求解释`（`.msg--action`），它不渲染成用户气泡——`tail` 里这一条 `role` 为 `null`，没有「你」的气泡。
2. 该动作记录之后紧跟一条 AI 消息，其 `text`（该条消息内全部 `.msg__text` 拼接）非空，且不是选择结果；最多三句、不超过 4 行，覆盖「每个选项会发生什么 / 怎么选 / 选错怎么改」。
3. 解释后出现**同一张问题卡片**：`newQuestion` 与刚才逐字相同，`newOptions` 与刚才逐字相同、顺序不变。
4. 没有合并到下一问，也没有替用户选中任何选项（没有卡片处于选中态）。
5. `configs` 数量与点击前相同；`chat_messages` 里这条内容仍是逐字的 `解释这个设置的含义`（渲染成动作行，不改原文）。

**不合格时记录什么**：`tail`、新旧问题与选项、`configs` 行数前后、AI 回复全文。

### E8-23 解释不算作答：不推进、不添加节点

**前置**：M2（原生应用，走真实 AI）；已有节点池（单配置或 0 行配置均可）；若是干净环境，先按首启添加节点再进入本用例。点「添加节点」（AI 就绪，应直接进对话），停在第一问卡片（2 个选项）；记录点击前的 `configs` 行数与当前问题。

**步骤**：

1. 连续点两次「解释这个设置的含义」（第二次在新卡片上）。
2. 观察有没有出现确认语、第二问或「正在添加」。
3. 再查 `configs` 行数与最近消息。

**预期**：

1. 两次都只得到解释 + 同一问题重问；不出现确认复述、不出现第二问、不出现「正在添加 / 已添加」。
2. 没有调用 `ConfigCreate`（`configs` 数量不变）；没有 `seed_source_not_confirmed` 之类的错误浮出到界面。
3. 解释不写进聊天历史之外的任何地方：刷新窗口后，问题仍可正常回答（同一 `questionId` 只回传过一次，没有第二次作答）。

**不合格时记录什么**：两次卡片文本、`configs` 行数、`chat_messages` 最近 6 条、是否出现确认语。

### E8-24 节点来源这一问点解释后，再选 Veyl 免费节点仍能添加

**前置**：M2（原生应用，走真实后端）；已有节点池（单配置或 0 行配置均可）；若是干净环境，先按首启添加节点再进入本用例。点「添加节点」（AI 就绪，应直接进对话），答完第一问，停在「节点从哪来」卡片（2 个选项）。

**步骤**：

1. 在节点来源卡片点「解释这个设置的含义」。
2. 等解释与原问题重问。
3. 点 `Veyl 免费节点（仅供试用）` 选项（逐字）。
4. 按 AI 的确认复述回答「添加」。
5. 查节点池与工具结果：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs; select count(*) from nodes; select role, substr(content,1,160) from chat_messages order by created_at desc limit 6;"
```

**预期**：

1. 解释本身没有授予节点同意；点选项后才继续。
2. 添加成功：免费节点进入节点池；`configs` 最多 1 行（首次添加才从 0 变 1）；没有出现 `seed_source_not_confirmed` / `source_required`。❗待实现：已有配置时再次添加不新建第二套。
3. 节点卡显示这 2 个免费节点，与节点池一致。
4. 解释那一步既没有被当成同意，也没有把同意吞掉——用户点了选项就能添加。

**不合格时记录什么**：`chat_messages` 最近 6 条、`configs` 与 `nodes` 行数、添加结果与错误码（如有）、每一步的卡片截图。

### E8-25 确认卡上没有「解释这个设置的含义」

**前置**：M2（原生应用，走真实 AI）；已有节点池（单配置或 0 行配置均可）；点「添加节点」（AI 就绪，应直接进对话），答完两问，停在确认卡（`添加` / `取消`；❗待实现：单配置落地前确认卡可能仍写 `创建`；判定词表以 `docs/design/tool-display.md` §3.5 为准）。

**步骤**：

1. 在确认卡上执行：

```js
(() => {
  const card = document.querySelector(".ask-card");
  return {
    question: card?.querySelector(".ask-card__question")?.textContent.trim() ?? null,
    options: [...document.querySelectorAll(".ask-card__option")].map((b) => b.textContent.trim()),
    explainCount: document.querySelectorAll(".ask-card__explain").length,
    bodyHasExplain: document.body.innerText.includes("解释这个设置的含义"),
  };
})()
```

2. 尝试用 Tab 遍历卡片内可聚焦元素，确认没有解释入口。

**预期**：

1. `options` 恰好是 `["添加","取消"]`（❗待实现：落地前可能仍是 `["创建","取消"]`）；`explainCount` 为 `0`，`bodyHasExplain` 为 `false`。
2. 卡片内可聚焦元素只有两个选项与「跳过」，没有解释按钮、也没有同名文字按钮。
3. 两张设置卡上仍各有一行解释（E8-21 已验），确认卡不继承。

**不合格时记录什么**：上述 JSON、卡片截图、可聚焦元素列表。

### E8-26 确认卡上手打「解释这个设置的含义」：只回一句、重问确认、不添加节点

**前置**：M2（原生应用，走真实后端）；已有节点池（单配置或 0 行配置均可）；停在确认卡（`添加` / `取消`；❗待实现：落地前可能仍显示 `创建`）；记录当前 `configs` 行数。

**步骤**：

1. 在输入框发送逐字 `解释这个设置的含义`（不是点按钮）。
2. 等 AI 回复，记录最近消息与卡片：

```js
(() => {
  const tail = [...document.querySelectorAll(".msg")].slice(-4).map((m) => ({
    action: m.classList.contains("msg--action") ? m.textContent.trim() : null,
    role: m.classList.contains("msg--user") ? "user" : m.classList.contains("msg--assistant") ? "ai" : null,
    text: [...m.querySelectorAll(".msg__text")].map((n) => n.textContent.trim()).filter(Boolean).join("\n"),
  }));
  const card = document.querySelector(".ask-card");
  return {
    tail,
    question: card?.querySelector(".ask-card__question")?.textContent.trim() ?? null,
    options: [...document.querySelectorAll(".ask-card__option")].map((b) => b.textContent.trim()),
    createdWord: document.body.innerText.includes("已创建") || document.body.innerText.includes("已添加"),
  };
})()
```

3. 查 `configs` 行数与最近消息：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs; select role, substr(content,1,160) from chat_messages order by created_at desc limit 6;"
```

**预期**：

1. 手打这串字同样渲染成动作行 `已请求解释`（不是用户气泡）；AI **只回一句**说清「添加会发生什么、取消会怎样」，不套三句模板、不展开选项。
2. 随后重问**同一个确认问题**，`options` 仍是 `["添加","取消"]`（❗待实现：落地前可能仍是 `["创建","取消"]`）；没有推进到执行，也没有替用户选。
3. `configs` 数量不变；`createdWord` 为 `false`，界面没有「已创建 / 已添加」。
4. 若模型违规调用 `ConfigCreate`：工具返回 `PRECONDITION_FAILED / explanation_pending`，界面仍无「已创建」，AI 按契约把确认问题重问；不得重试或换参数绕过。

**不合格时记录什么**：`tail`、确认卡前后对比、`configs` 行数、`chat_messages` 最近 6 条、工具错误（如有）。

### E8-27 AI 就绪时点「添加节点」直接进对话

**前置**：M2（原生应用，走真实 AI）；AI 已配置且可用；已有节点池（单配置或 0 行配置均可）；主界面有「添加节点」入口（空态或「我的服务器」）。

**步骤**：

1. 点「添加节点」。
2. 等界面稳定后执行：

```js
(() => {
  const msgs = [...document.querySelectorAll(".msg__text")].map((n) => n.textContent.trim());
  return {
    modal: Boolean(document.querySelector(".modal")),
    panel: Boolean(document.querySelector("#ai-panel")),
    composerFocused: document.activeElement?.closest(".ai-panel, #ai-panel, .composer") !== null,
    userMessages: [...document.querySelectorAll(".msg--user .msg__text")].map((n) => n.textContent.trim()).slice(-2),
    hasAskCard: Boolean(document.querySelector(".ask-card")),
    allTexts: msgs.slice(-3),
  };
})()
```

3. 查会话记录：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,80) from chat_messages order by created_at desc limit 4;"
```

**预期**：

1. `modal` 为 `false`：没有添加节点弹窗。
2. `panel` 为 `true`，右栏打开；`userMessages` 最后一条是添加节点的开场消息（当前实现逐字为 `帮我新建一套配置。`；❗待实现：单配置落地后应改为添加节点口径），且它是**用户可见**消息（不是 hidden）。
3. 紧接着出现第一问卡片（`hasAskCard` 为 `true`），选项逐字是 `TUN 模式` / `Proxy 模式`，卡片前有一段把两者讲清楚的概念说明。
4. `chat_messages` 里能查到这条用户消息；没有「AI 协助 / 我自己配置」两张卡。

**不合格时记录什么**：上述 JSON、`chat_messages` 最近 4 条、点击前后的截图。

### E8-28 无 AI 时点「添加节点」走两问表单兜底

**前置**：M2（原生应用）；干净安装、未配置 AI；首启页选「我懂网络，不用 AI」跳过引导，回到主界面（还没有节点，空态有「添加节点」）。

**步骤**：

1. 点「添加节点」。
2. 读弹窗与页面状态：

```js
(() => {
  const modal = document.querySelector(".modal");
  const texts = [...document.querySelectorAll(".msg__text")].map((n) => n.textContent.trim());
  return {
    modal: Boolean(modal),
    modalText: modal?.textContent.slice(0, 120) ?? null,
    newUserMessage: texts.includes("帮我新建一套配置。"),
    askCard: Boolean(document.querySelector(".ask-card")),
  };
})()
```

3. 按默认值走完两问 → 审视页，点主按钮，等连接结束。
4. 查节点池与连接：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs; select count(*) from nodes;"
```

**预期**：

1. `modal` 为 `true`，弹窗里是两问（怎么接管 / 节点从哪来）；`newUserMessage` 为 `false`，`askCard` 为 `false`——表单不进对话、不产生会话消息。
2. 审视页只读，主按钮是 `添加并连接`（未连接；❗待实现：落地前可能仍为 `创建并连接`）。
3. 添加成功并自动连接；`configs` 最多 1 行（首次添加才从 0 变 1）；节点卡出现新节点，按添加流程处理当前节点。

**不合格时记录什么**：上述 JSON、弹窗与审视页截图、`configs` 与 `nodes` 行数、连接结果。

### E8-29 AI 开场失败时自动落到手动表单

**前置**：M2（原生应用）；AI 已配置过、但 Key 可改；已有节点池；未连接。

**步骤**：

1. 设置 → AI 服务，把 API Key 改成一个明显错误的值并保存（允许保存后 `verified = false`）。
2. 回主界面点「添加节点」。
3. 等几秒，读页面状态：

```js
(() => {
  const modal = document.querySelector(".modal");
  return {
    modal: Boolean(modal),
    modalText: modal?.textContent.slice(0, 160) ?? null,
    hintVisible: document.body.innerText.includes("AI 没接上，先用表单建一套"),
    askError: [...document.querySelectorAll(".msg__text, .notice, .error")]
      .map((n) => n.textContent.trim())
      .filter((t) => /失败|没接上|错误/.test(t)).slice(-2),
  };
})()
```

4. 在自动打开的表单里按默认值走完两问 → 审视页，点主按钮添加。
5. 查节点池：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs; select count(*) from nodes;"
```

**预期**：

1. 会话里能看到开场失败的提示（`askError` 非空），不是无声无息。
2. `modal` 为 `true`，且页面出现 `AI 没接上，先用表单建一套`。
3. 表单两问可正常选择，审视页与主按钮正常；添加成功，节点进入节点池、`configs` 最多 1 行。
4. 断网时同样落到表单（可选复验）：表单能出现；若免费节点池为空，允许添加不出节点，但必须停在表单内给出失败原因，不回到空会话。

**不合格时记录什么**：上述 JSON、会话错误提示、弹窗截图、`configs` 与 `nodes` 行数。

### E8-30 中间区来源卡保持表单（唯一例外）

**前置**：M2（原生应用）；AI 已配置且可用；中间区出现「用 Veyl 免费节点」来源卡（如零配置引导后 AI 已生成面板、还没有节点）。

**步骤**：

1. 点中间区来源卡上的「用 Veyl 免费节点」。
2. 读页面状态：

```js
(() => ({
  modal: Boolean(document.querySelector(".modal")),
  modalText: document.querySelector(".modal")?.textContent.slice(0, 120) ?? null,
  lastUser: [...document.querySelectorAll(".msg--user .msg__text")].map((n) => n.textContent.trim()).slice(-1)[0] ?? null,
  askCard: Boolean(document.querySelector(".ask-card")),
}))()
```

**预期**：

1. `modal` 为 `true`，直接出现两问表单；`askCard` 为 `false`，没有走 AI 提问。
2. 最新用户消息不是 `帮我新建一套配置。`——用户已明确选了来源，不再让 AI 重问一遍。
3. 表单里不会预先改动用户已选的来源；走完能正常添加。

**不合格时记录什么**：上述 JSON、来源卡与表单截图、添加结果。

### E8-31 AI 路径：免费节点取不到时不添加节点、只重试一次

**前置**：M2（原生应用）；AI 已配置且可用；已有节点池；先清空免费节点缓存并断网，使 `ConfigCreate(source: "seed")` 回 `PRECONDITION_FAILED / seed_unavailable`：

```bash
sqlite3 "$HOME/.veyl/veyl.db" "delete from seed_cache;"
```

（缓存有内容时断网不会失败，`ConfigCreate` 只用本地缓存；也可用从未拉过免费节点的干净环境代替。）

**步骤**：

1. 点「添加节点」，答「TUN 模式」→「Veyl 免费节点（仅供试用）」→ 在确认卡上点「添加」（❗待实现：落地前可能仍显示「创建」）。
2. 观察 AI 消息与是否重试；查工具调用与配置：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select tool_name, is_error, substr(result_json,1,80) from tool_calls order by created_at desc limit 8; select count(*) from configs;"
```

3. 恢复网络，重复第 1 步。

**预期**：

1. AI 如实说「现在取不到 Veyl 免费节点」，并给出两个出口（改用「其它节点」（贴链接 / 订阅地址 / 自己填） / 稍后再试）；不编造节点、不建空配置。
2. 本请求内 `CatalogRefresh` **最多 1 次**；仍失败后不再自动重试。
3. 消息里**不出现**错误码（`seed_unavailable`）、种子地址或节点密码；`configs` 数量不变。
4. 没有偷偷换来源：用户选的是免费节点时，本请求的 `tool_calls` 里不应出现 `NodeImport`；若出现，它的 `source` 必须与用户当时给的来源一致（分享链接 → `text`，订阅地址 → `url`，逐项填写 → `manual`）。
5. 恢复网络后再走一遍，能正常添加节点。

**不合格时记录什么**：AI 回复全文、`tool_calls` 最近 8 条、`configs` 行数前后、重试次数；若池空是人为清空，记录清空方式。

### E8-32 连续两次点解释：每次都必须先有解释文字，再出卡片

**前置**：M2（原生应用，走真实 AI）；已有节点池（单配置或 0 行配置均可）；点「添加节点」进对话，停在第一问卡片（`TUN 模式` / `Proxy 模式`）。

**步骤**：

1. 点一次「解释这个设置的含义」，等稳定后执行：

```js
(() => {
  const tail = [...document.querySelectorAll(".msg")].slice(-4).map((m) => ({
    action: m.classList.contains("msg--action") ? m.textContent.trim() : null,
    role: m.classList.contains("msg--user") ? "user" : m.classList.contains("msg--assistant") ? "ai" : null,
    text: [...m.querySelectorAll(".msg__text")].map((n) => n.textContent.trim()).filter(Boolean).join("\n"),
  }));
  return {
    tail,
    card: document.querySelector(".ask-card__question")?.textContent.trim() ?? null,
    options: [...document.querySelectorAll(".ask-card__option")].map((b) => b.textContent.trim()),
  };
})()
```

2. 在新出现的同一张卡片上**再点一次**「解释这个设置的含义」，等稳定后再执行上面同一段 JS。
3. 对比两次的 `tail`，并查 `configs` 行数：

```bash
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select count(*) from configs;"
```

**预期**：

1. 每一次都先出现 `{action: 已请求解释}` 的**动作行**（不是用户气泡，`role` 为 `null`），紧接着出现 AI 的解释正文，然后才是同一张卡片；两次之间不能只有动作行和卡片。
2. AI 消息的 `text`（该条消息内全部 `.msg__text` 拼接）非空，且不等于问题原文；两次都有（第二次可以是不同措辞，但不能为空、不能只发卡片）。
3. 每次重问的 `card` 与 `options` 和点击前逐字相同、顺序不变。
4. 全程不出现确认复述、不出现第二问；`configs` 数量与点击前相同。

**不合格时记录什么**：两次 `tail` 全文、两次卡片与选项、`configs` 行数；若第二次只有卡片没有文字，附截图与请求时间线。

---

## 9. 协作协议

> 第 6 章与 §8.2 按开头「如何用 AI 执行本手册」执行：AI 可以操作浏览器预览、读 DOM、执行 JS；第 1–5 章、第 7 章和 §8.1 的系统/基线用例仍按本节的人机分工（系统动作由人做，AI 读日志 / DB / 截图）。

### 9.1 一条用例怎么交给 AI

测试者把用例编号和当前进度说清楚，例如：

> 执行 E4-03。E4-02 已通过，当前 TUN 已连接，网络服务是 Wi-Fi。请按用例里的「AI 取证」取证，并按「可观察预期」逐条判定。

更短的版本：

> E4-03，已连接，Wi-Fi。取证并判定。

AI 收到后只做三件事：

1. 执行该用例里写出的「AI 取证」命令或步骤中的 JS，原样保存返回值。
2. 对照「预期 / 可观察预期」逐条写「满足 / 不满足 / 无法判定」，并引用输出来源。
3. 给结论：通过 / 不通过 / 阻塞。失败时按 §0.5 生成 `evidence.txt` 和一行摘要。

### 9.2 AI 可以执行什么

- **M1 浏览器预览**：可以点击、输入、执行用例里的 JS，读取 DOM / `getComputedStyle` / 截图；可以清空 `veyl.*` localStorage 做清场。
- **M2 原生应用**：只读日志、SQLite、系统状态和截图；系统弹窗、断网、强杀、授权由测试者操作。
- 只执行本文写出的命令；不自己发明删除、改权限、改网络的命令。
- 需要读数据库时，只用 `sqlite3 -readonly`，且只跑 `SELECT`。
- 需要读日志时，用 `tail` / `grep`，不要 `cat` 整个大文件。

### 9.3 什么情况必须停下来问人

出现任意一条，AI 停止并把原始输出交给测试者：

1. 命令需要 `sudo`、管理员密码或系统授权。
2. 命令会修改网络、代理、DNS、路由、防火墙或系统设置。
3. 需要启动/停止应用、编译、安装、删除文件、杀进程。
4. 需要修改 `src/` 或 `src-tauri/` 代码。
5. 命令输出为空，或与用例写的字段完全对不上（例如日志里没有当天的文件）。
6. 前置条件不满足（例如要求 TUN 已连接，但当前是代理模式）。
7. 同一条用例出现两个以上异常，或异常影响继续测试。
8. 日志里出现密码、订阅链接、私钥等敏感内容——停止转发，先让测试者脱敏。

### 9.4 失败怎么归档

1. 测试者建目录：`~/Desktop/veyl-e2e/<日期>/<用例编号>/`。
2. AI 写 `evidence.txt`：每条命令 + 原始输出 + 执行时间。
3. 测试者补界面截图。
4. 写 `notes.md`：一行现象、应用版本、macOS 版本、发生时间。
5. 汇总到当天的 `summary.md`，每条一行：

```
E4-03 | 2026-11-11 15:20 | v0.1.0 | scutil 里没有 223.5.5.5，仍是 192.168.1.1 | ./E4-03/
```

**不要提交到仓库，不要把证据贴到公开渠道。**

---

## 10. 仍需人判断的部分

第 6 章与 §8.2 已经把可量化的视觉项改成 DOM 断言：字号、颜色 token、宽度、DOM 层级、`aria-*`、文案是否存在，都能二值判定。下面这些仍然只能由人判断：

| 类别 | 具体项 | 为什么 AI 不能判 |
|---|---|---|
| 审美 | 是否「舒服」「协调」「好看」 | 主观，无法二值判定；本手册不写这类验收项 |
| 体感速度 | 连接快慢、页面加载快慢、动画是否卡顿 | 依赖机器、网络和人的感受 |
| 文案语气 | 措辞是否自然、是否让人误解 | 需要产品/语言判断 |
| 授权弹窗 | 用户是否理解为什么要授权 | 需要真实用户视角 |
| 真实网络 | 浏览器是否真的能打开网站、视频是否流畅 | AI 只能看日志、退出 IP 和截图 |
| 托盘图标 | 形状是否容易辨认 | 需要看菜单栏 |
| 读屏体验 | VoiceOver 朗读是否顺畅 | 需要人听 |

AI 可以把这些整理成观察记录（截图、录屏、日志），但**结论由人签字**；本手册的其他条目都应能从 DOM / 截图 / 日志 / 系统输出中二值判定。

---

## 11. 附：快速命令库

以下命令全部只读，可单独复制。

```bash
# 今天应用日志（开发构建在仓库根；发布构建换 LOG_DIR）
tail -n 200 "$LOG_DIR/app-$(date +%F).log"
```

```bash
# 后台组件日志
tail -n 200 "$HOME/.veyl/helper-logs/helper.log"
```

```bash
# TUN 的 sing-box 日志（开发构建）
tail -n 4000 "$HOME/.veyl/helper-logs/sing-box.log" | grep -E 'hijack-dns|inbound|outbound|router: match' | tail -30
```

```bash
# 代理模式的运行时日志
tail -n 200 "$(ls -t "$HOME"/.veyl/logs/runtime-*.log 2>/dev/null | head -1)"
```

```bash
# 系统 DNS / 代理 / 路由
scutil --dns | sed -n '1,20p'; echo ---; scutil --proxy; echo ---; netstat -rn -f inet | grep '^default'
```

```bash
# 进程与监听端口
ps -Ao pid,comm,args | grep -E 'Veyl|veyl|sing-box' | grep -v grep; echo ---; lsof -nP -iTCP -sTCP:LISTEN | grep -E '127\.0\.0\.1|789[0-9]'
```

```bash
# 本地数据库（只读）
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select name, connection_mode, routing_mode, is_active from configs;"
```

```bash
# 最近对话与工具调用
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select role, substr(content,1,160), created_at from chat_messages order by created_at desc limit 10;"
sqlite3 -readonly "$HOME/.veyl/veyl.db" "select tool_name, is_error, created_at from tool_calls order by created_at desc limit 10;"
```
