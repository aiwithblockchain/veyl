/**
 * 事件与 UI → Host 调用的前端契约。
 *
 * 唯一来源：`docs/contracts/events.md` v2.11.0。
 * 本文件是事件名常量的唯一来源——组件、store、bridge 只能引用
 * `AGENT_EVENTS.*`，不得出现事件名字符串字面量（契约 §9.1）。
 */

export const CONTRACT_VERSION = "2.32.0" as const;

export const AGENT_EVENTS = {
  messageChunk: "message-chunk",
  thinkingChunk: "thinking-chunk",
  toolCallStart: "tool-call-start",
  toolCallEnd: "tool-call-end",
  status: "ai-status",
  compact: "ai-compact",
  requestEnd: "ai-request-end",
  runtimeStateChanged: "runtime-state-changed",
  runtimeHealthChanged: "runtime-health-changed",
  jobProgress: "job-progress",
  appLifecycleChanged: "app-lifecycle-changed",
  quitRequested: "quit-requested",
  quitDismissed: "quit-dismissed",
  defaultProfileUpdated: "default-profile-updated",
  askUserQuestion: "ask-user-question",
  configChanged: "config-changed",
  nodeListChanged: "node-list-changed",
  nodeSwitched: "node-switched",
  issueChanged: "issue-changed",
  layoutUpdated: "layout-updated",
  routingChanged: "routing-changed",
  regionChanged: "region-changed",
  rulesChanged: "rules-changed",
  coreUpgradeProgress: "core-upgrade-progress",
  coreUpgradeFinished: "core-upgrade-finished",
  nodeProbeProgress: "node-probe-progress",
  nodeProbeFinished: "node-probe-finished",
  myServerChanged: "my-server-changed",
  myServerOrderChanged: "my-server-order-changed",
  myServerAccountCleared: "my-server-account-cleared",
  myServerRenamed: "my-server-renamed",
  trialExpired: "trial-expired",
  settingsPoint: "settings-point",
  stageSelect: "stage-select",
  appUpdateProgress: "app-update-progress",
  appUpdateReady: "app-update-ready",
  appUpdateFailed: "app-update-failed",
  subscriptionChanged: "subscription-changed",
  nodeRefreshProgress: "node-refresh-progress",
  helperGuideRequested: "helper-guide-requested",
  helperGuideSettled: "helper-guide-settled",
} as const;

export type AgentEventName = (typeof AGENT_EVENTS)[keyof typeof AGENT_EVENTS];

/** AI 会话事件（1–7）与应用事件（8–18）分开，UI 两组都要订阅。 */
export const AI_EVENT_NAMES = [
  AGENT_EVENTS.messageChunk,
  AGENT_EVENTS.thinkingChunk,
  AGENT_EVENTS.toolCallStart,
  AGENT_EVENTS.toolCallEnd,
  AGENT_EVENTS.status,
  AGENT_EVENTS.compact,
  AGENT_EVENTS.requestEnd,
] as const;

export const APP_EVENT_NAMES = [
  AGENT_EVENTS.runtimeStateChanged,
  AGENT_EVENTS.runtimeHealthChanged,
  AGENT_EVENTS.jobProgress,
  AGENT_EVENTS.appLifecycleChanged,
  AGENT_EVENTS.quitRequested,
  AGENT_EVENTS.quitDismissed,
  AGENT_EVENTS.defaultProfileUpdated,
  AGENT_EVENTS.askUserQuestion,
  AGENT_EVENTS.configChanged,
  AGENT_EVENTS.nodeListChanged,
  AGENT_EVENTS.nodeSwitched,
  AGENT_EVENTS.issueChanged,
  AGENT_EVENTS.layoutUpdated,
  AGENT_EVENTS.routingChanged,
  AGENT_EVENTS.regionChanged,
  AGENT_EVENTS.rulesChanged,
  AGENT_EVENTS.coreUpgradeProgress,
  AGENT_EVENTS.coreUpgradeFinished,
  AGENT_EVENTS.nodeProbeProgress,
  AGENT_EVENTS.nodeProbeFinished,
  AGENT_EVENTS.myServerChanged,
  AGENT_EVENTS.myServerOrderChanged,
  AGENT_EVENTS.myServerAccountCleared,
  AGENT_EVENTS.myServerRenamed,
  AGENT_EVENTS.trialExpired,
  AGENT_EVENTS.settingsPoint,
  AGENT_EVENTS.stageSelect,
  AGENT_EVENTS.appUpdateProgress,
  AGENT_EVENTS.appUpdateReady,
  AGENT_EVENTS.appUpdateFailed,
  AGENT_EVENTS.subscriptionChanged,
  AGENT_EVENTS.nodeRefreshProgress,
  AGENT_EVENTS.helperGuideRequested,
  AGENT_EVENTS.helperGuideSettled,
] as const;

/* ------------------------------------------------------------------ */
/* 共用类型（runtime.md §2.6 / tools.md §1.3）                          */
/* ------------------------------------------------------------------ */

export type AivpnErrorCode =
  | "INVALID_ARGUMENT"
  | "NOT_FOUND"
  | "CONFLICT"
  | "PRECONDITION_FAILED"
  | "PERMISSION_DENIED"
  | "UNSUPPORTED"
  | "TIMEOUT"
  | "CANCELLED"
  | "UPSTREAM_ERROR"
  | "RATE_LIMITED"
  | "INTERNAL"
  | "RUNTIME_NOT_INSTALLED"
  | "RUNTIME_ALREADY_RUNNING"
  | "RUNTIME_NOT_RUNNING"
  | "RUNTIME_BUSY"
  | "RUNTIME_START_TIMEOUT"
  | "RUNTIME_CRASH_LOOP"
  | "RUNTIME_PORT_UNAVAILABLE"
  | "RUNTIME_CONFIG_INVALID"
  | "RUNTIME_HEALTH_FAILED"
  | "RUNTIME_EXITED"
  | "RUNTIME_STOP_TIMEOUT";

