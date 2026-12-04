# 观测与自愈：评审结论与验收清单

> 日期：2026-12-01
> 评审：Vera（代码与流程）、Clara（过度设计 / 不可能场景）
> 所审版本：基线 `99adc3e` + 修复 `d53cd39`
> 相关：`agent/docs/agent-health.md`、`agent/docs/agent-modules.md`（模块 9）、`docs/design/node-agent-mcp.md`

---

## 1. 结论

- **P0/P1：无。** 代码侧可收尾。
- **两条 P2，已修：**
  1. **`logging` 一个键两套失败，成功路径互相清账**：`failing`（写）与 `rotate_failing`（轮转）各自调用 `record_success` 清整行。轮转持续失败时，只要出现一次写失败再恢复，整行变绿，此后轮转失败永久不可见。现在成功只在另一义也绿时才清行。
  2. **确定性失败静默无限挂起**：`state.json` 读不了时启动循环永远等待，MCP 不绑定、`get_status` 不可达、systemd 认为进程健康。现在等待上限 10 分钟后记 error 并退出，由 systemd 接手；unit 同时补 `StartLimitIntervalSec=300` / `StartLimitBurst=5`，让快速崩溃循环进入 `failed`。
- **复核后 P2（Clara）：** 日志失败段的「最近失败」时间冻结在第一条。新增 `Health::touch_failure`，重复失败只前移 `last_at` / `last_failure_at`，不涨 `count` / `total`、不改写错误原文。
- **Clara：无过度设计。** 15 键 × 6 字段（`enroll` 为入网模块后补）、轮转五条边界、五套脱敏规则、`TeeWriter` 按行缓冲、收尾 10 秒窗口、`supervise_mcp` 均判定值得保留；WatchdogSec 明确判定暂不需要。
- 结论：观测与自愈模块可进入面板重设计阶段；剩余三条 P3 见 §4。

## 2. 本轮改动（`d53cd39`）

| 文件 | 内容 |
|---|---|
| `agent/src/logging.rs` | `note_write` / `note_rotation` 两义守卫，成功只清自己那半边；重复失败走 `touch_failure`；`rotate()` 重新 open 失败先打印已收集的问题；`TeeWriter` 锁毒化改 `into_inner`（不再静默停写） |
| `agent/src/health.rs` | 新增 `touch_failure`（只前移失败时间、不建行不改计数）；三处锁改 `into_inner` |
| `agent/src/agent.rs` | `load_state_or_wait` 返回 `Result`，超过 `STATE_READ_LIMIT=600s` 记 error 后由 `run()` 传播为非零退出；SIGTERM 收尾注释更正为「超时只约束外层等待，同步 save 仍可能被设备 hang 拖住」 |
| `cloudflare/control-plane/src/cloud_init.ts` | agent unit `[Unit]` 加 `StartLimitIntervalSec=300` / `StartLimitBurst=5`，注释写明与 10 分钟等待的取舍 |
| `cloudflare/control-plane/test/cloud_init.test.ts` | 两条断言钉住启动限制 |
| 文档 | `agent-health.md` §4.5 补 `logging` 两义与 `count` 口径；`agent-modules.md` 模块 9 补状态等待上限与 unit 启动限制 |

## 3. 评审中修掉的问题

| 级别 | 问题 | 修法 |
|---|---|---|
| P2 | `logging` 跨义清账 → 永久假绿 | 两义各持标记；成功只在另一义也绿时清行；四条组合均有测试 |
| P2 | 状态文件读不到时无限静默挂起 | 10 分钟上限后返回 `Err` 退出；unit 加启动限制；超时测试可注入 |
| P2（Clara） | 失败段的「最近失败」冻结在第一条 | `touch_failure` 只前移时间；重复失败不涨计数、不改原文 |
| P3 | `TeeWriter` 锁毒化静默停写 | `PoisonError::into_inner` |
| P3 | `Health` 三处 `unwrap` 与其它模块口径不一致 | 改 `into_inner` |
| P3 | `rotate()` 重开失败时已收集的问题不打印 | 先打印再返回 |

## 4. 已知边界

