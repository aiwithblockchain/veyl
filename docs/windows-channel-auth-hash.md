# Windows 通道鉴权：安装时钉住客户端哈希（设计稿）

> 日期：2026-12-02
> 状态：已实现并验证（2026-12-02）
> 范围：Windows 的 `veyl.exe ↔ veyl-service.exe` 命名管道对端认证；macOS 不变
> 相关：`docs/tun-privilege.md`（macOS XPC 对端验签）、`docs/windows-tun.md`、`crates/veyl-tun/src/windows/peer.rs`、`crates/veyl-tun/src/windows/pipe.rs`

---

## 1. 决策与目标

- 暂不采购代码签名证书。
- Windows 通道鉴权从 Authenticode 验签改为**安装时钉住客户端哈希**：
  - `--install`（提权）把同目录 `veyl.exe` 的 SHA-256 写入受保护的数据目录；
  - 服务端每次接受管道连接时，取对端进程镜像算 SHA-256，与钉住值比对；不匹配就断开。
- 两个平台的验证逻辑按编译期平台标签区分，不共用证书/签名处理代码：
  - **Windows**：`crates/veyl-tun/src/windows/peer.rs`（哈希钉住）；
  - **macOS**：`crates/veyl-tun/src/helper/macos/`（XPC `set_peer_code_signing_requirement`，维持现状）。
- 目标不是“证明发布者是谁”，而是“只有随本次安装投放的那份客户端能指挥本机服务”。

## 2. 现状（与代码对应）

- 客户端侧：`pipe::call` → `verify_server`（`pipe.rs:145,184`）核对管道服务端 PID 等于 SCM 记录的服务 PID；**不验服务端签名**。
- 服务端侧：`pipe.rs:493` 每个连接先 `peer::verify`（`peer.rs:123`）：
  1. `GetNamedPipeClientProcessId` 取客户端 PID；
  2. 会话必须等于当前控制台会话（`WTSGetActiveConsoleSessionId`）；
  3. `QueryFullProcessImageNameW` 取镜像路径；
  4. `check_signature` 做 WinVerifyTrust，可选钉证书指纹/发布者（`peer.rs:181-246`）；
  5. 发布构建若未配置指纹/发布者，直接失败关闭（`peer.rs:224-229`）。
- 管道 ACL：`D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{sid})`；取不到控制台用户时退回 `IU`（`pipe.rs:805`）。
- macOS：XPC 连接建立时校验 `anchor apple generic and identifier "<bundle>" and certificate leaf[subject.OU] = "<team>"`（`docs/tun-privilege.md` §4）；未签名/adhoc 包不可用 TUN。

## 3. 方案

### 3.1 平台拆分

- 通道鉴权保持在各自平台模块内：
  - macOS：不动；
  - Windows：`peer.rs` 的 `check_signature` 替换为 `check_client_hash`，`verify()` 的 PID/会话/镜像检查保留。
- 用现有 `#[cfg(target_os = "windows")]` 模块边界表达平台差异，不引入跨平台共享的“证书处理”抽象。

### 3.2 钉住文件

- 路径：`%ProgramData%\Veyl\state\client.sha256`。
- 目录 ACL：与 `logs` 同级（SYSTEM/Administrators 全控，Users 只读）；由 `ensure_data_layout` 创建并校验。Users 只读是为了让非提权 App 做「需要更新」判断。
- 格式：单行 `v1 <64 位小写十六进制>` + 换行；解析严格，其它格式视为缺失。
- 写入：`--install` 在 `ensure_data_layout` 之后、注册服务之前，原子写（临时文件 + rename）。
- 读取：服务端每次校验时读取；缺失/格式错 → 拒绝（失败关闭）。

### 3.3 安装与更新时序

`--install`：

