# 我的服务器 · 设计

> 依据：`src/agent/bridge.ts`（MyServer / Order / Catalog / Credential 类型）、`src/components/MyServersRail.tsx`、
> `MyServersPage.tsx`、`MyServerDetail.tsx`、`MyServerWizard.tsx`、`MobileExport.tsx`、`src/myservers/labels.ts`、`useMyServers.ts`；
> 控制面：`cloudflare/control-plane/src/orders.ts`、`servers.ts`、`billing.ts`、`provision.ts`、`traffic.ts`、`certs.ts`、
> `providers/digitalocean.ts`；agent：`agent/src/{server,cert,rotation,traffic,health,agent}.rs`、`agent/README.md`；
> 契约：`commands.md 2.118.0`（§7.14–7.17、7.21–7.23、7.27、7.28、7.35）、`events.md 2.32.0`（§4.22、4.23、4.24、4.27、4.28）。

## 1. 数据模型

- `MyServer`：`server_id`、`name`、`region`、`plan`、`state`、`ip`、`port`、`node_id`（控制面节点 id）、`local_node_id`（本地节点行）、
  `daily_price_cents`、`transfer_gib`、`traffic_used_bytes`、`traffic_limit_bytes`、`traffic_reset_at`、`traffic_state`、
  `provider_gone`、`charged_cents`、`refunded_cents`、`paid_until`、`billing_state`、`grace_ends_at`、`failure`。
- `MyServerState`：`creating` / `booting` / `installing` / `verifying` / `healthy` / `active` / `error` / `destroying` / `destroyed` / `gone`。
- `MyServerOrder`：`pending_payment` / `paid` / `provisioning` / `ready` / `cancelled` / `failed`；`charge_mode` 为 `upfront`（存量）或 `at_ready`（新单）。
- `MyServerCatalog`：地区、档位（日价、月估、每月流量额度、可用地区）、币种、更新时间。
- `MyServerCredentialNode`：服务器 id、本地节点 id、名称、host、port、method；**不含密码**。
- 账号级流量池 `TrafficPool`：本周期已用字节与已释放额度，与扣费同源。

## 2. 状态与进度

- 建机四阶段：`creating`（创建云服务器）→ `booting`（等待开机）→ `installing`（安装服务端）→ `verifying`（检查是否可用）→ `active`。
- `healthy` 与 `active` 在界面都表示可用；`error` 表示失败；`destroying` / `destroyed` 表示销毁；`gone` 为云服务商侧不存在。
- 进度块：四格逐格前进，状态一次跨多格时按每格至少 800 ms 补齐；单阶段超过 3 分钟改为「还在继续」；
  从 `created_at` 起 15 分钟显示「安装超时」；就绪后整块不渲染。
- 状态点：可用绿色、进行中中性/琥珀、失败红色、停机删除与云服务商已删除琥珀、欠费/停用琥珀。
- 失败：`failure.stage` 指出卡在哪一阶段（booting / installing / verifying / active）；详情显示对应原因。

## 3. 新建与结算

- 目录：`my_server_catalog { fresh: true }` 在打开向导时回源；失败返回 `catalog_unavailable`，**不回退旧目录**。
- 地区与档位：档位带 `regions`，只展示该地区可用的档位；不支持的档位禁用并说明；组合无效时创建不可点。
- 价格：界面用 `daily_price_cents`；月估 = 日价 × 30，仅展示；`transfer_gib` 为 0 时不显示额度行。
- 下单前预检：余额 ≥ 日价 × 7；不足时弹余额确认层（充值入口归账户模块）。Host 在下单时再校验一次。
- 下单：`my_server_create` 生成订单（TTL 10 分钟）；同一地区 + 档位重试复用幂等键，换选择换键。
- 结账：`my_server_checkout` 确认订单并开始建机；**确认下单不扣费**，机器就绪、订单激活后才结算第 0 天。
- 结账失败：如果服务器行已建出，直接打开该台的失败详情；否则停在向导按 reason 提示。
- 默认名称为「我的服务器 + id 后四位」；改名 1–24 个 Unicode 码点，允许重名。

## 4. 计费与停机

- 计费 Cron 每小时第 17 分跑一次；续费在到期前 **1 小时**进入可扣窗口，按天扣费。
- 新路径（`at_ready`）：窗口内扣不动 → **当场停机销毁**，没有宽限期，不写 `past_due` / `expired`。
- 存量 `upfront` 行仍可能有 `past_due` / `expired`：宽限 7 天，充值后可补扣恢复；超过 30 天不再补。
- `grace_ends_at = paid_until + 7d` 是派生值，只有旧行会出现。
- 余额门槛与扣费都由控制面计算；界面只展示，不做金额运算。
- 流量：单台只显示「已用 / 额度 / 清零点」；超支扣费与账号池归账户模块。因流量超支余额不足停机的机器 `traffic_state = "unpaid"`。
- 计费与健康无关：不做在线检测，不因机器掉线停扣。

