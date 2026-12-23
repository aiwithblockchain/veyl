# 契约：分流与 DNS

> 契约版本：`1.7.1`（**已并入**。并入时基线：`commands.md` 2.3.1 / `events.md` 2.1.0 / `tools.md` 3.2.0 / `runtime.md` 2.1.0 / `data-model.md` 3。此后各文件独立演进，一律以各文件头为准，本行不再追更）
> 状态：**已定稿并并入**，2026-11-04。`capabilities.md` 由 PM 维护，本文件不改它。
> 依据：`docs/user-flows.md` §1.4、`docs/config-execution.md` §7、`docs/capabilities.md` G/I 组、`docs/tun-mode.md` §3/§5、`docs/upgrade.md` §3、`docs/review-checklist.md` B3-01～B3-08
> 实现：`src-tauri/src/config/`（生成）、`src-tauri/src/rules/`（资源与更新）、Clash API（热切换）

---

## 0. 一句话

**规则数据随包、按需加载；三种分流模式由同一份超集配置表达；同一家族内用 selector 免重启切换；DNS 与分流由同一个 `RoutePlan` 一次生成，不写第二份分类。**

---

## 1. 名词

| 名词 | 定义 |
|---|---|
| **规则集（rule set）** | 一个 `.srs` 文件，sing-box 通过 `route.rule_set` 引用。上游只发这个格式 |
| **分类（category）** | 面向 AI 与 UI 的语义单位，如 `openai`、`google`。一个分类可对应 1–N 个规则集 |
| **规则数据（rules bundle）** | 随包/可更新的归档，含全部 `.srs`、`manifest.json`、`categories.json` |
| **分流模式（routing mode）** | `direct`（本地直连，其余走 VPN）/ `proxy_all`（全部走 VPN）/ `proxy_selected`（指定服务走 VPN） |
| **默认家族** | `direct` 与 `proxy_all` 合称「默认走 VPN 家族」；`proxy_selected` 是「默认直连家族」 |
| **RoutePlan** | 生成器内部的一次计算结果，同时产出 `route` 与 `dns` 两段。**唯一事实来源** |

---

## 2. 规则数据：怎么随包、怎么按需加载

### 2.1 随包归档

```
src-tauri/resources/rules/
  veyl-rules-<version>.tar.zst     # 2.25 MiB 级别，约 2,233 个 .srs
  LICENSE-GPL-3.0.txt
  SOURCE.txt                       # 上游仓库、tag、抓取时间
```

- **归档随安装包**，不在安装包里铺 2,233 个文件——文件数会让 macOS 签名与增量更新变慢。
- 首次启动解压到 `app_data/rules/<version>/`，写入 `rules_state`。
- 解压失败 → `RULES_NOT_READY`，**不降级成全局代理**（见 §10）。
- **APP 升级时的基线切换**：启动时若 `bundled_version` 比 `rules_state.active_version` 新（按 `<日期>.<序号>` 比较），解压新基线并切换；若用户已在线更新到更新版本，则保留用户的。

### 2.2 目录形态

```
app_data/rules/<version>/
  manifest.json
  categories.json
  geosite/<tag>.srs
  geoip/<cc>.srs
```

`manifest.json`：

```json
{
  "schema": 1,
  "version": "2026-11-03.1",
  "source": { "geosite_tag": "20261102203016", "geoip_tag": "20261012" },
  "items": [
    { "id": "geosite-cn", "kind": "geosite", "file": "geosite/cn.srs",
      "sha256": "<hex>", "bytes": 123456 }
  ]
}
```

`categories.json`（能力 I1 的数据源）：

```json
{
  "schema": 1,
  "version": "2026-11-03.1",
  "categories": [
    { "id": "openai", "name_zh": "ChatGPT / OpenAI", "name_en": "OpenAI",
      "description": "OpenAI 的网页与 API 域名", "item_count": 12,
      "rule_sets": ["geosite-openai"], "dns_classifiable": true }
  ]
}
```

### 2.3 按需加载

生成配置时**只把实际引用的规则集写进 `route.rule_set`**。sing-box 只加载被引用的文件，未引用的 2,233 个文件只占磁盘、不占内存。

一个配置最多引用：

| 来源 | 规则集 |
|---|---|
| 本地层（仅 `direct` 模式） | CN：`geosite-cn` + `geoip-cn`；其它国家：`geoip-<cc>` |
| 目标层（`proxy_selected`） | 每个目标分类的 `rule_sets` |
| 自定义规则里的分类 | 每个分类的 `rule_sets` |
| 固定 | 无（私网用 `ip_is_private`，不引规则集） |

**上限保护**：单个配置引用的规则集 > 32 个 → `PRECONDITION_FAILED / too_many_rule_sets`。正常人不会到这个量级；到了说明意图该被拆成两套配置。

### 2.4 构建期校验

构建脚本必须：

1. 解压归档，逐条比对 `manifest.items[].sha256` 与文件内容，不一致 → **构建失败**。
2. 校验 `categories.json` 里每个 `rule_sets` 都能在 manifest 里找到。
3. 把归档整体 hash 写进构建产物，APP 启动时比对（归档被替换是供应链攻击）。

理由见 `docs/upgrade.md` §5：TweetPilot 有过「忘了 bump 版本，老用户永久停在旧版」的事故，构建期校验是唯一能挡住它的地方。

### 2.5 更新

| 环节 | 做法 |
|---|---|
| 源 | **我们自己发布的归档**（GitHub Releases / Pages），不直接拉上游 2,233 个文件 |
| 触发 | **时机不变**：启动 5 分钟后一次；之后每 6 小时；连接失败且当前用种子节点时立即强制刷新一次；设置页手动「更新规则数据」。**不依赖连接**，但也不提前到启动瞬间——首启正在拉种子，叠加会互相抢 |
| 前置 | **不要求已连接**。先直连尝试（每次重新解析 DNS）；直连失败且已连接 → 经代理重试；仍未成功或未连接 → 排队，下次连接成功后自动重试。**代理是兜底，不是唯一路径** |
| 下载 | 临时目录，校验归档 `sha256` + 逐条 `manifest`，不覆盖当前版本。网络失败重试，**每次重试重新解析 DNS**，不复用上次的 IP |
| 切换 | 解压到 `<new-version>.tmp` → 校验 → rename 为 `<new-version>` → 更新 `rules_state.active_version`（单事务） |
| 旧版本 | 保留上一版目录；新版本 `sing-box check` 通过后删除更旧的版本 |
| 生效 | **下次连接**。路由不能热重载（`user-flows.md` §1.4 实测） |
| 失败 | 静默保留当前版本；记录失败的域名与解析到的 IP；`rules_status.checked_at` 更新；不插卡 |

手动更新在未连接时同样先直连尝试；直连失败才返回 `queued: true`，不报 `not_connected`。

---

## 3. 三种分流模式怎么落成 `route.rules` + `final`

### 3.1 出站结构（`direct` / `proxy_all` 共用）

```json
"outbounds": [
  { "type": "selector", "tag": "proxy", "outbounds": ["node-<id>", "..."], "default": "node-<当前节点>" },
  { "type": "direct", "tag": "direct" },
  { "type": "selector", "tag": "route-local", "outbounds": ["direct", "proxy"], "default": "direct" }
]
```

> `proxy_selected` 不生成 `route-local`，只生成 `proxy` 与 `direct`（见 §3.4）。

| tag | 用途 | 谁改 |
|---|---|---|
| `proxy` | 节点选择器（B2 换节点） | `node_switch` |
| `direct` | 直连 | 不变 |
| `route-local` | 「本地直连」那一层走哪；**只在 `direct` / `proxy_all` 生成** | **只在 `direct` ↔ `proxy_all` 之间热切** |

`route-local` 的 `outbounds` 里包含 `proxy`（一个 selector 引用另一个 selector）。sing-box 支持嵌套组，1.14.4 的发布记录还专门修过嵌套组的解析；生成后仍以 `sing-box check` 为准。若某个版本不支持，退化方案是 `route-local` 直接列出全部 `node-<id>` + `direct`，并在 `node_switch` 时同步它的选择——**两条路只选一条，不能同时存在**。

**不启用 `experimental.cache_file` 的 selector 记忆**：模式的唯一事实来源是 `configs.routing_mode`，重启后按配置重建；让 selector 自己记住上次选择会出现「库里的模式与运行时不符」。

### 3.2 模式 A：`direct`（本地直连，其余走 VPN）

