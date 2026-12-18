import { AGENT_EVENTS, CONTRACT_VERSION } from "./protocol";
import type {
  AgentEvent,
  Category,
  ConfigConnectMode,
  ConfigDetail,
  ConfigRouteMode,
  ConfigSummary,
  CommunityNodesRefreshData,
  CommunityNodesRevokeData,
  CommunityNodesStatus,
  NodeCreateInput,
  NodeAttachInput,
  NodeAttachResult,
  NodeForgetInput,
  NodeForgetResult,
  NodeRemoveInput,
  NodeRemoveResult,
  NodePasswordGetInput,
  NodePasswordGetResult,
  NodeUpdateInput,
  NodeUpdateResult,
  NodeImportResult,
  NodeProbeData,
  NodeProbeMethod,
  NodeProbePhase,
  NodeRefreshClassResult,
  ServerSyncChanged,
  ServerSyncFailure,
  NodeSummary,
  RuntimeSnapshot,
  RuntimeView,
  RouteSetModeData,
  RouteState,
  SubscriptionDeleteData,
  SubscriptionDetail,
  SubscriptionRefreshData,
  SubscriptionSummary,
  SystemRegion,
  TrialStatusData,
} from "./protocol";

export type { NodeAttachInput, NodeAttachResult, NodeForgetInput, NodeForgetResult, NodePasswordGetInput, NodePasswordGetResult, NodeRemoveInput, NodeRemoveResult, NodeUpdateInput, NodeUpdateResult, TrialStatusData } from "./protocol";
export type {
  CommunityNodesRefreshData,
  CommunityNodesRevokeData,
  CommunityNodesStatus,
  NodeRefreshClassResult,
  ServerSyncChanged,
  ServerSyncFailure,
} from "./protocol";

export type BridgeMode = "tauri" | "mock";

/** DeepSeek Key 的保存结果。后端可能只回 `{saved, validation}`，由 bridge 归一化。 */
export interface DeepSeekKeyState {
  /** 打码后的 Key，形如 `sk-****abcd`；未配置为 null。 */
  masked: string | null;
  /** 后端明确验证通过才为 true；未验证 / 校验失败都是 false。 */
  verified: boolean;
  /** 三态校验结果，与 tools.md §4.15 对齐。 */
  validation: "ok" | "invalid" | "unverified";
}

/** `chat_history` 的返回：DB 里的会话摘要与消息（时间为 ISO 8601）。 */
export interface StoredSessionSummary {
  id: string;
  title: string;
  created_at: string;
}

export interface StoredChatMessage {
  id: string;
  role: string;
  content: string;
  created_at: string;
  /** 后端若带回该条消息关联的工具，用它判断会话类型；没有就是 undefined。 */
  tool?: { tool?: string } | null;
}

export interface ChatHistory {
  sessions: StoredSessionSummary[];
  activeSessionId: string | null;
  messages: StoredChatMessage[];
}

/** `rename_session` 的返回；标题以返回值给的内容为准，不做本地推测。 */
export interface RenamedSession {
  id: string;
  title: string;
  createdAt: number;
}

/** `issue_report_reveal` / `issue_report_mail` 的返回（commands.md §7.12）。 */
export interface ReportActionData {
  opened: boolean;
  method: "reveal" | "mail_client" | "copy_only";
  report_dir: string;
  body_chars: number;
  /** 仅 copy_only 返回：邮件正文，供界面「复制正文」兜底。 */
  body?: string | null;
}

/** `issue_report_preference`：不传参数是读取，传参数是写入并回显。 */
export interface IssueReportPreference {
  includeDomains: boolean;
}

export interface ConfigListData {
  configs: ConfigSummary[];
  active_config_id: string | null;
}

/** `config_create` 的命令参数（commands.md §3.2）。 */
export interface ConfigCreateInput {
  name: string;
  connectMode: ConfigConnectMode;
  routingMode: ConfigRouteMode;
  /** 仅 proxy_selected 有意义：分类 id，来自 `category_list`。 */
  targets?: string[];
  source?: "seed" | "empty";
  nodeIds?: string[];
  listenPort?: number;
}

/** `config_update` 的命令参数；本轮界面只用改名。 */
export interface ConfigUpdateInput {
  configId: string;
  name?: string;
}

export interface ConfigActivateResult {
  active_config_id: string;
  /** 当前连接快照；可能仍属于另一套配置，不能据此推断「已断开」。 */
  runtime: RuntimeSnapshot;
}

export interface ConfigDeleteData {
  config_id: string;
  deleted: boolean;
  already_absent: boolean;
  active_config_id: string | null;
}

export interface NodeSwitchResult {
  config_id: string;
  node_id: string;
  previous_node_id: string | null;
  connected: boolean;
  runtime: RuntimeSnapshot | null;
}

/** `node_probe` 的单节点结果；线格式与 commands.md §4.4 完全一致。 */
export type NodeProbeResult = NodeProbeData;

/** Host `node_probe_reachability`：ICMP 与 TCP 控制端口一次返回（commands.md 2.56.0）。 */
export interface NodeReachabilityReport {
  icmp: {
    ok: boolean;
    rtt_ms: number | null;
    loss: number;
    /** 命令没跑成时的短码（`spawn_failed` / `timeout` / `io_error`）；正常为 null。 */
    error?: string | null;
  };
  tcp: { ok: boolean; ms: number | null; error: string | null };
}

/** 批量测速的运行态；`run` 非空才代表有批次在跑，缓存内容不代表已测完。 */
export interface NodeProbeRun {
  runId: string;
  done: number;
  total: number;
  /** Unix 毫秒。 */
  startedAt: number;
  phase: NodeProbePhase;
  method: NodeProbeMethod;
}

export interface NodeProbeAllData {
  runId: string;
  configId: string;
  /** 实际要测的节点数；带 nodeIds 时是过滤后的数量。 */
  total: number;
  concurrency: number;
  /** nodeIds 里不属于该配置、被忽略的 id。 */
  ignoredNodeIds: string[];
}

export interface NodeProbeSnapshotData {
  configId: string;
  results: NodeProbeData[];
  run: NodeProbeRun | null;
}

/** 模型提出、尚未回答的问题（1.2.0）。 */
export interface PendingQuestion {
  questionId: string;
  sessionId: string;
  requestId: string;
  question: string;
  options: string[];
  createdAt: number;
  expiresAt: number;
  /** 结构化提问的类型；普通提问为 null。 */
  kind?: string | null;
  /** kind = "core_upgrade_confirm" 时的升级明细。 */
  upgradeConfirm?: CoreUpgradeConfirmData | null;
  /** kind = "config_set_mode_confirm" 时的接管方式明细。 */
  configSetModeConfirm?: ConfigSetModeConfirmData | null;
  /** kind = "issue_submit_confirm" 时的问题墙上报明细。 */
  issueSubmitConfirm?: IssueSubmitConfirmData | null;
  /** Host 给的默认焦点下标（0 起）；缺失时确认卡默认落在「取消」。 */
  defaultIndex?: number | null;
}

export interface CoreUpgradeConfirmData {
  currentVersion: string | null;
  targetVersion: string | null;
  /** 安装包字节数；后端没给时为 null。 */
  size: number | null;
  restartRequired: boolean;
}

/** kind = "config_set_mode_confirm" 时的接管方式明细。 */
export interface ConfigSetModeConfirmData {
  configId: string | null;
  mode: ConfigConnectMode | null;
  previousMode: ConfigConnectMode | null;
  willDisconnect: boolean;
}

/** kind = "issue_submit_confirm" 时的上报明细（不含邮箱与原始 JSON）。 */
export interface IssueSubmitStepData {
  step: string | null;
  ok: boolean;
  durationMs: number | null;
  reason: string | null;
}

export interface IssueSubmitConfirmData {
  title: string | null;
  summary: string | null;
  expected: string | null;
  actual: string | null;
  repro: string | null;
  platform: string | null;
  appVersion: string | null;
  steps: IssueSubmitStepData[];
}

