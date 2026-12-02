# Veyl 项目约定

## 启动开发版

两条路，按要测什么选。

**日常调界面与提示词（热更新，无 TUN）**

```bash
bash scripts/dev/dev-with-log.sh      # 或 npm run app:dev（多一层日志归档）
```

走 `tauri dev`：前端热更新、Rust 改动自动重编重启，不签名、不安装。**TUN 不可用**（SMAppService 只认已签名 `.app`），连接测试用 Proxy 模式。提示词：`product.md` / `faq.md` 可以放到 `~/.veyl/prompts/override/<lang>/` 再重启应用，不必重编；`system.md` / `kickoff.md` 编进二进制，改完要触发 Rust 重编（例如 `touch src-tauri/src/main.rs`）。

**测 TUN、签名与安装包形态（完整链路）**

```bash
bash scripts/dev/tun-dev.sh --kill-existing
```

先结束旧实例，再构建 → 签名 → 装进 `/Applications` → 前台启动；日志在 `build/logs/tun-dev-<时间戳>.log`。

不要直接 `npm run tauri dev`：没有日志归档。两条路共用 `~/.veyl` 数据目录，不要同时跑。

## 给子会话派活

**一次只给一个子会话一个批次，不要塞整块功能。** 这条对所有会话生效——协调会话、PM、评审会话派单时都按它执行。

- 一批 = 一个能独立评审、能独立验证的改动，通常 **2–4 个文件**；超过就先拆，剩下的等这批评审通过再给。
- 按文件边界切，两个会话不要碰同一批文件；按阶段拆的（核心逻辑 → 接线 → 契约 → 界面），每段交付、评审完再给下一段。
- **每个阶段都要走完整闭环**：交付 → review → 按 review 改 → 再开下一批。不要一次性把一个模块的全部改动交给同一个会话。
- 派单里必须写清三件事：改哪些文件、验收怎么判定、什么不要动（不 commit、不跑构建、不启动 App）。
- **为什么**：一个会话任务过多时，最容易漏字段、漏测试、方向跑偏，而且一次评审根本看不完，返工成本远高于多派一轮。
