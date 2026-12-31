# 分发与发布检查

> 对应 `phase-1-requirements.md` 9.4 验收标准
> 层：M = 手工，D = 脚本检查
> 每个 RC 都必须跑一遍；证据归档到 `docs/test-cases/evidence/`

---

## 0. 当前口径（2026-11-02）

| 平台 | 签名状态 | P1 要求 |
|---|---|---|
| macOS | Developer ID + 公证 + staple | **必做**，对外发布前完成 |
| Windows | 默认不签名 | P1 只要求「能装、能跑、文档写清绕过提示」；**代码签名与分发是 P5 收尾任务**，不阻塞 P1 |

Windows 签名一旦启用，本文件 §3 的用例从 P2 升级为 P0。

---

## 1. 通用

| ID | 层 | 追溯 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|
| **TC-DIST-001** | D | 9.4 | 1) 解包安装包；2) 读取应用版本；3) 与 `tauri.conf.json` / `package.json` 比对 | 版本号完全一致；运行时清单里的 sing-box 版本与设置页显示一致 | P0 |
| **TC-DIST-002** | M | 9.4 | 1) 安装；2) 卸载；3) 检查残留 | 用户数据目录按设计保留或删除（二者择一，但必须与文档一致）；安装目录清空；无残留的 sing-box 子进程 | P1 |
| **TC-DIST-003** | D | GPL | 1) 检查安装包内容 | 含 `LICENSE`（GPL-3.0）；关于页含 sing-box 版本、许可证、源码地址；**不含**任何暗示官方关联的文案或图标 | P0 |
| **TC-DIST-004** | M | 隐私 | 1) 全新机器安装运行 10 分钟；2) 抓包 | 只与我们的目录服务与 DeepSeek 通信；无第三方遥测域名 | P1 |

---

## 2. macOS

| ID | 层 | 追溯 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|
| **TC-DIST-005** | D | 9.4 | `codesign --verify --deep --strict --verbose=2 Veyl.app` | 退出码 0；无 `code object is not signed at all` | P0 |
| **TC-DIST-006** | D | 9.4 | `spctl -a -vv Veyl.app` | 输出 `accepted`；`source=Notarized Developer ID` | P0 |
| **TC-DIST-007** | D | 9.4 | `codesign -dv --verbose=4 Veyl.app` | `Authority=Developer ID Application: <公司名>`；`Timestamp` 存在；`Runtime Version` 存在（hardened runtime 已开） | P0 |
| **TC-DIST-008** | D | 9.4 | `xcrun stapler validate Veyl.dmg` | 输出 `The validate action worked!` | P0 |
| **TC-DIST-009** | M | 9.4 | 1) 在一台**从未安装过**的 Mac 上从浏览器下载 DMG；2) 双击打开；3) 拖入 Applications；4) 首次启动 | 不出现「无法验证开发者」；不出现「已损坏」；首次启动不被 Gatekeeper 阻止 | P0 |
| **TC-DIST-010** | M | 9.4 | 上述机器**断网**后再启动一次 | 仍能启动（staple 生效，无需联网校验票据） | P0 |
| **TC-DIST-011** | D | 双架构 | `lipo -archs Veyl.app/Contents/MacOS/veyl` | 同时含 `arm64` 与 `x86_64` | P0 |
| **TC-DIST-012** | D | 嵌套二进制 | 1) 列出 `.app/Contents` 内所有 Mach-O；2) 逐个 `codesign --verify` | 全部已签名；无「未签名的嵌套二进制」 | P0 |
| **TC-DIST-013** | M | 9.4 | 在 x86_64 Mac 或 Rosetta 下运行 | 正常运行；`uname -m` 与运行时架构匹配；下载的是 `amd64` 版本的 sing-box | P1 |

> **可执行文件名以打包脚本为准**：`.app` 与安装包名跟随 `productName`（`Veyl`），但 `.app/Contents/MacOS/` 下的二进制名取决于 cargo crate 名，`veyl.exe` 同理取决于 Windows 的 crate 名。用例里写的是改名后的预期值；若 Bob 保留 `aivpn` 这个 crate 名，把命令里的 `veyl` / `veyl.exe` 换成 `aivpn` / `aivpn.exe` 即可——**这是唯一会随打包脚本变化的地方**。