export interface AivpnError {
  /** runtime.md 的版本，和事件契约不同步，不要拿 CONTRACT_VERSION 比。 */
  contract_version: string;
  code: AivpnErrorCode;
  message: string;
  retryable: boolean;
  details: Record<string, unknown> | null;
  request_id: string;
}

export interface NextAction {
  /** 按钮文案，≤ 12 个汉字 */
  label: string;
  /** 模型可见的工具名，PascalCase */
  tool: string;
  args: Record<string, unknown>;
}

/* ------------------------------------------------------------------ */
/* 1–7：AI 会话事件                                                    */
/* ------------------------------------------------------------------ */

export interface MessageChunkPayload {
  contract_version: typeof CONTRACT_VERSION;
  request_id: string;
  assistant_message_id: string;
  chunk: string;
  emitted_at: string;
}

export type ThinkingChunkPayload = MessageChunkPayload;

export type ToolPermissionLevel = "none" | "read_only" | "write" | "execute";
export type CallSource = "ui" | "agent";

export interface ToolCallStartPayload {
  contract_version: typeof CONTRACT_VERSION;
  request_id: string;
  assistant_message_id: string;
  tool_call_id: string;
  tool: string;
  action: string;
  permission_level: ToolPermissionLevel;
  source: CallSource;
  args_preview?: Record<string, unknown>;
  emitted_at: string;
}

/** events.md 2.11.0：Host 填的可直接点击动作，只带不透明 id，不带路径。 */
export interface DisplayActionPayload {
  kind: "reveal_report_dir" | "compose_report_mail" | string;
  report_id: string;
}

/**
 * events.md 2.24.0：一行事实只给 key + 语言无关的参数；
 * 未知 key / 未知枚举值由界面丢弃该行。
 */
export interface ToolFact {
  key: string;
  params?: Record<string, string | number>;
}

/** 面向用户的工具展示；缺失时前端回落到本地静态表。 */
export interface ToolDisplayPayload {
  facts?: ToolFact[] | null;
  changed?: "none" | "restored" | "unknown" | null;
  actions?: DisplayActionPayload[] | null;
}

export interface ToolCallEndPayload {
  contract_version: typeof CONTRACT_VERSION;
  request_id: string;
  assistant_message_id: string;
  tool_call_id: string;
  tool: string;
  success: boolean;
  result: string;
  result_truncated: boolean;
  error_code: AivpnErrorCode | null;
  duration_ms: number;
  next_actions: NextAction[];
  display?: ToolDisplayPayload | null;
  emitted_at: string;
}

export type AiStatusPhase =
  | "thinking"
  | "streaming_answer"
  | "preparing_tool"
  | "running_tool"
  | "waiting_permission"
  | "retrying"
  | "compacting"
  | "completed";

/** events.md §3.5：界面文案的唯一来源；`params` 只给 retrying 用。 */
export type AiStatusTextKey =
  | "ai.status.thinking"
  | "ai.status.streaming"
  | "ai.status.preparing"
  | "ai.status.working"
  | "ai.status.waiting_permission"
  | "ai.status.compacting"
  | "ai.status.completed"
  | "ai.status.retrying"
  | "ai.status.truncated";

export interface AiStatusParams {
  attempt?: number;
  max_attempts?: number;
  delay_seconds?: number;
  /** 诊断字段：Host 写日志，界面不渲染。 */
  reason?: string;
}

export interface AiStatusPayload {
  contract_version: typeof CONTRACT_VERSION;
  request_id: string;
  assistant_message_id: string;
  phase: AiStatusPhase;
  /** 2.23.0 起必填；旧事件缺失时按 phase 兜底。 */
  text_key?: AiStatusTextKey;
  params?: AiStatusParams;
  emitted_at: string;
}

export interface AiCompactPayload {
  contract_version: typeof CONTRACT_VERSION;
  request_id: string;
  assistant_message_id: string;
  phase: "compacting" | "completed";
  /** 2.23.0 起必带；旧事件缺省，界面固定用本地句。 */
  text_key?: "ai.compact.done";
  tokens_before: number | null;
  tokens_after: number | null;
  emitted_at: string;
}

export interface TokenUsage {
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number | null;
  cache_write_tokens: number | null;
}

export type RequestResult = "success" | "error" | "cancelled";

export interface AiRequestEndPayload {
  contract_version: typeof CONTRACT_VERSION;
  request_id: string;
  assistant_message_id: string;
  result: RequestResult;
  final_text: string | null;
  error: AivpnError | null;
  usage: TokenUsage | null;
  duration_ms: number;
  emitted_at: string;
}

/* ------------------------------------------------------------------ */
/* 8–10：应用事件                                                      */
/* ------------------------------------------------------------------ */

export type RuntimeState =
  | "idle"
  | "starting"
  | "running"
  | "degraded"
  | "restarting"
  | "stopping"
  | "failed";

export type RuntimeMode = "system_proxy" | "tun";

/** 连接期系统解析器是否已指向隧道（runtime.md 2.6.0）。 */
export type SystemDns = "tunnel" | "unchanged";

export type RuntimeTransitionEvent =
  | "start_req"
  | "process_ready"
  | "health_ok"
  | "health_fail"
  | "crash"
  | "stop_req"
  | "restart_req"
  | "stopped"
  | "give_up";

export interface RuntimeStateChangedPayload {
  contract_version: typeof CONTRACT_VERSION;
  from: RuntimeState;
  to: RuntimeState;
  event: RuntimeTransitionEvent;
  pid: number | null;
  upstream_version: string | null;
  reason: string | null;
  error: AivpnError | null;
  /** 迁移后的完整快照；state 必须等于 to。 */
  snapshot: RuntimeSnapshot;
  emitted_at: string;
}

