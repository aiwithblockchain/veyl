# 免费节点（Veyl 试用 + 公开免费节点）真机验收

> 对应实现：43e0cba / 46259cc / 1462394；设计见 `docs/design/free-node-sources.md` §12。
> 预计 30–40 分钟；标「条件项」的两条依赖上游列表变化，不能随时复现，另有说明。

## 0. 准备

**启动（统一用这条；它会先结束旧实例）**

```bash
bash scripts/dev/tun-dev.sh --kill-existing
```

构建 → 签名 → 装进 `/Applications` → 前台启动；日志在 `build/logs/tun-dev-<时间戳>.log`，下文「日志证据」都在这个文件里搜。

**数据库**：`~/.veyl/veyl.db`（改动前先备份）

```bash
cp ~/.veyl/veyl.db ~/.veyl/veyl.db.bak-$(date +%s)
```

**常用查询**

```bash
sqlite3 ~/.veyl/veyl.db "select count(*) from configs;"
sqlite3 ~/.veyl/veyl.db "select count(*) from nodes where source='community';"
sqlite3 ~/.veyl/veyl.db "select value from settings where key='community_nodes_consent';"
sqlite3 ~/.veyl/veyl.db "select value from settings where key='community_nodes_cache';"
sqlite3 ~/.veyl/veyl.db "select value from settings where key='server_sync_interval_minutes';"
```

**重置成「从未同意」的干净状态**（只在需要重走首次同意时做）

```bash
sqlite3 ~/.veyl/veyl.db "delete from settings where key in ('community_nodes_consent','community_nodes_cache'); delete from config_nodes where node_id in (select id from nodes where source='community'); delete from nodes where source='community';"
```

**判定基线**：当前上游快照 ss 节点 219 条，可导入 186 条（弱算法被跳过 33 条）；`urltest/selector/direct` 等组条目不计入跳过。

---

## 1. 同意与首次导入

### A1 未同意：零网络请求
1. 按上面重置成未同意，重启 App。
2. 等待 2 分钟（后台循环醒来一轮）。
3. 检索日志：不应出现 `公开节点手动刷新`、`公开节点刷新：state=`、`公开节点解析完成`；调试行 `节点刷新本轮` 里 `community_consented=false`。

**预期**：公开组仍是警告 + 「确认使用」；没有任何对 radarhub.top 的请求记录。

### A2 点「确认使用」
1. 节点卡 → `免费节点` → `公开免费节点`，点「确认使用」。
2. 等提示消失。

**预期**：出现节点行；组标题写 `公开免费节点（N）`，右侧显示 `刚刚`；标签计数 = 试用 + 公开。
**日志证据**：`公开节点解析完成：nodes=186 skipped=33 unsupported_method=33`（计数以当时上游为准，skipped 只应包含 `unsupported_method` / `unsupported_scheme` 这类协议原因，**不含** urltest/selector/direct），随后 `公开节点手动刷新结束：state=updated ...`。
**数据库**：`nodes where source='community'` = 186；`configs` 恒为 1。

### A3 同址不同密两条都在
```bash
sqlite3 ~/.veyl/veyl.db "select name,server,port from nodes where source='community' and server='130.49.189.158' and port=43558;"
```
**预期**：两行（Albania 01 / 02 这类），没有被并成一条。

### A4 单配置不变量
整个验收期间反复执行 `select count(*) from configs;`，**始终为 1**；导入、刷新、撤销都不新建或切换配置。

### A5 免费标签的分组视觉
1. 打开 `免费节点` 标签（未同意公开节点时）。
2. 看两组标题、界限与「确认使用」。

**预期**：`Veyl 试用` 与 `公开免费节点` 之间有一条清楚的分隔线（比行分隔重一档），上方有留白；
Veyl 试用组有行时标题写 `Veyl 试用（N）`，右侧写 `剩 X 天`（不到 1 天写 `剩不到 1 天`，
拿不到时间写 `试用中`）；未同意时组内文案
写明「与 Veyl 无关」「对方能看到你访问的网站」「请自行评估后使用」，`确认使用` 是墨色
实心按钮（与顶部连接主按钮同款），不是白底描边。已过期后标题不再写数量与到期时间，
只留组内的 `已过期`。

