> 日期：2026-12-21　范围：仓库根的**主客户端**（`/Applications/Veyl.app`），不是 `client/pc` 的 CLI。
> 性质：现场与机制交接。**不含拟改的代码**，只把证据、口径、开放问题摆齐，供接手的一路直接用。
> 修订：2026-12-21 第三节按复核改写——初稿把 `client/pc` 那条订阅的结果串到了主客户端，并把「走隧道的目标不通」写成「整机黑洞」，两处都已订正；第五节第 2 条的改动面随之收窄。

# 交接：TUN「连着但黑洞」与订阅刷新自锁

## 一、一句话

主客户端的数据面探针（10 秒一次）在跑，「连着但打不开网页」**只报不治**是 `docs/contracts/runtime.md` §4.3 明确的选择（「不做自动切换节点，也不做自动重连……恢复由用户触发」）。上一次真机出现的问题是：隧道连着、节点侧已死，隧道把**整机流量连 App 自己刷新订阅的那条路一起吞掉**，于是拿不到活节点，自锁十几个小时，直到手动断开／重起。

## 二、10:06–10:2x 的现场（健康态，供对照）

- 实例：`/Applications/Veyl.app` pid 69774，10:06:42 由 `bash scripts/dev/tun-dev.sh --kill-existing` 起（日志 `build/logs/tun-dev-20261221-100642.log`）；helper 10:08:00 `spawn pid=69913`（`~/.veyl-dev/helper-logs/{helper,sing-box}.log`）。
- 接管：`utun8` 路由 **2145** 条；`route -n get` 抽样 `8.8.8.8`、`223.5.5.5`、`20.247.166.64`、`110.242.68.66`、`104.16.132.229` **全部** → `utun8`。默认路由仍在 `en0`（`0/1`、`128/1` 由这 2145 条具体网段覆盖，helper 自检那行「关键段缺失」是安装中的瞬时观察）。
- 出网：不绑网卡 `github.com` 200（874ms / 1.47s / 2.87s）、`www.baidu.com` 200（0.17s，走 `route-local` 直连）；sing-box 经 shadowsocks 节点出网（`cp.cloudflare.com` 等）。
- DNS：`scutil --dns` resolver #1 = `127.0.0.1` + `223.5.5.5`（helper 10:08:01 记录「系统 DNS 已指向」）。

## 三、上一实例那一段（12-19 14:18 → 12-21 10:05）

**本节于 2026-12-21 复核后改写**：初稿有两处错——把 `client/pc` 那条订阅的结果串到了主客户端，又把「走隧道的目标不通」写成了「整机黑洞」。下面按复核后的口径，行号是 `build/logs/tun-dev-20261219-141832.log`（同一份 tee 里也含 veyl_lib 的 app 日志）。

**站得住的：**

- 08:31:04.935 `runtime_stop`（L543）→ 08:31:11.876 `TUN 接管已确认 pid=56941 tun=utun8 routes=完整`（L571）：一次手动「断开→重新连接」的全过程。
- 08:3x 对这条刚连起来的隧道实测：**不绑网卡** → `github.com` `SSL_ERROR_SYSCALL`；**`IP_BOUND_IF` 绑 `en0`** → 两次 HEAD 均 200（89ms / 112ms）。底层链路没坏，坏的是节点侧；**走这条隧道的目标不通**。
- **但不是整机黑洞**：08:32–10:05 之间 App 自己的控制面响应 **25 条、全 200**（`/v1/wallet` 在 09:21–09:40 多次 200，L600–L1042 区间）。控制面那条路没有经过这个死节点，而且**原因在源码里是写死的（原初稿标为待证，现已证实）**：自有域名永远直连——`src-tauri/src/control_plane/env.rs:149` `control_domain_suffixes_for` 无条件把 `BASE_DOMAIN`（`env.rs:17` = `dessage.org`）推进后缀表（注释「自有域名永远直连：种子源也在它下面，dev 构建同样要能拉种子」）；`src-tauri/src/rules/plan.rs:274-282` 把这条规则钉在「内网直连之后、所有分流之前」（`outbound=direct`，注释「控制面与种子源永远直连——它们由 App 自己管理，不能交给 App 管理的隧道」）；`plan.rs:340-347` 另有一条 DNS 规则把同批域名指向 `dns-local-1`（「解析若借道隧道，隧道坏了照样拿不到控制面」）；`plan.rs:63-66` 的 `RouteInput::control_domains` 文档同样写着「隧道坏掉时控制面不能跟着一起断，智能诊断与凭据刷新都要靠它」。契约侧早有这句：`docs/contracts/routing.md:171`「控制面与种子源都在主域 `dessage.org` 下，按该后缀直连」，顺序见同文件 §3.6（`:227`）。所以 IP 层确实进了隧道口（`route -n get 104.21.66.16 → utun8`），隧道内的规则再把它 direct 出去、不经节点——与 25/25 条 200 对得上：不是巧合，是设计。
- 这一段最早的失败是 10:00:44 `GET /v1/servers` `kind=timeout`（L1000）与 10:05:52 `GET /v1/wallet` `kind=dns`（L1042），都落在实例被替换的窗口里。

