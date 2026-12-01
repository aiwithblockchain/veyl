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
