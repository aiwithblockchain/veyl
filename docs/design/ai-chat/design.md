# 对话与 AI · 设计

> 依据：`src/agent/{bridge,protocol}.ts`、`src/state/chatStore.ts`、`src/components/{AiPanel,Composer,ToolCallCard,toolDisplay,AskQuestionCard,AssistantTab}.tsx`、
> `src/App.tsx`、`src/components/Onboarding.tsx`、`src/components/Settings.tsx`（AI 服务商）；
> Host：`src-tauri/src/llm.rs`、`src-tauri/src/claurst_session/{mod,prompts,layout,provider}.rs`、`src-tauri/src/tools/*`；
> 契约：`tools.md 3.64.0`、`commands.md 2.123.0`（§7.25–7.26、§8、§9.4）、`events.md 2.32.0`（§3、§4.1–4.8、4.13）。

## 1. 数据模型

- `LlmProvider`：`providerId`、`name`、`protocol`（`openai` / `anthropic`）、`baseUrl`、`model`、`hasKey`、`isActive`、`isBuiltin`。
- Key 存在 `secrets.enc` 的 `provider:<provider_id>`；接口只回打码值。
- `Session` / `ChatMessage`：本地会话、用户消息、助手时间线（文本 / 思考 / 工具 / 通知 / 系统错误）。
- `ToolCall`：工具名、权限级别、来源、参数预览、状态、结果、错误码、下一步动作、展示事实。
- 事件：`message-chunk` / `thinking-chunk` / `tool-call-start` / `tool-call-end` / `ai-status` / `ai-compact` / `ai-request-end` / `ask-user-question`。

## 2. 三个入口

- 首启判定：没有可用 AI 且用户没点过「不用 AI」时显示首启页。
- **DeepSeek Key**：`save_deepseek_key` 写入内置 provider 的 Key；成功即完成首启。
- **其他 AI**：自定义表单（协议、Base URL、模型、Key）；先测试连接、再保存并激活；激活失败或不可用则停在首启。
- **不用 AI**：写本机跳过标记，进主界面；之后可在设置 › AI 配置。
- 首启完成后可发一次开场指令（`ai_session_kickoff`），作为隐藏用户消息，不落用户气泡。

## 3. 服务商管理

- 内置 DeepSeek：`provider_id = deepseek`，默认模型 `deepseek-flash`；旧记录里的 `deepseek-chat` 在读取时归一为当前模型，只改官方端点上的过期值。
- 预设：DeepSeek、OpenAI、Anthropic、Moonshot、Ollama；Ollama 用 `http://localhost:11434`。
- 新增/编辑：名称、协议、Base URL、模型、API Key；Base URL 空串表示官方地址。
- 校验：模型必填；Base URL 必须是 http/https；http 只允许本机端点（`localhost` / `*.localhost` / `127.0.0.1` / `::1`）；新增或已存项无 Key 时（编辑无 Key 的已存项同样要求）非本机端点必须有 Key。
- 测试：用表单值发最小请求，不落库；返回 ok、耗时或错误。
- 保存：写 provider 列表；保存新 provider 不自动切换当前（唯一例外：当前没有 active 服务商时，第一个保存的自动激活）；切换走界面「使用这个服务」/ `llm_provider_activate`；当前项徽标为「使用中」；可单独激活；内置不可删除，删除其他 provider 同时删 Key。
- 就绪态同步（必须）：设置页保存 / 切换 / 删除 AI provider 成功后必须通知 App 刷新 AI 就绪态（`aiReady`、active provider 名称、配置引用），使设置打开期间右栏按新的当前项是否可用即时反映（激活可用项后才从「未连接 AI」变为可用；当前不可用或被删空则转为未连接）；点「使用这个服务」后立即生效。
- Key 打码：只留前缀与末四位；编辑时留空表示沿用已保存 Key。

## 4. 提示词与内容文档

- `system.md` / `kickoff.md` 由 `include_str!` 编进二进制；`system` / `kickoff` **不允许本地覆盖**。
- `product.md` / `faq.md` 随包释放到 `<data_dir>/prompts/<lang>/`；启动时内容变化才写盘。
- 覆盖路径：`<data_dir>/prompts/override/<lang>/{product,faq}.md`；空白或读取失败退回随包内容。
- 两套语言（zh / en）都释放；会话按当前语言选一套，找不到时回落中文。
- 系统提示词渲染：填入 `{{PROMPT_DIR}}` 与 `{{BLOCK_CATALOG}}`；能力清单占位符吞成空串；语言约束追加在动态段末尾。
- 内容文档不整段进上下文：提示词只给路径，AI 需要时用只读文件工具（Read / Glob / Grep）读取。
- 工具描述随请求下发；英文会话使用英文工具描述，缺英文时保留中文并记 warn。

## 5. 会话生命周期

- 新建：本地创建一个空会话；首条用户消息生成标题（最长 80 个字符，后端再校验）。
- 历史：启动时 `chat_history` 加载最近会话与消息；切换会话按需补拉；空库保留一个空会话。
- 发送：一条会话同一时刻只允许一个请求；本地乐观插入用户气泡与等待中的助手气泡；后端返回 `BUSY` 时撤回。
- 流式：`message-chunk` 追加文本；`thinking-chunk` 进入思考块；`tool-call-*` 进入时间线；`ai-status` 更新状态句。
- 停止：`ai_cancel` 取消当前请求；`request_end(result = cancelled)` 收尾，追加「已停止」。
- 失败：`request_end(result = error)` 保留已输出内容，追加错误行；不自动重发。
- 完成：`request_end(result = success)` 清忙碌态，记录 usage 与耗时。
- 压缩：`ai-compact` 追加「上下文已压缩」通知；截断由 `ai-status` 的 `truncated` 文案表达。
- 提问：`ask-user-question` 进入阻塞卡片，选项来自模型，15 分钟过期；答案或跳过回传；重启后从 `list_pending_questions` 恢复。
- 重命名：trim 后 1–80 个码点；删除：先取消在途请求，再删会话；删除当前会话后切到剩余第一个。