1. 停旧服务（现有）；
2. 复制 `veyl-service.exe` 到 `%ProgramFiles%\Veyl`（现有）；
3. `ensure_data_layout`（现有；新增 `state` 目录）；
4. **计算并写入客户端哈希**：来源为 `source.parent()/veyl.exe`（与 sidecar 同目录的客户端）；失败即中止安装并回滚（日志 `install-client-pin failed`）；
5. 注册并启动服务（现有）。

哈希鉴权生效后，安装器的管道探活不再可用：`--install` 的调用方是 `veyl-service.exe` 自身，不是被钉住的 `veyl.exe`，探活连接会被服务端按哈希拒绝。安装流程跳过该探活，安装日志记一行 `install-ping skipped（哈希鉴权）`。

更新：任何 `--install` 都重写钉住值（幂等）。App 静默升级后，服务二进制与钉住哈希都可能过期，由 stale 检测引导用户点「更新」。

### 3.4 服务端校验

`peer::verify` 保留 PID/会话/镜像检查，最后：

- 读 `state/client.sha256`；
- 对镜像文件流式计算 SHA-256（64 KiB 缓冲）；
- 与钉住值比较；不匹配 → `PeerError::Policy`（服务直接断开，不回复明细；客户端表现为 `transport_error`，见 §5）。

性能：`veyl.exe` 约 57 MB，哈希一次约 0.1–0.3 s（SSD）；App 每 6 秒的状态轮询会反复连接，已按**进程级缓存**避免重复哈希：

- 缓存键 `(pid, 进程创建时间, 镜像路径, 钉住值)`。进程运行期间 Windows 锁定镜像文件，同一进程的哈希不会变；PID 复用会带来不同的创建时间；钉住值更新（重装/升级）让旧条目不再命中。
- 创建时间用 `GetProcessTimes` 在已打开的客户端进程句柄上取（FILETIME 高低 32 位拼成 u64）；取不到就跳过缓存、照常哈希。
- 全局缓存容量 16 条，超出整体清空（App 通常只有一个客户端进程）；锁中毒按 miss 处理，只失去加速，不放松校验。
- 首次连接哈希一次，之后同一进程的连接直接命中；哈希不符（镜像被替换）不写缓存。

### 3.5 stale 检测与「需要更新」

`src-tauri/src/tun_service.rs::tun_service_status` 的 `stale` 判定扩展为二者任一：

- 已安装服务二进制与随包 sidecar 不同（现有）；
- `state/client.sha256` 缺失，或与 App 目录 `veyl.exe` 的 SHA-256 不同（新增）。

命中后沿用现有「需要更新」流程，点击触发 `--install` 重新钉住。

### 3.6 与签名/证书的关系

- Windows 的 Authenticode 对端验签停用；`VEYL_WIN_CERT_THUMBPRINTS` / `VEYL_WIN_PUBLISHER` 不再参与 Windows 通道判定（字段可保留给 W6）。
- `VEYL_WIN_ALLOW_UNSIGNED_DEV` 在 Windows 上不再需要（哈希钉住对 debug/release 一视同仁）。
- 分发签名（SmartScreen/企业信任）与本方案无关，后续单独接入。

## 4. 安全属性与已知限制

保护：

- 随便写的同用户程序无法直接指挥 SYSTEM 服务；必须提供与钉住值完全相同的镜像。
- 替换 App 目录里的 `veyl.exe` 后不会被接受（哈希不符）。

不保护：