## 5. 销毁、锁定与退款

- 创建中（`creating` / `booting` / `installing` / `verifying`）禁止销毁：界面不显示入口，服务端返回 `server_provisioning`。
- 销毁当前节点对应的服务器：先停运行时，再发销毁；停失败只记日志，销毁成功后补停。
- 退款：用户主动销毁退「未开始的整天」；装机失败、enroll 超时等非用户原因退全部已付天数；同一台只退一次。
- 余额不足停机留下的行是墓碑（`destroyed`）：保留到用户在「我的服务器」删除；节点由 `node_forget` 一并清理。
- 云服务商侧被删（`provider_gone`）：状态仍 active，冻结额度、停止扣费；用户销毁后移除。
- `my_server_rebuild` 未接入：控制面恒返回 `rebuild_not_supported`，界面不展示「重建」。

## 6. DO 资源、防火墙与凭据

- 每台机器一个 droplet，带 `veyl:node` 标签；全部机器共用一条防火墙 `veyl-shared-node-firewall`。
- 防火墙入站：节点端口带 30000–30999 的 TCP/UDP、控制端口 32100、ICMP；出站全放行。
- 节点端口在带内分配，避开控制端口与最近用过的端口；端口冲突重试。
- 凭据：控制面签发（Ed25519），Host 验签后写本地 `nodes(source = 'owned', source_key = server_id)` 与 `secrets.enc`；
  重复取凭据幂等复用本地节点行；请求期间换账号则整次丢弃（`account_changed`）。
- 更换连接密码：MCP 轮换 → 控制面更新 `node_port` → Host 刷新本地凭据；密码不回传界面。
- 销毁时按本地节点行的 `password_ref` 删密码；手动销毁连节点行一起删，余额不足停机留下的节点保留为墓碑。

## 7. 移动端导出

- 账户级远程配置令牌；`mobile_export_get` 幂等，重复打开不改 URL。只允许邮箱账户。
- 「新建节点」实心按钮在左栏列表区顶部，只在有服务器时出现；0 台时左栏不渲染这一枚，整屏唯一主按钮是中间空态的「新建节点」。标题行不再放 ＋ 图标（与列表顶部的同名主按钮重复）。左栏底部是一个贴左右与底边的全宽 footer 区（与左栏同底 `--rail`、无浮动边，上方 1px `--hair-strong` 发丝线与列表分隔，内边距上下 8px、左右 0，横向内边距放在入口行上以便悬停背景横贯全宽）；footer 里是整宽 40px 的「在其它设备上使用」入口行（电话图标与 13/500 `--ink` 文案同色、右侧 `--ink-3` chevron，悬停整行 `--bg-hover`，选中 2px `--focus` 左竖条 + 文字 600，不铺白色底），不随列表滚动，也不做成实心按钮。抽屉同样：入口行固定在抽屉底部 footer、上方发丝线、同底，不为这一处再改抽屉结构。
- 色阶：activity bar 与服务器列表列同属导航层，用新 token `--rail`（浅色 #E9E8E3，对内容底 `--canvas` 约 1.17:1；深色 #1E2126，比内容略亮一档）；卡片 `--card` 始终最高一级，边界由 `--hair-strong` 承担——浅色左栏 < 内容 < 卡片，深色内容 < 左栏 < 卡片，不引入新色相。
- 导出页与选中的服务器无关：打开时服务器行不高亮、只入口行显示选中，当次进入不改选中服务器；页头右上角只有「不会操作？问 AI」，无返回按钮，Esc 只处理就地浮层（重新生成确认 → 取消；下载卡 → 关闭并还焦点给触发按钮），无浮层时不离开页面；离开走左栏服务器行 / activity 图标 / 空态动作。
- 导语：「把你买来的节点装到手机或另一台电脑。按提示扫码、复制链接或导出文件。」范围（只含付费且节点已就绪的服务器）并入导语，不另起一行技术说明。
- 门禁：未登录（含设备身份/会话过期）不显示左栏入口；已登录且服务器列表可读（非加载中、无读取错误）即显示入口。无就绪服务器时端点返回 `no_ready_server`，页面按 `none` / `provisioning` / `unavailable` 三态给空态与动作（详见 `mobile-export-entry.md`）。
- 四种格式共用一枚令牌：`singbox`、`clash`、`ss`（不对外）、`shadowrocket`（Clash YAML 内联规则）。
- 界面按 App 展示九行（veyl-cli、Clash Mi、Clash Verge Rev、FlClash、Hiddify、sing-box、Shadowrocket、Clash Meta for Android、我的 App 不在列表里）；面板三种形态（手机：200 码 + 复制链接；纯桌面：无码、标题「在 {app} 里粘贴链接」、只复制链接；混合：200 码 + 中性标题「用 {app} 导入」与手机 / 电脑双说明）；sing-box 行另给桌面实验性说明链接；兜底行给 sing-box 与 Clash / Mihomo 两条链接与各自复制反馈；下载卡电脑平台是竖排文字链接（无码，140px、行高 32 / 窄版 ≥44），手机平台保留 120 码，混合 App 分「电脑」「手机」两组（纯桌面卡 174px、混合卡 298px）。格式只做内部映射；URL 含令牌，不渲染为文本、不进日志与 AI 上下文。
- 「重新生成」轮换令牌，三种远程 URL 同时失效；已复制的 `ss` 节点链接不受影响，只有重建服务器换密码才失效。
- 保存配置文件：写入用户选择的路径，供 veyl-cli 离线导入；文件含密码，界面提示导入后删除。