## 6. 工具

- 会话注册 **34 个 Veyl 工具**（`tools.md` §3 与 `vpn_tools()` 一致）加 **3 个只读内置文件工具**：
  `Read` / `Glob` / `Grep`，权限模式为 BypassPermissions。
  只读工具外层有路径白名单（`src-tauri/src/claurst_session/readonly_paths.rs`）：
  只允许读 `<data_dir>/prompts/<lang>`、override 目录与 app / 代理两个日志目录；
  helper / sing-box 日志含节点地址，不开放（诊断走已脱敏的 `RuntimeLogs`）。
  越界、`..` 穿越、符号链接指向外部与绝对 Glob pattern 返回 `path_not_allowed`；
  `Grep` 遍历到的文件按真实位置再由权限层判定，防止目录内链接绕过入口。
  写入、编辑与终端工具不注册。契约见 `tools.md` §0.1。
- 分组（Veyl 工具）：运行时与升级 5、配置与节点 6、连接与流量范围 4、诊断与问题 5、网络与目录 4、
  我的服务器与账户 5、设置/提问/服务商 5；精确清单以 `tools.md` §3 为准。
- 权限级别只是元数据：`none` / `read_only` / `write` / `execute`；**Host 不拦截、不弹权限卡**（只读文件工具的路径白名单是唯一例外，越界直接拒绝）。
- 有确认点的四个工具：`CoreUpgrade`、`ConfigSetMode`、`NodeRotateCredentials`、`submit_issue_to_public_wall`；
  确认由 Host 生成 `AskUserQuestion` 卡，模型无法伪造。`VpnConnect` / `NetRepair` 会改系统网络，但没有确认点。
- 结果信封：`content` 是模型唯一可见文本；`metadata.aivpn` 提供 `summary` / `data` / `error` / `next_actions`；
  `is_error = !ok`；`next_actions` 只服务界面。
- 参数预览：schema 标 `sensitive` 或命中黑名单的字段替换为 `***`；全部打码时省略预览。
- 展示：`display.facts` 只给 key + params，前端按语言组装；工具名、action、内部 id 不出现在用户界面；
  技术细节可展开；失败时显示建议动作，只读工具失败显示「没有改动」。

## 7. AI 布局协议

- 候选形状：`layout` 围栏（显式）、`json` / 无标记围栏、行首裸 JSON；后两者必须同时有 `version` 与 `blocks` 才算布局形状。
- `layout` 围栏**一律不进正文**；形状命中的 JSON 也一律不进正文；形状不命中按普通内容显示。
- 流式过滤：`Filter` 状态机逐 delta 吞掉布局；请求结束再用 `strip` 对原文复核一次；两份实现必须等价。
- 尺寸：围栏候选 64 KiB、裸候选 8 KiB；超过按普通代码块补发。
- 校验：`version = 1`；块白名单 `empty_hint` / `proxy_card` / `source_choice` / `update_hint` / `action_card`；
  最多 8 块；`action_card` 最多 3 个动作；重复块、未知块、非法 props、危险字符串都按整份非法处理。
- 适用性：`proxy_card` 在 Tun 模式下不适用；`source_choice` 在已有节点时不适用。
- 一条消息取最后一份合法布局；非法整份丢弃、保留上一版；布局按配置存库并带修订号。
- 块词汇表与渲染归 `../config-connection/design.md`「中间控制台与布局」；当前舞台只渲染 `action_card`。

## 8. 失败路径

- 未配置 AI：`requireAi` 弹 `AiRequiredDialog`，不执行动作。
- Key 无效 / 端点不可达：provider 测试失败返回原因；请求以 `request_end(error)` 结束。
- 上游波动：`ai-status(retrying)` 显示重试中，带延迟参数时显示秒数；不无限重试。
- 流式中断：保留部分输出，追加错误行；用户可重新发送。
- 工具失败：错误码 + 建议动作；不自动重试、不自动换节点。
- 后端忙碌：`sendMessage` 返回 `BUSY`，界面撤回乐观气泡并提示稍后再发。

## 9. 边界

- 不做 AI 中转；请求直接发往用户配置的端点。
- DeepSeek 默认关思考：应用侧 `DeepSeekNoThinking` 包装在流式与非流式两条路径都注入 `thinking: disabled`；
  不改 claurst 子模块。
- claurst 是只读子模块：应用侧适配，不改其源码。
- 中间区不提供聊天；对话只在右栏。
- 不提供开发者 API 或第三方机器人接入。

## 10. 关键不变量

1. Key 明文不进入任何返回、事件、日志或工具参数预览。
2. 工具结果以 `content` 为模型唯一可见文本；界面只读结构化展示。
3. Host 不做工具审批；确认点只存在于四个显式工具。
4. 布局围栏与形状命中的 JSON 不进入用户正文；非法布局整份丢弃。
5. 一条会话同一时刻只允许一个请求；取消与结束都以 `request_end` 收尾。
6. 英文会话使用英文工具描述与英文提示词；缺英文时保留中文。
7. 不改 claurst 子模块；DeepSeek 思考开关由应用侧包装实现。