```json
"route": {
  "rule_set": [
    { "tag": "geosite-cn", "type": "local", "format": "binary", "path": "<abs>/geosite/cn.srs" },
    { "tag": "geoip-cn",   "type": "local", "format": "binary", "path": "<abs>/geoip/cn.srs" }
  ],
  "rules": [
    { "ip_is_private": true, "action": "route", "outbound": "direct" },
    { "domain_suffix": ["dessage.org"], "action": "route", "outbound": "direct" },
    { "domain": [
        "account.apple.com", "appleid.apple.com", "idmsa.apple.com", "gsa.apple.com", "iforgot.apple.com",
        "amp-account.apps.apple.com", "auth.apps.apple.com", "buy.apps.apple.com",
        "p56-buy.itunes.apple.com", "api.apple-cloudkit.com", "appstoreconnect.apple.com",
        "notary-submissions-prod.s3-accelerate.amazonaws.com"
      ], "action": "route", "outbound": "route-local" },
    { "rule_set": ["geosite-cn", "geoip-cn"], "action": "route", "outbound": "route-local" }
  ],
  "final": "proxy"
}
```

第二条是 App 自己的控制通道（控制面与种子源都在主域 `dessage.org` 下，按该后缀直连），**永远直连**，见 §3.6。

第三条是「国内可直连的境外服务」（§3.8）。它**在 `direct` 与 `proxy_all` 下都生成**，出站写 `route-local` 而不是 `direct`：智能模式下 selector 默认 `direct`，全局模式下默认 `proxy`，于是 A↔B 热切（只拨 selector、不重建配置）两个方向都成立。route 与 DNS 用同一份清单生成，DNS 侧同样两条模式都生成。

生成时 `route-local` 的 `default` 按库里的模式填：`direct` 模式填 `direct`，`proxy_all` 填 `proxy`。运行时热切只是改这一个 selector 的当前值。

上面的 `rule_set` 是 CN 用户的形态；其它国家把两项换成单个 `geoip-<cc>`，路由骨架与 selector 完全不变（§3.7）。

### 3.3 模式 B：`proxy_all`（全部走 VPN）

规则与 A **完全相同**，只是把 selector 切到 `proxy`：

```
route-local = proxy
```

于是本地层规则命中的流量也走 `proxy`，`final` 仍是 `proxy` → 全部进隧道。

国内可直连的境外服务那条规则**照样存在**（出站同为 `route-local`，§3.8）：selector 切到 `proxy` 后它同样经节点送回，不会在全局模式下残留一个直连例外；反向切回智能时也不需要重建配置，selector 拨回 `direct` 即恢复直连。

**A ↔ B 的切换 = 一次 `PUT /proxies/route-local`，不改配置文件、不重启、不断流**（B3-02）。

### 3.4 模式 C：`proxy_selected`（指定服务走 VPN，其余直连）

```json
"route": {
  "rule_set": [
    { "tag": "geosite-openai", "type": "local", "format": "binary", "path": "..." },
    { "tag": "geosite-google", "type": "local", "format": "binary", "path": "..." }
  ],
  "rules": [
    { "ip_is_private": true, "action": "route", "outbound": "direct" },
    { "domain_suffix": ["dessage.org"], "action": "route", "outbound": "direct" },
    { "rule_set": ["geosite-openai", "geosite-google"], "action": "route", "outbound": "proxy" }
  ],
  "final": "direct"
}
```

- **不加载** `geosite-cn` / `geoip-cn`：`final = direct` 已经覆盖「其余直连」。
- 目标分类为空 → 生成配置时 `PRECONDITION_FAILED / route_targets_empty`。全部直连的配置没有存在意义（用户要的就是「指定服务走 VPN」）。

### 3.5 三模式对照

| | `direct` | `proxy_all` | `proxy_selected` |
|---|---|---|---|
| 本地层规则 | 有 | 有 | 无 |
| `route-local` | `direct` | `proxy` | 不存在 |
| `final` | `proxy` | `proxy` | `direct` |
| 目标分类规则 | 无 | 无 | 有 |
| 国内可直连境外服务（§3.8） | 有，出站 `route-local`（默认 `direct`） | 有，出站 `route-local`（默认 `proxy`） | 无 |
| 本地层规则集 | CN：`geosite-cn`+`geoip-cn`；其它：`geoip-<cc>`；**未知：无** | 同左 | 无 |
| 能否热切 | ↔ `proxy_all` | ↔ `direct` | **否** |

> DNS 那一层不随这张表走：它由「地区 + 模式」共同决定，见 §6.2。非中国的 `direct` / `proxy_all` 是 `route.final = proxy` 而 `dns.final = local`——**两个 final 本来就可以不一致**，它们分别管流量默认出口与解析默认出口。

### 3.6 顺序（不可变）

```
sniff → hijack-dns →（仅 Windows TUN）ip_version 6 reject → ip_is_private → 控制通道直连 → 自定义规则 →（CN 默认家族）国内可直连的境外服务 → 本地层/目标层 → QUIC 拒绝 → final
```

- `sniff` 必须在最前（`tun-mode.md` §3）。
- `hijack-dns` 必须在 `ip_is_private` 与分流之前，且 sniffer 列表必须含 `dns`。
- **QUIC 拒绝**（`{"protocol": "quic", "action": "reject"}`）：TUN 模式下所有平台固定插一条，位置在本地层/目标层之后、`final` 之前。只拒「要出海」的 QUIC——命中直连规则的 QUIC 不受影响。原因：YouTube 等客户端只发起 QUIC，而 UDP 经节点没有回包时它们会一直等 QUIC、不回落 TCP（Windows 2026-11-20、Android 2026-12-05 真机均复现「连上了但视频打不开」）。系统代理模式不经过 TUN，没有这条规则。

- **Windows TUN 的 IPv6 拒绝**：`sniff` / `hijack-dns` 之后、plan 规则（`ip_is_private` 起）之前，Windows TUN 固定插一条 `{"ip_version": 6, "action": "reject"}`（`config/builder.rs` 的 `build_routed_multi`）。它不依赖任何分流命中：**进入隧道的** IPv6 目的地一律拒绝；排除表内的 v6 段（`fc00::/7`、`fe80::/10`、`ff00::/8`、`::1/128`、`64:ff9b::/96`、`2002::/16`、节点旁路 `/128` 及用户 `/64` 以内排除）直连物理网卡，属预期直连。macOS 与系统代理模式没有这条规则。
- **控制通道直连**（`domain_suffix` → `direct`）紧跟内网直连，排在所有分流之前，用户规则也不能覆盖。控制面与种子源由 App 自己管理，**不能交给 App 管理的隧道**：2026-11-22 真机实测，轮换正在使用的节点时节点重启，经隧道发出的 `/credentials` 与 `/v1/servers` 连续 `tls handshake eof`，本机凭据只能等用户断开后才补上，智能诊断也拿不到数据。域名列表由 `control_plane::env::control_domain_suffixes()` 给出（控制面 host 不在主域下时单独加入，否则由 `dessage.org` 后缀覆盖）；探测用的临时运行时传空列表，不生成这条规则。
- **国内可直连的境外服务**（仅 `region = cn` 且 `mode` 为 `direct` / `proxy_all`）：一条 `domain` → `route-local`；两种模式共用同一份配置，热切只拨 selector，所以规则必须两边都生成。同一份清单也生成 `dns.rules` 的 `dns-local-1`；不看规则集是否降级。见 §3.8。
- 自定义规则在预置规则**之前**，用户覆盖优先。
- 顺序错是**静默失效**，B3-03 会用脚本断言索引严格递增。

### 3.7 所有国家都支持 `direct`，依据与 DNS 策略不同

产品负责人 2026-11-04 明确：**本国直连对所有国家都成立**；非中国改用本地 DNS 解析。

| 地区 | 本地层规则集 | 判定精度 | DNS 策略 |
|---|---|---|---|
| CN | `geosite-cn` + `geoip-cn` | 域名级 + IP 级 | 按域名分流：本地规则集 → local，其余 → remote |
| 其它国家 | `geoip-<cc>`（如 `geoip-jp`） | **仅 IP 级近似** | **所有域名走本地 DNS 直连解析**，再用 IP 判定走直连还是 VPN |
| 未知 | **无** | — | 国际组（`1.1.1.1` / `8.8.8.8`），不做本地直连层 |

**为什么非中国必须本地解析**：若走代理 DNS，本地网站会被解析成境外 IP，`geoip-<cc>` 判不出本地，`direct` 等于没生效——那还不如不提供这个选项。

