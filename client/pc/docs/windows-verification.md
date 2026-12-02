# veyl-cli · Windows 真机验证清单

> 状态：**已实现，未验证**。Windows 侧的全部代码至今只在 macOS 上做过类型检查
> （`scripts/check-windows.sh` + `pwsh` 解析检查），一次都没在 Windows 上运行过。
> 这份清单是拿到真机后要逐条过的账，不要把它读成「已完成」。

## 0. 前提

- Windows 10/11 x64，node/npm、cargo（MSVC）。
- 第一次在新机器上跑：`cd client\pc; npm install`。
- 服务与看门狗都要随包，且**看门狗必须和 App 同级**——detached 起来的路径取自
  `current_exe()` 的目录，找不到就只在日志里留一行。

## 1. 构建与安装（开发路径）

普通用户 PowerShell：

```powershell
powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev.ps1
```

它会：抓取 `sing-box.exe` + `wintun.dll`（缺什么补什么，产物进
`client\pc\src-tauri\resources\runtime\`）→ 构建 App、`veyl-cli-service`、`veyl-cli-proxy-guard`
→ 把运行时放到 App 可执行文件同级的 `runtime\` → 启动。

TUN 还要装服务（管理员 PowerShell，一次即可）：

```powershell
powershell -ExecutionPolicy Bypass -File client\pc\scripts\windows\dev-install-service.ps1
```

卸载：`...\scripts\windows\dev-uninstall-service.ps1`（清服务、安装目录、代理残留与登录兜底）。

### 未签名开发环境

对端校验默认要求可验证的 Authenticode 签名。本机没有签名环境时，**两个二进制都要**
在构建期设 `VEYL_WIN_ALLOW_UNSIGNED_DEV=1` 的 debug 构建才会放行；装完再设无效。

## 2. Proxy 模式（不需要服务，先验这条）

| # | 操作 | 判定 |
|---|---|---|
| P1 | 导入一份配置，设成 `Proxy 模式`，连接 | 注册表 `HKCU\...\Internet Settings` 的 `ProxyEnable=1`、`ProxyServer=127.0.0.1:1789x`；浏览器能上网 |
| P2 | 断开 | 两个值恢复成连接前的样子；用户自己配过的代理原样回来 |
| P3 | 连接前手工设一个 PAC（`AutoConfigURL`） | 连接后该值被清掉（否则 PAC 压过手动代理，表现为「显示已连接、流量不走我们」）；断开后原样还回 |
| P4 | 连接后 `taskkill /F /PID <veyl-cli pid>` | **1–3 秒内**注册表被还原；`%USERPROFILE%\.veyl-cli\logs\proxy-guard.log` 里有「处理完成：Restored」 |
| P5 | 上一步之后重启机器 | 下次登录后 `HKCU\...\RunOnce\veyl-cli-proxy-guard` 应当被消费掉（跑完即消失） |
| P6 | 正常断开后再看 `RunOnce` | 条目已删除（不能留着每次登录白跑） |
| P7 | 连接状态下直接重启（不先断开） | 登录后代理被还原，不会一直指着死端口 |

> P4–P7 是整套崩溃兜底的核心承诺。**P4 不过，就等于「崩溃后没网」还留在产品里**，
> 这一条不通过就不要对外说 Windows 的 Proxy 模式可用。

## 3. TUN 模式

| # | 操作 | 判定 |
|---|---|---|
| T0 | 装完服务后直接看布局 | `C:\Program Files\veyl-cli\` 下有 `veyl-cli.exe`、`veyl-cli-service.exe`、`veyl-cli-proxy-guard.exe`、`runtime\sing-box.exe`、`runtime\wintun.dll`。缺运行时会让后面所有连接都以 `runtime_missing` 失败，先在这里断掉 |
| T1 | 管理员装完服务后，普通用户 `& "C:\Program Files\veyl-cli\veyl-cli-service.exe" --client status` | 返回 `ok=true`，五个字段齐全 |
| T2 | 连接（TUN 模式） | 网卡出现 Wintun 适配器；`Get-NetRoute -DestinationPrefix "0.0.0.0/0"` 指向它；流量计数非 0 |
| T3 | 访问国内站点 / 境外站点 | 国内直连、境外走节点（与 macOS 同一套探针） |
| T4 | 连接中杀 App | 隧道关闭、无残留 `sing-box.exe`；DNS 与路由还原后网络可用 |
| T5 | 与主客户端同时开 | 服务名、管道名、安装目录、TUN 网段都不冲突（`VeylCliService` vs `VeylService`） |
| T6 | 崩溃后重启机器 | 下次连接能自愈（服务会重建 Wintun 适配器）；没有孤儿 `sing-box.exe` 占着适配器 |

## 4. 已知阻塞（现在就可以预期会失败）

1. **TUN 的规则集会缺**。服务从 `%ProgramData%\veyl-cli\rules\*.srs` 取规则，而当前
   **没有任何东西往那里写**：macOS 由 helper 解包 `veyl-rules-*.tar.zst`，Windows 侧
   没有对应实现。带 `rule_set` 的配置会以 `rule_set_missing` 失败（`protocol.rs` 的
   `reject_remote_rule_sets` 会点名缺哪个 tag）。要决定由服务解包（与 macOS 同构）还是
   由安装器解包，然后补齐。补的时候注意两点：`ensure_data_layout` 现在只建
   `runtime`/`tun`/`logs`，**没有 `rules`**，得一并建并上 `PRIVATE_SDDL`；归档在
   Windows 上会落在 `<安装目录>\resources\rules\veyl-rules-*.tar.zst`。
2. **release 构建的对端校验**。`VEYL_WIN_PUBLISHER` / `VEYL_WIN_CERT_THUMBPRINTS` 没注入时
   服务**失败关闭**，连自己的客户端都拒。`build.rs` 已经转发这两个变量，但**发布脚本
   还没注入**——不补这一步，release 包连不上。
3. **正式安装包**（NSIS）还没做。`tauri.windows.conf.json` 只把运行时映射到 App 同级的
   `runtime\`；映射语义已按 Tauri 文档定死（map 的值就是相对 `$RESOURCES` 的目标路径，
   `$RESOURCES` 在 Windows 就是 exe 所在目录），但 bundler 的实际行为仍要真机确认。
   写发布脚本时有三条具体的坑：

   - 走 bundling 前**必须先构建 `veyl-cli-service` 与 `veyl-cli-proxy-guard`**（照
     `scripts/release-dmg.sh` 的顺序），否则 tauri 的打包阶段会报 `... does not exist`。
   - 服务与看门狗**不在** resources 映射里，要进包得走 `bundle.externalBin`（文件名必须
     带 `-x86_64-pc-windows-msvc` 后缀，装完才会落成基名），或另补两条映射。
     **看门狗必须落在安装根**——`guard_binary()` 取的是 `current_exe()` 的目录。
   - 打包前必须先抓规则归档（`resources/rules/*.tar.zst` 被 gitignore）。缺了**不会报错**，
     只表现为运行时 `rule_set_missing`。

## 5. 记录

每条结果写清：命令、期望、实际、日志位置。失败先看
`%ProgramData%\veyl-cli\logs\service.log`、`%USERPROFILE%\.veyl-cli\logs\proxy-guard.log`
与 `sing-box-proxy.log`；服务层面的问题看 `sc.exe query VeylCliService` 与事件查看器。
