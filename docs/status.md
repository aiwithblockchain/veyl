# 当前工作进展

> 日期：2026-11-24（此后进展见 git log 与 `docs/design/`；本页不再逐批更新）
> 用途：单一进展入口。只展开**未完成与阻塞**；已完成的事项压缩成一行并带提交号。
> 更新方式：每批交付或决定变化时改这一份，不再散落在各任务书的状态行里。

---

## 已完成（近期）

| 工作 | 提交 |
|---|---|
| 提示词分层：`system.md` 瘦身、`kickoff.md` 独立、内容文档释放到磁盘、六个 claurst 基础工具注入、首启开场接线 | `5a7d8bc` |
| 语言切换批次 1：设置三档、`app_language_get/set`、`settings.app_language`、中英文提示词 | `5a7d8bc` |
| AI 文档梳理：问 AI 入口清单、产品介绍中英文初稿、FAQ 中英文占位、任务书与边界决定 | `93caaa8`、`841879a`、`c331980` |
| 余额刷新：去掉 15 分钟轮询；换账户清空余额、晚到响应按代次丢弃、重试绕过门禁 | `1b969e5`、`ff4ca90` |
| 界面事件写入日志（`ui_log` 通道） | `54a6c5f` |
| 节点自救链路：共享防火墙、agent、控制面 agent 接口、桌面端 `NodeRotateCredentials`、发版流水线 | `edd46c3`、`4173443`、`8578dbd`、`3c65d21`、`a42eefc` |
| AI 可选与统一入口：首启可跳过、右栏配置引导、统一告警、后端 `AI_NOT_CONFIGURED`、保存 Key 后激活 | `a25059e` |
| 节点配置同步：手动与定时拉取最新凭据、同值跳过、凭据串行锁、跨账号守卫 | `ac38a47` |
| 工具描述按会话语言（英文描述随工具集走，现 38 条 + `LocalizedTool`）、界面错误只回稳定码（`errorText` 映射） | `7ce7b29` |
| 事件状态与工具卡文案按 `text_key` 渲染（批次 B）、两语言回归手册 | `950b876` |
| 工具卡事实结构化（B3/B2b，100 条 `tool.fact.*`）、公开问题墙（`tools.md` 3.25.0）、节点诊断收尾、版本 1.1.0、同步档位改 30 分钟–24 小时 | `adace5b` |
| B3 复核修复与节点探测语义收口：工具卡参数名/枚举、缺字段不发 fact、`other_config` → `node_not_in_config`、Clash 404 独立原因、接手 TUN 复原连接上下文、契约 2.59.0 / tools 3.25.1 | `c8a142f` |
| 未登录门禁与登录保持：未登录不展示服务器数据、会话 30 天滑动、轮换 60 秒宽限且限次、设备停用保留原错误、契约 2.60.0 / tools 3.26.0；迁移 0012 已 apply 到 dev 与 prod，控制面 Worker 已于 2026-11-23 部署到 dev 与 prod（含种子 v2 与 Stripe 支付代码） | `078f771`、`9885e09`、`74d7ccb`、`8db8189` |
| 左栏与详情页改版：新建入口改为实心主按钮、不再显示价格、只在已有服务器时出现；详情页三块分区与两列事实区、就绪后不再显示「已开通 · 用了 X」 | `6c05b8d`、`ba33146`、`0b952f9`、`c4de885` |
| 创建记录时间线：审计为主 + 阶段时间戳补里程碑（契约 2.63.0 §7.31）、控制面 `GET /v1/servers/{id}/events` 与迁移 0013、Host `my_server_events`、详情页第四块；dev 已于 2026-11-24 部署（Worker `45470206`）。**2026-11-26 界面已下线**：面板、组件、i18n 与样式删除，建机时刻改由事实区「创建于」承担；命令与端点暂时保留 | `7c912f3`、`86b3ff7`、`ebbee8b`、`924f679` |
| 建机页重做：版心 960、单列吸底动作栏 / ≥900 两栏摘要、标题与分区层级、AI 入口移到标题行且未配 AI 不显示、删系统信息、风险说明块换中性色并写全计费与可达性口径 | `6f97697`、`a41b3a8` |
| 节点流量计量与扣费：agent nft 出站计数与事件触发上报、控制面 `POST /v1/agent/traffic` 去重/周期归属/超额扣费、迁移 0014；交叉评审 0 P1、P2 全闭合 | `390d017`、`9a96d2d` |
| AI 工具梳理收口：删三个分流旧工具（40）、合并节点写入为 `NodeImport`（38）、`ServerOptions` 改名、前置批删 `RuntimeStart`/`RuntimeStop` 与 `ConfigUpdate.routing_mode`（36）、第 5 组补 `MyServerWallet` / `LlmProviders` 与 `MyServers` 计费字段（38），契约 tools.md 3.38.0 / commands.md 2.83.0；第 5 组冒烟 4.1–4.6 实测通过；3.37.0 / 3.38.0 已提交，4.3 已复测通过（2026-11-27） | `051bc8d`、`6645206`、`eb46606`、`ce46f2b`、`ed366dd`、`4509717`、`2a94f6b`、`27149fb` |