## 8. 目标机 agent

### 8.1 安装与激活

- cloud-init 只负责装 agent：下载裸 ELF + sha256 校验 → 写 `/etc/veyl-agent.json`（0600）→ systemd unit → 启动 → 等 `/run/veyl-agent/ready`。
- 装机失败由 trap 调 `/v1/agent/fail` 上报阶段，控制面据此销毁未激活的机器。
- agent enroll：一次性 enrollment token → 长期 `server_token` + 期望状态 + 令牌公钥；enroll 成功后在 TTL 内可重放换发新 token。
- agent 安装/应用 sing-box：校验 sha256 → 写配置（0600）→ `sing-box check` → 原子替换 → systemd → `is-active`。
- 阶段上报：`installing` / `verifying` / `active`；`active` 才激活订单、写 node_id、开始计费。未激活机器 `failed` 触发销毁；已激活只记 `last_error`。
<!-- 待核对：agent 在真实 Ubuntu 上的 systemd、二进制下载与控制面联调尚未验收（agent/README.md「结论」）。 -->

### 8.2 证书

- 节点本地生成 ECDSA P-256 密钥与 CSR；控制面用统一根签叶证书，**SAN 由控制面构造**，不采信 CSR 里的名字。
- 叶证书剩余不足 30 天自动续期；续期失败继续用旧证书，错误进 `get_status`。
- 根私钥只在控制面 secret；节点只拿根证书用于信任校验。

### 8.3 MCP 与工具

- TLS 端点监听 `32100`，在所有请求前校验 Bearer `server_token`；`tools/call` 的 jti 一次性，重放表落盘。
- 三个工具：
  - `rotate_credentials`：选带内新端口 + 随机密码 → 写配置 → 重启 → 验活 → 上报 `rotated`；失败回滚旧配置。
  - `upgrade_singbox`：空入参；用自身 token 拉一次期望状态 → 下载/校验/替换 → 重启 → 验活 → 上报一次 `active`；失败换回 `.bak`。
  - `get_status`：只读，返回版本、运行时长、计量状态、错误表、证书状态、期望状态来源、监听统计。
- 轮换与升级共用 busy 锁；同时发起后到者返回 `agent_busy`。

### 8.4 期望状态、计量与失败

- 期望状态只在启动时拉一次；与本地一致只检查服务是否在跑，不一致才安装/应用；之后没有周期轮询。
- 启动后补报一次 `active`，修复「apply 成功但上报丢失」。
- 流量计量：nft 出站计数器，30 秒读、5 分钟落盘；达到 256 MiB 或空闲 30 分钟上报；失败保留冻结批次按 seq 重发，控制面去重。
- 计量状态文件损坏/丢失：记一条 `metering_state_lost`，以当前计数器重新开始，宁可少算不重复计。
- 健康：进程内固定键错误表（nft 读取、上报、状态文件、enroll 等），重启清空；`get_status` 带 `uptime_secs` 区分「一直健康」与「刚重启」。
- systemd 对 agent 与 sing-box 都是 `Restart=on-failure`；平台不做基于健康/在线的自动重启或销毁。

## 9. 运维与签名

- `admin.dessage.org` 由 Cloudflare Access 保护；Worker 直接读生产与 dev 的 D1，并做 DO 实例对账。
- 看板五类待处理：`gone` / `failed` / `cert` / `stale` / `no_version`；证书 7 天内到期告警，30 天内未续只提示，24 小时未联系算失联。
- 唯一写动作是签发「只读票」：独立 Ed25519 私钥、1 小时有效、只能调 `get_status`，写一条审计。
- 运维票用独立的 Ed25519 私钥，只在运维 Worker；业务签名密钥与根私钥不在运维 Worker。

## 10. 关键不变量

1. 确认下单不扣费；机器就绪并激活后才结算第 0 天。
2. 新扣费路径没有宽限期：窗口内扣不动即停机销毁；旧 `past_due` / `expired` 只服务存量数据。
3. 计费与健康无关；不做在线检测、自动重启或自动销毁。
4. 创建中禁止销毁，服务端是唯一判据。
5. 密码不进入界面、事件或日志；订阅/凭据 URL 只进 `secrets.enc`。
6. 证书私钥只在节点本地；根私钥只在控制面；叶证书 SAN 由控制面构造。
7. agent 没有周期心跳；联系时间只来自上报与流量。
8. 平台不做重建；命令保留只为未来端点。
