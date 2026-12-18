# veyl-cli Android 0.1.6 发版清单

> 状态：准备中（2026-12-18）。**不打包、不推送**；标 `U` 的项由用户执行。
> 依据：`client/Android/README.md`、`client/Android/scripts/release-android.sh`、上一版 tag `android-v0.1.5` 的发布资产与官网更新提交 `c8d6a0aa`。

## 0. 现状快照（2026-12-18 核对）

| 项 | 状态 |
|---|---|
| Android 版本 | 0.1.6，`client/Android` 五处已改（`package.json`、`package-lock.json`×2、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`src-tauri/tauri.conf.json`） |
| 上一版 | `android-v0.1.5`（2026-12-10），线上官网与 `/dl` 下载均为 0.1.5 |
| 签名凭据 | `~/keys/veyl/veyl-android-release.jks` 存在（600）；keychain 项 `veyl-android-keystore` 存在；证书 SHA-256 `e010e66f…`（CN=Veyl） |
| 本次范围 | Android 0.1.5 之后 main 上的 Android 改动：`2ff67035` 配置条同步状态与 ▾ 展开；`31e57d14`、`c425d768` 配置读取/刷新失败首页提示；`656e3c9a` 同步状态文案；`51af50c5` 反馈邮箱/隐私页迁 dessage.org；`ebd3c11e`、`6a8ed11e` 图标回到轻量母版。`veyl-client-core` 与 Android tunnel 插件无改动 |
| GitHub `android-v0.1.6` | 尚未创建；资产应为 `veyl-cli-0.1.6-android-arm64-v8a.apk`、`veyl-cli-0.1.6-android-armeabi-v7a.apk`、`SHA256SUMS` |
| 官网 | `cloudflare/edge/public/index.html` 与 `en/index.html` 仍 v0.1.5，待构建出 arm64 APK 后更新版本 / 路径 / SHA-256 |
| 发布说明草稿 | `build/packages/release-notes-android-0.1.6.md` |

## 1. 构建（U）

```bash
cd /Users/wesley/ai/veyl
CARGO_BUILD_JOBS=4 GRADLE_OPTS="-Dorg.gradle.workers.max=4" nice -n 5 bash client/Android/scripts/release-android.sh
```

- 前置：工作树只含本次版本号改动（或先提交版本号）；签名凭据走 keychain，脚本不会产出 unsigned 包。
- 产物：`client/Android/dist/android-release/` 下的 `app-arm64-release.apk`、`app-arm-release.apk`、`SHA256SUMS`。

## 2. 重命名 APK 并生成 SHA256SUMS（U）

```bash
cd /Users/wesley/ai/veyl/client/Android/dist/android-release
cp app-arm64-release.apk veyl-cli-0.1.6-android-arm64-v8a.apk
cp app-arm-release.apk veyl-cli-0.1.6-android-armeabi-v7a.apk
shasum -a 256 veyl-cli-0.1.6-android-arm64-v8a.apk veyl-cli-0.1.6-android-armeabi-v7a.apk > SHA256SUMS
cat SHA256SUMS
```

## 3. 发布 GitHub Release（U）

```bash
cd /Users/wesley/ai/veyl
gh release create android-v0.1.6 \
  client/Android/dist/android-release/veyl-cli-0.1.6-android-arm64-v8a.apk \
  client/Android/dist/android-release/veyl-cli-0.1.6-android-armeabi-v7a.apk \
  client/Android/dist/android-release/SHA256SUMS \
  --title "veyl-cli Android 0.1.6" \
  --notes-file build/packages/release-notes-android-0.1.6.md
```

## 4. 更新官网并发布

等第 2 步拿到 arm64 APK 的 SHA-256 后，改 `cloudflare/edge/public/index.html` 与 `cloudflare/edge/public/en/index.html` 各 4 处：

- 版本文本 `v0.1.5` → `v0.1.6`
- arm64 下载链接 `.../android-v0.1.5/veyl-cli-0.1.5-android-arm64-v8a.apk` → `.../android-v0.1.6/veyl-cli-0.1.6-android-arm64-v8a.apk`
- armv7 备选链接同理
- fineprint 的 `APK SHA-256` 换成新 arm64 哈希

然后：

```bash
cd /Users/wesley/ai/veyl
git add client/Android docs/release/android-0.1.6-checklist.md
git commit -m "chore(android): 版本号 0.1.6"
git add cloudflare/edge/public/index.html cloudflare/edge/public/en/index.html
git commit -m "chore(site): 官网 Android 下载更新到 0.1.6"
git tag android-v0.1.6
cd cloudflare/edge/prod && npx wrangler pages deploy
```

## 5. 发布后验证

- [ ] `curl -sI https://veyl-api.dessage.org/dl/veyl/android-v0.1.6/veyl-cli-0.1.6-android-arm64-v8a.apk` → 200，`content-length` 与本地一致
- [ ] 下载后 `shasum -a 256` 与官网 / `SHA256SUMS` 一致（arm64、armv7 各一）
- [ ] 官网中英文下载区显示 v0.1.6，armv7 链接也 200
- [ ] 真机覆盖安装 0.1.5 → 0.1.6，签名一致无需卸载；核对配置条同步状态 / 错误提示 / 新图标 / 隐私页与反馈邮箱新域名

## 6. 回滚

- 不合意的版本：先修问题发 0.1.7；不要删除已发布 Release（已安装用户覆盖升级依赖同签名新版本）
- 官网回退：revert 页面提交 → `cd cloudflare/edge/prod && npx wrangler pages deploy`