### A6 添加节点入口只在自定义节点里
1. 看节点卡右上角（任意标签）。
2. 切到 `自定义节点`，看「手动节点」标题行右侧。

**预期**：卡片右上角只有测速（有行时），**没有「+」**；`添加节点` 与 `添加订阅` 并排
出现在「手动节点」标题行右侧；有订阅时 `添加订阅` 移到订阅分组标题行，`添加节点`
仍在手动节点行。`我的服务器` / `免费节点` 标签里都没有添加入口。

### A7 公开组的「只显示可用」
1. 在公开组点测速，等结果出来（有测通也有测不通）。
2. 勾选组标题右侧的「只显示可用」。

**预期**：列表只剩测通的节点，未测与测不通都消失；取消勾选后全部回来。勾选状态下
点测速仍会测整组——被隐藏的节点也会被重测，测通后重新出现。若没有一个测通，组内
给「还没有测通的节点，先点测速，或者取消「只显示可用」。」，不是空白列表。
正在用的公开节点被过滤藏起来时，点状态行里的节点名会自动取消过滤并定位到该行。

### A8 已开启后的风险提示
1. 在公开组点「确认使用」，等节点出现。
2. 看组标题下方。

**预期**：常驻一行品红小字「网上公开免费节点，风险与 Veyl 无关。」；撤销后回到警告 +
「确认使用」，这行消失。

---

## 2. 刷新与调度

### B1 二次刷新同内容
1. 设置 → `节点刷新` → 点「立即刷新」（或组内重试入口）。
2. 查日志。

**预期**：`公开节点手动刷新结束：state=unchanged`；节点表 `updated_at` 不变（抽查一条）。
**数据库**：`community_nodes_cache` 的 `checked_at` 更新，`content_sha256` 不变。

### B2 档位与默认值
1. 设置 → `节点刷新`，展开档位下拉。

**预期**：六个选项 `手动 / 2 / 4 / 6 / 10 / 24 小时`，默认 6 小时；没有 30 分 / 1 时 / 8 时。
**数据库**：选完 2 小时后 `server_sync_interval_minutes` = `120`；重启后仍是 2 小时。

### B3 手动档不自动刷新
1. 档位选「手动」。
2. 重启 App，等 3 分钟。

**预期**：日志只有启动那一轮可能触发一次公开节点检查（距上次成功不足 6 小时则连这一次也没有）；之后每分钟的 `节点刷新本轮` 里不再出现刷新动作。种子同理。

### B4 启动闸门
1. 档位选 6 小时，确保刚刷新成功过（B1）。
2. 退出并重启 App。

**预期**：日志**没有**新的 `公开节点刷新` 行（距上次成功不足 6 小时）；`节点刷新本轮 community_due=false`。
3. 把系统时间或 `checked_at` 改早（或等 6 小时）再重启：应出现一次刷新。

### B5 手动「立即刷新」的三种前提
- 已登录（我的服务器有账号）+ 试用未过期 + 已同意：三类都刷新，任一失败只在行内标出对应项。
- 未登录 + 试用过期 + 已同意：只刷公开节点；不弹登录。
- 全都没有（未登录、试用过期、未同意）：显示「暂无可刷新内容」，结果不报错。
**日志证据**：`公开节点手动刷新开始：interval_minutes=...` 与结束行成对出现；跳过时不出现。

### B6 设置页的跳过原因
1. 公开组已开启，且上次成功更新不到一个间隔（例如 1 小时前、档位 6 小时）。
2. 打开 设置 → 连接，看最近一轮的逐类行（可能是页面打开前的定时轮）。

**预期**：公开免费节点一行写「已跳过（还没到刷新时间）」，不是空白「已跳过」；订阅关闭
写「已跳过（已关闭）」，开着但没订阅写「已跳过（还没有启用的订阅）」。点「立即同步」
会强制刷新公开组，结果变为「已是最新」或有更新。

