# 设置 · 设计

> 依据：`src/components/Settings.tsx`（分区、连接、高级、语言、端口、修复、运行时、版本）、
> `src/components/RuntimeUpgrade.tsx`、`TunHelper.tsx`、`src/components/UpdateSettingsRow`（`Settings.tsx` 内）、
> `src/App.tsx`（入口与咨询面板）、`src/agent/bridge.ts`、`src-tauri/src/store/settings.rs`、`src-tauri/src/llm.rs`；
> 契约：`commands.md 2.118.0`（§7.4、7.9、7.10–7.11、7.26、7.29、7.41）、`events.md 2.32.0`（§4.25、4.29–4.31、4.34–4.35）。

## 1. 组件与状态

- `Settings` 是模态弹层：头部标题 + 「咨询 AI」+ 关闭；左侧三个 tab（AI / 连接 / 高级），右侧面板。
- 分区内容按 `section` 条件渲染；运行时升级、helper、同步、钱包等状态提升到弹层层，切换分区不丢进度。
- 关闭弹层不清任务状态；重新打开继续显示。
- 「咨询 AI」在同一位面打开助手面板，并把当前设置事实注入对话；不改设置值。

## 2. AI 分区

- 复用 `llmProviderList/Save/Delete/Activate/Test`；列表标出当前与内置项。
- 表单校验：名称可选、协议二选一、模型必填、Base URL http(s)、http 仅本机、非本机必须有 Key。
- 保存后若无当前项则自动激活；删除非内置同时删 Key。
- 细节归 `../ai-chat/design.md`「服务商管理」，设置只提供入口与文案。

## 3. 连接分区

### 3.1 接管方式

- 分段控件：`system_proxy` / `tun`；调用 `configSetMode`。
- 已连接时先就地确认；未连接切回 Proxy 直接写库；切到 Tun 需要确认。
- 失败按 `restored` / `actualMode` 显示：已回到原值 / 连接已断开 / 状态未知。
- 权限失败转后台助手引导；细节归 `../config-connection/design.md`「接管方式切换」。

### 3.2 流量范围

- 分段控件：`direct`（智能）/ `proxy_all`（全局）；只在当前数据是这两档时显示。
- 调用 `routeSetMode`；已连接热切，失败保持原值。
- 细节归 `../config-connection/design.md`「流量范围切换」。

### 3.3 节点刷新

- 读 `serverSyncIntervalGet` 与 `nodeRefreshSettingsGet`；写 `serverSyncIntervalSet` 与 `nodeRefreshSettingsSet`。
- 间隔档位：0 / 120 / 240 / 360 / 600 / 1440 分钟；0 在下拉里显示「仅手动」，选中后标签下方说明「启动时也不刷新。」。
- 三个类开关：我的服务器、Veyl 节点、订阅；公开免费节点只显示状态与「去控制台开启」，不是开关。
- 「立即同步」调用 `nodeRefreshAll`；进度来自 `node-refresh-progress`，结果按类展示。
- 细节归 `../nodes/design.md`「刷新编排」。

### 3.4 本地代理端口

- 只在 `connectMode === "system_proxy"` 时渲染端口行；Tun 模式整行不渲染。
- 读 `proxyPortGet`（返回 `port` 与 `defaultPort = 7890`）；写 `proxyPortSet`。
- 校验：1–65535 整数；<1024 提示管理员权限；被占用/不可用允许保存，连接时顺延。
- 当前连接的实际端口来自运行时快照；保存值与实际值不同时分别说明。

## 4. 高级分区

### 4.1 语言

- 三档 `system` / `zh` / `en`；读 `appLanguageGet`，写 `appLanguageSet`。
- 写入成功才更新界面；失败保留原语言并显示错误。
- 界面立即切换；AI 新会话按新语言，已开会话保持创建时的语言。

### 4.2 修复网络

