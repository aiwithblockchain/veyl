# Veyl 项目约定

## 启动开发版

启动 App 统一用：

```bash
bash scripts/dev/tun-dev.sh --kill-existing
```

它会先结束旧实例，再构建 → 签名 → 装进 `/Applications` → 前台启动；日志在 `build/logs/tun-dev-<时间戳>.log`。不要直接 `npm run tauri dev`：TUN 在裸二进制上不可用（SMAppService 只认已签名 `.app`）。
