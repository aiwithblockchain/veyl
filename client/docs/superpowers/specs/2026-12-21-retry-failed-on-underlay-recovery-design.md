> 日期：2026-12-21　范围：CLI（`client/pc`）。**本文只写设计，不含任何代码改动。**
> 本稿是第三版：第一版按评审三条必须改与三条小项改过（原稿一处验收日志串是**编的**、全库不存在，已换真实串）；第二版由评审件 `2026-12-21-retry-failed-on-underlay-recovery-review.md` 定案——§3 **不加轮级守卫**、§4 **加一颗不起 HTTP 桩的端到端钉子**。清单随之锁定。
> 所有 `file:line` 按当前工作树核过；写成代码前仍需各自复核。

# 设计：底层链路恢复后补刷失败的订阅

## 0. 这批要解决什么（先判值不值得动）

**现状（已覆盖的部分）**：`autosync::retry_failed`（`autosync.rs:52`）只挂在「未连接 → 已连接」那条边（`lib.rs:104-118`，判据是 `snapshot.state == Connected` 且 `was_connected` 由 false→true，延迟 5 秒执行）。启动时没网 → 订阅刷失败 → 用户连上 → 5 秒后补刷，这条路径已经 work。

**缺口**：**连接状态没有离开 `Connected`** 时网络死而复生 → 没有边沿 → 那条 `Failed` 的订阅要一直等到 60 分钟轮（`AUTO_SYNC_INTERVAL = 3600s`，`autosync.rs:16`）或用户手动刷新。两种形态都落在这里：睡眠唤醒后网卡回来、醒着时 Wi-Fi 断又回。

**与 12-19 那轮故障的关系（正面回答）**：那一轮是 DarkWake 时网卡没就绪，`0d168cff` 已把它判成 `WakeHealth::UnderlayDown` 并选择「不处置」（`wake.rs:110`）——**那轮的问题是「无谓地拆掉隧道」，已经修完，不属本批**。本批买到的只是「链路回来后，失败的订阅多久能自愈」：从「最坏 60 分钟」缩到「链路回来 + 收尾延迟」。

**两个场景的差别（这是值不值得的分界线）**：

- **A. 睡眠 + 断网恢复**：边沿出现在**唤醒之后**，起点能被 `wake.rs` 的墙钟跳跃（`WAKE_GAP = 60s`，`wake.rs:15`）观察到；用户多半在场，一开屏就看到那行陈旧提示。
- **B. 醒着长时间无网后恢复**：边沿出现在**网络变化**那一刻，wake ticker 观察不到（它只认墙钟跳跃）；要覆盖它必须有一条常驻的周期判据。

**结论：本批是体验优化，不是必需项。** 建议取向：**只在 A 上做**（窄、无常驻判据、成本有界）；B 若要，另开一批、并重新判必需性。若评审认为「A 也不值」——这批整批不做，一行代码不改。**请评审在此处先表态，再往下读实现细节。**

**口径修正（评审小项一）**：本批承诺的自愈时间从**判定 `UnderlayDown` 那一刻**起算（不是从唤醒那刻）。从唤醒到那刻还要先走完 `probe_after_wake` 对**节点**的三次探测与退避（`WAKE_BACKOFF = [0s, 4s, 10s]`，`connection.rs:46-49`；循环在 `:1898-1914`，跨约 14 秒，不含每次探测自身的超时），之后才是那次直连出口探测。所以「唤醒后多久自愈」≈ 14 秒 + 一次探测 + 收尾 5 秒 + 观察窗口内首次探通（≤10 秒）。

## 1. 触发源

**为什么不用 `Connected` 边沿**：在这两个目标形态里它的触发次数是 **0**。`0d168cff` 的取向就是「底层不通时不拆隧道」，所以底层死掉再回来整个过程里，状态机一直停在 `Connected`，边沿不出现。（对「启动时就没网」那个形态它够用，而那正是现有 `retry_failed` 的职责。）

**为什么也不新加一条「通用可达性判据」**：那会多出一条与唤醒探针并存、口径可能不一致的判据，两套失败语义要各自维护。