export interface HealthSnapshot {
  contract_version: typeof CONTRACT_VERSION;
  process: boolean;
  clash_api: boolean;
  data_plane: boolean;
  /** TUN 数据面失败后对当前节点的归因；旧后端缺字段时按未知处理。 */
  node_reachable?: boolean | null;
  exit_ip: string | null;
  consecutive_failures: number;
  checked_at: string;
}

export interface RuntimeHealthChangedPayload {
  contract_version: typeof CONTRACT_VERSION;
  health: HealthSnapshot;
  /** 运行时流量统计；旧版后端不返回，UI 保留占位。 */
  traffic?: TrafficStats | null;
  /** 活跃连接数；旧版后端不返回。 */
  connections?: number | null;
  /** 出口 IP 探测耗时，界面不展示；旧版后端不返回。 */
  latency_ms?: number | null;
  /** 当前节点延迟（2.4.0 起界面只认这个）；旧版后端不返回。 */
  node_latency_ms?: number | null;
  emitted_at: string;
}

export type JobState = "queued" | "running" | "succeeded" | "failed" | "cancelled";

export interface JobProgressPayload {
  contract_version: typeof CONTRACT_VERSION;
  job_id: string;
  kind: "core_install" | "core_upgrade" | "diag" | "rules_update";
  state: JobState;
  stage: string;
  progress: number;
  message: string | null;
  error: AivpnError | null;
  /** 任务发起方；旧记录按 "ui" 读。 */
  origin: "ui" | "agent";
  emitted_at: string;
}

/** 运行时升级进度；phase 由后端定义，前端按常见别名归一。 */
export interface CoreUpgradeProgressPayload {
  contract_version?: typeof CONTRACT_VERSION;
  job_id: string;
  phase: string;
  received: number;
  total: number | null;
  /** 任务发起方；agent 表示由对话发起，ui 表示设置页。 */
  origin?: "ui" | "agent" | null;
  emitted_at?: string;
}

export interface CoreUpgradeFinishedPayload {
  contract_version?: typeof CONTRACT_VERSION;
  job_id: string;
  ok: boolean;
  code?: string | null;
  version?: string | null;
  /** 任务发起方；agent 表示由对话发起，ui 表示设置页。 */
  origin?: "ui" | "agent" | null;
  emitted_at?: string;
}

/** 应用更新包后台下载进度（events.md §4.29）；下载完成前界面上不出现任何提示。 */
export interface AppUpdateProgressPayload {
  contract_version?: typeof CONTRACT_VERSION;
  /** 0–100；响应没有 Content-Length 时为 null。 */
  percent: number | null;
  downloaded: number;
  total: number | null;
  emitted_at?: string;
}

/** 更新包已下载完成、验签通过并落盘（events.md §4.30）。 */
export interface AppUpdateReadyPayload {
  contract_version?: typeof CONTRACT_VERSION;
  version: string;
  notes: string | null;
  size: number;
  emitted_at?: string;
}

/** 检查 / 下载 / 安装失败（events.md §4.31）；只有 manual 时才向用户展示原因。 */
export interface AppUpdateFailedPayload {
  contract_version?: typeof CONTRACT_VERSION;
  code:
    | "CHECK_FAILED"
    | "DOWNLOAD_FAILED"
    | "SIGNATURE_INVALID"
    | "INSTALL_FAILED"
    | "UPDATE_NOT_READY";
  message: string;
  manual: boolean;
  emitted_at?: string;
}

/** 订阅实体变化（events.md §4.32）；载荷不含 URL 与密码。 */
export interface SubscriptionChangedPayload {
  contract_version?: typeof CONTRACT_VERSION;
  id: string;
  change: "created" | "updated" | "enabled" | "refreshed" | "deleted";
  /** 变更后的订阅节点数；deleted 为 0。 */
  node_count: number;
  emitted_at?: string;
}

/* ------------------------------------------------------------------ */
/* 节点刷新统一调度（commands.md §7.40 / events.md §4.33）              */
/* ------------------------------------------------------------------ */

export type NodeRefreshSource =
  | "servers"
  | "seed"
  | "community"
  | "subscriptions";

export type NodeRefreshState =
  | "updated"
  | "unchanged"
  | "offline"
  | "invalid"
  | "skipped"
  | "error";

export type NodeRefreshSkipReason =
  | "signed_out"
  | "trial_expired"
  | "not_consented"
  | "disabled"
  | "no_subscriptions"
  | "in_flight"
  /** 托管：返回后仍登录但会话代次变了，结果丢弃。 */
  | "account_changed";

/** 一类刷新的结果；四个字段 + 状态与原因，四类恒定存在。 */
export interface NodeRefreshClassResult {
  state: NodeRefreshState;
  reason: string | null;
  node_count: number;
  added: number;
  removed: number;
}

/** 托管类 `finished` 与 `node_refresh_all` 里附带的逐台变化 / 失败。 */
export interface ServerSyncChanged {
  server_id: string;
  /** 本地节点行 id（不是控制面 node_id）。 */
  node_id: string;
  /** 服务器名，直接用于提示文案。 */
  name: string;
  port_changed: boolean;
  password_changed: boolean;
}

export interface ServerSyncFailure {
  server_id: string;
  code: string;
}

/** `node-refresh-progress`（events.md §4.33）：逐类开始 / 结束。 */
export interface NodeRefreshProgressPayload {
  contract_version?: typeof CONTRACT_VERSION;
  run_id: string;
  trigger: "manual" | "scheduled";
  source: NodeRefreshSource;
  phase: "started" | "finished";
  /** started 恒为 null。 */
  state: NodeRefreshState | null;
  /** started 恒为 null。 */
  reason: string | null;
  node_count: number;
  added: number;
  removed: number;
  /** 仅 source = "servers" 的 finished 才有；其余事件缺省。 */
  changed?: ServerSyncChanged[] | null;
  failed?: ServerSyncFailure[] | null;
  emitted_at: string;
}

