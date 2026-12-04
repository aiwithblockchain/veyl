# 平台与运行时 · 流程

> 依据：`src-tauri/src/runtime/*`、`src-tauri/src/update/*`、`src-tauri/src/{i18n,logging,tun_service}.rs`、
> `src-tauri/src/control_plane/env.rs`、`src-tauri/src/proxy/*`、`crates/veyl-tun/*`、
> `scripts/packaging/*`、`scripts/release/*`；
> 契约：`runtime.md 2.8.0`、`tun-backend.md 1.9.1`、`commands.md 2.118.0`、`events.md 2.32.0`。

## 1. 首次启动与随包运行时

1. 启动 App：创建数据目录（`~/.veyl` 或 `~/.veyl-dev`，`0700`），不联网。
2. 需要连接时选择运行时：
   - 有已安装版本且校验通过 → 直接用；
   - 已安装版本校验失败 → 记 WARN，改用随包；
   - 随包校验失败 → 连接报错，提示安装包损坏或重装。
3. 随包安装：验签 → 读版本 → 复制到 `runtime/<version>` → 计算哈希 → 置为 active。
4. 用户看到连接进入「正在连接」，不下发任何「运行时安装」提示。
5. 设置 › 高级显示版本与来源（随包 / 已安装）。

## 2. macOS 第一次开启 TUN

1. 用户把接管方式切到 Tun。
2. App 先确认特权助手注册态：
   - 未注册 → 注册一次；注册失败 → 提示重装，不打开系统设置。
   - 已注册未批准 → 提示去「系统设置 › 登录项与扩展」批准；下次连接再请求。
3. 用户批准后再次连接：XPC 建立，发送 sing-box 配置。
4. helper 校验配置（只允许 tun 入站、路径禁用、密钥覆盖），停旧实例、起新实例。
5. helper 把系统 DNS 指向 `223.5.5.5`：
   - 成功 → 连接可用，DNS 状态为 `tunnel`；
   - 失败重试一次仍失败 → 连接照常可用，状态 `unchanged`，界面常驻「DNS 未接管」提示。
6. App 拿到 `pid` / Clash API / `since`，开始健康探测；用户在状态面板看到已连接。
7. `start` 超时：App 最多查 10 秒 `status`；隧道已起就按成功接上，否则报失败并给重试。

## 3. Windows 第一次开启 TUN

1. 用户把接管方式切到 Tun。
2. App 查服务状态：未安装 / 未运行 / 二进制过期。
3. App 弹出 UAC，运行 `veyl-service --install`：
   - 用户取消 → 服务未安装，提示需要管理员授权；下次连接再请求。
   - 安装失败 → 显示原因与日志位置。
4. 安装程序复制服务二进制、`sing-box.exe`、`wintun.dll` 与规则，写入客户端哈希钉住值，注册服务。
5. 服务被 SCM 拉起；App 连接命名管道，先验服务 PID，再发送配置。
6. 服务验客户端镜像哈希，通过后起 sing-box；首次启动要复制约 78 MB 运行时，界面保持「正在连接」。
7. 成功后 App 开始健康探测；失败返回 wire 码，App 翻译成用户文案。

## 4. TUN 连接期 DNS 降级与恢复

1. 连接期间 helper 每 5 秒最多复核一次主服务 DNS。
2. 用户换 Wi-Fi / 手动改 DNS：
   - 当前 DNS 不再含 `223.5.5.5` → `dns_hijack.applied = false`，
     原因固定「连接期间网络或 DNS 设置变了」；界面出现「DNS 未接管，国外网站可能较慢」。
   - 用户改回来 / 网络恢复且地址重新出现 → applied 回到 true，提示消失，不需要重连。
3. 断开：
   - 当前 DNS 仍等于我们写入的值 → 写回原始快照；
   - 网络已换 → 不写，丢弃快照；
   - 空键 → 用现读全局 DNS 或公网兜底救援，不用旧快照。
4. 还原后 flush 缓存并验证解析：
   - 可用 → 结束；
   - 不可用且在线 → 写 `223.5.5.5` / `119.29.29.29` 兜底再验证；
   - 明确离线 → 不覆盖用户 DNS。
5. 整个 stop 路径压在 9 秒内；超时也按不可用处理并兜底，不把用户留在坏 DNS 上。

## 5. App 崩溃 / 退出后

1. 正常退出：App 自己撤系统代理、停运行时、还原 DNS。
2. App 崩溃 / 强杀（macOS TUN）：
   - helper 最后一条 presence 租约断开，进入 20 秒宽限期；
   - 宽限期内新 App 登记租约 → 隧道保留，新 App 不把它显示成「即将停止」；
   - 宽限期结束仍无租约 → helper 停隧道、还原 DNS、退出。
3. 新 App 在宽限期内查 `status` 得到 `precondition_failed` → 不接手、不显示已连接。
4. 代理看门狗：App 死亡后 `flock` 释放，看门狗拿到锁，按租约快照还原系统代理，写恢复报告后退出。
5. 下次启动如仍有残留，`runtime.pid` / `probe.pid` 用于回收遗留 sing-box。

## 6. 后台组件更新（macOS）