**建议：把 `UnderlayDown` 的处置从「测一次、不通就记日志」延展成「接着测到通为止的一次性观察」**，复用同一条判据、同一套语义：

- 判据不变：内核**直连出口**的延时探测（tag 由 `wake::underlay_tag` → `assemble::direct_tag` 从「被连的那套配置」解析，`wake.rs:52`；探不通＝不通）。原实现里这次探测在节点三次探测**之后**、只做一次（`connection.rs:1920-1925`），不参与 `WAKE_BACKOFF`。
- **它不是「又一条判据」的理由**：判据本身一个字不改，改的是**观察的时间跨度**——原来是那个点上测一次，现在是在「测到不通」之后继续按固定间隔重测，直到探通或有上限。同一条线从「一个点」变成「一段」，不是新增一条线。
- 起点窄：**只在唤醒后首测为 `UnderlayDown` 时**进入观察；探通立刻退出并补刷。所以它对 B 场景依旧不覆盖——与 §0 的取舍一致，写在这里防误读。
- 不进这条路径的情形之一：直连出口通、只有节点死（`AllNodesDown`）——那不是底层没起来，补刷也治不了死节点，照旧由 `0d168cff` 的断开分支负责。
- **不进这条路径的情形之二（评审小项三）**：配置里**没有直连出口**时 `underlay_tag` 返回 `None`（`wake.rs:60-61`，测试 `:342`／`:352`），`probe_after_wake` 永远不会返回 `UnderlayDown`（`if let Some(underlay)`）。**这类配置的失败订阅不在本批覆盖范围内**——真机验收不要按「所有失败订阅都该自愈」判。
- **观察循环的两条守卫（评审小项二）**：① `state.shutdown_started`（ticker 循环里已有先例，`wake.rs:78-83`）；② `same_connection`（还在探活开始时那一条连接，`wake.rs:155-160`）——配置换了或断开了就退出观察。补刷本身与连接无关（不是正确性问题），但退出条件要写明。

## 2. 为什么（不）碰 `commands.rs` 的生产代码

**本批建议不碰 `commands.rs` 的生产代码，理由是「没有必须碰它的东西」**：

- 入口是现成的：`autosync::retry_failed`（`autosync.rs:52`），不需要新的 `#[tauri::command]`。
- 落盘与推前端也是现成的：补刷走 `sync_matching` → `crate::commands::refresh`（`autosync.rs:81`），状态由 `mark_sync`（`commands.rs:589`）写入、由 `emit_sync`（`commands.rs:811`）推给前端——**界面无需新增字段**。
- 观察循环是后端自己的节拍，不产生新事件。

**第二轮评审已定案 §3 不加轮级守卫，所以这个例外不存在**：`state.rs` 与 `commands.rs` 都不进本批——`commands.rs` 一个字符都不动（生产代码与测试夹具都不动）。

若评审要求「补刷这个动作对用户可见或可手动触发」，那是**另一批**：加命令入口或加新事件，都会碰生产代码；本设计不含它。这也把我先前预告里说「可能碰 `commands.rs`」的准确口径写明——**当时我没有设计，那句话不成立**。

## 3. 补刷口径

