# sing-box 生命周期：评审结论与验收清单

> 日期：2026-12-01
> 评审：Vera（代码与流程）、Clara（过度设计 / 不可能场景）
> 所审版本：基线 `2be30bf` + 修复 `1f5f727`（agent）
> 相关：`agent/docs/agent-modules.md`（模块 7）、`agent/docs/agent-health.md` §4、`docs/design/node-agent-mcp.md` §8

---

## 1. 结论

- **P0/P1：无（修复后）。** 代码侧可收尾。
- **P1 一条（修复前存在）**：启动应用路径换二进制不备份、不预检，错架构或截断的资产只要 sha 自洽就会被装上。节点能照常跑到下次重启，然后再也起不来——必须重建。现在下载后先在临时副本上跑 `version`（严格比对版本号）并 `check -c` 现有配置，通过才 rename 覆盖；坏资产碰不到正在服务的二进制。
- **复核阶段又发现并修掉两条本批引入的回归**：
  1. 启动快路径用单次 1 秒探测判「没在监听」，而控制面收到 `failed` 会销毁机器。`Type=simple` 的 unit 在端口 bind 之前就报 active，开机竞态下会误杀健康节点 → 改为 15 次 × 1 秒的监听窗口，两轮都不过才 `failed`。
  2. `version` 预检被套到了备份路径上：二进制不可执行时备份副本同样不可执行，升级直接 fatal——恰好堵死「坏二进制靠升级自愈」的入口 → 预检只作用于新下载的二进制，备份与恢复只复制。
- **P2 两条已修**：失败分类与契约 §8 不一致；验活/重启结果不进健康表。
- **复核后 P2-1（Vera）**：staged 预检对「退出 0 但版本输出无法解析」放行，rename 之后才严格复检，残留极窄的覆盖窗口 → 预检改为严格比较。
- Clara：无过度设计；六项新行为逐条判定值得。

## 2. 本轮改动（`1f5f727`）

| 文件 | 内容 |
|---|---|
| `agent/src/singbox.rs` | 安装到临时副本 → 严格 `version` 预检 → 有配置时 `check -c` → rename；`installed_version` 把「文件存在但不可执行」归为 `Ok(None)`（下次 ensure 可重装自愈）；`restart()` / `verify()` / 启动收敛分别以 `restart:` / `verify:` / `startup:` 记入 `singbox_apply`；`wait_listening` / `is_listening`；tar 成员名拒绝 `-` 开头与控制字符；成功后删除 `extract-<version>`；同版本跳过补设计说明 |
| `agent/src/rotation.rs` | `From<ControlError>`：transport、≥500、408/429 → retryable，其余 4xx/Decode → fatal；`From<ApplyError>` 保留 kind；进程内重试耗尽后把最后的 retryable 升为 fatal；升级 restore 失败显式升 fatal；启动快路径 `confirm_running` 改为监听窗口 |
| `agent/src/host.rs` | `write` 增加文件 fsync 与目录 fsync（best-effort）；新增 `remove_dir_all` |
| `agent/src/test_support.rs` | FakeHost 注入 `run` 执行错误与连接失败 |
| 文档 | `agent-health.md` 更新 `singbox_apply` 覆盖范围；`agent-modules.md` 模块 7 与统计缺口标为已完成、健康表键数 12 → 14；`node-agent-mcp.md` §8 失败分类口径 |

## 3. 评审中修掉的问题

| 级别 | 问题 | 修法 |
|---|---|---|
| P1 | 启动应用路径直接覆盖旧二进制：错架构但 sha 自洽的资产装上后旧二进制丢失，下次重启起不来 | tmp 安装 + `version` 预检 + `check -c` 现有配置 + rename；`installed_version` 对不可执行文件返回 `Ok(None)` |
| P1（复核期发现） | `confirm_running` 单次探测判死，`failed` 会触发控制面销毁机器；`Type=simple` 先 active 后 bind | 15×1 秒监听窗口；未过才 restart 一次再等一轮 |
| P1（复核期发现） | 备份副本也做 `version` 预检，坏二进制的节点升级失败，自愈入口被堵 | 预检只对 `expect.is_some()`（新下载）；备份/恢复纯复制 |
| P2 | 控制面不可达、5xx 也判 fatal，与契约 §8 不符 | 按类型映射；重试耗尽后升 fatal；408/429 与冻结语义对齐 |
| P2 | 重启/验活失败只在控制面阶段里可见，`get_status` 看不到 | `restart:` / `verify:` / `startup:` 前缀写入 `singbox_apply` |
| P2-1（Vera） | staged 预检对无法解析的版本输出放行，rename 后才严格复检 | 预检改为 `parse_version(...) == Some(want)` |
| P3 | 安装/检查失败分支留 tmp、解包目录不清理、tar 成员名可注入、Linux 上无意义的反斜杠规则、同版本跳过无说明 | 全部随批处理 |