/** `helper-guide-requested`（events.md §4.34）：AI 工具因后台助手未就绪请求引导。 */
export interface HelperGuideRequestedPayload {
  contract_version?: typeof CONTRACT_VERSION;
  /** Host 生成，只用于取消与匹配 settled，界面不得解析。 */
  request_id: string;
  /** connect = VpnConnect，mode = ConfigSetMode。 */
  source: "connect" | "mode";
  emitted_at?: string;
}

/** `helper-guide-settled`（events.md §4.35）：这次等待结束（批准 / 取消 / 超时）。 */
export interface HelperGuideSettledPayload {
  contract_version?: typeof CONTRACT_VERSION;
  request_id: string;
  outcome: "approved" | "cancelled" | "timeout";
  emitted_at?: string;
}

/** 单节点探测结论：ok 可用；unreachable 连不上；untested 没测成（不是失败）。 */
export type NodeProbeStatus = "ok" | "unreachable" | "untested";
/** `node_probe` / 批量测速共用的单节点结果（commands.md §4.4）。 */
export interface NodeProbeData {
  node_id: string;
  status: NodeProbeStatus;
  /** 与 status 同步：ok=true / unreachable=false / untested=null。 */
  reachable: boolean | null;
  latency_ms: number | null;
  /** none = 没测成（untested），不是「端口可达」。 */
  probe_method: "clash_delay" | "none";
  /** Unix 毫秒。 */
  checked_at: number;
  /** 失败短码；untested 时 reason 说明为什么没测成。 */
  error: { code: string; message: string; reason?: string | null } | null;
}

/** 批量测速的阶段：preparing 时临时运行时尚未就绪，没有任何结果。 */
export type NodeProbePhase = "preparing" | "probing";

/** 批量测速的方式；clash = 真实可用性；none = 这一批没能测（untested）。 */
export type NodeProbeMethod = "clash" | "none";

/** 批量测速单个节点完成；面板关闭后批次仍在后台跑（events.md §4.19）。 */
export interface NodeProbeProgressPayload {
  contract_version: typeof CONTRACT_VERSION;
  run_id: string;
  config_id: string;
  phase: NodeProbePhase;
  method: NodeProbeMethod;
  done: number;
  total: number;
  /** preparing 阶段为 null；逐节点完成事件非空。 */
  result: NodeProbeData | null;
  emitted_at: string;
}

/** 批次结束（跑完或取消），每个 run_id 恰好一条（events.md §4.20）。 */
export interface NodeProbeFinishedPayload {
  contract_version: typeof CONTRACT_VERSION;
  run_id: string;
  config_id: string;
  total: number;
  ok: number;
  failed: number;
  /** status=untested 的数量；不取消时 ok + failed + untested = total，不并进 failed。 */
  untested: number;
  /** 整批使用的方式：clash 是真实探测；none 表示这一批没测成。 */
  method: NodeProbeMethod;
  cancelled: boolean;
  /** 用户中途启动 VPN 导致取消时为 connected。 */
  reason: "connected" | null;
  network: "ok" | "offline";
  emitted_at: string;
}

export type AppLifecycleState = "foreground" | "background";

export interface AppLifecycleChangedPayload {
  contract_version: typeof CONTRACT_VERSION;
  state: AppLifecycleState;
  /** 首次发出时为 null。 */
  previous: AppLifecycleState | null;
  emitted_at: string;
}

/** Host 拦截到退出请求，等 UI 回 quit_decision。 */
export interface QuitRequestedPayload {
  contract_version: typeof CONTRACT_VERSION;
  emitted_at: string;
}

/** 超时或回落到原生弹窗时，Host 让 UI 收起自己那份。 */
export interface QuitDismissedPayload {
  contract_version: typeof CONTRACT_VERSION;
  emitted_at: string;
}

/** 免费节点试用到期，种子节点已从节点池移除（events.md §4.24）。 */
export interface TrialExpiredPayload {
  contract_version: typeof CONTRACT_VERSION;
  ended_at: string;
  removed_node_count: number;
  disconnected: boolean;
  emitted_at: string;
}

/** AI 把地区 / 规格选进新建节点舞台（events.md §4.26）；只改选择。 */
export interface StageSelectPayload {
  contract_version: typeof CONTRACT_VERSION;
  screen: "new_node";
  /** null = 这次没请求，不是清空；合并时只覆盖非 null 字段。 */
  region: string | null;
  plan: string | null;
  emitted_at: string;
}

/** AI 指路：打开设置并高亮某一段的某一行（events.md §4.25）。 */
export interface SettingsPointPayload {
  contract_version: typeof CONTRACT_VERSION;
  section: "ai" | "connection" | "advanced";
  row: string | null;
  emitted_at: string;
}

export interface DefaultProfileUpdatedPayload {
  contract_version: typeof CONTRACT_VERSION;
  seed_id: "veyl_seed";
  content_sha256: string;
  /** 文件里的 version，仅展示。 */
  version: string | null;
  node_count: number;
  new_version_available: boolean;
  /** Unix 毫秒。 */
  applied_at: number;
  emitted_at: string;
}