- **只刷 `SyncState::Failed`**（沿用 `should_retry`，`autosync.rs:56-58`）。
- **不刷 `Unauthorized`**：它的语义是令牌失效，`should_auto_sync` 已明确把它排除在自动刷新之外（`autosync.rs:22-25`），补刷只会再吃一次 401。`Never`（文件来源）与 `Ok` 同样不刷。
- 仍然「只刷失败的，不顺手刷健康的」：与 `retry_failed` 的注释同一理由（刚恢复时路由/DNS 还在收尾，刷健康的反而可能把一条好订阅写成 `Failed`）。补刷前保留稳定延迟——沿用现有的 5 秒（`lib.rs:115`）。
- **观察窗口**：进入观察后按**固定间隔 10 秒**重测直连出口，**总时长上限 5 分钟**（即最多 30 次），超限退出、只记一行日志，交给 60 分钟轮。理由：唤醒后网卡就绪实测在几十秒内（03:55 那轮约 20 秒），5 分钟远超它；上限的作用是「一直没网时不无限重试」。**不做指数退避**——这里的重试不打扰任何人，固定间隔更好读、更好测。
- **补刷本身不设重试**：每条边沿触发一次 `retry_failed`（内部仍是串行的 `sync_matching`），这次失败就等下一次边沿或 60 分钟轮，避免「失败→立刻再试」的紧循环。
- **与 60 分钟轮的关系：两条独立，不并轨**（沿用现状）。串行由 `sync_matching` 保证。
- **与 60 分钟轮可能重叠（第二轮评审定案：不加机制）**：现状没有轮级守卫——`sync_matching`（`autosync.rs:60-104`）没有任何跨实例标志，`state.sync_lock`（`state.rs:30`，已是 `pub`）是**每次 refresh 内部**的串行锁（`commands.rs:401/511/753`），不是「整轮」标志。所以观察触发的 `retry_failed` 可能与正在跑的 60 分钟轮重叠：**同一条订阅会被刷两次（串行执行、结果相同），本批不做轮级去重。**
  - 重叠后果已在评审核过：`refresh` 全程持 `sync_lock`（`commands.rs:401`），两次刷新完全串行化；第二次只是重复拉取同一份订阅、写出相同内容、多发一次事件与日志——**无正确性问题、无并发**。
  - 不做变体 1（`AppState` 加轮级标志）：为抑制「一次罕见的重复拉取」，要往生产 `AppState` 加一个常驻字段、还得碰 `commands.rs` 的测试字面量（`:2175`／`:2888` 两处 `AppState {` 字面量）——代价不对称。
  - 不做变体 2（观察触发前 `sync_lock.try_lock()` 判忙即跳过）：补刷**每条边沿只触发一次**，跳过了就要等下一小时，恰好削掉本批想买的「早自愈」；且它只到「逐次 refresh」级，不是整轮原子。

## 4. 钉子与验收

**测试怎么写出来（评审必须改 3）**：

- **不用真实等待**：沿用仓库已有的「**毫秒级可注入间隔**」缝（`connection.rs:157-160` 的 `ready_interval` / `connect_probe_retry`，测试里用 `:284` 的 `from_millis(20)`），把观察间隔与上限做成注入参数，测试喂毫秒级。**因此不需要 tokio 的 `start_paused` / `time::pause`，也不必给 tokio 打开 `test-util`**（`Cargo.toml:75` 当前没有该特性，不动它），测试仍是 `#[tokio::test]` 那套，与 `commands.rs` 里的 `multi_thread` 那批不冲突。
- **探测替身：把观察抽成自由函数，装三样注入件**——交付形态是 `watch_underlay_recovery(WatchHooks { should_continue, probe, retry }, UnderlayWatch { interval, limit, settle })`。`probe`／`retry` 之外**多一个 `should_continue`**（守卫也必须可注入，否则「守卫为假就不开窗口」与「连接已换就退出」两条钉不住）；这条多出来的缝第三轮评审已接受。钉子直接喂脚本化的「不通…不通…通」序列，不需要真 Connection，也**不需要把 `connection.rs:3903/3924` 那套桩搬出来**。
- **HTTP 桩：本批不需要，端到端钉子也不用桩**。观察循环的钉子只断言「注入的 retry 在探通的那一拍被调用一次、不通时不被调用」；`retry_failed` 本身「只刷 Failed」另由 `only_failed_profiles_are_retried_after_connecting`（`autosync.rs:151`）这类纯函数钉子覆盖。评审第二轮指定要的那颗端到端钉子走**缺本地密钥**的路径，而那条路径不联网（见下面钉子清单）——**所以既不起 HTTP 桩，也不必碰 `commands.rs` 测试模块里私有的 `serve`（`:1688`）**。
- **抽缝对文件清单的影响**：缝写在 `wake.rs`（自由函数）内，`retry_failed`／`sync_matching` 的泛型化在 `autosync.rs` 内——**清单锁定 3 个**（见 §5）。

钉子（`#[tokio::test]`）：

