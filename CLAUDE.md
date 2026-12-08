# Veyl 项目约定

## 启动开发版

两条路，按要测什么选。

**日常调界面与提示词（热更新，无 TUN）**

```bash
bash scripts/dev/dev-with-log.sh      # 或 npm run app:dev（多一层日志归档）
```

走 `tauri dev`：前端热更新、Rust 改动自动重编重启，不签名、不安装。**TUN 不可用**（SMAppService 只认已签名 `.app`），连接测试用 Proxy 模式。提示词：`product.md` / `faq.md` 可以放到 `~/.veyl-dev/prompts/override/<lang>/` 再重启应用，不必重编；`system.md` / `kickoff.md` 编进二进制，改完要触发 Rust 重编（例如 `touch src-tauri/src/main.rs`）。

**测 TUN、签名与安装包形态（完整链路）**

```bash
bash scripts/dev/tun-dev.sh --kill-existing
```

先结束旧实例，再构建 → 签名 → 装进 `/Applications` → 前台启动；日志在 `build/logs/tun-dev-<时间戳>.log`。

不要直接 `npm run tauri dev`：没有日志归档。两条路共用 `~/.veyl-dev` 数据目录（debug/dev-channel 构建）；正式 release 包用 `~/.veyl`，两者互不影响，但同一时刻只能跑一个实例。

从旧的共用目录升级：先退出 App，并停掉后台组件（`sudo launchctl bootout system/com.veyl.helper`、`launchctl bootout gui/$(id -u)/com.veyl.proxyguard`，没加载会报错，忽略即可），再 `mv ~/.veyl ~/.veyl-dev`；确认 `~/.veyl` 没有被后台组件以 root 重建，再启动。正式包会新建干净的 `~/.veyl`。

## 评审

- **涉及金额的改动必须做单位换算核对**：文档里任何「X 分（$Y）」都要满足 `X = Y × 100`；对外承诺的金额（界面文案）必须有测试钉住，配置与文案两侧互相校验。2026-12-02 曾把 300 分当成 $0.30（实际是 $3.00），设计、配置、测试一起错，直到真机付款才暴露。
- 功能全部落地后，要再做一次**端到端流程走查 + 跨层契约核对**（界面 → Host → 契约 → 控制面 → 账本），不能只靠每批的局部评审。
- 发 `dev-channel` 包前必须跑 `cargo test --manifest-path src-tauri/Cargo.toml --release --features dev-channel --lib veyl_paths::tests::the_helper_crate_sees_the_same_channel -- --exact`：它钉住 dev-channel feature 是否透传到 `veyl-tun` 的数据目录（debug 构建会被 `debug_assertions` 掩盖）。`scripts/release/build-macos-updater.sh` 已把它设成 dev-channel 发布门禁。

## 分流直连清单

国内可直连、但经节点出口会被对方拒绝的境外主机（Apple 账号这一类），记在 `src-tauri/resources/rules/direct-exceptions.json` 的 `regions.cn`——**加主机改这个文件，不改代码**。纳入判据（实测例外、随链路纳入、经机房出口被判异常三类）和实测要求见 `docs/contracts/routing.md` §3.8；清单缺失或损坏时退空清单并打 warn，不阻断连接。

## 给子会话派活

**一次只给一个子会话一个批次，不要塞整块功能。** 这条对所有会话生效——协调会话、PM、评审会话派单时都按它执行。

- 一批 = 一个能独立评审、能独立验证的改动，通常 **2–4 个文件**；超过就先拆，剩下的等这批评审通过再给。
- 按文件边界切，两个会话不要碰同一批文件；按阶段拆的（核心逻辑 → 接线 → 契约 → 界面），每段交付、评审完再给下一段。
- **每个阶段都要走完整闭环**：交付 → review → 按 review 改 → 再开下一批。不要一次性把一个模块的全部改动交给同一个会话。
- 派单里必须写清三件事：改哪些文件、验收怎么判定、什么不要动（不 commit、不跑构建、不启动 App）。
- **为什么**：一个会话任务过多时，最容易漏字段、漏测试、方向跑偏，而且一次评审根本看不完，返工成本远高于多派一轮。