/** 模型向用户提问（1.2.0）：answer 必须是 options 之一，空串 = 跳过。 */
export interface AskUserQuestionPayload {
  contract_version: typeof CONTRACT_VERSION;
  session_id: string;
  request_id: string;
  question_id: string;
  question: string;
  options: string[];
  /** Host 指定的默认焦点下标；null/缺省表示无默认（取消卡落在「取消」）。 */
  default_index?: number | null;
  /** 结构化提问的类型；普通提问没有该字段。 */
  kind?: string | null;
  /** kind = "core_upgrade_confirm" 时的明细（线格式 snake_case）。 */
  details?: Record<string, unknown> | null;
  created_at: number;
  /** Unix 毫秒，= created_at + 900_000；前端只读这个值做倒计时。 */
  expires_at: number;
  emitted_at: string;
}

/* ------------------------------------------------------------------ */
/* 配置 / 节点 / 问题 / 布局事件（events.md §4.9–4.13）                 */
/* ------------------------------------------------------------------ */

export type ConfigConnectMode = "system_proxy" | "tun";
export type ConfigRouteMode = "direct" | "proxy_all" | "proxy_selected";

/** commands.md §3.0；不含节点明细与凭据。 */
export interface ConfigSummary {
  config_id: string;
  name: string;
  connect_mode: ConfigConnectMode;
  routing_mode: ConfigRouteMode;
  node_count: number;
  listen_port: number | null;
  is_active: boolean;
  current_node_id: string | null;
  created_at: number;
  updated_at: number;
  last_used_at: number | null;
}

export interface NodeSummary {
  node_id: string;
  name: string;
  server: string;
  port: number;
  method: string;
  protocol: "shadowsocks";
  source: "seed" | "url" | "manual" | "owned" | "community";
  created_at: number;
}

/** `node_import_url` / `node_import_text` 的返回（commands.md §4.1）。 */
export interface NodeImportSkipped {
  name: string | null;
  reason:
    | "unsupported_scheme"
    | "unsupported_method"
    | "malformed"
    | "duplicate"
    | "subscription_empty";
}

export interface NodeImportResult {
  imported: number;
  skipped: NodeImportSkipped[];
  /** 本次新增的节点；已存在的不在这里。 */
  nodes: NodeSummary[];
}

export interface NodeCreateInput {
  name: string;
  server: string;
  port: number;
  method: string;
  password: string;
  configId?: string;
}

/** 把已存在的节点绑进全局配置（commands.md 2.37.0，仅 UI）。 */
export interface NodeAttachInput {
  /** 与 nodeIds 二选一：把种子节点全部绑进池子。 */
  source?: "seed";
  nodeIds?: string[];
  configId?: string;
}

export interface NodeAttachResult {
  /** 全局配置 id（可能是本次懒创建出来的）。 */
  config_id: string;
  created_config: boolean;
  attached_node_ids: string[];
  skipped_node_ids: string[];
  node_count: number;
  /** 原样返回；attach 不改当前节点。 */
  current_node_id: string | null;
}

/** 删掉一个本地节点行（`node_forget`）：停机删除的服务器留下的悬挂节点用它清掉。 */
export interface NodeForgetInput {
  nodeId: string;
}

export interface NodeForgetResult {
  /** 本地确实删掉了行；节点本来就不在时为 false，不报错。 */
  forgotten: boolean;
}

/** 移除自定义节点（`node_remove`，仅 UI）：只接受 source = url / manual。 */
export interface NodeRemoveInput {
  nodeId: string;
}

export interface NodeRemoveResult {
  removed: boolean;
  /** 删的是当前连接节点：Host 已先停运行时。 */
  wasCurrent: boolean;
}

export interface NodeUpdateInput {
  nodeId: string;
  name: string;
  /** 连接参数只有 `source = manual` 的节点可传；订阅节点只允许改名。 */
  server?: string;
  port?: number;
  method?: string;
  /** 省略或空串表示保持原密码；Host 不回传密码。 */
  password?: string;
}

export interface NodeUpdateResult {
  updated: boolean;
  /** 运行时正在跑这个节点（与 `node_remove` 同义，不看参数是否变化）。 */
  wasCurrent: boolean;
  /** 确实停了运行时：只有参数变了才会停，只改名不停。 */
  disconnected: boolean;
  paramsChanged: boolean;
  /** 改的是连接中配置里绑着的节点：Host 已按新设置重建运行时。 */
  rebuilt: boolean;
  /** 重建结果：`applied` / `failed` / `skipped`；没重建时为 null。 */
  rebuildStatus?: string | null;
  /** 重建失败时能直接给用户看的一句话；其余情况为 null。 */
  message?: string | null;
}

/** 读取手动节点已保存的明文密码（`node_password_get`，仅 UI）。只对 source = manual 的节点可用；不写库、不触发事件。 */
export interface NodePasswordGetInput {
  nodeId: string;
}

/** 返回已保存的明文密码；仅用于编辑节点弹窗「查看密码」。 */
export interface NodePasswordGetResult {
  password: string;
}

/** 服务分类（commands.md §10.7）。`proxy_selected` 的 targets 只能取这里的 id。 */
export interface Category {
  id: string;
  name_zh: string;
  name_en: string;
  description: string;
  item_count: number;
  rule_sets: string[];
  dns_classifiable: boolean;
}

export interface DnsConfig {
  mode: "auto" | "custom";
  local: string[];
  remote: string[];
}

export interface ConfigDetail extends ConfigSummary {
  nodes: NodeSummary[];
  dns: DnsConfig;
  tun_excludes: string[];
  layout: Layout | null;
  /** 与 layout 配套；从没编排过为 null。用来丢弃迟到的 layout-updated。 */
  layout_revision: number | null;
}

export interface ConfigChangedPayload {
  contract_version: typeof CONTRACT_VERSION;
  change: "created" | "updated" | "deleted" | "activated";
  config_id: string;
  /** deleted 时为 null。 */
  config: ConfigSummary | null;
  active_config_id: string | null;
  emitted_at: string;
}

