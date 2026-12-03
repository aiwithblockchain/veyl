# veyl Android（A0-1 骨架）

Tauri 2 + React 的 Android 空工程。当前只有一个占位页；隧道（Kotlin + libbox）
与业务界面在后续批次接入。

## 环境（A0-1 前必须就绪）

- JDK 17
- Android SDK（`ANDROID_HOME` / `ANDROID_SDK_ROOT`）、`adb`
- Android NDK
- Rust Android targets：

```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
```

> 2026-12-03 本机检查：没有 `ANDROID_HOME`、`adb`、Java Runtime 与 Android Rust
> target，因此 **没有执行** `npx tauri android init`，`src-tauri/gen/android/` 尚未生成。

## 命令

```bash
cd client/Android
npm install
npx tauri android init      # 需要 SDK + adb；生成 src-tauri/gen/android/
npx tauri android dev       # 真机运行占位页
```

正式构建：

```bash
npm run tauri android build
```

`npm run build` 只构建前端（`tsc && vite build`），不涉及 Android。

## 工具链记录（首次 init/dev 后填写）

| 项 | 版本 |
|---|---|
| JDK | 待填 |
| Gradle | 待填 |
| Android Gradle Plugin | 待填 |
| Kotlin | 待填 |
| compileSdk | 37（`gen/android/app/build.gradle.kts`；Tauri 2.13 库自身为 36） |
| targetSdk | 37 |
| minSdk | 24（`tauri.conf.json` 的 `bundle.android.minSdkVersion`） |
| NDK | 待填 |
| Rust targets | `aarch64-linux-android` / `armv7-linux-androideabi` / `x86_64-linux-android` |

## 结构

```
client/Android/
  package.json / vite.config.ts / index.html / tsconfig*.json
  src/                    React 占位页
  src-tauri/
    Cargo.toml            空 Tauri builder
    src/{main.rs,lib.rs}
    tauri.conf.json       identifier xyz.dessage.veyl.android
    capabilities/default.json
    icons/                从 client/iOS 复制的同品牌图标
    gen/android/          tauri android init 生成（当前未生成）
```

`src-tauri/gen/android/` 是否入库由 A0 结论决定；不要手改生成物，插件与
manifest 改动走 `android_path` 与 build.rs 注入。
