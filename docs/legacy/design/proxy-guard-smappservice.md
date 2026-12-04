# 代理看门狗改用 SMAppService.agent

> 日期：2026-12-02
> 状态：**已实现（2026-12-02）**；§9 记录实现前的实测结论
> 关联：`docs/design/proxy-crash-cleanup.md`（看门狗原始设计）、`src-tauri/src/proxy/guard_launch.rs`、`crates/veyl-tun/src/privilege/smappservice.rs`（TUN 助手的同类实现）

## 0. 结论先行

| # | 项 | 结论 |
|---|---|---|
| 1 | 问题 | 用过代理模式后，系统设置里出现一条以公司名 `Yushian (Beijing) Technology Co., Ltd.` 命名的后台项 |
| 2 | 根因 | 看门狗是运行时写进 `~/Library/LaunchAgents` 的普通 LaunchAgent，系统找不到它属于哪个 App，只能回退到签名里的开发者 |
| 3 | 做法 | plist 静态打进 App 包，改用 `SMAppService.agent()` 注册；归属随 App，列表显示「Veyl」 |
| 4 | 用户可见 | 公司名那条不再出现；首次注册仍可能弹一次「后台项目已添加」，但只写 Veyl |
| 5 | 不改 | 看门狗的还原逻辑、租约格式、日志路径、代理连接流程 |

一句话：**把 plist 从用户的 LaunchAgents 目录搬进 App 包，注册方式从 `launchctl bootstrap` 换成 `SMAppService.agent()`。**

---

## 1. 现状

`src-tauri/src/proxy/guard_launch.rs` 在每次启用代理时执行：

1. 用 `current_exe()` 推出同级的 `veyl-proxy-guard` 路径；
2. **运行时渲染** plist 写到 `~/Library/LaunchAgents/com.veyl.proxyguard.plist`，内容包括：
   - `ProgramArguments`：上面那个**绝对路径**
   - `WatchPaths`：`<data_dir>/proxy-lease.lock` 与 `<data_dir>/proxy-lease.json`
   - `StandardOutPath` / `StandardErrorPath`：`<data_dir>/logs/proxy-guard.log`
3. `launchctl bootout`（路径变了才做）→ `launchctl bootstrap gui/<uid>` → `kickstart -k`。

看门狗自己（`src-tauri/src/bin/veyl-proxy-guard/run.rs`）从 `$HOME` 推数据目录，日志靠 launchd 把 stderr 重定向到上面那个文件（`StderrLogger` 就是 `eprintln!`）。

打包侧（`scripts/packaging/build-dmg.sh`）只把二进制复制进 `Contents/MacOS/`，**包里没有 LaunchAgents 目录**。

**为什么会被归到开发者名下**：BTM 把用户级 LaunchAgent 当作独立的登录项，它不在任何 App 包里，只能按签名往上找开发者，于是生成一条 `Type: developer` 的记录，名字取证书上的法定实体。

对照：TUN 助手是 `SMAppService.daemon()` 注册、plist 在包内，BTM 记的是 `Parent Identifier: 2.io.github.aiwithblockchain.veyl`，列表里显示「Veyl」。

---

## 2. 目标形态

包内新增一个**静态** plist：

```
Veyl.app/Contents/Library/LaunchAgents/com.veyl.proxyguard.plist
```

内容固定，不含任何绝对路径：

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.veyl.proxyguard</string>
  <key>BundleProgram</key>
  <string>Contents/MacOS/veyl-proxy-guard</string>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ProcessType</key>
  <string>Background</string>
  <key>ThrottleInterval</key>
  <integer>1</integer>