/** 公开免费节点的同意与状态（`community_nodes_status`）。 */
export interface CommunityNodesStatus {
  consented: boolean;
  node_count: number;
  /** 最近一次成功检查的 ISO 时间；从没成功过为 null。 */
  checked_at: string | null;
  source: string;
}

export type CommunityNodesRefreshState =
  | "updated"
  | "unchanged"
  | "offline"
  | "not_consented";

/** 刷新后重建运行配置的结局（commands.md §7.38）；只在 updated / unchanged 出现。 */
export type CommunityRuntimeRebuild =
  | { status: "applied" }
  | { status: "skipped"; reason: string }
  | { status: "failed"; restored: boolean };

/** 立即刷新的结局；与种子刷新同构，UI 可走同一套分支。 */
export type CommunityNodesRefreshData =
  | {
      state: "updated";
      node_count: number;
      added: number;
      removed: number;
      removed_node_name: string | null;
      replacement_node_name: string | null;
      runtime_rebuild: CommunityRuntimeRebuild | null;
    }
  | {
      state: "unchanged";
      node_count: number;
      runtime_rebuild: CommunityRuntimeRebuild | null;
    }
  | {
      state: "offline";
      cached: boolean;
      message: string;
      reason: "offline" | "invalid_content" | "local_write";
    }
  | { state: "not_consented" };

/** 撤销同意：删掉的节点数与被换掉的当前节点。 */
export interface CommunityNodesRevokeData {
  removed: number;
  removed_node_name: string | null;
  replacement_node_name: string | null;
}

/* ------------------------------------------------------------------ */
/* 订阅（commands.md §7.39）                                           */
/* ------------------------------------------------------------------ */

export type SubscriptionResult =
  | "never"
  | "updated"
  | "unchanged"
  | "offline"
  | "invalid";

/** 订阅列表行；不含完整 URL，只给 host。 */
export interface SubscriptionSummary {
  id: string;
  name: string;
  enabled: boolean;
  /** 本订阅关联的节点数，不是节点池总量。 */
  node_count: number;
  url_host: string;
  last_checked_at: string | null;
  last_success_at: string | null;
  last_result: SubscriptionResult;
  last_reason: string | null;
  created_at: string;
  updated_at: string;
}

/** 订阅下的一个节点；不含密码。 */
export interface SubscriptionNode {
  node_id: string;
  name: string;
  server: string;
  port: number;
  method: string;
  /** 是否为全局配置的当前节点。 */
  current: boolean;
}

export interface SubscriptionDetail extends SubscriptionSummary {
  nodes: SubscriptionNode[];
}

export type SubscriptionRefreshState = "updated" | "unchanged" | "offline" | "invalid";

export interface SubscriptionRefreshData {
  state: SubscriptionRefreshState;
  node_count: number;
  added: number;
  removed: number;
  renamed: number;
  current_node_changed: boolean;
  replacement_node_name: string | null;
  reason: string | null;
}

export interface SubscriptionDeleteData {
  removed_nodes: number;
  kept_nodes: number;
  current_node_changed: boolean;
  replacement_node_name: string | null;
}

export type NodeListChangedReason =
  | "seed_refreshed"
  | "community_refreshed"
  | "community_revoked"
  | "url_import"
  | "manual_create"
  | "node_deleted"
  | "bindings_changed"
  /** 智能修复成功后本机刷新。 */
  | "node_rotated"
  /** my_server_sync 拉到新端口 / 新密码。 */
  | "node_synced"
  /** node_update 改了名称或连接参数。 */
  | "node_updated"
  /** 订阅创建 / 刷新 / 删除导致节点集合变化。 */
  | "subscription_created"
  | "subscription_refreshed"
  | "subscription_deleted";

export interface NodeListChangedPayload {
  contract_version: typeof CONTRACT_VERSION;
  reason: NodeListChangedReason;
  /** 只有 bindings_changed 时非空。 */
  config_id: string | null;
  node_count_total: number;
  /** 超过 200 条时给空数组。 */
  changed_node_ids: string[];
  emitted_at: string;
}

export interface NodeSwitchedPayload {
  contract_version: typeof CONTRACT_VERSION;
  config_id: string;
  from_node_id: string | null;
  to_node_id: string;
  /** 是否同时做了在线热切换。 */
  connected: boolean;
  /** connected = false 时为 null。 */
  runtime: RuntimeSnapshot | null;
  emitted_at: string;
}

export type IssueSeverity = "P0" | "P1" | "P2";
export type IssueState = "open" | "handed_off" | "resolved" | "ignored";

/** commands.md §6.0。 */
export interface IssueSummary {
  issue_id: string;
  type: string;
  target: string;
  title: string;
  severity: IssueSeverity;
  mode: "system_proxy" | "tun";
  state: IssueState;
  count: number;
  first_seen: number;
  last_seen: number;
  config_id: string | null;
  session_id: string | null;
}

export interface IssueChangedPayload {
  contract_version: typeof CONTRACT_VERSION;
  change: "created" | "updated" | "handed_off" | "resolved" | "ignored" | "reopened";
  issue: IssueSummary;
  /** 当前应插卡的那一条；null = 中间不插卡。 */
  blocking_issue_id: string | null;
  open_counts: { P0: number; P1: number; P2: number };
  emitted_at: string;
}

/** AI 能写进布局的块（events.md §4.13）：issue_card 是本地叠加层，不在词汇表里。 */
export type BlockType =
  | "empty_hint"
  | "proxy_card"
  | "source_choice"
  | "update_hint"
  | "action_card";

export interface Layout {
  version: 1;
  blocks: Array<{ type: BlockType; props?: Record<string, unknown> }>;
}

export interface LayoutUpdatedPayload {
  contract_version: typeof CONTRACT_VERSION;
  config_id: string;
  /** 每配置单调递增，从 1 开始。 */
  revision: number;
  layout: Layout;
  emitted_at: string;
}