**不成立的（初稿之误）：**

- 「订阅刷新失败一路到 10:05」：`state=offline` 共 22 处，最后一次是 12-21 07:39:04（L500），**全部在 08:31 手动重连之前**；08:31 之后到实例替换前没有任何刷新行——09 点 60 条 `node_refresh` 全是 `reason=not_due`，即根本没跑。
- 「08:31:04 的断开与订阅刷新成功是同一秒」：**没有这一行**。L538 那条 200 是 `08:31:01.933 GET /v1/wallet`（控制面，不是订阅），比断开早 3 秒。
- 订阅刷新与隧道之间是否有因果：**本日志证明不了**。失败行只写 `reason=provider_unavailable`（12-19 14:18:38，L66）、`reason=offline`（L67）、`reason=fetch_failed`（14:20:21 手动那次，L167），没有「被隧道吞」的证据。

**「自锁」降级为待证假设**：只有订阅源那条路确实走隧道、且节点已死时，才会出现「刷不了 → 旧列表里挑」。本次日志既不支持也不否定；先要证的是「订阅源走哪条路」（与上面控制面那条待证是同一件事）。

**用户侧的出路**：界面文案写着「先点『断开』停掉隧道，再选一个节点连接」（`src/i18n/zh.ts:605`）——断开即撤隧道与它铺的路由，流量回物理链路（机制推断，未在此处单独实测）。而两个动作里「重新连接」在节点本身已死时大概率空转：08:31 那次重连之后我实测仍是黑洞，就是这条的直接例证（见五.3）。

## 四、代码侧口径（供接手核）

- `src-tauri/src/lifecycle.rs:569` `TUN_DATA_PLANE_INTERVAL = 10s`；`spawn_tun_data_plane_loop`（:583）每拍跑 `DataPlaneProbe::direct(DEFAULT_DATA_PLANE_PROBE)`；探测目标是 `http://cp.cloudflare.com/generate_204`（`src-tauri/src/runtime/manager.rs:22`）。
- 判据是「经 TUN 出网的普通请求」（不设代理、由系统路由接管），**不看有没有流量**；失败去抖在 session 内，**连续两次**才置 `false`（`lifecycle.rs:615-617`）。
- 发事件：`emit_tun_health`（`lifecycle.rs:718`）带完整 `health`；节点可达性结论另存三态，注释写明「本批不推导、不切节点、不上界面」（`lifecycle.rs:621-635`）。
- **消费者**：只有事件与诊断报告（`src-tauri/src/tools/services.rs:3261` `data_plane_check` → `app.data_plane`）。没有任何一处据此断开、回退到 Proxy 或切节点。
- 契约依据：`docs/contracts/runtime.md` §2.3.1（`data_plane` 判定口径）、§4.3（恢复与消费方责任）。§4.3 把「不自动切换／不自动重连」写成明确取向，原因是探测失败分不出「节点坏了／本地上游断了／探测目标临时不可达」，且自动切换会让用户不知道自己在哪台服务器上；同节列出消费方**最少要做**的三件事（状态词不得只写「已连接」、给 `health.checked_at` 新鲜度、给「重新连接」「更换节点」两个不依赖 AI 的动作）。

## 五、开放问题（接手要点）