</dict>
</plist>
```

注册/卸载：

```rust
let service = SMAppService::agentServiceWithPlistName("com.veyl.proxyguard.plist");
service.registerAndReturnError()?;
// 卸载：service.unregisterAndReturnError()?
```

`agentServiceWithPlistName` 要**完整文件名（含 `.plist`）**。少了后缀系统会报
`Unable to read plist: com.veyl.proxyguard`，注册永远失败（2026-12-02 实测）。
TUN 助手的 `com.veyl.helper.plist` 也是同样用法。

`BundleProgram` 是相对 App 包根的路径，App 被移动或换路径都不需要重写 plist——这正是现在「每次 enable 都重写 plist」要解决的问题。

---

## 3. 三个必须处理的差异

### 3.1 WatchPaths 去掉了

`WatchPaths` 和 `Standard*Path` 都要求绝对路径，而包内 plist 是静态的、不能写死某个用户的家目录。launchd 不展开 `~` 或 `$HOME`。

- 触发源改为：`RunAtLoad`（登录时）+ 每次 `enable()` 时 `register()` 后 `kickstart`。
- 看门狗的常驻逻辑不变：拿到租约就每秒检查，连续 3 次没有租约自己退出（`IDLE_CHECKS`）。
- **风险**：`WatchPaths` 原本是「租约文件变化时把看门狗叫醒」的兜底。去掉之后，唯一可靠的启动点是 App 调用的 kickstart。因为 kickstart 就发生在写租约的同一段代码里，理论上没有窗口；但必须实测（§9-2）。

### 3.2 日志改由看门狗自己写

`StandardOutPath` 去掉后 launchd 不再收集 stderr，现在的 `StderrLogger` 会写到无处可去。

- 在 `run()` 启动时打开 `<data_dir>/logs/proxy-guard.log`（append，`0o600`，目录不存在就建），实现一个文件 logger。
- **路径和文件名保持不变**，`docs/testing/e2e-acceptance.md` 里读这个文件的用例不用改。
- 写日志失败（磁盘满、权限）不能让看门狗退出——降级为不记录。

### 3.3 注册状态

注册后读一次 `status()`：

| 状态 | 处理 |
|---|---|
| `enabled` | 正常 |
| `requiresApproval` | 设置页「后台助手」那一行加一句「代理崩溃恢复待批准」+ 同一行的「打开系统设置」按钮；不阻断代理连接 |
| `notFound` | 包内 plist 缺失（打包问题）：`log::warn!`，代理照常可用，只是失去崩溃兜底 |
| 其他 | 同上，只记日志 |

**任何注册失败都不能阻断代理连接**——现在 `proxy/mod.rs:210` 也只是 warn，保持这个语义。

---

## 4. 迁移（老用户）

新版本第一次启用代理时：

1. 如果 `~/Library/LaunchAgents/com.veyl.proxyguard.plist` 存在：
   - `launchctl bootout gui/<uid>/com.veyl.proxyguard`（失败忽略）
   - 删除该文件
2. 再按新方式注册。

必须幂等：文件不存在、bootout 报 `No such process` 都算成功。**不能跳过这一步**，否则旧任务和新任务会同时存在，两个看门狗抢同一把文件锁（虽然有 flock 兜底，但会有两条记录）。

---

## 5. 打包改动

`scripts/packaging/build-dmg.sh`（以及 dev 用的 `scripts/dev/tun-dev.sh` 路径）：

- 把 `com.veyl.proxyguard.plist` 复制到 `Veyl.app/Contents/Library/LaunchAgents/`；
- 确保签名发生在复制之后（现有顺序是「组装内容 → 签名」，plist 在包内会随 `CodeResources` 一起签）；
- 缺这个文件时打包直接失败（`die`），不要出个「能装但没看门狗」的包。

---

## 6. 失败模式

| 情况 | 行为 |
|---|---|
| 包内 plist 缺失 | 注册返回 `notFound`，记 warn；代理正常，崩溃后不自动还原网络 |
| 注册抛错 | 同上，只记日志，不做用户可见报错 |
| 用户关掉了「允许在后台」 | `requiresApproval`，设置页给提示；代理仍可连接 |
| 迁移时 bootout 失败 | 记 warn 继续注册；两条记录并存只是噪音，功能不受影响 |
| 看门狗崩溃（KeepAlive） | launchd 重启，与现状一致 |
| App 被 `kill -9` | 看门狗在 1 秒内发现租约失效并还原网络（现状行为，本次不改） |

---

## 7. 验收

**归属（本次要修的东西）**

1. 启用一次代理，然后：
   ```bash
   /usr/bin/sfltool dumpbtm | grep -A8 "com.veyl.proxyguard"
   ```
   断言：`Parent Identifier: 2.io.github.aiwithblockchain.veyl`，`Type: agent`；
   **不再出现** `Name: Yushian (Beijing) Technology Co., Ltd.` 的 `developer` 记录。
2. 系统设置 → 通用 → 登录项与扩展：只有「Veyl」一条，图标是 App 图标，没有公司名。

**功能不回退**

3. 代理连接正常，`launchctl print gui/$(id -u)/com.veyl.proxyguard` 显示运行中。
4. 代理连接状态下 `kill -9` App：2 秒内系统代理还原，网络恢复。
5. 断开代理后看门狗自行退出（`pgrep -f veyl-proxy-guard` 为空）。
6. 日志仍然写到 `~/.veyl/logs/proxy-guard.log`，内容与现在同格式。

**迁移**

7. 装旧版的机器升级后，`~/Library/LaunchAgents/com.veyl.proxyguard.plist` 被删除，`launchctl print` 里只有一个任务。
   **先至少启用一次代理再验收**：迁移发生在 `enable()` 里；不启用就直接验收，旧的
   LaunchAgents plist 与 BTM 里的 developer 记录可能还残留。若 `sfltool dumpbtm`
   仍显示旧记录，先重启复测；`sfltool resetbtm` 会清掉本机**所有 App** 的后台项，
   只在本机可接受时使用。

---

## 8. 回滚

代码回滚即可：旧路径会重新写 LaunchAgents 并 bootstrap，新注册的 agent 会随新版本卸载。若要手工清：`launchctl bootout gui/$(id -u)/com.veyl.proxyguard` + 删除包内 plist 不影响运行。

**卸载依赖**：`veyl_tun::privilege::agent::unregister()` 目前没有调用方。App 是拖拽删除式安装，没有卸载钩子；删掉 App 后由 macOS 的 BTM 清理已删 App 的后台项（系统设置里可能短暂残留一条）。若以后加卸载器，应在那里调用 `unregister()` 再删 App。

---

## 9. 实测结论（2026-12-02）

用签名探针 App（独立 label `com.veyl.proxyguard.probe`）在一台 macOS 27.2.1
上真机跑通，三条都通过：

1. **`launchctl kickstart` 可以唤起 SMAppService agent 任务**。空闲退出后
   `kickstart` 退出码 0，进程 113–168 ms 内起来；`kickstart -k` 同样有效。
2. **去掉 `WatchPaths` 后时序仍然够快**。看门狗运行中检查间隔实测
   1.07–1.10 s（`ProcessType: Background` 没有造成定时器合并延迟）；租约消失后
   约 3.25 s 空闲退出（3 次检查）。`enable()` 写租约后紧跟 kickstart，没有漏掉的窗口。
3. **首次注册不需要用户批准**。`register()` 直接返回 `status=enabled`，不写
   `~/Library/LaunchAgents`；BTM 记录为 `Type: agent (0x8)`、`Parent Identifier`
   指向 App、`Executable Path: Contents/MacOS/probe-guard`，没有 developer 类记录。
   系统可能弹一次「后台项目已添加」通知，但无需在登录项里点允许。

另外确认：

- **`BundleProgram` 相对路径解析正确**，任务能正常运行。
- **开发构建也能注册**：已签名的 `.app` 即使放在 build 目录（不在
  `/Applications`）也能注册成功；只有裸二进制（`tauri dev` 产物）不行。
  所以 §9 原来「开发环境预期不可用」应理解成「裸二进制不可用」。
- `kill -9` 看门狗后 KeepAlive 在 169 ms 内拉起；空闲退出码 0 不会被重启
  （`SuccessfulExit=false` 生效）。
- 没有 `StandardErrorPath` 时 stderr 确实被丢弃：§3.2 自己写文件日志是必需的。

---

## 10. 明确不做

- 不改 TUN 助手的注册方式。
- 不改看门狗的还原逻辑、租约格式、单实例锁。
- 不改日志文件名与位置。
- 不引入用户可开关的「崩溃恢复」选项。