- `a_failed_refresh_is_retried_once_the_underlay_comes_back`——脚本化序列「不通…通」，注入的 retry 在探通那一拍被调用一次；
- `the_underlay_watcher_does_not_start_when_nothing_failed`——没有 `Failed` 配置时不进入观察（不产生任何探测）；
- `an_unauthorized_profile_is_not_retried_by_the_underlay_edge`——`Unauthorized` 不参与补刷；
- `the_watcher_gives_up_after_its_window`——窗口到顶退出、只记日志、不补刷；
- `the_watcher_stops_when_the_connection_changes`——`same_connection` 不再成立即退出（§1 守卫二）；
- **第一版列过、交付里没有的 `a_reachable_underlay_never_enters_the_watch`，记账在这儿**：删它不是漏做，是它由构造保证、不需要独立钉子——(a) `UnderlayDown` 本身蕴含「直连出口探不通」（`connection.rs:1922` 的 `if let Some(underlay) = underlay` ＋ `is_err()`），所以「首测就通」与「进入观察」互斥；(b) 观察循环在生产里**只有一个调用点**——`wake.rs:189`，就在 `UnderlayDown` 分支内；(c) 上游已有 `connection.rs:3924` 的 `a_reachable_underlay_still_reports_all_nodes_down` 钉住「直连出口通 ⇒ 不判 `UnderlayDown`」。三条合起来，这条不需要单独钉。
- `a_retry_reaches_a_keyless_failed_subscription`（端到端，第二轮评审指定要的那一颗，**不起 HTTP 桩**）——mock app ＋ `AppState::for_tests`（`state.rs:82`）＋ 一条 `Subscription` 来源、**本地读不到链接**的配置（种子 `sync_state = Failed`、`sync_error = None`）；调**真实的** `autosync::retry_failed`；断言 `sync_error` 由 `None` 变 `Some`（可再断言 `自动刷新订阅 profile=… nodes=… state=Failed` 那行）。它钉的是「补刷真的会打到一条订阅上」，与闭包钉子（钉「探通那拍只调一次 retry」）不重叠。
  - 不起桩的理由：缺本地密钥的路径**不联网**——`commands.rs:412-422` 里 `secret_get` 返回 `None` 即 `mark_sync(..., SyncState::Failed, Some("这台机器上读不到这条订阅的链接；重新粘贴一次可恢复"))` 直接返回。
  - 前提一件：`retry_failed` 与 `sync_matching` 要放宽成泛型 runtime（`R: tauri::Runtime`），与既有 `emit_profiles`／`emit_sync`／`profile_refresh`／`profile_set_connect_mode` 同一先例，一行级、仍在 `autosync.rs` 内——**文件清单不变**。
  - **接线那一行怎么办（第二轮评审定案：不补钉子，换两条交换）**：闭包钉子里喂的 `retry` 是**测试自己的闭包**，只证明「探通那拍会调一次传入的 retry」，**证明不了生产调用点传的是 `autosync::retry_failed`**——把它接成 `sync_once` 或接成空操作，闭包钉子照样绿。但补钉子要让那行可注入（给 `on_wake`／`spawn` 的生产签名再加一层参数），与本批「窄、不加机制」冲突；而这条残余的风险就是「接错函数」，一眼可在 diff 里看出。因此换两条：① **那行接线必须是「一行、字面直呼 `crate::autosync::retry_failed`」，不许包一层间接或从别处转发**，可核性交给 diff 评审；② 真机验收加一条定向反例（见下）。

**真机验收（一次「睡眠 + 断网」恢复）——日志串必须是真实存在的（评审必须改 1）**：