/** `route_get` 的返回（commands.md §10.1）。 */
export interface RouteState {
  config_id: string;
  routing_mode: ConfigRouteMode;
  applied_mode: ConfigRouteMode | null;
  targets: string[];
  custom_rules: Array<Record<string, unknown>>;
  route_revision: number;
  applied_revision: number | null;
  effective: "current_connection" | "next_connection";
  reconnect_required: boolean;
  /** 本地直连层依据：CN = domain_and_ip，其它 = ip_only，未知 = none。 */
  local_direct_basis: "domain_and_ip" | "ip_only" | "none";
  /** 实时判定的小写 cc；未知为 null。 */
  detected_region: string | null;
  /** 运行配置实际使用的地区；未连接或当时未知为 null。 */
  applied_region: string | null;
}

/** `route_set_mode` 的返回（commands.md §10.2）。 */
export interface RouteSetModeData extends RouteState {
  hot_switched: boolean;
  reconnect: "not_running" | "reconnected" | "reconnect_failed" | null;
}

/** `system_region` 的返回（commands.md §10.10）。 */
export interface SystemRegion {
  region: string | null;
  source: "system" | "ai";
}

export interface RoutingChangedPayload {
  contract_version: typeof CONTRACT_VERSION;
  config_id: string;
  routing_mode: ConfigRouteMode;
  applied_mode: ConfigRouteMode | null;
  targets: string[];
  route_revision: number;
  applied_revision: number | null;
  change: "mode" | "targets" | "custom_rule";
  hot_switched: boolean;
  reconnect_required: boolean;
  emitted_at: string;
}

export interface RegionChangedPayload {
  contract_version: typeof CONTRACT_VERSION;
  region: string | null;
  source: "system" | "ai";
  emitted_at: string;
}

export interface RulesChangedPayload {
  contract_version: typeof CONTRACT_VERSION;
  active_version: string;
  previous_version: string | null;
  geosite_tag: string | null;
  geoip_tag: string | null;
  item_count: number;
  effective: "next_connect";
  emitted_at: string;
}

/** `my-server-changed`（events.md 2.13.0）：只带状态增量，详情仍以 `my_server_get` 为准。 */
export interface MyServerChangedPayload {
  contract_version: string;
  server_id: string;
  state: string;
  failure?: {
    stage: string;
    code: string;
    message: string;
    retryable: boolean;
  } | null;
  node_id?: string | null;
  at: string;
  emitted_at: string;
}

/** `my-server-order-changed`（events.md 2.13.0）：下单 / 开通进度。 */
export interface MyServerOrderChangedPayload {
  contract_version: string;
  order_id: string;
  state: string;
  failure?: {
    code: string;
    message: string;
    retryable: boolean;
  } | null;
  server_id?: string | null;
  at: string;
  emitted_at: string;
}

/** `my-server-renamed`（events.md 2.19.0）：服务器改名成功。 */
export interface MyServerRenamedPayload {
  contract_version: string;
  server_id: string;
  name: string;
  /** 本地节点行 id；空 = 本地还没有节点行，连接页本来也没有它。 */
  local_node_id: string | null;
  emitted_at: string;
}

/** `my-server-account-cleared`（events.md 2.18.0）：登出被服务端拒绝后本地已清理。 */
export interface MyServerAccountClearedPayload {
  contract_version: string;
  reason:
    | "device_revoked"
    | "account_blocked"
    | "token_invalid"
    | "auth_required"
    | "server_rejected";
  emitted_at: string;
}

/* ------------------------------------------------------------------ */
/* trial_status（commands.md §7.19）                                    */
/* ------------------------------------------------------------------ */

/** 免费节点 7 天试用：available 未开始 / active 生效中 / expired 已到期。 */
export type TrialState = "available" | "active" | "expired";

export interface TrialStatusData {
  state: TrialState;
  started_at: string | null;
  expires_at: string | null;
  /** Host 算好的剩余毫秒；available 为 null，expired 恒为 0。 */
  remaining_ms: number | null;
  seed_node_count: number;
}

/* ------------------------------------------------------------------ */
/* 事件联合类型                                                        */
/* ------------------------------------------------------------------ */