**代价是 DNS 泄漏**：本地 DNS 能看到用户查询的域名。这与产品「默认不防泄漏」的方针一致，**不额外弹提示、不在文案里承诺防护**（`user-flows.md` §5 的例外小节）。

- 非中国用户的 `direct` 模式**照常提供服务**，不报错、不隐藏。
- **文案仍要如实说明近似**：「尽量让你的本地网站直连；判断按 IP 归属，可能有个别网站不准」。
- 地区判定来自系统时区 / 系统区域 / `LANG`（`VEYL_REGION` 可显式覆盖），**离线、不测 IP**；判不出就是未知，**不再回落 `cn`**。
- 未知地区 + 用户手选「本地网站直连」：没有本地规则集，实际等价于「全部走 VPN」；界面如实说明（`design/create-config.md` §7.4.1）。

### 3.8 国内可直连的境外服务

有些境外厂商的服务在中国大陆**可以直连**，但经机房（节点）出口访问时会被对方按来源 IP 拒绝。2026-12-08 实测：中国用户 + TUN + 智能模式（`region = cn`、`mode = direct`，出口为自建 DigitalOcean 新加坡节点）访问 `https://account.apple.com/` 返回 **502**（响应头 `Server: Apple`，是 Apple 自己的错误页）；`appleid.apple.com` 502/302 抖动、`iforgot.apple.com` 502。同一隧道出口访问 `idmsa.apple.com`、`www.icloud.com`、`www.apple.com` 正常（后者解析到国区 CDN，本来就走直连）；去掉隧道直连 Apple 账号页正常。**隧道没坏**——是分流把这几台账号主机送出了国，而 Apple 拒绝机房来源 IP。它们不在 `cn.srs`，也不在 `apple@cn.srs`，`geosite-cn` 覆盖不到。另有一类表现为访问被判异常：直连路径正常，经机房出口访问时被 Apple 判定这次访问非法/异常（账号页报错、动作被拦，不返回 502），按同一机制列入清单，判据见下文「怎么扩充」第 3 类。这类里时延差只是辅助观察，不单独作为纳入理由。

因此 CN 的默认家族在直连层**之前**多一条独立的**国内可直连的境外服务**规则（不以 `.srs` 命中为前提）：

- **只在 `region = cn` 且 `mode` 为 `direct` / `proxy_all` 时生成**；`proxy_selected`（没有 `route-local` 出站）与其它地区不生成。
- `route.rules` 排在「内网直连 → 控制通道直连」之后、「本地规则集 → `route-local`」之前，出站是 **`route-local`**；`dns.rules` 用**同一份清单**把同一组域名指向 `dns-local-1`，排在控制通道 DNS 规则之后、geosite 规则之前。**route 与 DNS 不允许写两份清单**（§6.2 同源不变量）。

  清单不在代码里：它是随安装包分发、与规则归档同目录的 `src-tauri/resources/rules/direct-exceptions.json`，安装时拷进 `rules/<version>/`；`rules::plan::build` 从 `InstalledRules.direct_exceptions` 读 `regions["cn"]`。生成结果与语义和 1.6.0 的常量实现一致，只是数据的住处变了。

  控制面 profile 不做地区门控：它没有 `region` 概念，`request.cf.country` 记的是拉取地不是使用地；现有 profile 本来就无条件把 `geosite-cn` / `geoip-cn` 直连，例外清单按同一口径无条件生成。
- **为什么两种模式都生成、且出站用 `route-local`**：A↔B 热切只拨 `route-local` selector、不重建配置（§4.1）。若规则只在 `direct` 生成，切到智能后运行配置里没有它，Apple 账号仍走节点、要重连才修；反向切到全局又会残留一条 `direct` 直连例外。两边都生成并写 `route-local`，selector 默认值决定去向：智能下 `direct`，全局下 `proxy`。DNS 侧不随热切变化，所以同样两种模式都写 `dns-local-1`。**全局模式下的 DNS 变化**：这条规则出站是 `route-local`→`proxy`，经节点送回，行为与改动前一致；但解析仍指向 `dns-local-1`，即清单里这些主机在 CN 的全局模式下由远程 DoH 改为本地解析。这沿用 `geosite-cn` 在 `proxy_all` 下已本地解析的既定口径（§6.2）。
- 不依赖任何 `.srs`：本地层因规则集缺失降级（`local_downgraded`）时，这条清单规则仍然生效。
- 按 `domain`（精确主机）匹配，不用 `domain_suffix`，避免把同域下的其它主机一并带进直连层。
- 自定义规则（`rule_custom` / `config_rules`）尚未实现；实现后按 §3.6 应排在预置规则之前，届时才谈得上「用户把这些主机改回走 VPN」。

**数据坏了会怎样**：清单文件缺失、读不动或 JSON 解析失败时，加载一律退成空清单并打 `warn`——只少一条直连例外（行为退回修复前），**不会让路由构建失败**，也不影响连接。清单不参与规则归档的 manifest 校验（它随安装包签名分发），也没有联网更新通道。桌面端随 App 版本发布更新；手机与 CLI 的 profile 由控制面直接引用同一份清单生成（sing-box JSON 的 route 与 DNS 各一条、Clash / Shadowrocket 为逐主机 DOMAIN 规则），控制面重新部署后生效——客户端下次拉取 profile 时拿到新规则（PC 启动后自动刷新一次、之后每小时；手机端按各自刷新策略）。

**怎么扩充**：操作路径是「改 `direct-exceptions.json` → 在下面的表格里补依据 → 随版本发布」。清单只收三类境外主机，**不能凭记忆加**：

1. **实测例外**：在**直连路径**下实测可达、且经机房出口会被拒绝。这是本清单的主体，加之前必须同时验证这两点。
2. **随链路纳入**：已确认属于同一条账号链路的主机，为避免流程中途换路可以一并纳入，但必须在表里如实标注「未单独实测」，不得把它算作实测依据。
3. **经机房出口被判异常（非 502）**：它与第 1 类的验证路径相同（直连可达 vs 经节点异常），区别只在拒绝形式：不返回 502，而是页面判异常、动作被拦；时延差（每条 TCP/TLS 连接多约 0.2–0.35s、域名解析多约 0.1s）降为辅助证据，不作纳入主判据，但两路数字仍需记录。

当前清单（即 `direct-exceptions.json` 的 `regions.cn`）：

| 主机 | 依据（2026-12-08 / 2026-12-23） |
|---|---|
| `account.apple.com` | 隧道出口 502（`Server: Apple`），直连正常 |
| `appleid.apple.com` | 隧道出口 502/302 抖动，直连正常 |
| `idmsa.apple.com` | 隧道出口 200；属 Apple 账号登录链路，一并直连避免流程中途换路（未单独做直连对照） |
| `gsa.apple.com` | Apple 账号服务主机，随账号流程一并纳入；已确认不在 `cn.srs`，未单独实测 |
| `iforgot.apple.com` | 隧道出口 502，直连正常 |
| `amp-account.apps.apple.com` | 经节点访问 App Store 账号页被判异常（用户实测）；**账号页主接口**。辅证：直连 TLS 0.41s vs 经节点 0.67s（+0.26s） |
| `auth.apps.apple.com` | 经节点访问 App Store 账号页被判异常（用户实测）；账号鉴权。辅证：直连 TLS 0.40s vs 经节点 0.65s（+0.25s） |
| `buy.apps.apple.com` | 经节点访问 App Store 账号页被判异常（用户实测）；购买接口。辅证：直连 TLS 0.22s vs 经节点 0.55s（+0.33s）。直连时支付请求源 IP 为本地 IP（与不经 VPN 时一致）。 |
| `p56-buy.itunes.apple.com` | 经节点访问 App Store 账号页被判异常（用户实测）；iTunes Store 购买接口。辅证：直连 TLS 0.22s vs 经节点 0.56s（+0.34s）。直连时支付请求源 IP 为本地 IP（与不经 VPN 时一致）。 |
| `api.apple-cloudkit.com` | 经节点访问 App Store 账号页被判异常（用户实测）；账号页依赖的 CloudKit 接口。辅证：直连 TLS 0.11s vs 经节点 0.32s（+0.21s）。CloudKit 为第三方 App 共用接口，全局模式下这部分也直连。 |
| `appstoreconnect.apple.com` | 2026-12-23 本机实测：`notarytool` 走 Veyl TUN 时 `/notary/v2` 经节点、103 MB 上传长时间卡在低速；断开 Veyl 直连后同一命令正常公证（走本机 en0）。Xcode/notarytool 公证 API 端点。 |
| `notary-submissions-prod.s3-accelerate.amazonaws.com` | 2026-12-23 本机实测：`appstoreconnect.apple.com` 已直连后，`notarytool` 上传仍卡住；sing-box 日志显示公证上传命中该主机并走到 `outbound/shadowsocks`，直连 en0 后同一上传正常完成并 Accepted。Apple 公证上传端点（S3 accelerate）。 |