---

## 3. Windows

| ID | 层 | 追溯 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|
| **TC-DIST-014** | M | 9.4 | 1) 干净 Win10 / Win11 从浏览器下载 NSIS 安装包（`Veyl_<ver>_x64-setup.exe`）；2) 双击安装 | 安装可完成；出现 SmartScreen「Windows 已保护你的电脑」时，按文档步骤「更多信息 → 仍要运行」可继续 | P0 |
| **TC-DIST-015** | M | 9.4 | 检查发布文档 | 文档中**存在**「更多信息 → 仍要运行」的图文说明；存在 `SHA256SUMS` 并提供校验命令 | P0 |
| **TC-DIST-016** | M | 9.4 | 1) 安装后启动；2) 完成一次连接 | 功能与 macOS 一致（单测覆盖不到的路径在这里发现） | P0 |
| **TC-DIST-017** | D | 9.4 | `Get-FileHash Veyl_<ver>_x64-setup.exe -Algorithm SHA256` 与 `SHA256SUMS` 比对 | 一致 | P0 |
| **TC-DIST-018** | M | 已知限制 | 1) 在启用 AppLocker/WDAC 策略的机器上安装 | 记录实际表现（预期：可能被拦截）。这是**已知限制**，需写进文档，不作为 P1 缺陷 | P2 |
| **TC-DIST-019** | M | P5（签名启用后） | `signtool verify /pa /v Veyl_<ver>_x64-setup.exe` 及 `veyl.exe` | 均通过；安装时显示公司发布者名称 | P2 → 启用签名后升 P0 |
| **TC-DIST-020** | M | `windows-handover.md` §9 | 1) 用**标准用户**（无内建管理员）安装；2) 首次切「全部流量」，UAC 里输入普通账号（被拒）或直接取消 | 界面提示服务未安装、仍可用 Proxy 模式、可重试；不假装连上；没有卡住的提权进程 | P1 |
| **TC-DIST-021** | M | `windows-handover.md` §9 | 用组策略关闭 UAC 提权（如「用户账户控制: 管理员批准模式」禁用后无法提权），首次切「全部流量」 | 提示可理解（说明需要管理员权限、服务未安装），关掉提示后界面照常，Proxy 模式可用；不反复弹窗、不死循环 | P1 |
| **TC-DIST-022** | M | `windows-handover.md` §9 | 1) 禁用 `VeylService`（`sc config VeylService start= disabled`）；2) 另起一轮用杀软隔离 `veyl-service.exe`；3) 再制造崩溃循环（反复结束服务或换成坏二进制） | 界面显示具体错误（服务未运行 / 启动失败 / 安装被打断），可切回 Proxy；不静默当作已连接；排障看 `%ProgramData%\Veyl\logs\install.log`（安装卸载；该日志待实现，见 `windows-handover.md` §9）与运行日志；记录杀软的拦截文案 | P2 |
| **TC-DIST-023** | M | `windows-handover.md` §9 | 1) 装旧版并切一次「全部流量」（服务 v1）；2) 覆盖安装新版（静默 `/S` 与交互各一次）；3) 再降级回旧版 | **已知缺口：静默升级不换服务二进制**。应用应通过 `tun_service_status.stale` 触发一次重装或明确提示；降级后 `stale` 反向成立并重装；最后服务版本与应用随包 sidecar 一致 | P1 |
| **TC-DIST-024** | M | `windows-handover.md` §9 | 1) 连上 Tun 后**应用仍在运行**直接执行卸载器；2) 记录进程、Wintun 适配器、系统代理、DNS、目录 | 卸载先停服务与 sing-box、删适配器、清代理/DNS，再删目录；应用被结束或提示先退出；服务正忙时等待而不是静默跳过；卸载后无残留 | P0 |
| **TC-DIST-025** | M | `windows-handover.md` §9 | 用户 A 安装并使用 Tun；用户 B 登录后安装、再卸载；切回 A 连接 | 记录实际行为（预期：B 卸载停掉全机服务并删 `%ProgramData%\Veyl`，A 下次连接需重装）；不出现权限错误卡死；结论回填「多用户共享服务」条 | P2 |
| **TC-DIST-026** | M | `windows-handover.md` §9 | 1) 安装服务后重启；2) 卸载后**不重启**查看 `%ProgramFiles%\Veyl`，再重启查看 | 不重启时 `%ProgramFiles%\Veyl` 通常即应消失（卸载钩子从 `%TEMP%` 副本执行）；若镜像仍被占用（杀软扫描、服务映像未完全释放）仍可能走 `PendingFileRename`，复制/改名失败退回直接运行时同理；服务自启动类型为 Automatic，随重启自动运行；无孤儿 sing-box 进程与 `tun0` 适配器 | P1 |