**AI 工具这一项已完成**：Read / Edit / Write / Bash / Glob / Grep 已注册进会话，能力清单从提示词移除；不再需要额外的「只读文档工具」（原 D7 关闭）。

---

## 未完成

| # | 工作 | 现在的状态 | 下一步 | 谁 |
|---|---|---|---|---|
| 1 | 产品介绍中英文 review | 初稿已提交，七处事实是我从设计文档推的 | 逐条核对：销毁退未用完整天、建机门槛 7 天、端口示例 7890、供应商仅预览、切换 AI 服务开新会话、退出登录不影响连接、手机只导出付费节点 | 用户 |
| 2 | FAQ 文档内容 | 只有中英文占位。2026-11-28 决定暂缓：产品仍在变，内容后续随版本补充；D5 编号与长度上限一并推迟 | 暂缓，随产品版本补充；恢复时再定 D5 的编号与长度上限 | 用户 + PM |
| 3 | 入口的用户提示词 | 设置页「咨询 AI」已定稿并落地（`928b36c`）：带当前分区的实际值开口，不再反问模块；连接页芯片已过；设置 › 连接 的「新建节点」动作与建机向导的「让 AI 帮我选」都已移除，入口清单由 11 条改为 9 条 | 逐个过 #2、#5、#8–#9（#1 已过）；#3、#4、#6、#7 稳定不动 | 用户 + PM |
| 4 | 文档版本管理（D3/D4） | 已落地（2026-11-28）：文档头 `version`/`updated` 字段 + 契约检查；`~/.veyl/prompts/override/<lang>/` 覆盖 product / faq，覆盖优先、只读、删除后恢复随包；2026-11-28 真机通过（写覆盖 → 重启 → AI 引用 → 删除恢复） | — | 已完成 |
| 5 | 入口上下文放置（D6） | 已定（2026-11-28）：入口额外上下文保持用户消息；无需开发 | — | 已完成 |
| 6 | 语言切换批次 5 / 回归 | B3/B2b 已随 `adace5b` 提交：工具卡 facts 结构化（100 条 `tool.fact.*`）、三处 `text` 删除、事件契约 2.24.0；回归手册 `design/i18n-regression.md` 已写 | 按手册跑两语言回归（构建与真机由用户执行） | 用户 |
| 7 | Windows 语言读取真机核对 | 代码已按 `PreferredUILanguages` 改，macOS 无法验 | 在 Windows 上设「区域格式 en-US + 显示语言中文」，看「跟随系统」解析成哪种语言 | 用户 |
| 8 | 首启开场真机验收 | 只有 jsdom 测试。2026-11-28 真机：已有配置的会话不再重发开场白（通过），改为状态摘要；首启配置后主动开口这一半还没测 | 构建后完成首启配置，确认 AI 用开场词主动开口（可与 #15 一起测） | 用户 |
| 9 | 推送 | 本地领先 `origin/main` 多个提交（上次推送停在 `0cceb40`；之后有 `7ce7b29`、`950b876`、`adace5b` 等功能批次与若干 docs 提交） | 线路可用时 `git push` | 用户 |
| 10 | 1.1.0 发布 | 版本号已升到 1.1.0（`adace5b`）；此前公证失败（`HTTPClientError.connectTimeout`），网站下载链接仍 404 | 重试公证与发布 | 用户 |
| 11 | 契约自检 | 已归零：93 项通过、0 失败（`mobile_export_*` 与 `rules_update` 由移动端批次补齐，`tools.md` 三处版本字面量在 `7ce7b29` 修） | — | 已完成 |
| 12 | 余额修复真机验证 | 跨账户与门禁修复未在真机走过。2026-11-28 真机：MyServerWallet 报当前账号余额 44.10 美元与快照时间，格式正确；跨账户切换的闪现与日志尚未观察。2026-11-29 真机：切到 B 后余额为 B 的、无 A 闪现；切换时 VPN 在连，出现「正在收尾」属断开流程；晚到响应未制造（日志无 discarded）。结论：主路径通过、晚到未测 | 晚到响应的 discarded 路径（可选制造） | 用户 |
| 13 | 节点凭据签发流程讨论 | 记在 `notes/pending-topics.md` #1 | 约一次专门讨论 | 用户 + PM |
| 14 | 移动端导出（并行进行中） | 文档已回写真机结果并提交（`fa0b73f`）；Hiddify 真机通过；**Shadowrocket 的 Surge 配置结论已被 2026-11-24 复测推翻**（两台 iOS 设备两条导入路径均失败），端点已改发内联分流规则的 Clash YAML（契约 2.64.0），**同日真机通过**：导入成功、国内直连、境外走节点 | 收尾：轮换排查期间暴露过密码的节点凭据；切换节点失败对照其它订阅同样复现，记为客户端行为 | 用户 + 其它会话 |
| 15 | AI 可选与统一入口真机验收 | 只有 jsdom 测试；验收 6 条见 `design/ai-optional.md` §6 | 构建后逐条走：跳过首启重启不再弹、未配置右栏显示「配置 AI」、告警层级与取消无残留、配好后恢复输入框并自动展开一次、手动链路照常、动作入口弹同一告警 | 用户 |
| 16 | 控制面 Stripe 迁移（契约 2.61.0） | 代码已提交（`74d7ccb`）并部署到 dev 与 prod；dev 两把密钥已设。**prod 未设 `STRIPE_SECRET_KEY`（须 `sk_live_…`）与 `STRIPE_WEBHOOK_SECRET`，充值返回 `no_api_key`**；未做 dev 实测 | 补 prod 密钥；用真实测试卡走一次充值 → 余额 → 建机 | 用户 + 协调会话 |
| 17 | 创建记录端到端验收 | **已下线（2026-11-26），不再验收**：用户判断该面板没有用，界面整体删除 | — | — |
| 18 | sing-box 按需升级 / 删期望状态轮询 | 已提交：服务端 `b8fab75`、App `5d8a888`；批次二评审与 delta 复核通过。契约 2.75.0、91 项检查通过。单测只过编译，`cargo test` 与真机未跑 | 用户跑 `cargo test` 与真机：详情页版本、检查升级、失败不销毁、无周期请求 | 用户 |
| 19 | 流量计量真机验收与发版 | 已提交：`390d017`（agent）、`9a96d2d`（控制面）；门禁 agent 97、控制面 20 文件 351、tsc 通过；交叉评审 0 P1、P2 全闭合。agent 改动要发新版二进制并重建节点才生效 | 发版 → 重建 dev 节点 → 跑 `traffic-billing.md` §6.10：1 GB 比对误差 ≤1%、断网补发不重账、空闲每天 ≤48 次；另需 PM 定 §11 #8 对 DO 账单 5% 的措辞（即时超额扣费与月末净算口径不同） | 用户 + PM |