/** 阻塞确认卡的 kind：这几种走 AskQuestionDialog，其余提问走消息流内联。 */
export function isConfirmQuestionKind(kind: string | null | undefined): boolean {
  return (
    kind === "core_upgrade_confirm" ||
    kind === "config_set_mode_confirm" ||
    kind === "node_rotate_confirm" ||
    kind === "issue_submit_confirm"
  );
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function readString(...values: unknown[]): string | null {
  for (const value of values) {
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  return null;
}

function readSize(...values: unknown[]): number | null {
  for (const value of values) {
    if (typeof value === "number" && Number.isFinite(value) && value > 0) return value;
  }
  return null;
}

function readNonNegative(...values: unknown[]): number | null {
  for (const value of values) {
    if (typeof value === "number" && Number.isFinite(value) && value >= 0) {
      return value;
    }
  }
  return null;
}

/**
 * 从提问载荷里读结构化信息。明细可能在 `upgrade` / `confirm` / `data`
 * 下，也可能与 `kind` 同级；两种形状都认，避免前后端字段位置不同直接丢卡。
 */
export function readQuestionDetail(raw: Record<string, unknown>): {
  kind: string | null;
  defaultIndex: number | null;
  upgradeConfirm: CoreUpgradeConfirmData | null;
  configSetModeConfirm: ConfigSetModeConfirmData | null;
  issueSubmitConfirm: IssueSubmitConfirmData | null;
} {
  const kind = readString(raw.kind);
  const defaultIndex = readIndex(raw.default_index, raw.defaultIndex);
  if (kind === "core_upgrade_confirm") {
    const merged = {
      ...(asRecord(raw.upgrade) ?? {}),
      ...(asRecord(raw.confirm) ?? {}),
      ...(asRecord(raw.data) ?? {}),
      ...(asRecord(raw.details) ?? {}),
      ...raw,
    };
    return {
      kind,
      defaultIndex,
      upgradeConfirm: {
        currentVersion: readString(merged.current_version, merged.currentVersion),
        targetVersion: readString(merged.target_version, merged.targetVersion),
        size: readSize(merged.size, merged.download_size, merged.bytes),
        restartRequired:
          merged.restart_required === true || merged.restartRequired === true,
      },
      configSetModeConfirm: null,
      issueSubmitConfirm: null,
    };
  }

  if (kind === "config_set_mode_confirm") {
    const merged = {
      ...(asRecord(raw.confirm) ?? {}),
      ...(asRecord(raw.data) ?? {}),
      ...(asRecord(raw.details) ?? {}),
      ...raw,
    };
    return {
      kind,
      defaultIndex,
      upgradeConfirm: null,
      configSetModeConfirm: {
        configId: readString(merged.config_id, merged.configId),
        mode: readConnectMode(merged.mode),
        previousMode: readConnectMode(
          merged.previous_mode,
          merged.previousMode,
        ),
        willDisconnect:
          merged.will_disconnect === true || merged.willDisconnect === true,
      },
      issueSubmitConfirm: null,
    };
  }

  if (kind === "issue_submit_confirm") {
    const merged = {
      ...(asRecord(raw.confirm) ?? {}),
      ...(asRecord(raw.data) ?? {}),
      ...(asRecord(raw.details) ?? {}),
      ...raw,
    };
    const steps = Array.isArray(merged.steps)
      ? merged.steps.flatMap((item) => {
          const record = asRecord(item);
          if (!record) return [];
          const step = readString(record.step);
          if (!step) return [];
          return [
            {
              step,
              ok: record.ok === true,
              durationMs: readNonNegative(record.duration_ms, record.durationMs),
              reason: readString(record.reason),
            },
          ];
        })
      : [];
    return {
      kind,
      defaultIndex,
      upgradeConfirm: null,
      configSetModeConfirm: null,
      issueSubmitConfirm: {
        title: readString(merged.title),
        summary: readString(merged.summary),
        expected: readString(merged.expected),
        actual: readString(merged.actual),
        repro: readString(merged.repro),
        platform: readString(merged.platform),
        appVersion: readString(merged.app_version, merged.appVersion),
        steps,
      },
    };
  }

  return {
    kind,
    defaultIndex,
    upgradeConfirm: null,
    configSetModeConfirm: null,
    issueSubmitConfirm: null,
  };
}

/** 默认焦点下标：只认 0 起的整数，其它形状当作没给。 */
function readIndex(...values: unknown[]): number | null {
  for (const value of values) {
    if (typeof value === "number" && Number.isInteger(value) && value >= 0) {
      return value;
    }
  }
  return null;
}

function readConnectMode(...values: unknown[]): ConfigConnectMode | null {
  for (const value of values) {
    if (value === "tun" || value === "system_proxy") return value;
  }
  return null;
}

/** UI 发起的连接/断开正在进行中；按钮据此禁用，防止重复提交。 */
export type RuntimeAction = "start" | "stop";

/** 默认配置包状态（commands.md §8.1–8.2）。 */
export interface DefaultProfileStatus {
  packageId: string | null;
  version: string | null;
  appliedAt: string | null;
  newVersionAvailable: boolean;
  nodeCount: number;
  /** 上次检查时间（ISO 8601）；从未检查为 null。 */
  checkedAt: string | null;
  /** 这次结果来自网络还是缓存。 */
  source: "network" | "cache" | null;
  /** 本次是否真的更新了节点。 */
  changed: boolean;
  /** 没换成远端内容时的细分原因；local_write = 内容没问题，写到本机失败。 */
  reason: "offline" | "invalid_content" | "local_write" | null;
  /** 新增 / 移除节点数；后端拿不到时给 0。 */
  added: number;
  removed: number;
}

/** 全局本地代理端口（设置 → 连接）。命令只给 UI 用，AI 不可调用。 */
export const DEFAULT_PROXY_PORT = 7890;

export interface ProxyPortSettings {
  port: number;
  /** 后端常量默认值；「恢复默认」一类文案用它，不在界面写死 7890。 */
  defaultPort: number;
}

/** 界面语言选择；缺省或非法值后端一律按 system 处理。 */
export type AppLanguage = "system" | "zh" | "en";

/** 实际生效的语言；系统语言解析只在 Rust 一处做，前端不自己读 OS locale。 */
export type ResolvedLanguage = "zh" | "en";

export interface AppLanguageState {
  selected: AppLanguage;
  resolved: ResolvedLanguage;
}

export type ProxyPortAvailability = "free" | "occupied" | "unavailable";

export interface ProxyPortSaveResult {
  port: number;
  /** 保存那一刻的探测结果：可用 / 被占用 / 这台机器上用不了。 */
  availability: ProxyPortAvailability;
}

/** UI 只用前两种；后两种留给 AI 工具，共用同一实现。 */
export type NetRepairAction = "restore_direct" | "flush_dns";

export interface NetRepairResult {
  ok: boolean;
  action: NetRepairAction;
  detail: string;
  exitIp: string | null;
  verified: boolean;
}

/** 强制重置网络的单步状态；后端目前只回 ok 布尔，skipped 留给后续逐步事件。 */
export type NetworkResetStepStatus = "ok" | "failed" | "skipped";

export interface NetworkForceResetStep {
  id: string;
  ok: boolean;
  detail: string;
  status?: NetworkResetStepStatus;
}

/** `network_force_reset` 的返回：八步固定、顺序固定，UI 只按 steps 渲染。 */
export interface NetworkForceResetResult {
  ok: boolean;
  verified: boolean;
  exitIp: string | null;
  steps: NetworkForceResetStep[];
}

/** 运行时（建立连接时实际运行的程序）的版本来源。 */
export type CoreActiveSource = "bundled" | "installed";

export interface CoreInfo {
  bundledVersion: string;
  activeVersion: string;
  activeSource: CoreActiveSource;
  restartRequired: boolean;
}

export interface CoreUpdateCandidate {
  version: string;
  /** 安装包字节数；后端没给时为 0。 */
  size: number;
}

export type CoreUpdateNetwork = "ok" | "unreachable" | "source_error";

export interface CoreCheckUpdatesResult {
  network: CoreUpdateNetwork;
  candidates: CoreUpdateCandidate[];
  /** true = 本次联网失败，结果来自上次成功验签的缓存，不能当作实时结果。 */
  cached: boolean;
  /** 失败原因；后端可选返回。 */
  message?: string;
}

/** 仅 debug 构建的 TUN 诊断结果；只读，不改路由与连接。 */
export interface TunProbeData {
  /** 一句话结论。 */
  conclusion: string;
  /** 报告文件绝对路径，位于 ~/.veyl/diagnostics/。 */
  reportPath: string;
  /** 接口、地址、路由数与关键段覆盖，每项一行。 */
  utun: string[];
  /** 当前节点服务器 TCP 直连结果。 */
  node: string;
  /** 系统 DNS 解析结果。 */
  dns: string;
  /** 经隧道访问固定 HTTPS 的结果。 */
  https: string;
  /** sing-box pid / 存活 / 建立时间。 */
  process: string;
}

/** 后台组件（接管全部流量）的当前状态。 */
export type TunHelperState =
  | "running"
  | "not_running"
  | "stale"
  | "start_failed"
  | "file_invalid"
  /** 后端给了未知取值：只读展示，不提供动作。 */
  | "unknown";

/**
 * 后台助手的注册状态：决定「连接全部流量」前是否要先让用户去系统设置批准。
 * 旧 Host 不返回该字段，归一化为 `unsupported`。
 */
export type TunHelperRegistration =
  | "enabled"
  | "requires_approval"
  | "not_registered"
  | "not_found"
  | "unsupported";

/**
 * 后台助手就绪结论：后端把「差什么」收成一个值，界面不再自己拼注册态与运行态。
 * 旧 Host 不返回该字段，保持 undefined 以便与 unsupported 区分。
 */
export type TunHelperReadiness =
  | "none"
  | "approval"
  | "install"
  | "update"
  | "restart"
  | "reinstall"
  | "unregistered"
  | "unsupported";

export interface TunHelperInfo {
  runningBuild: string | null;
  /** 人读的版本号（旧 helper 不返回时为 null）；界面只显示这个，不显示构建哈希。 */
  helperVersion: string | null;
  expectedBuild: string | null;
  stale: boolean;
  state: TunHelperState;
  needsAdminRestart: boolean;
  /** 注册状态；`requires_approval` 表示等用户在系统设置里批准。 */
  registration: TunHelperRegistration;
  /** 代理崩溃恢复（用户级 LaunchAgent）的注册态；旧 Host 缺省按 `unsupported`。 */
  proxyGuardRegistration?: TunHelperRegistration;
  /** 就绪结论；旧 Host 没有该字段，保持 undefined。 */
  readiness?: TunHelperReadiness;
}

export interface TunHelperRestartResult {
  ok: boolean;
  restarted: boolean;
  needsAdminRestart: boolean;
}

/**
 * `tun_helper_prepare` 的返回：只补「注册」这一件事，不含运行状态。
 * Host 只回 `registration`（`services.rs` 的 `tun_helper_prepare`）。
 */
export interface TunHelperPrepareResult {
  registration: TunHelperRegistration;
}

/** Windows 后台（TUN 特权）服务状态；macOS 恒为已安装、运行中。 */
export interface TunServiceStatus {
  installed: boolean;
  running: boolean;
  /** 已安装二进制与随包 sidecar 不一致（静默升级后服务仍是旧 exe）。 */
  stale: boolean;
}

export interface TunServiceInstallResult extends Omit<TunServiceStatus, "stale"> {
  /** 安装进程是否成功（`exitCode === 0`）。 */
  ok: boolean;
  /** 安装进程退出码（0 成功；非 0 见 veyl-service 的退出码表）。 */
  exitCode: number;
}

export type OsPlatform = "macos" | "windows" | "other";

/** 模型端点配置（R32）。线格式 snake_case，由 bridge 转成 camelCase。 */
export type LlmProtocol = "openai" | "anthropic";

export interface LlmProvider {
  providerId: string;
  name: string;
  protocol: LlmProtocol;
  /** 空串表示使用该类型的官方地址。 */
  baseUrl: string;
  model: string;
  hasKey: boolean;
  isActive: boolean;
  isBuiltin: boolean;
}

export interface LlmProviderInput {
  /** 编辑时带；新增时不传。 */
  providerId?: string;
  name: string;
  protocol: LlmProtocol;
  baseUrl: string;
  model: string;
  /** 空串表示沿用已保存的 Key；新增且非本机端点时必须填写。 */
  apiKey: string;
}

export interface LlmProviderTestResult {
  ok: boolean;
  latencyMs: number | null;
  error?: string;
}

/** Base URL 是否指向本机：http 只对这些主机放行，且允许不填 Key。 */
export function isLocalEndpoint(url: string): boolean {
  const host = hostOf(url);
  if (!host) return false;
  return (
    host === "localhost" ||
    host === "127.0.0.1" ||
    host === "::1" ||
    host === "[::1]" ||
    host.endsWith(".localhost")
  );
}

/** Base URL 只允许 http / https；空串表示用官方地址。 */
export function isHttpUrl(url: string): boolean {
  const trimmed = url.trim();
  if (!trimmed) return true;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === "http:" || parsed.protocol === "https:";
  } catch {
    return false;
  }
}

function hostOf(url: string): string | null {
  const trimmed = url.trim();
  if (!trimmed) return null;
  try {
    return new URL(trimmed).hostname;
  } catch {
    return null;
  }
}

/** 异常退出后系统代理被自动还原的结果（契约 commands.md §7.13）。 */
export interface ProxyRecovery {
  status: "restored" | "already_restored" | "left_alone" | "failed";
  /** 我们写进去的端点，`server:port`。 */
  endpoint: string;
  /** 还原后读到的系统代理；用户没有代理时为 null。 */
  current: string | null;
  /** 仅 failed 非 null，已脱敏，可直接展示。 */
  error: string | null;
  at: number;
  source: "watchdog" | "startup" | "signal";
}

export interface ProxyRecoveryReportData {
  recovery: ProxyRecovery | null;
}

/** 我的服务器（契约 commands.md §10.1，设计 my-servers.md §5）。 */
export type MyServerState =
  | "creating"
  | "booting"
  | "installing"
  | "verifying"
  | "healthy"
  | "active"
  | "error"
  | "destroying"
  | "destroyed"
  | "gone";

/**
 * 本周期流量状态（契约 2.78.0；口径已收窄）：单台只有两种。
 * `unpaid` = 因流量超支余额不足已停机。`near` / `over` 是**账号池**的判定，
 * 不再出现在单台上；旧控制面还在发的 near / over 在归一化时降级为 `ok`。
 */
export type MyServerTrafficState = "ok" | "unpaid";

/** 账号级流量池（契约 2.79.0）；旧控制面不返回。 */
export interface TrafficPool {
  usedBytes: number;
  limitBytes: number;
}

/** `my_server_list` 的返回。 */
export interface MyServerList {
  servers: MyServer[];
  /** 账号池；控制面没给时缺省，不按 0 处理。 */
  traffic_pool?: TrafficPool;
}

export interface MyServerFailure {
  stage: MyServerState;
  code: string;
  message: string;
  retryable: boolean;
}

/** 创建记录的事件类型（契约 §7.31）：只认归一化后的 code，不暴露审计 action 与原文。 */
export type MyServerEventCode =
  | "order.confirmed"
  | "machine.created"
  | "install.started"
  | "verify.started"
  | "activated"
  | "create.failed"
  | "install.failed"
  | "check.failed"
  | "settle.failed"
  | "destroyed"
  | "port.changed"
  | "agent.rejoined"
  | "refunded"
  | "refund.pending";

export interface MyServerEvent {
  /** Unix 毫秒；Host 原样透传，界面负责格式化。 */
  at: number;
  code: MyServerEventCode;
  /** 折叠次数；仅 > 1 时出现。 */
  count?: number;
  /** 仅 activated：sing-box 版本。 */
  version?: string;
  /** 仅 refunded / refund.pending：退款金额（USD 分）。 */
  amount_cents?: number;
  /** 仅 destroyed：控制面白名单里的原因；未知值缺省。 */
  reason?: string;
}

export interface MyServerEvents {
  events: MyServerEvent[];
  has_more: boolean;
}

export interface MyServer {
  server_id: string;
  /** 建这台机器的订单；列表接口带上时用来把订单对到服务器。 */
  order_id?: string;
  name: string;
  region: string;
  plan: string;
  state: MyServerState;
  created_at: string;
  ip: string | null;
  port: number | null;
  /** 安装成功后才有；这是**控制面**的节点 id（`nd_…`）。 */
  node_id: string | null;
  /** 本地节点行的 id；空 = 本地还没有节点行。与 `node_id`（控制面 id）不是一回事。 */
  local_node_id: string | null;
  hourly_usd: number;
  monthly_usd: number;
  /** 售价快照（USD 分 / 天），即每天实际扣多少。 */
  daily_price_cents: number;
  /** 建成时刻（ISO 8601）；旧机器没有这个字段时为 null。 */
  ready_at?: string | null;
  /** 进入「安装服务端」「检查是否可用」的时刻；旧 Host 不返回。 */
  installing_at?: string | null;
  verifying_at?: string | null;
  /** 节点最近一次上报的 sing-box 版本；从未上报过为 null，详情页显示「未知」，升级入口仍可点。 */
  singbox_version?: string | null;
  /** 已付到哪个时刻（ISO 8601）；开通成功扣费后才写入，待开通时为 null。 */
  paid_until: string | null;
  /** pending = 已建机、还没开通扣费；开通成功后才变 active。 */
  billing_state: "pending" | "active" | "past_due" | "expired";
  /** 派生值：paid_until + 7d；仅 past_due / expired 时非空。 */
  grace_ends_at: string | null;
  /** 每月公网出口流量额度（GiB）快照；0 = 未知。 */
  transfer_gib: number;
  /** 本周期（UTC 自然月）已用字节；没有上报行 = 0。 */
  traffic_used_bytes: number;
  /** 本周期已释放额度（字节）；0 = 额度未知（`transfer_gib = 0`）。 */
  traffic_limit_bytes: number;
  /** 本周期清零点（下个 UTC 月 1 日 00:00，ISO 8601）；旧控制面为空串。 */
  traffic_reset_at: string;
  /** 额度未知时恒为 `ok`：不知道额度就不能断言超支。 */
  traffic_state: MyServerTrafficState;
  /**
   * DO 侧已确认不存在（`provider_gone_at`）：额度冻结在失联时刻，不再释放、
   * 不再扣费。`state` 仍是 active（用户还没在应用里销毁），账号池的上限、
   * 每日增量与「每天约」都必须把这类机器排除，否则会把已消失的机器当成还会涨。
   *
   * 可选：旧 Host / 旧控制面不给这个字段，按「没失联」处理。
   */
  provider_gone?: boolean;
  /** 建行失败时的扣费快照（USD 分）；后端未给按 0。 */
  charged_cents?: number;
  /** 建行失败时已退回的金额（USD 分）；后端未给按 0。 */
  refunded_cents?: number;
  failure: MyServerFailure | null;
}

/** 节点配置同步间隔；0 = 手动，不跑定时任务。 */
export type SyncIntervalMinutes = 0 | 120 | 240 | 360 | 600 | 1440;

export interface ServerSyncData {
  servers: MyServer[];
  changed: ServerSyncChanged[];
  failed: ServerSyncFailure[];
}

/** 节点刷新的三个类开关与当前间隔（commands.md §7.41）。 */
export interface NodeRefreshSettings {
  interval_minutes: SyncIntervalMinutes;
  servers_enabled: boolean;
  seed_enabled: boolean;
  subscriptions_enabled: boolean;
}

export interface NodeRefreshServersResult extends NodeRefreshClassResult {
  /** 与 my_server_sync 同形；skipped / offline 时为 null。 */
  data: ServerSyncData | null;
}

export interface NodeRefreshSubscriptionResult extends NodeRefreshClassResult {
  subscription_id: string;
}

export interface NodeRefreshSubscriptionsResult extends NodeRefreshClassResult {
  items: NodeRefreshSubscriptionResult[];
}

/** `node_refresh_all` 的完整报告（commands.md §7.40）：四类恒定存在。 */
export interface NodeRefreshReport {
  run_id: string;
  trigger: "manual" | "scheduled";
  started_at: string;
  finished_at: string;
  servers: NodeRefreshServersResult;
  seed: NodeRefreshClassResult;
  community: NodeRefreshClassResult;
  subscriptions: NodeRefreshSubscriptionsResult;
}

/** 桥 / 封装的统一结果：Host 的 `node_rotate_credentials` 原样返回。 */
export interface NodeRotateCredentialsResult {
  ok: true;
  /** 轮换后的节点端口；密码不回传。 */
  port: number;
  /** Host 是否已顺手重读过服务器/节点数据。 */
  refreshed: boolean;
}

/** 桥 / 封装的统一结果：Host 的 `node_upgrade_singbox` 原样返回（契约 2.75.0）。 */
export interface NodeUpgradeSingboxResult {
  /** 升级前节点上已安装的版本；节点读不到时契约给字符串 `"unknown"`（§7.35）。 */
  installed: string;
  /** 控制面本次期望的版本（已去掉 `v` 前缀）。 */
  target: string;
  /** false = 节点已是最新，这次什么都没装。 */
  upgraded: boolean;
}

export type MyServerOrderState =
  | "pending_payment"
  | "paid"
  | "provisioning"
  | "ready"
  | "cancelled"
  | "failed";

export interface MyServerOrder {
  order_id: string;
  state: MyServerOrderState;
  region: string;
  plan: string;
  /** 展示用金额快照。 */
  amount_usd: number;
  created_at: string;
  expires_at: string | null;
  server_id: string | null;
  failure: { code: string; message: string; retryable: boolean } | null;
}

export interface MyServerRegion {
  id: string;
  name: string;
  continent: "asia" | "europe" | "north_america" | "south_america" | "oceania" | "africa";
}

export interface MyServerPlan {
  id: string;
  label: string;
  hourly_usd: number;
  monthly_usd: number;
  /** 售价（USD 分 / 天）；界面用它，月价 = 日价 × 30 仅供展示。 */
  daily_price_cents: number;
  /** 每月公网出口流量额度（GiB）；0 = 未知，界面不显示。 */
  transfer_gib: number;
  /** 这个档位可用的地区 id；旧控制面不返回（undefined = 不限制）。 */
  regions?: string[];
}

export interface MyServerCatalog {
  regions: MyServerRegion[];
  plans: MyServerPlan[];
  currency: string;
  updated_at: string;
}

export interface MyServerCreateInput {
  region: string;
  plan: string;
  idempotencyKey: string;
}

export interface MyServerRebuildResult {
  newServerId: string;
  state: MyServerState;
}

/** `my_server_credentials` 的返回：Host 验签落库后的**本地**节点（2.26.0，无密码）。 */
export interface MyServerCredentialNode {
  server_id: string;
  node_id: string;
  name: string;
  host: string;
  port: number;
  method: string;
}

/** 显式重新注册设备后的新身份（§19.2.4）；旧服务器的本地记录保留为只读。 */
export interface MyServerDeviceIdentity {
  account_id: string;
  device_id: string;
}

/** 本机设备身份状态；只读本地，不含任何凭据。 */
export interface MyServerIdentity {
  has_identity: boolean;
  account_id: string | null;
}

/** 登录态摘要（2.27.0）：界面只展示 `logged_in` 与 `email`。 */
export interface MyServerAccount {
  logged_in: boolean;
  email: string | null;
  account_id: string | null;
  device_id: string | null;
  account_kind: "device" | "email" | null;
  /** 本地 refresh 会话到期时刻（ISO 8601，2.60.0）；未登录为 null。 */
  session_expires_at: string | null;
}

/** 发验证码的结果（2.27.0）。 */
export interface MyServerLoginTicket {
  sent: boolean;
  cooldown_seconds: number;
  retry_after_seconds?: number;
}

/** 余额与可充值档位（2.28.1）；金额一律 USD 分。 */
export interface MyServerWallet {
  balance_cents: number;
  currency: string;
  denominations_cents: number[];
  /** 自定义充值范围（USD 分）；旧后端缺省时前端按 600 / 50000 兜底。 */
  min_topup_cents?: number;
  max_topup_cents?: number;
  /**
   * 每天在扣的合计（USD 分，2.85.0）；旧控制面没有该字段时界面回退到
   * 客户端按列表自己求和。与「每天约」同口径，不重复计算。
   */
  daily_cents?: number;
  /**
   * 余额还能用几天（2.85.0）；`null` = 没有在跑的机器。
   * `undefined` = 旧 Host / 旧控制面没给，界面整段不显示。
   */
  remaining_days?: number | null;
  /** 自己的推荐码（2.104.0）；只有邮箱账户有，旧 Host 缺省。 */
  referral_code?: string | null;
  /**
   * 已经用过邀请码（2.112.0）：用过或开关关闭为 true，界面据此隐藏输入行。
   * device 恒 true（不能充值，同样隐藏输入行）；缺省 = 旧 Host，客户端不显示输入行。
   */
  referral_used?: boolean;
  updated_at: string;
}

/** 充值收银台会话（2.27.0）。 */
export interface MyServerTopup {
  topup_id: string;
  checkout_url: string | null;
  denomination_cents: number;
}

/** 账单流水类别（2.76.0）；`machine_day` 已包含建机第 0 天由 `order` 写下的那笔。 */
export type BillingEntryKind =
  | "topup"
  | "machine_day"
  | "traffic"
  | "refund"
  | "referral"
  | "other";

/** 账单里出现过的机器摘要；解析不出机器时条目里的 `server` 为 null。 */
export interface BillingLedgerServer {
  id: string;
  name: string;
  plan: string;
  region: string;
}

/** 一笔流水（`commands.md` §7.36）。 */
export interface BillingLedgerEntry {
  id: string;
  kind: BillingEntryKind;
  /** USD 分：扣费为负、入账为正。 */
  amount_cents: number;
  /** epoch **毫秒**（不是秒），客户端按本地日展示。 */
  at: number;
  server: BillingLedgerServer | null;
  note: string | null;
  /** 仅 referral 行（2.112.0）：推荐人 / 充值人；旧 Host 与旧数据缺省。 */
  role?: "referrer" | "referee";
}

/** 近 N 天账单（2.76.0，仅 UI）。 */
export interface BillingLedger {
  balance_cents: number;
  currency: string;
  /** 实际生效的天数：入参越界时控制面回落为 30。 */
  window_days: number;
  /** 列表被 1000 条上限截断；`totals` 仍是全量。 */
  truncated: boolean;
  /** `bonus_cents` 是推荐奖励合计（2.105.0）；旧控制面缺省。 */
  totals: { topup_cents: number; bonus_cents?: number; charge_cents: number };
  entries: BillingLedgerEntry[];
}

/** 手机端导出（commands.md §7.21 / §7.22，2.48.0 起含 Shadowrocket 配置）。 */
export type MobileExportFormat =
  | { format: "singbox"; url: string; qr_data_url: string }
  | { format: "clash"; url: string; qr_data_url: string }
  | { format: "ss"; url: string; qr_data_url: string }
  | { format: "shadowrocket"; url: string; qr_data_url: string };

export type MobileExportData =
  | {
      state: "ok";
      node_count: number;
      created_at: number;
      /** 控制面环境的站点 origin（不带尾斜杠）；与 profile URL 的 API 主机无关。 */
      site_url: string;
      formats: MobileExportFormat[];
    }
  | { state: "login_required" }
  | { state: "no_ready_server" };

/** 导出配置文件（commands.md §7.34）：Host 取回 profile 并写入用户选择的绝对路径。 */
export type MobileSaveFileData =
  | { state: "saved"; path: string; node_count: number }
  | { state: "login_required" }
  | { state: "no_ready_server" };

export type MobileClientId =
  | "singbox"
  | "hiddify"
  | "cmfa"
  | "shadowrocket"
  | "clashmi"
  | "clashverge"
  | "flclash";

export type MobilePlatform =
  | "ios"
  | "android"
  | "windows"
  | "macos"
  | "linux";

/** 单个平台的下载入口：各平台地址不同（commands.md §7.23）；桌面平台没有二维码。 */
export interface MobileClientQrEntry {
  platform: MobilePlatform;
  url: string;
  /** 手机平台是 `data:image/svg+xml;base64,…`；桌面平台（windows/macos/linux）恒为 `null`。 */
  qr_data_url: string | null;
}

/** 下载页二维码（commands.md §7.23 / 2.50.0）：URL 由 Host 固定映射，一个平台一条。 */
export interface MobileClientsQrData {
  platforms: MobileClientQrEntry[];
}

/**
 * `my_server_checkout` 余额不足的 details（2.37.1）：建机门槛是日价 × 7，
 * 实际只扣 1 天。`shortfall_cents` 是唯一短差字段（不存在 `shortfall`）。
 * 三个字段各自可选：新旧 Worker 只回其中一个时，不能把整段丢掉。
 */
export interface MyServerInsufficientBalanceDetails {
  /** 日价 × 7（USD 分）。 */
  required_cents?: number;
  /** `required_cents − 余额`，恒 > 0（USD 分）。 */
  shortfall_cents?: number;
  min_days?: number;
}

function readCount(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value)
    ? Math.max(0, Math.trunc(value))
    : null;
}