- 补刷这条路径上**只有两行日志**：`自动刷新订阅 profile={} nodes={} state={:?}`（`autosync.rs:84`，`Debug` 形态即 `state=Ok`）与 `自动刷新失败 profile={} code={}`（`autosync.rs:94`）。**全库没有「订阅刷新完成」这个串**——原稿那句是我编的，作废。
- **本批内要补的一处改动**：补刷走 `sync_matching` → `commands::refresh`（`autosync.rs:81`），**不经过** `profile_refresh`（`commands.rs:896`），所以 `88810d01` 那四条带 `state`／`error` 的日志（`commands.rs:913-929`）只覆盖**手动**刷新。按现状，软失败的原因在这条路径上永远看不到。改法：把 `autosync.rs:84` 那行改成带状态与原因（`updated.sync_error` 在 `Ok` 分支现成可取，`mark_sync` 已把原因写进返回的 `Profile`）。这是本批的一部分（`autosync.rs` 本来就在清单里）。
- **日志级别有意分叉（第三轮评审的 nit，写在这儿免得真机验收按 WARN 去找）**：补刷这条路径（`自动刷新订阅 …`）软失败打 **INFO**；手动那条（`88810d01`）软失败打 **WARN**（`commands.rs:912-930` 里 `SyncState::Failed`／`Unauthorized` 走 `log::warn!`）。两条路径不同、级别不同——验收时按 `自动刷新订阅` 这个串找，不要按 WARN 找。
- 验收序列（改后）：`唤醒探活：底层链路未就绪，暂不处置` →（链路回来）→ 新增行「底层链路恢复：补刷失败的订阅」→ `自动刷新订阅 profile=… nodes=… state=Ok`（成功）／`state=Failed` 且带 `error=`（失败）。
- **反例必须不出现**：窗口内不出现成排的重复探测（上限生效）；`唤醒探活：所有节点都不可用` 不因本批多出来；**`自动刷新订阅 …` 只应出现「那次标记为失败的那条订阅」那一行**——出现多条、或出现从未失败过的配置 id，就是把接线接成了 `sync_once`（那正是 `autosync.rs:50-51` 注释里「刚恢复时刷健康的配置，反而把一条好订阅写成 Failed」的真机 16:30 踩过的坑）。
- 界面：不需要新增元素；`emit_sync` 推的既有事件足以让左栏那行「订阅没能更新」提示消失——这正是你此前问过的「提示不跟恢复走」的同一个点。

## 5. 明确不做的事 + 文件清单

不做：

- 不改唤醒探针的断开策略（`AllNodesDown` 照旧断开，`0d168cff` 的取向不动）；
- 不做 B 场景（醒着长时间无网）的常驻判据——另批，且要重新判必需性；
- 不做 UI 新入口/新提示；
- 不与 60 分钟轮并轨、不给补刷加指数退避；
- 不碰主客户端（那是另一路，交接见 `docs/design/config-connection/2026-12-21-tun-blackhole-handoff.md`）；
- 不给 tokio 加 `test-util`、不引入 `start_paused`；
- 不搬运 `connection.rs` 的测试桩，不在本批新增 HTTP 桩。

文件清单（按 CLAUDE.md「一批 2–4 个文件」）：

1. `client/pc/src-tauri/src/wake.rs`——观察循环抽成自由函数（注入 `probe`／`retry`／间隔／上限）＋两条守卫；
2. `client/pc/src-tauri/src/autosync.rs`——完成行日志带 `state` 与原因（§4）；按 §3 选定的变体加判忙；
3. `client/pc/src-tauri/src/lib.rs`——唤醒探活与 autosync 之间的接线；
4. 测试按 Rust 惯例放各自文件内。

→ **清单锁定：3 个源文件**（`wake.rs`／`autosync.rs`／`lib.rs`，+各自测试，含自由函数的注入缝；`retry_failed`／`sync_matching` 的泛型化也在 `autosync.rs` 内）。§3 不加守卫机制，所以 `state.rs` 与 `commands.rs` 都不进清单——**`commands.rs` 一个字符都不动**。

## 6. 取值清单（均已有定论）

1. 观察间隔与上限（本设计取 10s / 5min）——评审已同意；
2. 窗口超限后是否要留一行**用户可见**的告警——评审已同意「只记日志」；
3. §0 的取向——评审已表态「A 做、B 不做」；若两边用户认为连 A 也不值，整批不做。
4. §3 的轮级守卫——评审第二轮定案：**不加**，重叠后果写实（见 §3）。
5. §4 的端到端钉子——评审第二轮定案：**要，只加一颗**（缺密钥的订阅不联网，不必起桩）。