1. ~~界面是否真的照 §4.3 做了~~ —— **已补齐（2026-12-21 由「主客户端服务器连接失败」会话给出，我逐处核过当前工作树）**：三件最少动作早就落地，且提交早于那十几个小时（`74f2cfd4` 2026-11-12「连着但流量出不去，界面不再说『已连接』」、`aa992608` 2026-12-10）。状态词 `src/components/ConnectionStage.tsx:873` 用 `console.state.noTraffic`「已连接，不通」（`src/i18n/zh.ts:612`）；判定唯一入口 `src/ui/dataPlane.ts:11 dataPlaneDown`（要求 `state=running` ＋ `health.data_plane === false` ＋ `checked_at` 在 `DATA_PLANE_FRESH_MS`(:4) = 30s 内）；归因句 `ConnectionStage.tsx:1497-1501`（`nodeUnreachable` → 「当前节点连不上。」`zh.ts:603`／`nodeReachable` → 「节点能连上，但流量没出去，问题更像在本机的隧道或代理设置上。」`zh.ts:604`，`null` 时不显示）；两个动作 `ConnectionStage.tsx:1517`（`failed || noTraffic` 时主按钮切「重新连接」`zh.ts:779`），换节点由 `zh.ts:602/605/606` 指路、不依赖 AI。事件链路 `src/agent/protocol.ts:340/342`（`data_plane`／`node_reachable`）→ `src/agent/bridge.ts:1683/1726`（落 `runtime.health`）。
   - **两条保留，别当结论**：① `checked_at` 只用于 30s 新鲜度判定，没有作为时间戳显示给用户（严格读 §4.3 那句只算做了一半）；② 双方都没有「那几小时屏幕上显示了什么」的回顾证据（`health` 不落日志、实例已换）——上面是**当前代码路径**，不是当时的运行快照。
2. **要不要让「用户订阅源」绕开隧道**（先证后改，现已收窄到具体对象）：控制面与**种子源**都免疫（都在 `dessage.org` 下，按源码与契约永远直连，见第三节），所以真正会走隧道的只有**用户自己那条第三方订阅**（日志里 `sub_aaca4191fe7ca7d5`，其刷新型 `state=offline`）。口子要写准——要绕的是「用户订阅源这条 URL」，**不是「订阅刷新」这个动作本身**。
   **反方一并写在这里**：用户订阅 URL 本身可能在国内直连打不开，让它绕开隧道（走直连出口／绑物理网卡）反而可能连不上——所以这是要真设计的取舍，不是顺手改。可选方向（都待证）：按订阅源逐个选路；或在刷新失败时明确告诉用户「这条订阅的域名走直连不通」，把选择交给他。不谈自动切换。
3. **「重新连接」在节点已死时是不是空转**：§4.3 要求的两个动作里，「重新连接」用同一套配置重连同一个节点，节点本身死了就大概率原地打转。是否值得在 `nodeUnreachable`（判定已存在，`dataPlane.ts:22`）为真时把它换成更相关的引导（例如直接把「换节点」提到主位）。这条不属于契约违反，是两动作的可用性问题。
4. **要不要有 CLI 那边的分辨**：`client/pc` 的 `0d168cff` 在唤醒探活里先分「节点不可用」与「底层链路没起来」（后者不处置）；其在 `AllNodesDown` 时**会断开**，与主客户端 §4.3 的取向相反。两个产品两套契约，需分别确认，别互相照抄。

## 六、约束与不要动

- 改动落在仓库根 `src-tauri/`，**越界**于「代码改动限定在 `client/`」的约定——动手前先问用户。
- 工作树里当前有别的会话未提交的 5 个文件（`src/App.tsx`、`src/App.trial.test.tsx`、`src/components/ConnectionStage.tsx`、`src/myservers/useMyServers.ts`、`src/myservers/useMyServers.test.tsx`）＋ 另一会话的 `client/pc/src-tauri/src/commands.rs`：**不要 `git add -A`**。
- 本机临时复现件（未入库，可随手删）：`/tmp/veyl-recovery/en0proxy.py`（只绑 `en0` 的本地 CONNECT 代理，端口 18080，已停）、`probe.py`。