/** 从错误 details 逐字段读 7 天门槛；一个都读不到才返回 null。 */
export function readInsufficientBalanceDetails(
  details: Record<string, unknown> | null | undefined,
): MyServerInsufficientBalanceDetails | null {
  if (!details) return null;
  const required = readCount(details.required_cents);
  const shortfall = readCount(details.shortfall_cents);
  const minDays = readCount(details.min_days);
  if (required === null && shortfall === null && minDays === null) return null;
  return {
    ...(required !== null ? { required_cents: required } : {}),
    ...(shortfall !== null ? { shortfall_cents: shortfall } : {}),
    ...(minDays !== null ? { min_days: minDays } : {}),
  };
}

export interface MyServerSshCredentials {
  host: string;
  port: number;
  username: string;
  auth_type: "password" | "key";
  password?: string | null;
  public_key?: string | null;
  updated_at: string;
}

/** `runtime_start` 的返回：完整快照 + 幂等命中标记。 */
export interface RuntimeStartResult extends RuntimeSnapshot {
  /** 同一套已连接 / 正在启动：没有重新启动，`state` 可能是 `starting`。 */
  already_running?: boolean;
}

/** 在线切换接管方式（config_set_mode，2.34.0）。 */
export interface ConfigSetModeInput {
  configId?: string;
  mode: ConfigConnectMode;
}