## 4. 已知边界

- **同版本跳过不复查 sha**：重建镜像但版本号不变时不会更新二进制。这是有意选择（文档与注释已写明），版本号必须随内容变化。
- **升级时预检的是旧配置**：若新版本只能跑即将写入的新配置，会被保守拒绝；节点保持旧二进制与旧配置继续服务，不会损坏。
- **启动快路径最坏 30 秒才判 failed**（15+15 秒）：只对真正起不来的节点生效；成功是一秒内返回。
- **同一失败可能记两次**（`restart:` 与 `startup:` 各一条），`singbox_apply` 的连续失败数会偏大，红绿状态不变。
- **启动快路径不持 busy 锁**：启动窗口内若有桌面发起的轮换/升级，两边可能交错 restart。窗口极小，本版未加锁。
- **解包失败不清理** `extract-<version>`（成功必清）：最多每个版本残留约 30 MB，不会累积到失控。
- **升级下载最长约 300 秒**，可超过桌面 180 秒预算：桌面先超时，节点继续完成（有 late-result 日志），属既有行为。
- **verify 的出站探测只证明机器有出网**，不是穿隧验证；穿隧验证需要本地 SS 客户端，仍延后。
- **`Type=simple`**：systemd 报 active 不等于端口已绑。任何「active 即正常」的判断都不能替代监听探测。

## 5. 真机验收清单（延后统一执行）

1. **真实资产**：从 GitHub release 重定向下载，sha256 与控制面一致，安装后 `version` 正常，`extract-<version>` 已被清理。
2. **错架构资产**：用另一架构的 URL 配正确 sha。安装被预检拒绝，旧二进制字节不变、sing-box 继续服务，`singbox_apply` 有 install 失败记录。
3. **坏二进制自愈**：`chmod -x` 或截断现有二进制后执行 `upgrade_singbox`。备份不探测，新版本装上并 active；升级结果里 `installed` 为 `unknown`。
4. **升级回滚**：放一个 sha 正确但启动即退出的 ELF。restart/verify 失败后应恢复 `.bak`、重启并回到旧版本。
5. **systemd 时序**：冷启动时 sing-box 与 agent 同时启动；人为让 sing-box 延迟 5 秒绑定端口，节点仍报 `active`、不发 `failed`。
6. **真死节点**：让 sing-box 无法启动。确认约 30 秒内只发一次 `failed`，且 `get_status` 有 `startup:` 记录。
7. **掉电窗口**：写入配置后立即断电，重启后配置非零长度（fsync 生效）；残留的 tmp 二进制不影响启动。
8. **磁盘满**：在下载 / 解包 / 安装各阶段填满磁盘。错误进 `singbox_apply`，旧二进制未受影响。
9. **出站阻断**：阻断 `1.1.1.1:443`，`verify:` 失败归 retryable，节点仍可被桌面升级或重建。
10. **控制面 5xx / 408 / 429**：临时让控制面返回这些状态，`rotate_credentials` 与 `upgrade_singbox` 应返回 retryable；进程内重试耗尽后变为 fatal。

## 6. 观测口径

`singbox_apply` 一行覆盖整个生命周期，失败原因看 `last_error` 前缀：

| 前缀 | 含义 |
|---|---|
| `install sing-box:` | 下载、sha256、解包、staged 预检、安装失败 |
| `apply:` | 写配置、`check`、unit、restart（经 `apply` 入口）失败 |
| `restart:` | 单独的重启失败（升级与启动快路径） |
| `verify:` | 本机监听或出站探测失败 |
| `startup:` | 启动快路径「配置匹配但未收敛」 |

最终是否收敛仍以控制面 `active` 阶段为准；本模块没有新增健康键。