- 复制正版 `veyl.exe`（哈希相同）后自行启动/注入；哈希钉住不防注入。
- 验签与运行镜像之间的 TOCTOU（同 `docs/contracts/tun-backend.md` 的 R1，WinVerifyTrust 的同类问题）：校验的是镜像路径**当下**的磁盘字节，不是进程内已映射的镜像；同用户可以在进程启动后改名正在运行的镜像、在原路径放一份正版 `veyl.exe` 通过校验，再让那份已映射的旧镜像继续指挥服务。修法与 R1 相同（从进程内映射取字节），本方案不处理，代码不改。
- 安装前的 TOFU 窗口：`--install` 钉住的是提权那一刻 App 目录里的 `veyl.exe`；同用户攻击者若能在 UAC 批准前替换它，钉住的也会是替换后的字节。这是 W6「提权安装器执行用户可写目录文件」问题的一部分，本方案不解决。
- 无发布者身份：只能证明“字节与安装时一致”，不能证明是谁构建的。
- 多用户/版本偏差：服务与钉住值全机共享，App 是 per-user；不同用户装不同版本会互相触发「需要更新」（与现有共享服务限制同类，接受）。
- 管理员/SYSTEM 攻击者不在威胁模型内。

## 5. 失败模式与日志

- `--install`：`install-client-pin ok|failed`（含来源路径与短哈希前缀）。
- 服务端：`拒绝客户端：客户端哈希与安装时钉住的值不符` / `客户端哈希未钉住`（不打印完整哈希与钉住文件路径；客户端镜像路径沿用既有拒绝日志）。
- 对外错误码不变：服务端拒绝在客户端表现为 `transport_error`（连上后被断开），不是 `peer_unverified`（后者仍是客户端校验服务端失败的本地码）。
- 回滚：钉住写入失败按安装失败处理（exit 3），避免服务起来却谁也连不上。

## 6. 迁移与兼容

- 旧版服务 + 新 App：stale 检测（服务二进制不同）→ 引导更新 → 新 `--install` 写入钉住值。
- 新版服务 + 缺钉住值（服务被单独更新）：连接被拒；stale 检测发现缺失 → 引导更新。
- 全新安装：`--install` 先写钉住值再启动服务，首次连接即可。
- macOS：完全不受影响。

## 7. 测试计划

单元：

- 钉住文件格式解析（合法/缺失/错误 hex/多余内容）；
- `state` 目录 ACL 创建与校验；
- stale 判定的纯函数（与文件哈希解耦）；
- 进程级缓存纯逻辑：键命中/失配、容量清空、锁中毒与缺创建时间的降级。

机器：

1. 未签名干净安装 → 切 Tun → 连接成功（依赖运行时投放就绪）；
2. 替换 App 目录 `veyl.exe`（同大小、不同字节）→ 连接被拒，日志出现哈希不符；
3. 更新 App（新哈希）但不更新服务 → 设置页「需要更新」→ 更新后连接恢复；
4. 删除 `state/client.sha256` → 连接被拒 + 「需要更新」；
5. 普通用户可读钉住文件、不可写；
6. 连续 Status/Start 调用延迟可接受；同一客户端进程的重复连接命中进程级缓存（§3.4）。

macOS 回归：CI `cargo check`（XPC 路径未动）。

## 8. 决策记录（2026-12-02，已确认）

1. **钉住文件目录**：新建 `%ProgramData%\Veyl\state`，ACL 与 `logs` 同级（SYSTEM/Administrators 全控，Users 只读）。不复用 `logs`。
2. **哈希时机**：每次连接都对客户端镜像计算 SHA-256；先实测 Status/Start 的延迟，若超出预算再引入「volume serial + file index + size + mtime」缓存（替换文件会产生新 file index）。
   - 2026-12-02 修订：改为进程级缓存，键 (pid, 创建时间, 镜像路径, 钉住值)；文件身份缓存未采用。
3. **Authenticode**：Windows 通道鉴权停用验签；`check_signature` / `verify_authenticode` 与 `VEYL_WIN_CERT_THUMBPRINTS` / `VEYL_WIN_PUBLISHER` 相关代码保留（标注 W6 备用，允许 dead_code），不删除。
4. **多用户版本偏差**：接受现状，与「服务/数据目录全机共享」的既有取舍一致；不额外加策略。

## 9. 实现涉及文件（本批已落地）