export interface ConfigSetModeData {
  config_id: string;
  mode: ConfigConnectMode;
  previous_mode: ConfigConnectMode;
  changed: boolean;
  connected: boolean;
  /** false = 回滚失败，当前是断开状态。 */
  restored: boolean;
  confirmation: "accepted" | "not_needed";
}

/** 界面上报（commands.md §9.1.1）；只是状态，不是用户说过的话。 */
export type UiScreen =
  | "onboarding"
  | "client"
  | "new_node"
  | "servers"
  | "settings"
  | "trial_expired";

export interface UiControl {
  id: string;
  label: string;
  kind: "button" | "choice" | "row";
}

export interface UiLastAction {
  id: string;
  value?: string;
}

export interface UiContext {
  screen: UiScreen;
  controls: UiControl[];
  last_action: UiLastAction | null;
}

/** 界面上下文随消息带给 Host；不落库、不赋权。 */
export interface SendMessageOptions {
  hidden?: boolean;
  context?: UiContext;
}

/** 退出确认的两个结果：留后台继续跑，或断开并退出。 */
export type QuitDecisionAction = "background" | "quit";

export interface AgentBridge {
  readonly mode: BridgeMode;  /** 订阅全部事件（AI 会话 + 应用事件）；返回取消订阅函数。 */
  subscribe(listener: (event: AgentEvent) => void): () => void;
  sendMessage(
    sessionId: string,
    text: string | undefined,
    options?: SendMessageOptions,
  ): Promise<{ requestId: string }>;
  /** 取消一条请求；返回 false = 后端确认这条请求已经不在跑了。 */
  cancel(requestId: string): Promise<boolean>;
  /** 事件不可达时的兜底快照（契约 §5 `runtime_status`）。 */
  getRuntimeSnapshot(): Promise<RuntimeSnapshot | null>;
  /** 应用自身版本；设置「关于」与诊断信息用。 */
  getAppVersion(): Promise<string>;
  /** 读取界面语言（设置 › 高级 › 语言）。 */
  appLanguageGet(): Promise<AppLanguageState>;
  /** 写入界面语言；写库成功才返回新值，失败抛错、界面保持原语言。 */
  appLanguageSet(lang: AppLanguage): Promise<AppLanguageState>;
  /** UI 直连：发起连接；不传 configId 时用当前激活配置。返回启动后的快照。 */
  runtimeStart(configId?: string): Promise<RuntimeStartResult>;
  /** UI 直连：断开连接并恢复系统代理。 */
  runtimeStop(): Promise<void>;
  /** 回传退出确认的选择；Host 收到后按 background / quit 继续退出流程。 */
  quitDecision(action: QuitDecisionAction): Promise<void>;
  /** 免费节点试用状态；只读本地，不触发到期清理。 */
  trialStatus(): Promise<TrialStatusData>;
  /** 左栏配置列表。只读本地库，不联网。 */
  configList(): Promise<ConfigListData>;
  /** 中间底部节点详情的数据源。 */
  configDetail(configId: string): Promise<ConfigDetail>;
  configCreate(input: ConfigCreateInput): Promise<ConfigDetail>;
  /** 就地修改一套配置；改连接方式必须新建。 */
  configUpdate(input: ConfigUpdateInput): Promise<ConfigDetail>;
  /** 删除一套配置；正在连接的配置由 UI 先断开。 */
  configDelete(configId: string): Promise<ConfigDeleteData>;
  /** 只改「当前用哪套」，不碰运行时：断开只发生在启动新连接时。 */
  configActivate(configId: string): Promise<ConfigActivateResult>;
  /** 在线切换接管方式；已连接时会断开重连，UI 与 AI 都要先确认。 */
  configSetMode(input: ConfigSetModeInput): Promise<ConfigSetModeData>;
  /** 切换某套配置的当前节点；已连接时由 Host 热切换，不断流。 */
  nodeSwitch(configId: string, nodeId: string): Promise<NodeSwitchResult>;
  /** 测试单个节点连通性。不可达是正常结果，不抛错。 */
  nodeProbe(nodeId: string): Promise<NodeProbeResult>;
  /** 节点诊断第一步：一次调用同时做 ICMP 与 TCP 控制端口；只回结果，不做判定。 */
  nodeProbeReachability(
    serverIp: string,
    controlPort: number,
  ): Promise<NodeReachabilityReport>;
  /** 批量测速：全局同时只允许一个批次；关闭面板不取消。nodeIds 省略 = 全部。 */
  nodeProbeAll(configId?: string, nodeIds?: string[]): Promise<NodeProbeAllData>;
  /** 取消批次；runId 不存在或已结束时 cancelled=false，不报错。 */
  nodeProbeCancel(runId: string): Promise<{ cancelled: boolean }>;
  /** 打开面板时读取缓存与运行态；不发网络请求。 */
  nodeProbeSnapshot(configId?: string): Promise<NodeProbeSnapshotData>;
  /** 手动建一个 Shadowsocks 节点；不自动连接。 */
  nodeCreate(input: NodeCreateInput): Promise<NodeSummary>;
  /** 把已存在的节点绑进全局配置；池子为空时由 Host 懒创建。 */
  nodeAttach(input: NodeAttachInput): Promise<NodeAttachResult>;
  /** 删掉一个本地节点行；停机删除的服务器留下的节点由用户手动清。 */
  nodeForget(input: NodeForgetInput): Promise<NodeForgetResult>;
  /** 移除订阅 / 手动添加的节点；托管与免费节点由 Host 拒绝。 */
  nodeRemove(input: NodeRemoveInput): Promise<NodeRemoveResult>;
  /** 编辑自定义节点：订阅节点只改名，手动节点可改连接参数（密码留空表示不改）。 */
  nodeUpdate(input: NodeUpdateInput): Promise<NodeUpdateResult>;
  /** 读取手动节点已保存的明文密码；仅 UI 使用，仅 manual 节点。 */
  nodePasswordGet(input: NodePasswordGetInput): Promise<NodePasswordGetResult>;
  /** 从订阅地址导入节点；只接受 https，拉取失败整体失败。 */
  nodeImportUrl(url: string, configId?: string): Promise<NodeImportResult>;
  /** 导入用户粘贴的 ss:// 文本；不发网络请求。 */
  nodeImportText(text: string, configId?: string): Promise<NodeImportResult>;
  /** 从本地文件导入节点；path 必须来自系统文件对话框或窗口拖放。 */
  nodeImportFile(path: string, configId?: string): Promise<NodeImportResult>;
  /** 用系统文件对话框选一个节点文件；取消返回 null。仅 UI 使用。 */
  pickNodeFile(): Promise<string | null>;
  /** 服务分类目录（只读），「只指定服务」的 targets 从这里取 id。 */
  categoryList(query?: string, limit?: number): Promise<{ categories: Category[]; total: number }>;
  /** 系统时区 / 区域推断或 AI 写入的地区；判不出时 region 为 null。 */
  systemRegion(): Promise<SystemRegion>;
  /** 当前配置的分流状态；只读、不联网、不发事件。 */
  routeGet(configId?: string): Promise<RouteState>;
  /** 切换两档流量范围；已连接且 direct ↔ proxy_all 时热切。 */
  routeSetMode(mode: "direct" | "proxy_all", configId?: string): Promise<RouteSetModeData>;
  /** 只读的默认配置包状态，不联网。 */
  defaultProfileStatus(): Promise<DefaultProfileStatus>;
  /** 拉取并应用默认配置包；不打断在线连接，下次连接生效。 */
  defaultProfileRefresh(): Promise<DefaultProfileStatus>;
  /** 读取「本地代理端口」设置；从未设置过时后端给默认值。 */
  proxyPortGet(): Promise<ProxyPortSettings>;
  /** 保存「本地代理端口」；端口被占用也允许保存，只在行内提示。 */
  proxyPortSet(port: number): Promise<ProxyPortSaveResult>;
  /** 异常退出后的系统代理恢复结果；仅用于首屏提示一次，没有恢复动作时为 null。 */
  proxyRecoveryReport(): Promise<ProxyRecoveryReportData | null>;
  /** 「我的服务器」：可售地区 / 套餐 / 价格（本期只读展示）。 */
  /** `fresh` = 回源取 DigitalOcean 当下可用性；只给新建向导用，别处保持缓存。 */
  myServerCatalog(fresh?: boolean): Promise<MyServerCatalog>;
  myServerList(): Promise<MyServerList>;
  /** 批量同步节点配置：拉列表 + 逐台取凭据落库；单台失败不影响整批。 */
  myServerSync(): Promise<ServerSyncData>;
  /** 读取同步间隔；缺失或非法时 Host 按 360（6 小时）返回。 */
  serverSyncIntervalGet(): Promise<{ minutes: SyncIntervalMinutes }>;
  /** 保存同步间隔；只接受 0 / 120 / 240 / 360 / 600 / 1440。 */
  serverSyncIntervalSet(
    minutes: SyncIntervalMinutes,
  ): Promise<{ minutes: SyncIntervalMinutes }>;
  /** 立即同步四类节点（托管 → 试用 → 公开免费 → 订阅）；类级失败以返回值表达。 */
  nodeRefreshAll(): Promise<NodeRefreshReport>;
  /** 读取三个类开关与当前间隔；只读、不联网。 */
  nodeRefreshSettingsGet(): Promise<NodeRefreshSettings>;
  /** 部分更新类开关；只写传了的字段，返回最新值。 */
  nodeRefreshSettingsSet(patch: {
    servers_enabled?: boolean;
    seed_enabled?: boolean;
    subscriptions_enabled?: boolean;
  }): Promise<NodeRefreshSettings>;
  /** 公开免费节点：同意状态、节点数与最近一次检查时间（只读，不联网）。 */
  communityNodesStatus(): Promise<CommunityNodesStatus>;
  /** 写入同意状态；只写设置，不联网。首次导入由 `communityNodesRefresh` 完成。 */
  communityNodesConsentSet(consent: boolean): Promise<CommunityNodesStatus>;
  /** 撤销同意：删除全部公开节点、关联与凭据，并停止刷新。 */
  communityNodesRevoke(): Promise<CommunityNodesRevokeData>;
  /** 立即刷新公开节点；未同意时不联网，返回 `not_consented`。 */
  communityNodesRefresh(): Promise<CommunityNodesRefreshData>;
  /** 订阅列表：按创建时间升序；只读、不联网、不刷新。 */
  subscriptionList(): Promise<{ subscriptions: SubscriptionSummary[] }>;
  /** 订阅详情：含节点清单，不含密码。 */
  subscriptionGet(subscriptionId: string): Promise<SubscriptionDetail>;
  /** 新建订阅：拉取并解析成功才落库，失败不写任何数据。 */
  subscriptionCreate(url: string, name?: string): Promise<SubscriptionDetail>;
  /** 只改订阅名。 */
  subscriptionUpdate(
    subscriptionId: string,
    name: string,
  ): Promise<SubscriptionSummary>;
  /** 只改启用状态：不删节点、不刷新。 */
  subscriptionSetEnabled(
    subscriptionId: string,
    enabled: boolean,
  ): Promise<SubscriptionSummary>;
  /** 立即刷新：失败以返回值表达，节点保持原样。 */
  subscriptionRefresh(subscriptionId: string): Promise<SubscriptionRefreshData>;
  /** 删除订阅：独有节点连带删除，共用的只解除关联。 */
  subscriptionDelete(subscriptionId: string): Promise<SubscriptionDeleteData>;
  myServerGet(serverId: string): Promise<MyServer>;
  /** 创建记录时间线（2.63.0）：只读历史，不落本地库、不注册 AI 工具。 */
  myServerEvents(serverId: string): Promise<MyServerEvents>;
  /** 改服务器名：只能改自己的，允许重名；服务端按码点校验 1–24。 */
  myServerRename(serverId: string, name: string): Promise<MyServer>;
  /** 下单；本期是假支付，只产生一张订单。 */
  myServerCreate(input: MyServerCreateInput): Promise<MyServerOrder>;
  /** 结账并开始建机（2.39.0 起返回订单）；余额不足回 `insufficient_balance`，details 带 7 天门槛。 */
  myServerCheckout(orderId: string): Promise<MyServerOrder>;
  /** 订单详情：结账后 `server_id` 才会落在这张订单上（Host 2.40.0）。 */
  myServerOrderGet(orderId: string): Promise<MyServerOrder>;
  /** 取消未完成订单（已建实例会先销毁）。 */
  myServerCancelOrder(orderId: string): Promise<MyServerOrder>;
  /** 销毁旧机并用同地区同套餐新建。 */
  myServerRebuild(
    serverId: string,
    confirm: boolean,
  ): Promise<MyServerRebuildResult>;
  myServerDestroy(serverId: string, confirm: boolean): Promise<MyServer>;
  /** 取凭据；客户端验签后落库，界面不展示。 */
  myServerCredentials(serverId: string): Promise<MyServerCredentialNode>;
  /** 智能修复：更换节点连接密码（会重启节点）；Host 没接时省略。 */
  nodeRotateCredentials?(
    serverId: string,
  ): Promise<NodeRotateCredentialsResult>;
  /** 检查并升级节点上的 sing-box；走与更换密码相同的一次性门票通道。Host 没接时省略。 */
  nodeUpgradeSingbox?(serverId: string): Promise<NodeUpgradeSingboxResult>;
  /** 取 SSH 登录信息；仅 UI 通道。 */
  myServerSshCredentials(serverId: string): Promise<MyServerSshCredentials>;
  /** 身份丢失后的显式重新注册；丢弃旧身份，旧服务器记录保留为只读。 */
  myServerRegisterDevice(): Promise<MyServerDeviceIdentity>;
  /** 只读本地：是否已有设备身份；不联网、不注册、不刷新令牌。 */
  myServerIdentity(): Promise<MyServerIdentity>;
  /** 发邮箱验证码（2.27.0）；60 秒冷却由控制面决定。 */
  myServerLoginStart(email: string): Promise<MyServerLoginTicket>;
  /** 校验验证码并登录；Host 自动带设备证明。登录不再处理邀请码（2.110.0）。 */
  myServerLoginVerify(email: string, code: string): Promise<MyServerAccount>;
  /** 只读本地登录态：不联网、不刷新令牌。 */
  myServerAccount(): Promise<MyServerAccount>;
  /** 服务端登出；失败原样上报，界面不假装已退出。 */
  myServerLogout(): Promise<MyServerAccount>;
  /** 本地登录态已结束（登出 / 会话过期）：清账号级托管节点与凭据。幂等。 */
  myServersForgetOwned?(): Promise<{ ok: boolean }>;
  /** 余额与充值档位（2.28.1）；前端不做金额运算。 */
  myServerWallet(): Promise<MyServerWallet>;
  /** 近 N 天账单流水（2.76.0，仅 UI）；`days` 缺省 30，越界由控制面回落。 */
  myServerBillingLedger(days?: number): Promise<BillingLedger>;
  /** 创建充值收银台会话（2.28.0）；`referralCode` 可选（2.112.0 优惠券模型），Host 负责用系统浏览器打开。 */
  myServerTopup(denominationCents: number, referralCode?: string): Promise<MyServerTopup>;
  /** 手机端导出（2.46.0）；Host 未接入时不实现，界面按生成失败处理。 */
  mobileExportGet?(): Promise<MobileExportData>;
  /** 重新生成手机端导出令牌；确认由界面负责。 */
  mobileExportRotate?(): Promise<MobileExportData>;
  /** 下载页二维码（2.47.0）：入参是客户端枚举，URL 由 Host 固定映射。 */
  mobileClientsQr?(client: MobileClientId): Promise<MobileClientsQrData>;
  /** 让用户选择配置文件的保存位置；取消返回 null。 */
  pickProfileSavePath?(): Promise<string | null>;
  /** 导出配置文件（2.71.0）：path 来自 pickProfileSavePath。 */
  mobileExportSaveFile?(path: string): Promise<MobileSaveFileData>;
  /** 恢复网络：撤代理 → 停运行时 → 清明文配置（不依赖 AI）。 */
  netRepair(action: NetRepairAction): Promise<NetRepairResult>;
  /** 强制重置网络：UI 专用，不注册为 AI 工具动作。 */
  networkForceReset(): Promise<NetworkForceResetResult>;
  /** 当前运行时版本与来源；命令不存在时抛错，由 UI 降级为只读。 */
  coreInfo(): Promise<CoreInfo>;
  /** 检查运行时更新；网络不可达是正常结果，不抛错。 */
  coreCheckUpdates(): Promise<CoreCheckUpdatesResult>;
  /** 开始升级；进度通过 core-upgrade-progress / finished 事件回流。 */
  coreUpgrade(version: string): Promise<{ jobId: string }>;
  coreCancelUpgrade(jobId: string): Promise<{ cancelled: boolean }>;
  /** 回到随包版本。 */
  coreRollback(): Promise<void>;
  /** 仅 debug 构建：TUN 已连接时采集一次诊断；未连接抛 PRECONDITION_FAILED。 */
  tunProbe(): Promise<TunProbeData>;
  /** 后台组件状态；命令缺失时抛错，由 UI 降级为只读。 */
  tunHelperInfo(): Promise<TunHelperInfo>;
  /**
   * 提前注册后台组件（切到 Tun 模式前）。只注册、不打开系统设置；
   * 返回等批准时由界面弹引导。旧 Host 没有这条命令时可以不实现。
   */
  tunHelperPrepare?(): Promise<TunHelperPrepareResult>;
  /** 检查并更新后台组件；可能需要一次管理员授权。 */
  tunHelperRestart(): Promise<TunHelperRestartResult>;
  /** 把用户送到「系统设置 › 通用 › 登录项与扩展」，由用户自己允许后台助手。 */
  tunHelperOpenSettings(): Promise<void>;
  /**
   * 结束一次 AI 工具发起的后台助手授权等待（commands.md §7.42）。
   * 只有工具来源的引导需要；幂等，未知 id 也成功。
   */
  helperGuideCancel?(requestId: string): Promise<void>;