---

## 4. 发布前人工清单

按顺序执行，任一项不过即停止发布：

- [ ] 版本号三处一致（`tauri.conf.json` / `package.json` / 安装包文件名）
- [ ] `CHANGELOG` 与本次实际变更一致
- [ ] 运行时清单里的 `sha256` 与本机重新下载计算的值一致（**每次发版都要重算**，不要沿用旧值）
- [ ] 安装包在干净 macOS 与干净 Windows 各装一次
- [ ] 首次启动引导可走完
- [ ] 卸载后无残留进程
- [ ] 下载页提供 `SHA256SUMS` 与校验说明
- [ ] 关于页/GPL 声明存在
- [ ] 已知问题清单已更新（至少包含：系统代理不覆盖部分应用、Windows 未签名提示）
- [ ] 证据归档：`docs/test-cases/evidence/<YYYYMMDD>-release-<版本>/`

---

## 5. 下次发版复测项（非阻塞）

### GitHub 大文件上传速度（2026-12-24 遗留）

1.1.9 发版期间 GitHub 上传曾严重缓慢。下次版本发布、上传安装包时，记录文件大小、耗时、出口节点和平均速度；若明显异常，先排查当前节点与线路，不要只看 Speedtest 或下载测速结果。

- 2026-12-24 新加坡 DO + BBR 基线：50 MB × 2，分别 14.28 / 14.42 秒，约 29.37 / 29.09 Mbps（3.67 / 3.64 MB/s）。
- 2026-12-31 Veyl 1.1.10 实测（纽约 DO 节点 `198.199.90.118`，`tcp_congestion_control=bbr`、`default_qdisc=fq_codel`，出口 IP `198.199.90.118`）：
  - 真实 Release 上传（Draft `v1.1.10`）：`Veyl-1.1.10.dmg` 107,407,134 字节 / 39.57 秒 = 2.71 MB/s（21.7 Mbps），与 2026-12-24 BBR 基线同量级。
  - `Veyl_1.1.10_aarch64.app.tar.gz` 85,124,314 字节 / 168.77 秒 = 0.50 MB/s（4.03 Mbps）；`Veyl_1.1.10_x64.app.tar.gz` 86,878,626 字节 / 282.2 秒 = 0.31 MB/s（2.46 Mbps）。
  - 18:02 临时 Draft 复测 10 MiB / 10.77 秒 = 0.97 MB/s（7.79 Mbps），测后已删除临时 Release 与临时文件。
  - 备注：首包正常；后续上传期间跨境链路抖动（直连 ping 节点 RTT 250–1468 ms、经隧道 HTTPS 出现 TLS 成功但无数据、GitHub 曾以 `HTTP 408 Upload body timed out due to inactivity` 中断），同时间节点本机测速仍正常（Cloudflare 下行 92 MB/s、GitHub 下载 35 MB/s、Cloudflare 上行 28.7 MB/s、负载 0）；更改连接密码轮换端口（30135 → 30810）未立即改善。节点→GitHub 上行未单独测。
- 复测使用独立的临时 Draft Release；结束后删除 Release、对应 tag 和本地临时文件，不向正式 Release 上传测试资产。
- 不同时段、节点和 GitHub 上传入口可能波动，该数值只作同方法参考。Apple 公证流量已走直连例外，不与本项混算。