DNS 侧同样是辅助证据：直连本地解析 14ms，经节点远程 DoH 110ms。

第 6–10 行（App Store 账号页）来自同一次账号页访问的整体实测：日志确认这些主机当时都走节点，切直连后页面恢复；未逐主机单独复现。`appstoreconnect.apple.com` 与 `notary-submissions-prod.s3-accelerate.amazonaws.com` 按第 1 类实测例外纳入：经 TUN 上传无法正常完成，直连 en0 后公证正常。

与 geosite/geoip 层的关系：这组主机**不在** `cn.srs` / `apple@cn.srs`，规则集覆盖不到；geosite/geoip 仍是主体直连层，本清单只补「在中国大陆可直连、经机房出口被判异常」这一类例外。将来同类服务（如微软账号）沿用同一机制扩充这份数据文件，而不是新增规则集。

---

## 4. 热切换协议

### 4.1 `route_set_mode`

| 当前 | 目标 | 已连接时 |
|---|---|---|
| `direct` | `proxy_all` | **热切**：`PUT /proxies/route-local {"name":"proxy"}` |
| `proxy_all` | `direct` | **热切**：`PUT /proxies/route-local {"name":"direct"}` |
| 任一家族 | 另一家族（涉及 `proxy_selected`） | **先确认，再断开重连**；未确认时拒绝 |

跨家族切换需要换 `final`，而 `final` 不能热重载（`user-flows.md` §1.4 实测：`PUT /configs` 返回 204 但不生效）。因此：

- 已连接 + 跨家族 + **没有 `confirmReconnect: true`** → `PRECONDITION_FAILED`，`details.reason = "will_disconnect"`，`details { applied_mode, target_mode }`。**不静默切断**。
  确认文案必须包含两点：会断开一次并自动重连；**域名解析方式也会改变**（§6.4）。
- 带 `confirmReconnect: true` → Host 按 `runtime_stop` → 写库 → `runtime_start` 的顺序执行（与 `config_activate` 的确认语义同等对待），返回 `reconnect = "reconnected" | "reconnect_failed"`。
- 未连接 → 只写库，不需要确认。

与能力 G2 的口径一致：G2 写的是「切换分流方式（A/B）」——热切只承诺 A/B。

### 4.2 读回校验

每次热切写完后**读回两个 selector 的实际值**，据此给出 `applied_mode`，而不是假定成功：

```
(route-local, final) = (direct, proxy) → direct
(route-local, final) = (proxy,  proxy) → proxy_all
(route-local, final) 不存在 / final=direct → proxy_selected
```

- `applied_mode` 与 `applied_revision` 一律取自 **`RuntimeSnapshot`**（`applied_route_revision`），不是从库里推；断开后为 `null`。
- `proxy_selected` 没有 `route-local`，`applied_mode` 取快照里建连时记录的模式。
- 写失败或读回不一致 → `PRECONDITION_FAILED / route_switch_failed`，**库里模式不变**，并尝试把 selector 恢复到切换前的值。
- 部分失败的处理顺序：先写目标值，失败则写回旧值；两次都失败只记日志并报告 `applied_mode` 的真实值，不改库。

### 4.3 不影响已有连接

selector 只影响**新连接**；已建立的连接继续走原出口直到自然结束（B3-02 的验证方式就是持续 curl 观察 30 秒零失败）。这是 sing-box 的行为，不改。

---

## 5. 自定义规则

### 5.1 语义

用户或 AI 指定的、叠加在预置规则之上的覆盖。**不随种子/规则数据更新被覆盖**（B3-04）。

| 字段 | 取值 | 说明 |
|---|---|---|
| `action` | `proxy` / `direct` | 这条命中后走哪 |
| `match_type` | `domain` / `domain_suffix` / `domain_keyword` / `ip_cidr` / `category` | 前四种是字面匹配；`category` 引用分类目录里的一个 id |
| `value` | 字符串 | 域名 / CIDR / 关键字 / 分类 id |
| `note` | 可空 | 用户可读的来源说明（如「用户说 ChatGPT 要能开」） |

- `category` 是给 AI 用的：用户说「让 ChatGPT 走 VPN」，AI 用 I1 把服务名翻成分类，再加一条 `category` 规则，而不是自己拼 20 个域名。
- 加 `category` 规则时，生成器把该分类的 `rule_sets` 一并加进 `route.rule_set`。
- 同一 `(config_id, action, match_type, value)` 不允许重复 → `CONFLICT`。
- 自定义规则**只影响本套配置**，不影响节点池或其它配置。

### 5.2 与分层的顺序

```
自定义规则（按 position）→ 本地层/目标层 → final
```

自定义 `direct` 可以覆盖目标层的 `proxy`（用户想把某个子域从 VPN 里摘出来），这是刻意的：**用户的显式覆盖优先于我们的分类**。

### 5.3 生效时机

改自定义规则会改 `route.rules`，**不能热重载**：

- 写入成功 → `effective = "next_connect"`，`reconnect_required = true`。
- 已连接时 UI 必须提示，不静默。
- 库里保存 `route_revision`（每次变更 +1），事件携带它，UI 据此判断「当前连接是否已应用」。

---

## 6. DNS 策略

### 6.1 服务器

| 组 | 数量 | 用途 | detour |
|---|---|---|---|
| `dns-local-*` | 2–3 | 本地/直连流量解析 | `direct` |
| `dns-remote-*` | 2 | 走 VPN 的流量解析 | `proxy` |

默认候选（`dns.mode = "auto"` 时由生成器按地区填）：

| 地区 | local | remote |
|---|---|---|
| CN | `223.5.5.5`、`119.29.29.29` | `https://1.1.1.1/dns-query`、`https://dns.google/dns-query` |
| 其它 | 系统 DNS（若非回环）+ `1.1.1.1`（直连） | 同上 |

- **非中国 A/B 只生成 `dns-local-*`**：没有域名级分类，不需要 remote 服务器。其它组合只有在有规则或 final 引用 `dns-remote` 时才生成它——不生成用不到的服务器，配置更小，也不会让人误以为「有代理 DNS 就一定会用」。
- `dns.mode = "custom"` 时用配置里的 `local` / `remote`，数量与格式在 `config_create` 校验。
- 自动模式**排除回环与指向本机的 DNS**：系统 DNS 是 `127.0.0.1` / `::1` / 本机 mixed 端口时（用户开着别的代理），改用 `1.1.1.1` + `8.8.8.8` 直连，避免把解析打回自己的代理形成环。
- remote 一律 DoH 经代理：明文 UDP 53 在部分网络会被劫持，DoH 经隧道才能拿到可信结果。

### 6.2 规则

DNS 规则与 `final` **由同一个 `RoutePlan` 生成**，按「地区 + 模式」有四种组合：

| 地区 | 模式 | DNS 规则 | `dns.final` | 形态 |
|---|---|---|---|---|
| CN | `direct` / `proxy_all` | 国内可直连境外服务 → `dns-local-1`；本地层规则集 → `dns-local-1`；自定义 `direct` → `dns-local-1` | `dns-remote-1` | 域名级 |
| CN | `proxy_selected` | 目标层 + 自定义 `proxy` → `dns-remote-1`；自定义 `direct` → `dns-local-1` | `dns-local-1` | 域名级 |
| 其它 | `direct` / `proxy_all` | **无域名规则** | `dns-local-1` | IP 级 + 全本地解析 |
| 其它 | `proxy_selected` | 目标层 + 自定义 `proxy` → `dns-remote-1`；自定义 `direct` → `dns-local-1` | `dns-local-1` | 域名级（目标）+ 全本地（其余） |
| 未知 | `direct` / `proxy_all` | **无域名规则** | `dns-local-1` | 无本地层（等价全走 VPN），DNS 用国际组 |
| 未知 | `proxy_selected` | 目标层 + 自定义 `proxy` → `dns-remote-1`；自定义 `direct` → `dns-local-1` | `dns-local-1` | 域名级（目标）+ 全本地（其余） |

**控制通道例外**：所有地区、所有模式的 `dns.rules` 都以
`{ "domain_suffix": [控制通道域名], "server": "dns-local-1" }` 开头（只在 App 自己的连接运行时生成，探测运行时除外），
保证解析也不借道隧道。它不参与「本地 / 目标」分类，不算第二份域名清单。