  /** Windows 后台服务状态（只读）。macOS 返回恒定的已安装、运行中。 */
  tunServiceStatus(): Promise<TunServiceStatus>;
  /** 以管理员身份运行 veyl-service --install；UAC 取消以 code "cancelled" 拒绝。 */
  installTunService(): Promise<TunServiceInstallResult>;
  /** 给界面分平台用。 */
  osPlatform(): Promise<OsPlatform>;
  /** 用系统文件管理器定位日志文件。 */
  openLogDir(): Promise<void>;
  /** 在文件管理器中显示问题报告目录；只认 Host 登记过的 reportId。 */
  issueReportReveal(reportId: string): Promise<ReportActionData>;
  /** 调起系统邮件客户端并预填收件人、标题、正文；不发送。 */
  issueReportMail(reportId: string): Promise<ReportActionData>;
  /** 报告是否包含完整域名；这是脱敏宽松度的唯一入口。 */
  issueReportPreference(includeDomains?: boolean): Promise<IssueReportPreference>;
  /** 用系统默认浏览器打开链接。tauri 侧等 Host 接 opener 后实现。 */
  openExternal(url: string): Promise<void>;
  /** 重启后恢复会话：不传 sessionId 时取最近一个会话。 */
  getChatHistory(sessionId?: string): Promise<ChatHistory>;
  /** 首启开场的用户提示词（按当前语言）；只在「刚完成首启配置」发一次。 */
  aiSessionKickoff(): Promise<{ text: string }>;
  /** 重命名会话；标题的 trim 与长度校验都由后端做。 */
  renameSession(sessionId: string, title: string): Promise<RenamedSession>;
  /** 删除会话（R31）：不可恢复；有进行中的请求时先 cancel 再调用。 */
  deleteSession(sessionId: string): Promise<void>;
  /** 读取 Key 的配置状态（只返回打码值，永不返回明文）。 */
  getDeepSeekKey(): Promise<DeepSeekKeyState>;
  /** 保存 Key；只进本机加密存储。 */
  saveDeepSeekKey(key: string): Promise<DeepSeekKeyState>;
  /** 从本机存储删除 Key。 */
  clearDeepSeekKey(): Promise<void>;
  /** 回答模型的提问：普通提问接受任何非空文本，空字符串表示跳过；升级确认卡仍只认 options 原文。 */
  replyUserQuestion(sessionId: string, questionId: string, answer: string): Promise<void>;
  /** 会话里尚未回答的问题（重连恢复用）。 */
  listPendingQuestions(sessionId: string): Promise<PendingQuestion[]>;
  /** 模型端点列表与当前项（R32 高级模式）。 */
  llmProviderList(): Promise<{ providers: LlmProvider[]; activeProviderId: string | null }>;
  llmProviderSave(input: LlmProviderInput): Promise<LlmProvider>;
  llmProviderDelete(providerId: string): Promise<void>;
  llmProviderActivate(providerId: string): Promise<void>;
  /** 用表单里的值发一个最小请求；不落库。 */
  llmProviderTest(input: LlmProviderInput): Promise<LlmProviderTestResult>;
  dispose(): void;
}