---

## 节点自救（agent + MCP）未完成

设计：`design/node-agent-mcp.md`；评审：`design/node-agent-review.md`。开工前先把这四件事对齐：发版产物 → 控制面配置 → dev 部署 → 真机验收。

| # | 工作 | 现在的状态 | 下一步 | 谁 |
|---|---|---|---|---|
| N1 | agent release 产物 | 已完成：run `45015144375` success，`amd64` / `arm64` / `SHA256SUMS` 三个资产已发布 | — | 已完成 |
| N2 | 控制面 `AGENT_SHA256` | 已完成：amd64 摘要 `4f82df12…` 填入 prod 与 dev，与 release 的 `SHA256SUMS` 逐字一致（`9ff5492`） | — | 已完成 |
| N3 | dev 部署 | 迁移 0010/0011 已应用（问题墙批次）；`AGENT_TOKEN_SIGNING_JWK` 未设置 | 部署时带上 `fca3ea4`、`5c70ef1`、`9ff5492`，先确认四个 secret | 用户 + issue-report-api |
| N4 | 真机验收（设计 §13 五条） | 全部未做 | 建机上报 active / 停服务后修复 / 模拟端口被封后轮换并同步到手机 / 伪造与重放令牌被拒 / 修复失败引导重建 | 用户 |
| N5 | 「智能修复」按钮 | 已完成：按钮、确认、三态、7 类失败文案、真桥接；65 项测试绿 | 契约增量写入 `commands.md`（2.53.0） | 已交付 |
| N6 | 控制面不可达的说明 | 已完成（`agent_token_unavailable` 就地提示，不静默失败） | — | 已交付 |
| N7 | arm64 分发 | 只有一组 `AGENT_*` 配置，先按 amd64 | 按架构加第二组变量 | be-lead |
| N8 | 控制端口限流 | 未做 | 令牌端点限流（流量近零，但公网可达） | be-agent |
| N9 | `server_token` 轮换 | 已定：每次 enroll（含 TTL 内重放）重签，旧值立即失效，销毁即作废 | — | 已定 |
| N10 | 并发修复 | 只有 agent 侧 busy 拒绝兜底 | 桌面端前置串行化，同一节点只允许一个修复在跑 | be-desktop |
| N11 | musl 交叉构建 | 首次未验证，`Cross.toml` 是照 aws-lc-sys 的依赖推的 | N1 出结果后核对日志 | Kai |
| N12 | agent 评审修复（10 项） | 已完成并复核：79 项测试、release 构建无 warning、demo 10/10、release 拒绝 insecure 配置——MCP 任务监督、sing-box 存活检查、命令超时与先 bind 后 apply、重签后按连接重载证书、版本与 tar 路径校验、https 与 200 MiB 上限、状态损坏恢复与 409 终态、jti 落盘、脱敏双写 | 真机按最短剧本验证 | 已交付 |
| N13 | 控制面评审修复（4 项） | 已完成并复核：258/258、typecheck 干净——`failed` 只销毁装机阶段、enroll TTL 内可重放换发、cloud-init 插值白名单与 0600、期望状态校验 | — | 已交付 |
| N14 | agent 日志落盘 | 已完成：`/var/log/veyl-agent/agent.log`、5 MiB × 3、脱敏、启动横幅区分 cold/restored；55 项测试 | — | 已交付 |