- `crates/veyl-tun/src/windows/peer.rs`（哈希校验替换签名校验；Authenticode 代码保留供 W6）
- `crates/veyl-tun/src/windows/acl.rs`（新增 `state` 目录与 `create_private_dir`）
- `src-tauri/src/bin/veyl-service/install.rs`（写入钉住值；移除安装器管道探活）
- `src-tauri/src/bin/veyl-service/plan.rs`（路径/格式/测试）
- `src-tauri/src/tun_service.rs`（stale 判定）
- 文档/契约：`docs/contracts/tun-backend.md`（对端认证一节）后续补 Windows 注记

## 10. 机器级验证（2026-12-02）

- `--install` 输出 `[5/8] 钉住客户端哈希 … 完成（16db72d278c9…）`；`state/client.sha256` 内容为 `v1 16db72d2…`，与安装后的 `veyl.exe` SHA-256 完全一致。
- 新服务启动后 `service.log` 持续记录 `接受客户端 … image=D:\Users\A\AppData\Local\Veyl\veyl.exe 签名=<hash-pin>`，不再出现 Authenticode 拒绝。
- 运行时与规则集同时就位：`sing-box` 从 `%ProgramData%\Veyl\runtime\8f30682e…\sing-box.exe` 启动；`rules` 2240 项。
- 连接成功：`tun0`（sing-tun Tunnel）Up；App 日志 `TUN 已连接 pid=3636`，托盘 `Connected`；出口 IP 已变为节点地址。
- 状态轮询不再重复哈希：状态连接来自同一 `veyl.exe` 进程，首次连接流式哈希一次（约 0.1–0.3 s）后命中进程级缓存（§3.4），之后每 6 秒的轮询不再读取约 57 MB 镜像；重装/升级改变钉住值（进程运行期间替换镜像本身不改变钉住值），旧条目自动失效。
- 旧测试二进制（`veyl_tun-*.exe`）在 19:17 的拒绝属于更新前的旧服务，与本实现无关。

### 最终合并构建复验（2026-12-02 20:3x）

收尾批次与上游「特权服务搬进共享 crate」合并后重新完整构建（sidecar `49656221…`，App 构建产物 `51a73be5…`），覆盖安装并重新 `--install`：

- `[5/8] 钉住客户端哈希 … 完成（11e3c831…）`；`state/client.sha256` 为 `v1 11e3c831…`，与安装后的 `veyl.exe` 一致。安装版与构建产物的差异仅为 Tauri 写入的 3 字节 bundle 类型标记（`BUNDLE_TYPE_VAR_UNK` → `..._NSS`），确认为同一二进制。
- `veyl-service.exe` 三处一致：`binaries/` 暂存、App 目录、`C:\Program Files\Veyl` 均为 `49656221…`。
- `service.log` 持续记录 `接受客户端 pid=3736 image=D:\Users\A\AppData\Local\Veyl\veyl.exe 签名=<hash-pin>`，无拒绝；日志尾部不再出现空的 ` / `（本批 `pipe.rs` 修复）。
- `tun0`（sing-tun Tunnel）`Up`，`sing-box` 运行中，出口 IP `64.177.43.69`。
- 合并附带修复：上游重构移除服务壳 `mod server` 后，卸载路径的遗留清理仍引用 `crate::server`（E0433）；已改为 `crate::win::server`（commit `ae93efa5`）。

### 收尾构建复验（2026-12-03）

收尾批次合入后的最终构建（sidecar `87a98a5f…`，App 构建产物 `9ad4e794…`）：
覆盖安装后 `state/client.sha256` 为 `v1 cfcf785b…`，与安装后的 `veyl.exe` 一致；
`--install` 在服务运行中完成替换（`install-copy ok`，约 0.21s，无 Win32 5）；
`service.log` 持续 `接受客户端 pid=572 … 签名=<hash-pin>`，`tun0` Up，出口 IP `64.177.43.69`。
其余收尾项（W5-07/W5-08 与控制台隐藏）的验证记录见 `windows-handover.md` §9.2。