**国内可直连境外服务例外**：CN 的默认家族（`direct` / `proxy_all`）在控制通道规则之后再插一条
`{ "domain": [§3.8 的清单], "server": "dns-local-1" }`，与 `route.rules` 的直连规则同源（§3.8），
同样不算第二份清单。两种模式都生成——A↔B 热切时 DNS 本来就不变（§6.4）。

**同源不变量（覆盖两种形态，必须写成测试）**

1. 「哪些域名算本地 / 哪些算目标」只由一个 `Classification` 表决定；DNS 与 route 都从它读，**不允许出现第二份域名清单或第二套分类逻辑**。
2. **域名级形态**（CN 的 A/B、任意地区的 C）：`dns.rules` 引用的每个 `rule_set` 必须也出现在 `route.rule_set` 里（子集关系）；`direct` → `dns-local`、`proxy` → `dns-remote`，与 route 同源。
3. **IP 级形态**（非中国的 A/B）：DNS **不做域名分类**，全部本地解析；route 仍按 `geoip-<cc>` 判定。这是产品明确接受的降级（§3.7），不是遗漏，也不是「忘了配 DNS」。
4. **`dns.rules` 只引用 `kind = "geosite"` 的规则集**。`geoip` 是纯 IP 匹配，DNS 查询阶段还没有目标 IP，写进去不会命中——它只参与 `route.rules`。
5. **自定义规则按形态生效**：域名级形态下，`domain` / `domain_suffix` / `domain_keyword` / `category` 同时改 DNS 与 route；IP 级形态下它们**只改 route**（DNS 已全本地，无可再分）。`ip_cidr` 永远只改 route。
6. 一条 `direct` 规则在域名级形态下既把流量指向 `direct`，也把该域名解析指向 `dns-local`；`proxy` 相反。

### 6.3 TUN 额外要求

- 必须配 `route.default_domain_resolver`（取第一个 `dns-local` 的 tag）。配了多条 DNS 却缺它不是降级，是 **FATAL 起不来**（`tun-mode.md` §5）。
- 规则顺序：`sniff` → `hijack-dns` →（仅 Windows TUN）`ip_version: 6` reject → `ip_is_private` → 分流 → QUIC 拒绝。
- sniffer 必须含 `dns`，否则劫持规则不命中。
- `strategy` **两个平台统一 `ipv4_only`**，由生成器决定，仍然不是配置项：
  - macOS 的 TUN 接口仅分配 IPv4（`172.19.0.1/30`）；Windows 分配 IPv4（`198.18.0.1/15`）+ IPv6 ULA（`fdfe:7665:796c::1/64`），但**不接管 IPv6**：ULA 只为避免 sing-tun 在「TUN 无 v6 地址」时给整机 WFP 加 IPv6 block（那会连 `::1` 回环一起封）。**进入隧道的** IPv6 目的地由路由规则一律拒绝；排除表内的 v6 段直连物理网卡，属预期直连（§3.6）。`prefer_ipv4` 只是「优先」，解析结果里仍会带 AAAA；这些流量进入一个没有 IPv6 出口的 TUN，表现就是黑洞，或绕过隧道的泄漏。macOS 真机：`www.facebook.com` 的 AAAA 被客户端优先使用，指向系统里别人留下的 `utun0`–`utun3`，`curl` 反复报 `SSL_ERROR_SYSCALL`；只有支持 happy eyeballs 的客户端才会回落到 IPv4。
  - `ipv4_only` 直接不要 AAAA，把这个分支消灭在解析阶段。
  - **这是「没有 IPv6 出口」的结论，不是平台差异遗留**：Windows 的 ULA 不构成 IPv6 接管（没有出口，隧道内 v6 目的地被拒绝）。将来给 TUN 做 IPv6 接管时，`tun/mod.rs` 的 `TUN_DNS_STRATEGY`、生成器的覆盖逻辑与本节要一起改回来。改 `strategy` 属于契约变更，不是实现细节。
- **控制面下发、手机 / CLI / PC 订阅导入的 profile 同一结论**：`cloudflare/control-plane` 的 `singboxConfig` 在 `dns` 上固定 `strategy: "ipv4_only"`。手机网络给 AAAA 很常见，profile 的 TUN 同样没有 IPv6 出口；不固定的话，清单内直连域名的 AAAA 会 `network is unreachable` 且不回落 A（2026-12-08 Android 真机，`www.apple.com`）。PC 以订阅导入该 profile 时同样继承这一项：`veyl-client-core` 的 `runtime_config` 只换 `inbounds` / `experimental` / `log`、不剥 `dns`，所以系统代理模式也会只取 A；代理模式下直连域名不经 sing-box，行为不变。
- **已知边界**：`ipv4_only` 下 AAAA 返回空，只提供 IPv6 入口的站点在 TUN 模式下不可用。要支持纯 IPv6 站点必须先做 IPv6 接管，**不能**只把 `strategy` 改回 `prefer_ipv4`——那样又回到 AAAA 黑洞。

### 6.4 DNS 与热切

| 切换 | route 变化 | DNS 变化 |
|---|---|---|
| A ↔ B（同家族） | 只改 `route-local` selector | **不变**：同一地区、同一家族的 DNS 规则与 final 完全相同 |
| 任意跨家族（涉及 C） | `route.final` 改变，必须重连 | **必定改变**：C 多了目标域名的 remote 规则；CN 的 final 还在 local ↔ remote 之间切换 |

- **「换 final 要重连」没有例外。** `route.final` 与 `dns.final` 是两个层各自的默认出口，不需要一致；非中国 A/B 的 `(proxy, local)` 组合是合法且刻意的。
- A↔B 热切时 DNS 完全不动，所以 `route-local` 的 selector 切换不会影响解析——这是它能做到「不断流」的一部分。
- **国内可直连境外服务**那条规则在 A/B 配置里都存在、出站同为 `route-local`（§3.8），所以热切两个方向都不需要重建配置：智能下 selector=`direct` 时直连，全局下 selector=`proxy` 时经节点送回。DNS 侧两种模式都指向 `dns-local-1`，同样不变。
- **跨家族确认文案**：除「会断开一次并自动重连」外，再加一句「**域名解析方式也会改变**」。不需要新增字段：跨家族必然改变 DNS 行为，UI 只要按 `will_disconnect` 分支写死这句话即可。

---

## 7. 命令

以下为建议并入 `commands.md` 2.1 的条目。命名与参数遵循该文件的 camelCase 规则；能力 ID 按 `capabilities.md` G/I 组。

### 7.1 共用类型

```ts
type RoutingMode = "direct" | "proxy_all" | "proxy_selected";

type CustomRule = {
  rule_id: string;                 // rul_<16 hex>
  action: "proxy" | "direct";
  match_type: "domain" | "domain_suffix" | "domain_keyword" | "ip_cidr" | "category";
  value: string;
  note: string | null;
  position: number;
  created_at: number;              // Unix 毫秒
};

type RouteState = {
  config_id: string;
  routing_mode: RoutingMode;
  applied_mode: RoutingMode | null; // 当前连接实际生效的模式；未连接为 null
  targets: string[];               // 分类 id，仅 proxy_selected
  custom_rules: CustomRule[];
  route_revision: number;          // 每次改规则 +1
  applied_revision: number | null; // 当前连接生成时的 revision；建连时记录，断开清空
  effective: "current_connection" | "next_connection";
  reconnect_required: boolean;
  local_direct_basis: "domain_and_ip" | "ip_only" | "none"; // CN = domain_and_ip，其它 = ip_only，未知 = none
  detected_region: string | null;  // 实时判定的小写 cc；未知为 null
  applied_region: string | null;   // 运行配置实际使用的地区；未连接或当时未知为 null
};
```

### 7.2 `route_get { configId? }` → `RouteState`

- **G1** 查看当前分流方式。`configId` 省略用 active 配置。
- 只读，不联网，不发事件。
- `applied_mode` 从运行时 selector 读回，不是从库里推——两者可能不同（见 `applied_revision`）。
- `detected_region` 是**实时**判定（`system_region` 同源）；`applied_region` 是**本次连接生成配置时**用的地区（`RuntimeSnapshot.route_region`）。已连接时两者可能不同，界面以 `applied_region` 为准。
- **`applied_region = null` 表示建连时判不出地区，不是「回退到 `detected_region`」的开关。** 已连接时它是 `null` 就按「未知」显示，不得用实时值顶上；未连接时 `applied_region` 本来即为 `null`，此时才用 `detected_region`。
- `local_direct_basis` 三个取值：`"domain_and_ip"` = 域名级 + IP 级本地层（CN）；`"ip_only"` = 只有 IP 级本地层（其它已知地区）；`"none"` = 未知地区，**没有本地直连层**（连接时 `geosite-cn` / `geoip-<cc>` 为空，DNS 走国际组，等价于全部走 VPN）。