- **清除残留代理**：`netRepair("restore_direct")`；撤代理、停运行时、删明文配置、直连探测；不影响 Tun 接管。
- **生成问题报告**：`issueReport*` 两阶段；可勾选是否包含域名；报告写桌面目录。报告先脱敏：节点地址整值换成 `***`，节点名 / 配置名换成 `节点 N` / `配置 N`；随后归约家目录并处理 `key=value` 凭据（都在 `mask_secrets` 之前，避免整条路径被当成 token），再做 token / base64 掩码与模式规则（域名、URL、IP、邮箱、手机号、家目录）。默认整值 `***`；例外只有别名与「包含域名」下的公网 IP 前缀：开关放行域名（含 URL 主机），并把公网 IP 放宽为 IPv4 前两段 / IPv6 前三组；私网 IP 始终原样保留。
- **重置网络**：`networkForceReset`；二次确认；八步固定顺序；单步失败不中断；结果逐项显示。
  期间连接请求得到 `runtime_busy`，界面不判为连接失败。细节归 `../config-connection/flows.md`。

### 4.3 更新与诊断（折叠）

- **运行时版本**：`coreInfo` / `coreCheckUpdates` / `coreUpgrade` / `coreCancelUpgrade` / `coreRollback`；
  默认随包版本；升级中显示进度与取消；完成后提示是否需要重启。
- **后台组件（Tun helper）**：`tunHelperInfo` / `tunHelperPrepare` / `tunHelperRestart`；
  显示已启用 / 待批准 / 未注册 / 不支持；授权未完成时说明去系统设置。
- **打开日志**：`openLogDir`；不接收路径参数。
- **复制诊断信息**：复制当前状态，不含 Key。
- 仅开发构建：TUN 诊断（`tunProbe`）与「重新运行引导」。

### 4.4 版本与更新

- `appVersion` 显示 App 版本；`app_update_status` / `app_update_check` / `app_update_install` 驱动检查、下载与安装。
- 下载完成提示重启；不自动重启。进度与就绪走 `app-update-progress` / `app-update-ready` / `app-update-failed`。

## 5. 持久化模型

| 存储 | 内容 |
|---|---|
| 后端 `settings` 表 | 语言档位、本地代理端口、用户地区、AI 服务商列表与当前项、节点刷新间隔与三类开关、公开节点同意、问题报告域名偏好、订阅相关设置 |
| `secrets.enc` | AI Key（`provider:<id>`）、订阅 URL、节点密码等 |
| 每套全局配置 | 接管方式、流量范围、布局与当前节点 |
| `localStorage` | 右栏开合与版式版本、左栏/助手宽度、首启跳过、是否连接过、邀请码「不再提示」 |
| 云端账户 | 余额、账单、订阅、服务器 |

- 读设置不写库；缺失或非法值回落默认（语言 `system`、端口 7890、间隔 360 分钟）。
- 前端不硬编码默认端口，使用 Host 返回的 `defaultPort`。

## 6. 失败路径

- 分区读取失败：行内显示「读取失败」与重试，不伪装成默认值。
- 模式/范围切换失败：保持原值并就地提示；不静默改库。
- 端口保存失败：保留原端口并提示；连接时按实际端口显示。
- 同步失败：按类显示失败或跳过原因；不删已有节点。
- 语言保存失败：保持原语言。
- 重置/修复失败：逐项显示失败步骤与下一步，不阻塞关闭弹层。
- 运行时检查失败：按「继续用随包版本」处理，不提供缓存升级结果。

## 7. 关键不变量

1. 设置行只显示一个事实；可复制的值就地复制。
2. 端口行只在 Proxy 模式出现；Tun 模式不显示端口。
3. 不提供每行「问 AI」；只有右上角统一咨询入口。
4. 界面不出现实现词：用 Proxy/Tun、智能/全局。
5. 默认值由 Host 提供；前端不硬编码端口等默认值。
6. 危险操作必须就地确认，确认文案说明影响范围。
7. 设置修改不打断正在进行的连接、下载或升级，除非操作本身要求（如切模式、重置网络）。