---

## 3. 撤销与隧道

### C1 正连着公开节点时关闭
1. 在 `公开免费节点` 里选一个节点并连接（Proxy 模式）。
2. 组标题右侧「关闭」→ 二次确认。

**预期**：界面回到未连接；组内回到警告 + 「确认使用」；节点行立即消失。
**日志证据**：先有服务的 `断开：模式=...` 与 `断开完成`，再有 `公开节点已撤销：removed=186`。
**数据库**：community 节点数 0，`config_nodes` 无残留，consent 键被删或为 `0`。

### C2 撤销后重启不再刷新
1. C1 之后重启 App，等 3 分钟。

**预期**：组内仍是「确认使用」空态；日志无公开节点请求。

### C3（条件项）刷新把正在使用的节点删掉
上游列表变化时才能触发：正在用的公开节点在新列表里消失。
**预期**：隧道保持（不会自己断），连接区显示「配置已变更，请重新连接」；重连后落到回落节点。后台定时刷新触发时也应有这条提示，但**没有**「已换成 X」弹窗。

### C4（条件项）整批改名不误报
上游整批改名时：节点 id 不变、名称更新；正在用其中一个时**不出现**「配置已变更」。
**日志证据**：`community_refreshed` 事件的 `changed_node_ids` 为空但仍发事件（界面名称会刷）；手动刷新结果为 `state=updated`、`added=0 removed=0`。

---

## 4. 试用与自定义导入

### D1 试用过期
1. 把本地试用强制改成已过期（无界面入口，直接改库；先按 §0 备份）：

```bash
sqlite3 ~/.veyl/veyl.db "update trial_state set started_at = (strftime('%s','now')-8*86400)*1000, ended_at = NULL where id = 1;"
```

   （反向重置：`delete from trial_state;` 等于试用重新计时。）
2. 重启 App，打开 `免费节点` 标签。

**预期**：标签仍在；`Veyl 试用` 组只剩标题与「已过期」（标题右侧不再显示数量与倒计时），**不出现**卡级「这条配置没有节点了」；`公开免费节点` 组不受影响，仍可刷新。后台清理删掉 `source='seed'` 行后组标题仍在，不闪。

### D2 自定义导入 sing-box：完整配置
1. 自定义节点 → 粘贴下面这份完整配置（带 `inbounds` / `route` / `dns`，ss 与 hysteria2 混排）：

```json
{
  "inbounds": [{ "type": "mixed", "listen": "127.0.0.1", "listen_port": 7890 }],
  "outbounds": [
    { "type": "shadowsocks", "tag": "ss-ok", "server": "198.51.100.8", "server_port": 8388, "method": "aes-256-gcm", "password": "test-pw" },
    { "type": "hysteria2", "tag": "hy2", "server": "198.51.100.9", "server_port": 443, "password": "x" },
    { "type": "direct", "tag": "direct" }
  ],
  "route": { "final": "ss-ok" },
  "dns": { "servers": [{ "address": "1.1.1.1" }] }
}
```

2. 确认导入。

**预期**：ss 节点 `ss-ok` 入池并切到「自定义节点」；hysteria2 记为跳过；`direct` 不计入跳过；`inbounds`/`route`/`dns` 不执行、不报错。
**日志/提示**：导入结果为「导入 1 条、跳过 1 条」。

### D3 自定义导入 sing-box：只有组条目
1. 粘贴一份只含 `urltest` / `selector` 的配置。

**预期**：提示「配置文件里没有可用的 Shadowsocks 节点」，**不是**「不是订阅」；跳过列表为空（组条目静默忽略）。

### D4 导入名称超长
1. 粘贴一条 ss 节点，名称给 80 个字符。

**预期**：导入成功，列表里名称显示为截断后的 64 个字符（不报「导入失败」）。

---

## 5. 结果记录

逐条记录：通过 / 不通过 / 未执行（条件项），不通过时附日志时间点与 `~/.veyl/veyl.db` 查询结果。完成后回填到设计文档 §12 的勾选状态。