### 7.3 `route_set_mode { configId?, mode, confirmReconnect? }` → `RouteSetModeData`

```ts
type RouteSetModeData = RouteState & {
  hot_switched: boolean;
  reconnect: "not_running" | "reconnected" | "reconnect_failed" | null;
};
```

- **G2** 切换分流方式。
- 同一模式 → 幂等返回，不发事件。
- 同家族且已连接 → 热切（§4）；`effective = "current_connection"`、`reconnect_required = false`、`hot_switched = true`。
- 跨家族且已连接、未带 `confirmReconnect` → `PRECONDITION_FAILED / will_disconnect`，**不产生任何变更**。
- 跨家族且已连接、带 `confirmReconnect: true` → 断开 → 写库 → 重连；`reconnect` 给出结果。重连失败**不抛错**：切换本身已成功，`reconnect = "reconnect_failed"`，运行时快照里的 `last_error` 说明原因。
- 未连接 → 只写库；`effective = "next_connection"`、`reconnect_required = false`、`reconnect = "not_running"`。
- `mode = "proxy_selected"` 且 `targets` 为空 → `PRECONDITION_FAILED / route_targets_empty`。

### 7.4 `route_targets_set { configId, categories }` → `RouteState`

- **G4** 设置「指定服务」的分类集合，整体替换。
- 每个 id 必须在 `categories.json` 里存在 → 否则 `NOT_FOUND / category_unknown`，`details.unknown` 一次列全。
- `dns_classifiable = false` 的分类 → `UNSUPPORTED / category_not_dns_classifiable`。这类分类只有 IP 规则集，在 `proxy_selected` 下会造成「解析走本地、流量走 VPN」的错位（§6.2）。
- 只在 `proxy_selected` 下有实际作用；其它模式允许保存，切换模式时生效。
- 不热切：`effective = "next_connection"`。

### 7.5 `rule_custom_list { configId }` → `{ rules: CustomRule[] }`

- **G4** 按 `position` 升序返回。

### 7.6 `rule_custom_add { configId, action, matchType, value, note? }` → `CustomRule`

- **G4** 追加到末尾（`position = max + 1`）。
- 校验：`matchType` 与 `value` 匹配（域名语法、CIDR 合法性、分类存在且 `dns_classifiable`）；重复 → `CONFLICT`。
- 返回后发 `routing-changed`，`reconnect_required = true`。

### 7.7 `rule_custom_delete { configId, ruleId }` → `{ rule_id, deleted, already_absent }`

- **G4** 幂等；不存在 → `deleted = false`、`already_absent = true`。
- **不重排** `position`：删除留下空位不影响顺序，避免每次删除都写全表。排序始终按 `position`，新增取 `max + 1`。
- 发 `routing-changed`。

### 7.8 `category_list { query?, limit? }` → `{ categories: Category[], total }`

- **I1** 分类目录，AI 与 UI 共用。
- `query` 对中英文名与 id 做不区分大小写的子串匹配；`limit` 默认 50、上限 200。
- 只读，不联网，读当前生效版本的 `categories.json`。

```ts
type Category = {
  id: string;
  name_zh: string;
  name_en: string;
  description: string;
  item_count: number;
  rule_sets: string[];
  // 是否至少有一个 geosite 规则集。false 的分类无法参与 DNS 决策，
  // 不能用于「指定服务走 VPN」或自定义 category 规则（§6.2 同源约束）。
  dns_classifiable: boolean;
};
```

### 7.9 `rules_status` → `RulesStatus`（**G3 / I2**）

```ts
type RulesStatus = {
  active_version: string;          // 目录名
  manifest_sha256: string;
  geosite_tag: string | null;
  geoip_tag: string | null;
  geosite_age_days: number | null;
  geoip_age_days: number | null;
  stale: boolean;                  // geosite > 3 天或 geoip > 35 天
  item_count: number;
  total_bytes: number;
  checked_at: number | null;       // Unix 毫秒
  bundled_version: string;         // 随包基线版本
  pending_update: boolean;         // 有排队的更新，下次连接后自动执行
};
```

- 只读，不联网。
- `stale` 只用于设置页提示与 `update_hint`，不阻断连接。

### 7.10 `rules_update {}` → `{ queued: boolean, job_id: string | null }`

- **G3 / I2** 更新规则数据（§2.5）。
- **先尝试直连**（每次重新解析 DNS）：
  - 直连成功 → 异步执行，立即返回 `queued: false` + `job_id`，进度走 `job-progress`（`kind = "rules_update"`）。
  - 直连失败且已连接 → 异步执行，job 内自动改走代理重试，仍返回 `job_id`。
  - 直连失败且未连接 → 排队：`queued: true`、`job_id = null`，`rules_status.pending_update = true`；下次连接成功后重新解析并重试。**不弹「更新失败」**——没有失败，只是时候未到。
- 已有更新在跑 → `CONFLICT`，`details.job_id` 指向进行中的任务。
- 成功切换目录后发 `rules-changed`，`effective = "next_connect"`。

---

## 8. 事件

> **§8 的两个载荷归 `events.md` 所有**：`contract_version` 跟 `events.md`（当前 `2.32.0`），不跟本文件；字段语义以 `events.md` §4.14 / §4.15 为准。

### 8.1 `routing-changed`

```ts
type RoutingChangedPayload = {
  contract_version: "2.32.0";
  config_id: string;
  routing_mode: RoutingMode;
  applied_mode: RoutingMode | null;   // 热切后为实际生效值；仅写库时保持旧值
  targets: string[];
  route_revision: number;
  applied_revision: number | null;
  change: "mode" | "targets" | "custom_rule";
  hot_switched: boolean;
  reconnect_required: boolean;
  emitted_at: string;
};
```

触发：`route_set_mode` / `route_targets_set` / `rule_custom_add` / `rule_custom_delete` 提交后。

- `hot_switched = true` 时，`applied_mode` 与 `routing_mode` 一致；
- `hot_switched = false` 时，两者可以不同，UI 据此提示「下次连接生效」。

### 8.2 `rules-changed`

```ts
type RulesChangedPayload = {
  contract_version: "2.32.0";
  active_version: string;
  previous_version: string | null;
  geosite_tag: string | null;
  geoip_tag: string | null;
  item_count: number;
  effective: "next_connect";
  emitted_at: string;
};
```

触发：`rules_update` 成功切换目录后。**不打断当前连接**；当前连接继续用旧规则，直到下次连接。

### 8.3 `job-progress` 扩展

`kind` 增加 `"rules_update"`。`stage` 取值：`downloading` / `verifying` / `extracting` / `switching` / `done`。

---

## 9. 数据模型增量

### 9.1 `configs` 新增列

```sql
ALTER TABLE configs ADD COLUMN route_targets_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE configs ADD COLUMN route_revision INTEGER NOT NULL DEFAULT 0;
```

- `route_targets_json`：分类 id 数组，仅 `proxy_selected` 使用。
- `route_revision`：`targets` 或自定义规则每次变更 +1；用于判断当前连接是否已应用。

> 这两列是「一套配置的一组值 + 一个单调计数」，仍属 `data-model.md` §3.1 用 JSON 列的同一判据；不建子表。

### 9.2 新表 `config_rules`

自定义规则有**独立生命周期**（逐条增删、排序），与 DNS/内网排除不同，因此建子表而不是 JSON：

```sql
CREATE TABLE config_rules (
    id          TEXT PRIMARY KEY,               -- rul_<16 hex>
    config_id   TEXT NOT NULL REFERENCES configs (id) ON DELETE CASCADE,
    action      TEXT NOT NULL CHECK (action IN ('proxy', 'direct')),
    match_type  TEXT NOT NULL CHECK (match_type IN
                  ('domain', 'domain_suffix', 'domain_keyword', 'ip_cidr', 'category')),
    value       TEXT NOT NULL,
    note        TEXT,
    position    INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL
);

CREATE UNIQUE INDEX idx_config_rules_unique
    ON config_rules (config_id, action, match_type, value);
CREATE INDEX idx_config_rules_order ON config_rules (config_id, position);
```

### 9.3 新表 `rules_state`（单行）