1. 启动：登记 presence 租约 → 比较包内 helper 与运行中 helper 的 cdhash。
2. 不一致且没有隧道 → 调 `restart`；helper 回 ok 后以 75 退出，launchd 拉起新映像。
3. 隧道在跑 → 不换；等断开 5 秒后每 5 秒查一次，隧道一直连着就一直等。
4. 旧 helper 不认识 `restart`：
   - 静默路径只记 `needs_admin_restart`，不弹窗；
   - 用户主动请求 Tun / 点「重启」→ 弹一次管理员授权；拒绝则本次不再试。
5. 包内 helper 验签失败 → `file_invalid`，不执行、不重启，设置页说明需要重装。
6. 每 6 小时重复一次检查；本次进程内失败过的路径不再自动重试。

## 7. App 自动升级

1. 启动 10 秒后静默检查更新；有新版立即后台下载，界面无提示。
2. 下载完成 → 验签 → 落盘 `updates/update-<version>-<target>.bin` + `pending.json` →
   发 `app-update-ready`，设置图标出现圆点、连接页出现提示条。
3. 用户点「稍后」：提示收起，状态保持 `ready`；下次启动直接安装。
4. 用户点「重启并更新」：
   - 再次校验大小与签名；
   - `attempts` 加一并落盘；
   - 安装 → 撤代理、停运行时 → 主线程重启。
5. 重启被取消 / 调度失败 → 状态退回 `ready`，前端不停在 `installing`。
6. 安装失败 / 签名失败 → 删包与标记，记失败版本；自动检查不再下载同一版本，手动检查可重试。
7. 下次启动读到 `pending.json`：
   - 版本已等于当前 → 清理（安装成功）；
   - attempts ≥ 1 → 清理并记失败（上次未生效）；
   - 包丢失 / 大小不符 → 清理；
   - 其余 → 自动安装并重启。
8. 手动检查失败 → 显示失败码与原因；静默检查失败 → 只写日志，回 `idle`。

## 8. 运行时手动升级与回滚

1. 设置 › 高级 › 运行时版本 →「检查更新」：联网拉清单并验签；失败显示网络或源错误。
2. 有新版本 → 选择版本 →「升级」。
3. 下载 → 比 sha256 → 验平台签名 → 解包 → 校验二进制版本 → 安装到 `runtime/<version>`。
4. 进度经事件显示；同一次只允许一个任务；可取消，取消只清临时文件。
5. 完成后提示「重启后生效」；当前连接不受影响。
6. 重启 App 后 active 指向新版本；新版本校验失败 → 回落随包。
7. 「回滚到随包」：删除 / 隔离已安装版本，active 回到随包，提示重启生效。
8. AI 发起升级：先检查更新 → 弹确认卡（版本、大小、是否需重启）→ 用户逐字同意后才下载。

## 9. 切换语言

1. 设置 › 高级 › 语言：跟随系统 / 中文 / English。
2. 保存成功 → 前端 store 立即更新，整棵界面切换，`<html lang>` 同步；不重启。
3. 系统语言非 zh/en → 英文；读取失败 → 保持中文默认。
4. 新开 AI 会话按新语言；已开会话的系统提示词、回复、状态行、工具卡保持创建时语言。
5. 登录、连接、服务器、正在进行的 AI 请求都不受影响。
6. 英文缺 key → 回退中文原句并记日志；中文缺 key → 空串（由测试拦截）。

## 10. 构建、发布与通道

1. 改版本号：`package.json` / `tauri.conf.json` / `Cargo.toml` 三处一致；dev 包必须高于已安装版本。
2. macOS prod：`build-dmg.sh` 出 universal DMG；`build-macOS-updater.sh` 按架构出 `.app.tar.gz` + `.sig`。
3. macOS dev：只出两个架构的更新包 + `.sig`（`--dev-channel`）。
4. Windows prod：`build-msi.ps1` 出 NSIS `*-x64-setup.exe`；先签 exe，再打安装包，再签安装包。
5. `release.sh --upload --confirm <version>`：
   - prod 建草稿 `v<version>`，上传 DMG + 2 更新包 + 2 签名；
   - dev 建 prerelease `update-dev-<version>`，上传 2 更新包 + 2 签名；
   - 脚本不推 git；tag 由 `gh` 在远端创建。
6. 资产发布后运行 `assemble-update-manifest.mjs` 生成控制面清单：
   - prod 必须三平台齐全，缺一个失败；
   - dev 可缺，缺的整键省略；
   - 签名 key id 必须与公钥匹配；清单写完提交再部署。
7. 客户端按构建决定通道：正式包查 prod 清单，dev / dev-channel 查 dev 清单；运行时不接受覆盖。

## 11. 环境判定的走查

1. debug 构建启动 → 日志显示 dev 控制面；`~/.veyl-dev`。
2. `VEYL_CONTROL_PLANE_ENV=production` + debug → 连 prod；数据目录仍是 `.veyl-dev`。
3. 正式包启动 → 只连 prod；`VEYL_CONTROL_PLANE_ENV=dev` 被忽略。
4. dev-channel 包启动 → 默认 dev；`env=production` 仍可切到 prod；URL 覆盖不生效。
5. 非法值（`staging` / `prod` / 空串）→ 忽略，回落默认。