/** 打码：只留前缀与末四位，永不回显明文。 */
export function maskKey(key: string): string {
  const trimmed = key.trim();
  const tail = trimmed.slice(-4);
  return `sk-****${tail}`;
}

export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export const EMPTY_HEALTH = {
  contract_version: CONTRACT_VERSION,
  process: false,
  clash_api: false,
  data_plane: false,
  node_reachable: null,
  exit_ip: null,
  consecutive_failures: 0,
  checked_at: new Date(0).toISOString(),
} as const;

export function emptyRuntimeView(): RuntimeView {
  return {
    state: "idle",
    pid: null,
    upstream_version: null,
    uptime_seconds: null,
    config_id: null,
    config_name: null,
    node_id: null,
    node_name: null,
    config_hash: null,
    system_proxy_enabled: false,
    system_dns: null,
    health: { ...EMPTY_HEALTH },
    connections: null,
    restart_count: 0,
    last_error: null,
    mixed_port: null,
    port_fallback: null,
    connected_since: null,
    latency_ms: null,
    node_latency_ms: null,
    traffic: null,
    applied_route_revision: null,
    route_region: null,
    direct_ip: null,
  };
}

/** start 返回成功即已经连上；事件/快照竞态可能还停在非在线态，先校正为在线。 */
export function viewAfterConnected(view: RuntimeView): RuntimeView {
  if (view.state === "running" || view.state === "degraded") return view;
  return { ...view, state: "running", last_error: null };
}