```sql
CREATE TABLE rules_state (
    id                INTEGER PRIMARY KEY CHECK (id = 1),
    active_version    TEXT NOT NULL,       -- 目录名，如 "2026-11-03.1"
    manifest_sha256   TEXT NOT NULL,
    bundled_version   TEXT NOT NULL,       -- 随包基线；用于判断是否从未更新过
    geosite_tag       TEXT,
    geoip_tag         TEXT,
    item_count        INTEGER NOT NULL,
    total_bytes       INTEGER NOT NULL,
    applied_at        INTEGER NOT NULL,    -- 首次解压或切换时刻
    checked_at        INTEGER             -- 最近一次检查/更新尝试
);
```

- 规则文件本身在磁盘，**不进库**（与预置资源的一致原则，`configs-and-nav.md` §8）。
- `bundled_version` 用于设置页区分「用的是随包版还是更新过的版本」。

### 9.4 运行时快照新增字段（并入 `runtime.md` 时执行）

```ts
// RuntimeSnapshot 增加
applied_route_revision: number | null;  // 本次连接生成配置时的 configs.route_revision
```

- 建连时从配置读入并随进程保存；断开置 `null`。
- 与 `configs.route_revision` 比较：相等 → 规则已生效；不等 → 改了但当前连接还没用上，界面显示「下次连接生效」。
- 它也回答「当前这个连接用的是哪一版规则」——不需要额外的内存状态或第二份记录。
- 字段恒存在，未连接写 `null`。

### 9.5 问题类型

规则过期时登记 P2 `rule_stale`（不插中间卡，仅进问题列表）。`target` 为 `geosite` / `geoip`。

---

## 10. 错误码

| 码 | 含义 | `details.reason` |
|---|---|---|
| `PRECONDITION_FAILED` | `will_disconnect` / `route_targets_empty` / `route_switch_failed` / `too_many_rule_sets` | |
| `NOT_FOUND` | `category_unknown`（`details.unknown`）、配置不存在 | |
| `CONFLICT` | `duplicate_rule`、规则更新进行中（`details.job_id`） | |
| `RULES_NOT_READY` | 规则目录缺失/损坏，无法生成配置 | 不降级为全局代理 |
| `RULES_INTEGRITY` | 归档或单文件 sha256 不符 | 保留旧版本 |
| `UNSUPPORTED` | 运行时不支持所需 selector/规则集能力 | |

---

## 11. 与其它契约的改动清单（已执行）

| 文件 | 改动 |
|---|---|
| `commands.md` | +9 条命令（§7，`route_set_mode` 增加 `confirmReconnect`）；§11 能力映射加 G1–G4 / I1 / I2；§2 总表编号顺延 |
| `events.md` | +2 事件（`routing-changed` / `rules-changed`）；`job-progress.kind` 增加 `rules_update`；事件总数 18 → 20 |
| `data-model.md` | +2 列、+2 表（§9）；索引汇总更新 |
| `capabilities.md` | **PM 维护**：G1–G4 / I1 / I2 的「实现状态」列填上命令名 |
| `runtime.md` | `RuntimeSnapshot` 增加 `applied_route_revision`（§9.4） |
| `tools.md` | +9 个 AI 工具（与 §7 同名）；`RouteSetMode` 的热切语义写进工具描述，避免模型以为 `proxy_selected` 也能热切 |

---

## 12. PM 裁定记录

六项已于 2026-11-03 全部裁定，本文件按裁定定稿。

| # | 议题 | 决议 | 来源 |
|---|---|---|---|
| 1 | 跨家族切换必须重连 | **已定**：接受；已连接时必须 `confirmReconnect`，Host 断开重连，与 `config_activate` 同级 | PM 2026-11-03 |
| 2 | 非中国是否提供 `direct` | **已定：所有国家都提供**。CN 用 `geosite-cn` + `geoip-cn`，其它国家用 `geoip-<cc>`（IP 级近似），文案如实说明 | PM 2026-11-03（`user-flows.md` 决策表已改） |
| 3 | 自定义规则匹配词汇 | **已定**：`domain` / `domain_suffix` / `domain_keyword` / `ip_cidr` / `category` | PM 2026-11-03 |
| 4 | 规则更新是否必须已连接 | **已修订**：不要求已连接；先直连（每次重新解析 DNS），失败且已连接再走代理，未连接且直连失败才排队。GitHub 是按 IP 封的，时通时不通，代理不是唯一路径 | PM 2026-11-04 实测 |
| 5 | 规则归档由谁发布 | **已定**：我们的构建流水线打包发布，客户端不直连上游 | PM 2026-11-03 |
| 6 | 如何表达「当前连接用的是哪一版规则」 | **已定**：`RuntimeSnapshot.applied_route_revision` 与 `configs.route_revision` 比较；相等即已生效，不等即下次连接生效 | PM 2026-11-03 |
| 7 | 非中国 `direct` 模式的 DNS | **已定：全部域名走本地 DNS 直连解析**，再用 `geoip-<cc>` 按 IP 判定；接受 DNS 泄漏，不额外提示 | 产品负责人 2026-11-04（`user-flows.md` §5 例外） |

---

## 13. 验收对应

| 审查项 | 本设计的落点 |
|---|---|
| B3-01 三种模式 `check` 通过 | §3.2–§3.4 的完整骨架 |
| B3-02 免重启不断流 | §4.1（A↔B 只改 selector）、§4.3 |
| B3-03 规则顺序 | §3.6 |
| B3-04 自定义规则不被种子覆盖 | §5.1（独立表，不在种子层） |
| B3-05 DNS 完整 | §6.1–§6.3（含 `default_domain_resolver`） |
| B3-06 文案无禁用词 | 不在契约层；UI 用「哪些网站走 VPN / 直连」 |
| B3-07 按需加载 | §2.3 |
| B3-08 先 `check` 再启动 | §2.4 / `config-execution.md` §7 既有规则 |

---

## 14. 变更记录

### 1.7.3（2026-12-23，直连例外清单新增公证上传端点）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | §3.8 `regions.cn` 在 11 台基础上追加 `notary-submissions-prod.s3-accelerate.amazonaws.com`（`appstoreconnect.apple.com` 之后，原 11 台及顺序不变）；`direct-exceptions.json` 版本同步为 `2026-12-23.2`，随包测试与字面量同步为 12 台 | 数据扩充 | 2026-12-23 本机实测：`appstoreconnect.apple.com` 已直连后，`notarytool` 上传仍被 sing-box 送往 `outbound/shadowsocks`；直连 en0 上传正常并 Accepted |

### 1.7.2（2026-12-23，直连例外清单新增公证接口）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | §3.8 `regions.cn` 在 10 台基础上追加 `appstoreconnect.apple.com`（`api.apple-cloudkit.com` 之后，原 10 台及顺序不变）；`direct-exceptions.json` 版本同步为 `2026-12-23.1`，随包测试字面量同步为 11 台 | 数据扩充 | 2026-12-23 本机 `notarytool` 实测：走 Veyl TUN 时上传被节点拖慢，直连 en0 后公证正常；该主机不在 `cn.srs` / `apple@cn.srs` |

### 1.7.1（2026-12-08，手机 / CLI profile 固定 `ipv4_only`）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | §6.3：控制面 `singboxConfig` 的 `dns.strategy` 固定 `ipv4_only`，与桌面 TUN 同一结论。手机网络常返回 AAAA，profile 的 TUN 没有 IPv6 出口，AAAA 直连是黑洞且不回落 A。覆盖手机 / CLI；PC 订阅导入时同样继承（`runtime_config` 不剥 `dns`，系统代理模式也只取 A） | 契约变更（覆盖控制面 profile） | 2026-12-08 Android 真机：`www.apple.com` 的 AAAA 直连 `network is unreachable`，页面不加载 |