export interface AgentEventMap {
  [AGENT_EVENTS.messageChunk]: MessageChunkPayload;
  [AGENT_EVENTS.thinkingChunk]: ThinkingChunkPayload;
  [AGENT_EVENTS.toolCallStart]: ToolCallStartPayload;
  [AGENT_EVENTS.toolCallEnd]: ToolCallEndPayload;
  [AGENT_EVENTS.status]: AiStatusPayload;
  [AGENT_EVENTS.compact]: AiCompactPayload;
  [AGENT_EVENTS.requestEnd]: AiRequestEndPayload;
  [AGENT_EVENTS.runtimeStateChanged]: RuntimeStateChangedPayload;
  [AGENT_EVENTS.runtimeHealthChanged]: RuntimeHealthChangedPayload;
  [AGENT_EVENTS.jobProgress]: JobProgressPayload;
  [AGENT_EVENTS.appLifecycleChanged]: AppLifecycleChangedPayload;
  [AGENT_EVENTS.quitRequested]: QuitRequestedPayload;
  [AGENT_EVENTS.quitDismissed]: QuitDismissedPayload;
  [AGENT_EVENTS.defaultProfileUpdated]: DefaultProfileUpdatedPayload;
  [AGENT_EVENTS.askUserQuestion]: AskUserQuestionPayload;
  [AGENT_EVENTS.configChanged]: ConfigChangedPayload;
  [AGENT_EVENTS.nodeListChanged]: NodeListChangedPayload;
  [AGENT_EVENTS.nodeSwitched]: NodeSwitchedPayload;
  [AGENT_EVENTS.issueChanged]: IssueChangedPayload;
  [AGENT_EVENTS.layoutUpdated]: LayoutUpdatedPayload;
  [AGENT_EVENTS.routingChanged]: RoutingChangedPayload;
  [AGENT_EVENTS.regionChanged]: RegionChangedPayload;
  [AGENT_EVENTS.rulesChanged]: RulesChangedPayload;
  [AGENT_EVENTS.coreUpgradeProgress]: CoreUpgradeProgressPayload;
  [AGENT_EVENTS.coreUpgradeFinished]: CoreUpgradeFinishedPayload;
  [AGENT_EVENTS.nodeProbeProgress]: NodeProbeProgressPayload;
  [AGENT_EVENTS.nodeProbeFinished]: NodeProbeFinishedPayload;
  [AGENT_EVENTS.myServerChanged]: MyServerChangedPayload;
  [AGENT_EVENTS.myServerOrderChanged]: MyServerOrderChangedPayload;
  [AGENT_EVENTS.myServerAccountCleared]: MyServerAccountClearedPayload;
  [AGENT_EVENTS.myServerRenamed]: MyServerRenamedPayload;
  [AGENT_EVENTS.trialExpired]: TrialExpiredPayload;
  [AGENT_EVENTS.settingsPoint]: SettingsPointPayload;
  [AGENT_EVENTS.stageSelect]: StageSelectPayload;
  [AGENT_EVENTS.appUpdateProgress]: AppUpdateProgressPayload;
  [AGENT_EVENTS.appUpdateReady]: AppUpdateReadyPayload;
  [AGENT_EVENTS.appUpdateFailed]: AppUpdateFailedPayload;
  [AGENT_EVENTS.subscriptionChanged]: SubscriptionChangedPayload;
  [AGENT_EVENTS.nodeRefreshProgress]: NodeRefreshProgressPayload;
  [AGENT_EVENTS.helperGuideRequested]: HelperGuideRequestedPayload;
  [AGENT_EVENTS.helperGuideSettled]: HelperGuideSettledPayload;
}

export type AgentEvent = {
  [K in keyof AgentEventMap]: { name: K; payload: AgentEventMap[K] };
}[keyof AgentEventMap];

/* ------------------------------------------------------------------ */
/* runtime_status 命令返回（runtime.md §2.5）                           */
/* ------------------------------------------------------------------ */

export interface TrafficStats {
  up_bytes: number;
  down_bytes: number;
  up_rate: number;
  down_rate: number;
  sampled_at: string;
}

export interface RuntimeSnapshot {
  /** runtime.md 的版本，和事件契约不同步，不要拿 CONTRACT_VERSION 比。 */
  contract_version: string;
  state: RuntimeState;
  mode: RuntimeMode | null;
  pid: number | null;
  upstream_version: string | null;
  uptime_seconds: number | null;
  /** 当前配置与节点（runtime.md 2.0.0）。 */
  config_id: string | null;
  config_name: string | null;
  node_id: string | null;
  node_name: string | null;
  config_hash: string | null;
  system_proxy_enabled: boolean;
  health: HealthSnapshot;
  traffic: TrafficStats | null;
  connections: number | null;
  restart_count: number;
  last_error: AivpnError | null;
  last_transition_at: string;
  /** 本地 mixed 入口端口；每次连接可能不同，UI 不得硬编码。 */
  mixed_port: number | null;
  /** 用户设置的端口被占用、本次顺延时非空；正常连接、未连接、TUN 均为 null。 */
  port_fallback: {
    requested: number;
    actual: number;
    /** occupied = 被别的软件占用；unavailable = 低端口没权限等用不了。 */
    reason: "occupied" | "unavailable";
  } | null;
  /** 连接成功时刻（ISO 8601）；未连接为 null。 */
  connected_since: string | null;
  /** 出口 IP 探测耗时，界面不展示。 */
  latency_ms: number | null;
  /** 当前节点延迟（2.4.0）；界面只显示这个。 */
  node_latency_ms: number | null;
  /** 本次连接生成配置时的 route_revision；未连接为 null。 */
  applied_route_revision: number | null;
  /** 本次运行配置实际使用的地区（小写 cc）；断开为 null。 */
  route_region: string | null;
  /** 连接期系统解析器是否已指向隧道；未连接 / 代理模式 / failed 为 null。 */
  system_dns: SystemDns | null;
  /** 不经代理测得的直连出口 IP（1.1.0）；用于对照「是否真的走了代理」。 */
  direct_ip: string | null;
}

/** 状态面板的合并视图：runtime_status 快照 + 实时应用事件。 */
export interface RuntimeView {
  state: RuntimeState;
  pid: number | null;
  upstream_version: string | null;
  uptime_seconds: number | null;
  config_id: string | null;
  config_name: string | null;
  node_id: string | null;
  node_name: string | null;
  config_hash: string | null;
  system_proxy_enabled: boolean;
  health: HealthSnapshot;
  traffic: TrafficStats | null;
  connections: number | null;
  restart_count: number;
  last_error: AivpnError | null;
  mixed_port: number | null;
  /** 本次连接是否因端口降级而顺延；只有 system_proxy 且真降级时非空。 */
  port_fallback: {
    requested: number;
    actual: number;
    reason: "occupied" | "unavailable";
  } | null;
  connected_since: string | null;
  /** 出口 IP 探测耗时，界面不展示。 */
  latency_ms: number | null;
  /** 当前节点延迟（2.4.0）；界面只显示这个。 */
  node_latency_ms: number | null;
  applied_route_revision: number | null;
  /** 本次运行配置实际使用的地区（小写 cc）；断开为 null。 */
  route_region: string | null;
  /** 连接期系统解析器是否已指向隧道；未连接 / 代理模式 / failed 为 null。 */
  system_dns: SystemDns | null;
  direct_ip: string | null;
}