/** stop 返回成功即已经断开；清掉连接期字段，避免面板继续显示出口与计时。 */
export function viewAfterStopped(view: RuntimeView): RuntimeView {
  return {
    ...view,
    state: "idle",
    pid: null,
    connected_since: null,
    port_fallback: null,
    route_region: null,
    system_dns: null,
    latency_ms: null,
    node_latency_ms: null,
    traffic: null,
    connections: null,
    last_error: null,
  };
}

/** 健康事件逐条拉快照太贵；与 helper 侧 5 秒复核对齐。 */
export const HEALTH_SNAPSHOT_REFRESH_MS = 5_000;

/**
 * 健康事件要不要顺带刷新快照。只在连接态、且距上次刷新满 5 秒时才拉：
 * TUN 的系统 DNS 复核结果只出现在 runtime_status 里，不进事件快照。
 */
export function shouldRefreshSnapshotOnHealth(
  state: RuntimeView["state"],
  lastRefreshAt: number,
  now: number,
): boolean {
  if (state !== "running" && state !== "degraded") return false;
  return now - lastRefreshAt >= HEALTH_SNAPSHOT_REFRESH_MS;
}

/** 把快照与事件合并成状态面板的视图。 */
export function applyRuntimeEvent(
  view: RuntimeView,
  event: AgentEvent,
  options: { identity?: boolean } = {},
): RuntimeView {
  const identity = options.identity ?? true;
  switch (event.name) {
    case AGENT_EVENTS.runtimeStateChanged: {
      const to = event.payload.to;
      // 离开在线态就清掉连接时刻，避免面板继续计时。
      const keepConnection = to === "running" || to === "degraded";
      // 新连接不继承旧连接：上一次离开在线态的事件可能没到，上线时先清掉，交给随后的快照。
      const fromOnline =
        event.payload.from === "running" || event.payload.from === "degraded";
      // 事件自带完整快照：连接属于哪套配置从这里取，别等下一次 runtime_status。
      const snapshot = event.payload.snapshot;
      return {
        ...view,
        state: to,
        pid: event.payload.pid,
        upstream_version: event.payload.upstream_version ?? view.upstream_version,
        config_id: keepConnection
          ? identity
            ? (snapshot?.config_id ?? view.config_id)
            : view.config_id
          : null,
        config_name: keepConnection
          ? identity
            ? (snapshot?.config_name ?? view.config_name)
            : view.config_name
          : null,
        node_id: keepConnection
          ? identity
            ? (snapshot?.node_id ?? view.node_id)
            : view.node_id
          : null,
        node_name: keepConnection
          ? identity
            ? (snapshot?.node_name ?? view.node_name)
            : view.node_name
          : null,
        last_error: event.payload.error,
        connected_since: keepConnection ? view.connected_since : null,
        port_fallback: keepConnection ? view.port_fallback : null,
        route_region: keepConnection ? view.route_region : null,
        system_dns: keepConnection ? (fromOnline ? view.system_dns : null) : null,
        latency_ms: keepConnection ? view.latency_ms : null,
        node_latency_ms: keepConnection ? view.node_latency_ms : null,
        traffic: keepConnection ? view.traffic : null,
        connections: keepConnection ? view.connections : null,
      };
    }
    case AGENT_EVENTS.runtimeHealthChanged: {
      const online = view.state === "running" || view.state === "degraded";
      const payload = event.payload;
      const traffic = online
        ? "traffic" in payload
          ? payload.traffic ?? null
          : view.traffic
        : null;
      const connections = online
        ? "connections" in payload
          ? payload.connections ?? null
          : view.connections
        : null;
      const latency = online
        ? "latency_ms" in payload
          ? payload.latency_ms ?? null
          : view.latency_ms
        : null;
      const nodeLatency = online
        ? "node_latency_ms" in payload
          ? payload.node_latency_ms ?? null
          : view.node_latency_ms
        : null;
      return {
        ...view,
        health: payload.health
          ? { ...EMPTY_HEALTH, ...payload.health }
          : view.health,
        traffic,
        connections,
        latency_ms: latency,
        node_latency_ms: nodeLatency,
      };
    }
    default:
      return view;
  }
}

