# AI 切 Tun 的授权闭环：工具等待批准后自动继续

> 日期：2026-12-03。状态：设计定稿，待实现。
> 背景：AI 切 Tun / 连接 Tun 时缺后台权限，当前实现只把失败交给模型，用户在工具卡点「去允许后台助手」、去系统设置允许、再回来重新让 AI 操作。对 AI 产品是两段式流程，用户要替系统跑腿。
> 目标：用户只说一次；系统授权那一步由用户完成；授权完成后工具自动继续，同一次 AI 回复报告结果。

## 1. 流程

1. AI 调 `ConfigSetMode` 或 `VpnConnect`，目标需要后台助手。
2. 服务层发现未就绪（`helper_requires_approval` / `tun_denied` / 可引导的 `helper_missing`）：
   - 切模式：保持现有行为，不停连、不写库；
   - 连接：连接未建立，返回同一原因。
3. 工具**不直接失败**：生成 `request_id`，发 Host→UI 事件 `helper-guide-requested { request_id, source }`（`source` = `mode` / `connect`），然后等待。
4. 前端打开现有的 `HelperPermissionDialog`（source 决定文案）。用户只做系统动作：
   - macOS：去系统设置允许后台助手；
   - Windows：在弹层里点「以管理员身份安装」。
5. 工具每秒检查一次助手是否就绪，最多等 5 分钟：
   - 就绪：发 `helper-guide-settled { request_id, outcome: "approved" }`，**重试原服务调用一次**，把真实结果返回给模型；
   - 用户关闭/取消：前端调命令 `helper_guide_cancel(request_id)`，工具停止等待，发 settled `{ outcome: "cancelled" }`，返回原权限错误；
   - 超时：发 settled `{ outcome: "timeout" }`，返回原权限错误。
6. 同一次 AI 回复即可说「已连接 / 已切换」，或说明用户取消/超时。

## 2. 边界

- 只对权限类失败进入等待；其它失败照旧立即返回。`readiness` 为 `reinstall` / `unregistered`（`helper_requires_reinstall` / `helper_registration_failed`）时**不等待**：重装才能修好，等待只会白等超时。
- 工具调用最多等 5 分钟；等待期间界面显示工具进行中，不要叠进度弹窗。
- 用户点 Stop（AI 请求被取消）时，Host 按发起这次等待的 AI 请求 id 整轮收起等待：工具在下一次轮询返回取消并发 `settled(cancelled)`，前端弹层关闭；不绑定请求的等待不受影响。
- 工具来源的引导：App 不要再执行自己的 `onInstalled` / 关闭后重试，避免与工具的自动重试重复；UI 自己发起的引导保持现有重试行为。
- 引导只由 Host 事件触发，payload 只有 `request_id` / `source` / 契约版本，不携带路径、命令或模型可控的自由文本。
- Windows 的 `prepare` 恒为 unsupported；等待期间轮询服务状态（installed / running / stale）。
- 取消命令只允许结束一个在途的 `request_id`，重复调用幂等。

## 3. 契约

- `events.md`：新增 `helper-guide-requested`、`helper-guide-settled`，版本 2.31.0 → 2.32.0。
- `commands.md`：新增命令 `helper_guide_cancel`，版本 2.113.0 → 2.114.0。
- `tools.md`：`ConfigSetMode` / `VpnConnect` 的权限失败改为「发引导并等待，批准后重试一次」，工具面不变。

## 4. 实现边界

- 后端第一批：事件、命令、等待器、契约与测试。
- 后端第二批：接入 `ConfigSetMode` / `VpnConnect`，去掉两处「失败只带动作」的临时路径。
- 前端一批：监听事件、打开引导、取消与自动关闭、tool-origin 不重复重试、测试。
- 不做：自动替用户点系统设置 / 跳过 UAC；等待期间允许模型自行重试同一动作。