### 1.7.0（2026-12-08，直连例外清单扩到 10 台，新增「经机房出口被判异常」纳入依据）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | §3.8 清单的 `regions.cn` 从 5 台扩到 10 台：新增 `amp-account.apps.apple.com`、`auth.apps.apple.com`、`buy.apps.apple.com`、`p56-buy.itunes.apple.com`、`api.apple-cloudkit.com`；原有 5 台及其顺序不变 | 数据扩充 | 用户真机实测：经节点访问 App Store 账号页被 Apple 判为异常，直连正常 |
| 2 | §3.8「怎么扩充」由两类改为三类，新增第 3 类**经机房出口被判异常（非 502）**：它与第 1 类的验证路径相同（直连可达 vs 经节点异常），区别只在拒绝形式——不返回 502，而是页面判异常、动作被拦；时延差（每条 TCP/TLS 连接多约 0.2–0.35s、DNS 多约 0.1s）降为辅助证据，不作主判据，两路数字仍需记录 | 纳入依据新增（语义增加，故升 minor） | 用户实测与拍板 |
| 3 | 同机对照数字（辅助证据，TLS 握手为端到端耗时，直连 vs 经自建新加坡节点）：`amp-account.apps.apple.com` 0.41s / 0.67s、`auth.apps.apple.com` 0.40s / 0.65s、`buy.apps.apple.com` 0.22s / 0.55s、`p56-buy.itunes.apple.com` 0.22s / 0.56s、`api.apple-cloudkit.com` 0.11s / 0.32s；DNS 直连本地解析 14ms、经节点远程 DoH 110ms | 实测记录 | 2026-12-08 真机 |
| 4 | 手机与 CLI 的 profile 也引用同一份清单：控制面 sing-box JSON 在 223.5.5.5 之后、geosite/geoip 之前加 domain 直连规则，dns.rules 首位加同清单→dns-cn；Clash 与 Shadowrocket 在 RULE-SET / DOMAIN-SUFFIX,cn 之前插逐主机 DOMAIN 规则。不做地区门控，随控制面部署生效 | 覆盖手机与 CLI（PC / Android / iOS 客户端均导入该 profile） | 控制面直接 import 仓库 direct-exceptions.json，单一源 |

### 1.6.1（2026-12-08，直连例外清单改为随包数据文件）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | §3.8 的清单从 1.6.0 的代码常量改为随包数据文件 `src-tauri/resources/rules/direct-exceptions.json`，随安装包分发、与规则归档同目录，安装时拷进 `rules/<version>/`；`rules::plan::build` 从 `InstalledRules.direct_exceptions` 读 `regions["cn"]`，route 与 DNS 仍同源。生成结果与语义不变，仅数据住处改变 | 实现变更（取代 1.6.0 的「实现常量」） | 清单需要随包更新，不必为改数据重编 |
| 2 | 加载失败（文件缺失 / 读不动 / JSON 解析失败）退成空清单并打 `warn`，只少一条直连例外、不阻断路由构建；不参与 manifest 校验（随安装包签名），无联网更新 | 已知边界 | 数据损坏时行为退回修复前 |

### 1.6.0（2026-12-08，国内可直连的境外服务）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | 新增 §3.8：`region = cn` 且 `mode` 为 `direct` / `proxy_all` 时，`route.rules` 在控制通道之后、本地层之前加一条 `domain` → `route-local`，`dns.rules` 用同一份常量指向 `dns-local-1`；不依赖 `.srs`，规则集降级时仍生效 | 规则新增 | 2026-12-08 隧道出口实测：`account.apple.com` 502（`Server: Apple`）、`appleid`/`iforgot` 502/302，直连正常；这几台主机不在 `cn.srs` / `apple@cn.srs` |
| 2 | 出站用 `route-local` 且 A/B 两种模式都生成：A↔B 热切只拨 selector、不重建配置；若只在 `direct` 生成，切到智能后规则缺席、切到全局后残留直连例外 | 语义修正（评审 Mira） | 热切实现只改 `route-local` 选择器 |
| 3 | §3.6 顺序、§6.2 DNS 例外、§6.4 热切说明同步；当时为代码常量（1.6.1 迁到数据文件） | 实现约束 | 同上 |

### 1.5.0（2026-11-22，控制通道直连）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | §3.2 / §3.4 / §3.6：`route.rules` 在 `ip_is_private` 之后新增 `domain_suffix` → `direct`，覆盖 App 自己的控制通道（当前控制面 host + `veyl.dessage.xyz`，含种子源）；排在所有分流之前，用户规则不能覆盖 | 规则新增 | 2026-11-22 真机：轮换正在使用的节点，节点重启期间经隧道的 `/credentials`、`/v1/servers` 连续 `tls handshake eof`，凭据刷新与智能诊断都拿不到控制面 |
| 2 | §6.2：`dns.rules` 首条为同一组域名的 `domain_suffix` → `dns-local-1`（探测用的临时运行时不生成） | 规则新增 | 同上：解析也不能借道隧道 |

### 1.4.0（2026-11-11，macOS 也改 `ipv4_only`）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | §6.3 的 `dns.strategy` 由「macOS `prefer_ipv4`、Windows `ipv4_only`」改为**两个平台统一 `ipv4_only`**；写明「因为我们不接管 IPv6，不是平台差异遗留」，以及将来做 IPv6 接管时要一起改动的位置 | 语义变更（破坏性） | 真机：macOS TUN 只有 IPv4，AAAA 指向系统里别人留下的 utun 后黑洞，`curl` 报 `SSL_ERROR_SYSCALL` |
| 2 | §6.3 新增已知边界：`ipv4_only` 下纯 IPv6 站点在 TUN 模式不可用；要支持必须先做 IPv6 接管 | 已知边界 | 同上 |

### 1.3.0（2026-11-07，地区判定与未知地区）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | 地区判定改为 `VEYL_REGION` → 系统时区 → 系统区域 → `LANG` → 未知；离线、不测 IP | 语义修正 | 原来只读 `LANG`，GUI 下常是 `en_US` 甚至缺失，中国用户会被判成美国 |
| 2 | 未知地区**不再回落 `cn`**：无本地层规则集，DNS 用国际组（`1.1.1.1` / `8.8.8.8`）；`design/create-config.md` §7.4 | 语义修正 | 给非中国用户套中国 DNS 与 `geosite-cn` 会让解析异常；宁可少优化，不要错优化 |
| 3 | 四个入口（连接 / 测速 / `route_get` / `system_region`）统一读同一个 `Region`，删除各处 `unwrap_or("cn")` | 实现约束 | 折返点在 `plan.rs normalized_region`，只改调用方不会改变行为 |
| 4 | `RouteState` 新增 `applied_region`，`local_direct_basis` 增加 `"none"`；本地层规则集缺失时降级为无本地层（仅系统推断的地区；用户显式选的分类缺规则集仍报错） | 字段/语义 | 已连接时要报运行配置实际使用的地区；未知地区报 `ip_only` 与事实不符 |

### 1.2.0（2026-11-05，DNS strategy 按平台）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | §6.3 的 `dns.strategy` 由「本批固定 `prefer_ipv4`」改为按平台取值：macOS `prefer_ipv4`、Windows `ipv4_only`；仍不是配置项 | 语义修正 | 产品负责人：Windows TUN 只有 IPv4 地址，`prefer_ipv4` 仍会放进 AAAA，导致黑洞或泄漏 |

### 1.1.0（2026-11-04，批 3 修订）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | 非中国 `direct` / `proxy_all` 改为**全本地 DNS 解析**（原设计是 remote，会让本地站解析成境外 IP、geoip 判不出本地） | 语义修正 | 产品负责人 |
| 2 | 同源约束改为覆盖两种形态：域名级（CN A/B、任意 C）与 IP 级 + 全本地解析（非 CN A/B） | 约束重写 | 同上 |
| 3 | 明确 `route.final` 与 `dns.final` 可以不一致，分属两层；跨家族重连规则无例外 | 澄清 | 同上 |
| 4 | 跨家族确认文案加「域名解析方式也会改变」；不新增字段 | 交互约束 | 同上 |
| 5 | 规则更新改为「先直连、代理兜底、未连接且直连失败才排队」 | 语义修正 | GitHub 按 IP 封、时通时不通（2026-11-04 实测） |

### 1.0.0（2026-11-03，批 3）

| # | 变更 | 类型 | 来源 |
|---|---|---|---|
| 1 | 由 `0.1.0-draft` 定稿 | 元数据 | PM 复核 |
| 2 | `direct` 模式对所有国家开放：CN 用 `geosite-cn`+`geoip-cn`，其它国家用 `geoip-<cc>`（IP 级近似，文案如实说明） | 语义修正 | PM 裁定 2 |
| 3 | 跨家族切换必须 `confirmReconnect`，Host 断开重连，不静默切断 | 语义修正 | PM 裁定 1 |
| 4 | 未连接时 `rules_update` 排队，下次连接自动执行；不返回失败 | 语义修正 | PM 裁定 4 |
| 5 | 新增 `RuntimeSnapshot.applied_route_revision`，与 `configs.route_revision` 比较判断是否生效 | 字段新增（待并入 `runtime.md`） | PM 裁定 6 |
| 6 | 五种匹配词汇、归档由我们发布 | 确认 | PM 裁定 3、5 |