/**
 * 快照请求发出后如果又收到健康事件，快照回来时这些字段可能比事件里的值旧。
 * 只覆盖健康事件会写的字段（health / 流量 / 连接数 / 两种延迟），其余仍以快照为准。
 */
export function keepLiveHealth(base: RuntimeView, current: RuntimeView): RuntimeView {
  return {
    ...base,
    health: current.health,
    traffic: current.traffic,
    connections: current.connections,
    latency_ms: current.latency_ms,
    node_latency_ms: current.node_latency_ms,
  };
}

export function snapshotToView(snapshot: RuntimeSnapshot): RuntimeView {
  // 后端旧版本不会返回新字段；一律归一成 null，UI 不显示 undefined。
  return {
    state: snapshot.state,
    pid: snapshot.pid,
    upstream_version: snapshot.upstream_version,
    uptime_seconds: snapshot.uptime_seconds,
    config_id: snapshot.config_id,
    config_name: snapshot.config_name ?? null,
    node_id: snapshot.node_id ?? null,
    node_name: snapshot.node_name ?? null,
    config_hash: snapshot.config_hash ?? null,
    system_proxy_enabled: snapshot.system_proxy_enabled,
    system_dns: snapshot.system_dns ?? null,
    health: snapshot.health
      ? { ...EMPTY_HEALTH, ...snapshot.health }
      : { ...EMPTY_HEALTH },
    connections: snapshot.connections ?? null,
    restart_count: snapshot.restart_count,
    last_error: snapshot.last_error,
    mixed_port: snapshot.mixed_port ?? null,
    port_fallback: snapshot.port_fallback ?? null,
    connected_since: snapshot.connected_since ?? null,
    latency_ms: snapshot.latency_ms ?? null,
    node_latency_ms: snapshot.node_latency_ms ?? null,
    traffic: snapshot.traffic ?? null,
    applied_route_revision: snapshot.applied_route_revision ?? null,
    route_region: snapshot.route_region ?? null,
    direct_ip: snapshot.direct_ip ?? null,
  };
}