---

## 已知缺口（不阻塞，已记录）

- `runtime_status` / `chat_history` 仍返回字符串错误，不走六字段信封；界面已按 `errorText` 兜底。
- `app_language_*` / `server_sync_interval_*` 的 `INTERNAL` 没有 `details.reason`，界面只能走调用点兜底。
- 问题报告产出的文件名与章节标题仍是中文（`报告.md` / `现场.json` / `先看我.txt`、`SECTIONS` 标题硬编码），英文会话下报告内容会中英混杂；属 i18n 批次 5 已知缺口。
- 连接页探测 tooltip 仍读 `probe.error.message`，若后端把它清空会显示空 title。
- `trial.error.fetchWith` 已无引用，待清理。
- `tools.md` §4.13 / §4.54 仍有「全部软件 / 本机代理」旧用词，未收口。
- 旧草案 `issue-report-api.md` / `node-diagnosis-flow.md` 已归档；问题报告见 `docs/design/settings/design.md`「高级分区」，诊断入口见 `docs/design/nodes/design.md`「诊断入口」。
- 旧 Host 没有 `my_server_account` 命令时，服务器列表的兜底拉取会被未登录守卫挡住；Host 与界面同包发布，只在版本错配或热更时出现，未加旁路（`9885e09`）。
- 可选字段：`vpn.rs` 的 `config_name` / `node_name` 为空串时仍会推出 fact，卡片会显示空值；属可选字段、无中文兜底，未收（`c8a142f` 复核记录）。
- 偶发：`agent::questions::memory_tests::explaining_a_setting_marks_a_pending_explanation` 在并行全量中挂过一次；事后单跑 20 次全过，判为时序 flake，尚未复现。
- 偶发：`App.servers.test.tsx`「登录弹窗开着时 Esc 只关弹窗」与 `DiagnosisPanel.test`「重置后连续两次没测成」，在并行全量中各挂过一次；单跑与复跑均通过，待观察。
- CI 第 1/2 步在 HEAD 上既有红：`check-secrets.sh` 与 `secret-scan.sh` 命中既有测试假凭据与示例 IP，需单独一批加 `check-secrets:allow` 标记。
- 节点配置同步档位已改为 `手动 / 30 分钟 / 1 / 4 / 8 / 24 小时`、默认 4 小时（2026-11-22 拍板；旧 5/15/30/60 已下线，非法值拒绝）。
- dev 曾于 2026-11-24 13:42/13:46 被一份未提交的紧凑写法（`method=` / `udp=1`）覆盖部署，导致 iOS Shadowrocket 导入报「无法获取订阅节点」；14:23 已从 main 重发（`f81ad45c`）恢复 Surge 文本；14:52 端点改为内联分流规则的 Clash YAML（`c9059395`，契约 2.64.0），同日真机通过（国内直连、境外走节点）；15:20 订阅限流 30 → 120 次/小时（`cbeeaf2d`）。