- **10 分钟等待 + StartLimit 是有意取舍**：等待远长于 300 秒窗口，所以持续性状态文件错误表现为「每 10 分钟退出一次」，不会命中 StartLimit；只有秒级崩溃循环才会进入 `failed`。不要为了触发 StartLimit 缩短等待。
- **单元进入 `failed` 后不会自愈**：需要人工在 console `systemctl reset-failed veyl-agent`（或重建）。`failed` 状态的可见性依赖控制台或外部观测，agent 自身已无法回答。
- **重开失败归因到写失败**：`rotate()` 重新 open 失败时不会写一条 `rotate:`，随后的写失败会以 `write:` 记录同一行——能看到坏了，但原因文本指向写入。属可接受的近似。
- **`touch_failure` 在失败段内每行一次锁**：只在已经失败时发生，正常路径零成本；一次事故的计数仍是 1（失败段数），时间保持最新。
- **`logging` 的 `count` 是失败段数，不是连续失败次数**：`agent-health.md` §4.5 已写明。
- **`eprintln!` 未随健康行一起去抖**：持续故障时 journald 每行再多一两行。
- **`logging` 行在 `log.file: null`（开发模式）时既无成功也无失败**：面板显示「尚无成功记录」，不说明文件日志被关闭。
- **`supervise_mcp` 分支退出前不做计量收尾**：最多丢一个上报窗口，计量层的累计计数可补。
- **WatchdogSec 未启用**：需要 `Type=notify` + sd_notify；现有卡点都有上限（nft 30s、下载 300s、控制面请求 20s 等），出现真实卡死事故再上。
- **脱敏只认 snake_case 键名**：`password: x`、camelCase、`x-auth-token` 不匹配；令牌有 `agt_`/`enr_` 前缀兜底，属纵深防御缺口。
- **就绪文件 `/run/veyl-agent/ready` 的两处字面量**（agent 与 cloud-init）各自维护：不一致时 cloud-init 60 秒后以 `stage=ready` 失败并销毁实例，响亮且可重建。
- **`get_status` 暂未增加**：已安装 sing-box 版本、`log.file`、持久化启动次数——留待面板重设计阶段。

## 5. 真机验收清单（延后统一执行）

1. **正常停止**：`systemctl stop veyl-agent`，确认计量最终落盘、`counter_last` 与冻结报告完整；再 `kill -9`，确认最多丢一个 300 秒窗口且重启后计数器补齐。
2. **安装期重启**：cloud-init 安装过程中硬杀 agent，确认下次启动收敛、不重复消费入网 token。
3. **状态文件不可读**：`chmod 000 /var/lib/veyl-agent/state.json` 后重启。确认单元 active、32100 不监听、无 ready；10 分钟后进程退出、systemd 重启，日志有明确 error；连续命中限制后单元 `failed`，console 执行 `systemctl reset-failed` 可再起。
4. **快速崩溃循环**：用一个 startup panic 桩验证 300 秒窗口内 5 次后单元 `failed`，并观察 journal 增速。
5. **磁盘满与轮转**：`fallocate` 填满磁盘，制造写失败；把 `agent.log.1` 换成非空目录制造轮转失败。确认两义分别记账、互不清账；两者都恢复后行才转绿。
6. **脱敏**：真实轮换后 `grep` 日志与 `get_status.last_error`，确认没有密码、token、`agt_`/`enr_` 原文。
7. **时钟偏差**：节点时钟快/慢各 5 分钟，确认票的拒绝归因正确、`get_status.now` 能解释差异。
8. **重启后的面板**：`systemctl restart` 后立刻查看健康页，确认零值行渲染为「尚无成功记录」而不是绿色。
9. **失败段语义**：人为制造写失败，连续多行后确认 `count` 仍为 1、`last_failure_at` 持续前移、`last_error` 保留首条原因。
10. **开发模式**：`log.file: null` 启动，确认健康页对 `logging` 的展示含义。
11. **启动期信号**：启动过程中发送 SIGTERM，确认进程正常退出（启动期尚未安装信号处理，按默认动作终止）。

## 6. 观测口径

健康表现为 15 键（观测与自愈批未新增；`enroll` 由入网模块后补）。`logging` 一行同时表达「文件写入」与「轮转」两类失败：

| 字段 | 含义 |
|---|---|
| `count` | 当前失败段数（两类失败各算一段），非连续行数 |
| `last_ok_at` | 最近一次两类都成功 |
| `total` | 进程内累计失败段数 |
| `last_failure_at` | 最近一次失败（失败段内持续前移） |
| `last_error` | 失败段第一条原因，`write:` 或 `rotate:` 前缀 |

面板判断「日志正常」应同时看 `last_ok_at` 与 `total`，不能只看 `count == 0`。