---

## 阻塞

- **推送**：`github.com:443` 间歇不通（DNS 与 ICMP 正常）。2026-11-22 10:47 的推送成功，随后 `ls-remote` 又超时；推之前先试一次连接。
- **真机验收**：7、8、12、N4 都要构建或部署后由用户执行；代码侧已就绪。

## 未解决（2026-12-04 文档重组结项）

**文档重组已于 2026-12-04 结项**（八个模块文档、引用迁移、校验与评审全部完成；任务文档已删除）。以下为结项时移交的未完成项，继续在本页跟踪。

- **契约与实现不一致**：`commands.md` §7.10 说 Windows 随包运行时用 Authenticode 验签，实现是 `VEYL_RUNTIME_SHA256` 构建期哈希（`runtime/signature.rs` 注明尚未接入 Authenticode）；端点说明写 dev-channel 构建连 dev、运行时不接受环境变量，实际 debug 构建也连 dev，且 debug 下 `VEYL_CONTROL_PLANE_ENV=production` 可覆盖。待架构师同步。
- **冻结契约的上游链接**：`tun-backend.md` 头部 4 个链接指向已删除的 legacy 文档；契约不改，是否只修引用待架构师决定。
- **tun-backend 头部**「Windows 真机待验收」：仓库内没有 Windows 真机验收记录，暂不改。
- **外部条件**：`updates.veyl.app` 实测已失效（CNAME 到 Hostinger，证书 CN=localhost 且 2025-09 过期、HTTPS 空响应）。运行时清单已改到控制面 API 主机 `/runtime/manifest-v1.json`（Worker 读取 `RUNTIME_MANIFEST` secret；存储受 Worker secret 单条 5 KB 上限约束，客户端 64 KiB 只是传输上限）；2026-12-11 已发布正确形状的信封（1715 字节，key_id=prod）并写入生产 secret，验签公钥随仓库 `src-tauri/runtime-update-pubkeys.txt` 编进二进制（dev Worker 尚未写入）；端到端验签链路已用 `veyl-runtime-selftest check-updates` 验收（在线、非缓存、无更高版本），下载/安装路径待造更高版本再验。Windows 没有系统 DNS 接管是否为待补缺口，待平台负责人确认。
- **发布**：`release.sh` 固定要求 5 个资产（DMG + 4 个更新包），首版只发 DMG 时不能直接用 `--upload`。
- **真机**：agent 的系统下载 / systemd / 控制面联调未在真实 Ubuntu 验收；Android 的授权拒绝、系统撤销、飞行模式 / 断网恢复、Private DNS / IPv6、通知常驻、热切换出口 IP 变化待验（记录见 `client/docs/android-plan.md` §10）。
- **产品待定**：pc 删除正在使用的配置不会自动断开，移动端会先断开；是否统一待拍板。
- **仍指向已归档文档的引用**：`cloudflare/*`、`agent/src/*.rs`、`client/docs` 源文档自身的上游引用、`client/pc/docs/review-2026-12-02.md` 的记录性引用；归对应会话处理。
- **Android always-on（A2-4，待提交与真机）**：系统在开机 / 网络变化时以空 Intent 拉起服务并从 Keystore 恢复上次手动连接的配置。落地后把客户端文档的「进程被杀不自动重连」改为「应用自身不自动重连；系统开启 always-on 时由系统拉起并按策略恢复」，涉及 client-apps requirements「系统集成」与 design「移动端」。
