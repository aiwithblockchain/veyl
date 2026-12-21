import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import type {
  ConfigConnectMode,
  ConfigDetail,
  ConfigRouteMode,
  NodeSummary,
  RuntimeView,
  SubscriptionNode,
  SubscriptionSummary,
} from "../agent/protocol";
import type { AgentBridge } from "../agent/bridge";
import { BridgeError } from "../agent/errors";
import { IconChevronRight, IconPlus } from "./icons";
import { useSubscriptions } from "../config/useSubscriptions";
import type { VpnConnectionState } from "../config/useVpnSession";
import type { NodeProbesController } from "../config/useNodeProbes";
import { dataPlaneDown, nodeReachable, nodeUnreachable } from "../ui/dataPlane";
import { useFocusTrap } from "../ui/focus";
import { isComposingEvent } from "../ui/ime";
import { formatClock } from "../ui/format";
import { failureHeadline } from "../ui/middleArea";
import { displayNodeNames, formatLatency } from "../ui/nodeList";
import {
  formatUsdCents,
  nodeTombstoneWord,
  trialGroupHint,
  trialPhase,
} from "../myservers/labels";
import type { PendingServerNode } from "../myservers/pendingServerNodes";
import { nodeUnreachableAsk } from "../ui/assistantPrompts";
import type { ActionCard } from "../ui/actionCard";
import { useT } from "../i18n";
import { errorText } from "../i18n/errorText";
import type { AppUpdateController } from "../update/types";
import { UpdateBanner } from "../update/UpdateBanner";
import { StageQuickToggles, type ModeSwitchResult } from "./StageQuickToggles";

interface Props {
  config: ConfigDetail | null;
  connection: VpnConnectionState;
  runtime: RuntimeView;
  onStart: () => void;
  onStop: () => void;
  onReconnect: () => void;
  onSwitchNode: (nodeId: string) => Promise<{ ok: boolean; message?: string }>;
  /** 移除自定义节点（url / manual）；结果由行内确认区展示。 */
  onRemoveNode?: (nodeId: string) => Promise<{
    ok: boolean;
    message?: string;
    wasCurrent?: boolean;
  }>;
  /** 编辑自定义节点：打开编辑弹层（订阅只改名，手动可改连接参数）。 */
  onEditNode?: (node: NodeSummary) => void;
  nodeProbes: NodeProbesController;
  /** 最近一次失败是否来自已连接态：决定失败标题。 */
  failedAfterConnected: boolean;
  /** 连接全部流量前正在准备后台组件：按钮要说明在等授权。 */
  helperPreparing: boolean;
  onReportProblem?: () => void;
  reportBusy?: boolean;
  /** AI 编排的 action_card；点击只上报，不执行命令。 */
  actionCards?: ActionCard[];
  onActionCardAction?: (action: { id: string; label: string }) => void;
  /** 连接失败时交给 AI 检查（固定前缀，跑 DiagRun）。 */
  onDiagnose?: () => void;
  /** 自有节点测不通：打开节点诊断面板（App 统一构造依赖）。 */
  onAnalyzeNode?: (target: { serverId: string; nodeName: string }) => void;
  /** 服务器已停机删除、只剩本地节点行：灰显、不可点，等用户去「我的服务器」删。 */
  danglingNodeIds?: ReadonlySet<string>;
  /** 试用步骤流完成后的收敛句：已加入 N 个试用节点，最快 Xms。 */
  trialSummary?: { configId: string; count: number; fastestMs: number | null } | null;
  /** 试用截止时间（ISO）：免费组标题右侧按剩余天数写到期文案。 */
  trialExpiresAt?: string | null;
  /** 试用状态：expired 立即可判到期，不必等时间字段。 */
  trialState?: "available" | "active" | "expired" | null;
  /** 试用步骤流完成时的一次性预选；之后任何测速都不重新推导。 */
  preselect?: {
    configId: string;
    nodeId: string;
    nonce: number;
    /** 只有试用流程测过速、标「最快」是实话；其它来路默认不标。 */
    markFastest?: boolean;
  } | null;
  /** 自动升级：只在下载完成（ready）且用户没点「稍后」时出现提示条。 */
  update?: AppUpdateController | null;
  /** 预选应用后通知 Host 消费掉，避免切走再回来二次应用。 */
  onPreselectApplied?: (nonce: number) => void;
  /** 测速当前分组里的这些节点（只读，不改选中）。 */
  onProbe?: (nodeIds: string[]) => void;
  /** 批次在跑时把入口换成「停止测速」：点了就取消这一批。 */
  onProbeCancel?: () => void;
  /** 自定义节点 › 手动节点分组头的「添加节点」：打开手动填写弹层。 */
  onAddNode?: () => void;
  /** 试用相关入口：到期卡的「新建节点」与试用组底部引导行。 */
  onNewNode?: () => void;
  /** 用户已有自有服务器（含建机中/待接入）：试用引导与到期卡都不再引导新建。 */
  hasOwnServers: boolean;
  /** 建机中的服务器数：节点区空态据此说「正在准备」而不是「去查看」。 */
  installingServerCount?: number;
  /** 试用准备流程的只读视图：在 Veyl 试用组内联显示准备 / 失败。 */
  trialFlow?: TrialFlowView | null;
  onRetryTrial?: () => void;
  onSkipTrialProbe?: () => void;
  /** 本会话已手动测过速：收尾句去掉数字。 */
  manualProbed?: boolean;
  /** 测速入口是否可点；Host 据此决定 context 里是否列 client.probe。 */
  onProbeAvailabilityChange?: (available: boolean) => void;
  /** 试用「新建节点」入口是否在场；Host 据此决定 context 里是否列 client.trial_new_node。 */
  onTrialNewNodeAvailabilityChange?: (available: boolean) => void;
  /** 舞台快捷切换：与设置页共用同一份状态与同一条命令。 */
  routingMode?: ConfigRouteMode | null;
  onSetConnectMode?: (
    mode: ConfigConnectMode,
    options?: { onRestoring?: () => void },
  ) => Promise<ModeSwitchResult>;
  onSetRoutingMode?: (
    mode: "direct" | "proxy_all",
  ) => Promise<{ ok: boolean; message?: string }>;
  /** 接管方式、流量范围与「测不通」动作：交给 App 展开右栏并发送固定问题。 */
  onAskAi?: (prompt: string) => void;
  /** 行内「问 AI」：额外带上节点 id，App 用来记住本轮在聊哪台。 */
  onAskAiAboutNode?: (nodeId: string, prompt: string) => void;
  /** 节点 id → 服务器 id（自有节点才查得到）；查不到不给诊断入口。 */
  serverIdForNode?: (nodeId: string) => string | null;
  /**
   * 服务器列表还没读回来：节点与服务器的对应关系未知，也不能当成「一台服务器都没有」。
   * 这时不弹「问 AI」兜底（它本来是给「服务器已过期 / 停机」的），也不给「去建一台」的引导；
   * 列表到齐后入口与引导会自己出现。
   */
  serverLookupPending?: boolean;
  /** 控制面这次没把服务器列表读回来：和上面一样，不能当成「一台服务器都没有」。 */
  serverLookupFailed?: boolean;
  /** 周期同步发现当前连接节点的配置变了：hero 点重连时 stop → start 后重测。 */
  onReconnectAndTest?: () => Promise<boolean>;
  /** 周期同步发现当前连接节点的配置变了：hero 区提示重新连接。 */
  staleConfigNode?: boolean;
  /** 用户点了 hero 的「重新连接」：调用方清掉提示。 */
  onStaleConfigRetry?: () => void;
  /** 服务器已就绪、节点还在等断开后 attach：灰显列出，告诉用户重新连接后可用。 */
  pendingServerNodes?: PendingServerNode[];
  /** 余额预估：每日消耗与剩余天数；null = 未登录 / 没取到钱包 / 没有计费中的机器。 */
  balanceRunway?: { dailyCents: number; remainingDays: number | null } | null;
  /** 点「余额预估」打开账号弹层。 */
  onOpenAccount: () => void;
  /** 公开免费节点：状态由 App 持有（含请求中与最近失败），组件只渲染。 */
  community?: CommunityNodesPanelState | null;
  /** 点「确认使用」：App 写同意并立即刷新一次。 */
  onCommunityConsent?: () => void;
  /** 刷新失败时组内「重试」。 */
  onCommunityRefresh?: () => void;
  /** 关闭公开节点组（二次确认后调用）。 */
  onCommunityRevoke?: () => void;
  /** App 给的「已更新 / 已换成 X」提示；只显示，不在这里持久化。 */
  communityNotice?: string | null;
  /** 上一次关闭公开节点失败：节点还在，组内要看得见。 */
  communityRevokeFailed?: boolean;
  /** 订阅管理：不传 bridge 时自定义组只显示手动节点（旧行为）。 */
  bridge?: AgentBridge | null;
}

/** 公开免费节点的面板状态：App 持有，组件只读。 */
export interface CommunityNodesPanelState {
  consented: boolean;
  nodeCount: number;
  /** 最近一次成功拉取的 ISO 时间；从没成功过为 null。 */
  checkedAt: string | null;
  /** 正在执行的动作；非 null 时按钮禁用。 */
  pending: "consent" | "refresh" | "revoke" | null;
  /** 最近一次刷新失败；有旧集合时只做提示。 */
  lastError: "offline" | "invalid_content" | "local_write" | null;
}

/** 试用准备流程的只读视图：App 持有状态机，舞台只负责展示。 */
export interface TrialFlowView {
  phase: "fetch" | "join" | "probe" | "done" | "failed";
  failedStep: "fetch" | "join" | "probe" | null;
  error: string | null;
}

/** 待接入节点类型对外导出：调用方与测试都从这里取。 */
export type { PendingServerNode };

/** 节点来源三分：我的服务器 / 自定义节点 / 免费节点。 */
type NodeSourceGroup = "owned" | "custom" | "free";
/** 三个标签都参与切换；免费标签由试用状态与公开节点同意状态决定是否出现。 */
type TabSource = NodeSourceGroup;

/** 余额预估只在快用完时出现：剩余天数小于 7 才提醒，正常余额不常驻一行。 */
const BALANCE_RUNWAY_WARN_DAYS = 7;

/** 读数里的数字用等宽：账号面板的余额是整串等宽，这里只等宽数字本身。 */
function withMonoDigits(text: string) {
  // 只包数字；金额的 $ 与中文量词留在正文字体里。
  return text.split(/(\d+(?:\.\d+)?)/).map((part, index) =>
    /^\d+(?:\.\d+)?$/.test(part) ? (
      <span key={index} className="num">
        {part}
      </span>
    ) : (
      part
    ),
  );
}

/** 测速入口的转速表图标：指针用聚焦紫红，表盘跟当前文字色（深灰）。 */
function SpeedIcon() {
  return (
    <svg
      className="stage-probe__icon"
      viewBox="-86 89 769 480"
      width="20"
      height="13"
      aria-hidden="true"
      focusable="false"
    >
      <g fill="currentColor">
        <path d="M-59.7,529.3c-14.6,0-27.3-12.7-27.3-27.3s12.7-27.3,27.3-27.3H-5.1c14.6,0,27.3,12.7,27.3,27.3s-12.7,27.3-27.3,27.3h-54.6ZM599.3,529.3c-14.6,0-27.3-12.7-27.3-27.3s12.7-27.3,27.3-27.3h54.6c14.6,0,27.3,12.7,27.3,27.3s-12.7,27.3-27.3,27.3h-54.6ZM31.3,247.1c-10.9-10.9-10.9-27.3,0-38.2,10.9-10.9,27.3-10.9,38.2,0l27.3,27.3c10.9,10.9,10.9,27.3,0,38.2-10.9,10.9-27.3,10.9-38.2,0l-27.3-27.3ZM524.7,208.9c10.9-10.9,27.3-10.9,38.2,0,10.9,10.9,10.9,27.3,0,38.2l-27.3,27.3c-10.9,10.9-27.3,10.9-38.2,0-10.9-10.9-10.9-27.3,0-38.2l27.3-27.3ZM269.8,147c0-14.6,12.7-27.3,27.3-27.3s27.3,12.7,27.3,27.3v54.6c0,14.6-12.7,27.3-27.3,27.3s-27.3-12.7-27.3-27.3v-54.6Z" />
        <path d="M-28.9,505.5c-1.1-10.8-1.6-21.7-1.6-32.6,0-182,145.6-329.5,327.7-329.5s329.5,147.5,329.5,329.5-.5,21.8-1.6,32.6h54.7c1-11.4,1.5-22.9,1.5-34.5-1.8-211.2-172.9-380.5-384.1-380.5S2.2,181.5-56.1,325.4c-24.4,58.4-33.5,120.1-28.4,180.1H-28.9Z" />
      </g>
      <path
        className="stage-probe__needle"
        d="M318.1,427l-187.7-52.7c-10.1-2.8-20.9,1.4-26.3,10.3h0c-5.5,8.9-4.4,20.4,2.7,28.2l131.9,143.6c35.5,38.6,98,32.6,125.5-12.1h0c27.4-44.7,4.5-103.2-46-117.4Z"
      />
    </svg>
  );
}

/**
 * 连接舞台：48px 状态带 + 400 居中卡片 + 整宽主按钮。
 * 旧 Console 的结构（大计时器 + 右侧小按钮 + 底部节点面板）不再使用。
 */
export function ConnectionStage({
  config,
  connection,
  runtime,
  onStart,
  onStop,
  onReconnect,
  onSwitchNode,
  onRemoveNode,
  onEditNode,
  nodeProbes,
  failedAfterConnected,
  helperPreparing,
  onReportProblem,
  reportBusy = false,
  actionCards = [],
  onActionCardAction,
  onDiagnose,
  onAnalyzeNode,
  danglingNodeIds = new Set<string>(),
  trialSummary = null,
  trialExpiresAt = null,
  trialState = null,
  preselect = null,
  onPreselectApplied,
  onProbe,
  onProbeCancel,
  onAddNode,
  onNewNode,
  hasOwnServers,
  installingServerCount = 0,
  trialFlow = null,
  onRetryTrial,
  onSkipTrialProbe,
  manualProbed = false,
  onProbeAvailabilityChange,
  onTrialNewNodeAvailabilityChange,
  routingMode = null,
  onSetConnectMode,
  onSetRoutingMode,
  onAskAi,
  onAskAiAboutNode,
  serverIdForNode,
  serverLookupPending = false,
  serverLookupFailed = false,
  onReconnectAndTest,
  staleConfigNode = false,
  onStaleConfigRetry,
  pendingServerNodes = [],
  balanceRunway = null,
  onOpenAccount,
  community = null,
  onCommunityConsent,
  onCommunityRefresh,
  onCommunityRevoke,
  communityNotice = null,
  communityRevokeFailed = false,
  update = null,
  bridge = null,
}: Props) {
  const t = useT();
  const [now, setNow] = useState(() => Date.now());
  const [switchError, setSwitchError] = useState<string | null>(null);
  const [switching, setSwitching] = useState<string | null>(null);
  const [menuFor, setMenuFor] = useState<string | null>(null);
  /** 菜单放不下时向上展开：卡片 overflow:hidden，向下会被底边裁掉。 */
  const [menuUp, setMenuUp] = useState(false);
  const [confirmFor, setConfirmFor] = useState<{ id: string; name: string } | null>(
    null,
  );
  const [removeBusy, setRemoveBusy] = useState(false);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const [removedNotice, setRemovedNotice] = useState<string | null>(null);
  /** 用户手动选的来源标签；null 跟随当前节点所在的组。 */
  const [pickedSource, setPickedSource] = useState<TabSource | null>(null);
  const [nodeQuery, setNodeQuery] = useState("");
  /** 公开免费节点「只显示可用」：只看最近一次测速 ok 的行；测速仍覆盖整组，别漏测被藏起来的人。 */
  const [onlyReachable, setOnlyReachable] = useState(false);
  /** 最近一次手动测速来自哪个栏目：反馈只落在发起的那一栏。 */
  const [probeScope, setProbeScope] = useState<TabSource | null>(null);
  /** 关闭公开节点组的二次确认。 */
  const [revokeConfirm, setRevokeConfirm] = useState(false);
  const subscriptions = useSubscriptions(bridge);
  /** 订阅节点分组默认展开；折叠状态只存在本次界面里。 */
  const [collapsedSubs, setCollapsedSubs] = useState<Set<string>>(new Set());
  /** 订阅弹层：新建 / 改名 / 删除二次确认。 */
  const [subDialog, setSubDialog] = useState<
    | { kind: "create" }
    | { kind: "rename"; id: string; name: string }
    | { kind: "delete"; id: string; name: string; count: number }
    | null
  >(null);
  const [subUrl, setSubUrl] = useState("");
  const [subName, setSubName] = useState("");
  const [subBusy, setSubBusy] = useState(false);
  const [subError, setSubError] = useState<string | null>(null);
  const [subNotice, setSubNotice] = useState<string | null>(null);
  /** 订阅组头的「更多」菜单：同一时刻只开一条。 */
  const [subMenuFor, setSubMenuFor] = useState<string | null>(null);
  const nodeListRef = useRef<HTMLDivElement | null>(null);
  const menuWrapRef = useRef<HTMLSpanElement | null>(null);
  const moreButtonRef = useRef<HTMLButtonElement | null>(null);
  const removedTimerRef = useRef<number | null>(null);
  const subDialogRef = useRef<HTMLDivElement | null>(null);
  const subUrlInputRef = useRef<HTMLInputElement | null>(null);
  const subNameInputRef = useRef<HTMLInputElement | null>(null);
  const subCancelRef = useRef<HTMLButtonElement | null>(null);
  const subMenuTriggerRef = useRef<HTMLButtonElement | null>(null);
  const revokeConfirmRef = useRef<HTMLDivElement | null>(null);
  const removeConfirmRef = useRef<HTMLDivElement | null>(null);
  useFocusTrap(subDialog !== null, subDialogRef);
  useFocusTrap(revokeConfirm, revokeConfirmRef);
  useFocusTrap(confirmFor !== null, removeConfirmRef);
  // trap 记录打开前焦点并先落首个可聚焦控件；这里随后按弹层形态改到目标控件。
  useLayoutEffect(() => {
    if (subDialog === null) return;
    if (subDialog.kind === "create") subUrlInputRef.current?.focus();
    else if (subDialog.kind === "rename") subNameInputRef.current?.focus();
    else subCancelRef.current?.focus();
  }, [subDialog]);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  // 换配置等于换一批节点：来源标签与搜索都回到「跟随当前节点」。
  useEffect(() => {
    setPickedSource(null);
    setProbeScope(null);
    setNodeQuery("");
  }, [config?.config_id]);

  /** 节点改名走 NodeUpdate（不发订阅事件）：配置里的节点名一变就刷新订阅详情。 */
  const configNodeNamesKey = (config?.nodes ?? [])
    .map((node) => `${node.node_id}:${node.name}`)
    .join("|");
  useEffect(() => {
    if (bridge === null) return;
    void subscriptions.reload();
  }, [bridge, configNodeNamesKey, subscriptions.reload]);

  useEffect(() => {
    if (menuFor === null) return;
    const onDown = (event: MouseEvent) => {
      if (menuWrapRef.current?.contains(event.target as Node)) return;
      setMenuFor(null);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [menuFor]);

  useEffect(
    () => () => {
      if (removedTimerRef.current !== null) {
        window.clearTimeout(removedTimerRef.current);
      }
    },
    [],
  );

  const connected = runtime.state === "running" || runtime.state === "degraded";
  const degraded = runtime.state === "degraded";
  const failed = runtime.state === "failed";
  const noTraffic = dataPlaneDown(runtime, now);
  const starting =
    connection === "starting" ||
    runtime.state === "starting" ||
    runtime.state === "restarting";
  const stopping = connection === "stopping" || runtime.state === "stopping";

  const connectedAt = runtime.connected_since
    ? Date.parse(runtime.connected_since)
    : Number.NaN;
  const seconds = Number.isFinite(connectedAt)
    ? Math.max(0, Math.floor((now - connectedAt) / 1000))
    : null;
  const showTimer = connected && !noTraffic && seconds !== null;

  const nodes = config?.nodes ?? [];
  const displayNames = displayNodeNames(nodes);
  /** 本地预选：只在试用步骤流完成时写入一次，点「连接」时才真正切换。 */
  const [pickedId, setPickedId] = useState<string | null>(null);
  const [fastestMarkId, setFastestMarkId] = useState<string | null>(null);
  const appliedPreselect = useRef<number | null>(null);
  /** 自己发起的切换目标：用于区分 current_node_id 的外部变化。 */
  const ownTargetRef = useRef<string | null>(null);
  const lastCurrentRef = useRef<string | null>(config?.current_node_id ?? null);
  const latencyOf = (nodeId: string, nodeLatency: number | null): number | null => {
    const probe = nodeProbes.results[nodeId];
    if (probe) {
      // 只有 status=ok 且真有数字才算可用；untested / unreachable 都不回落到旧延迟。
      return probe.status === "ok" && probe.latency_ms !== null
        ? probe.latency_ms
        : null;
    }
    if (runtime.node_id === nodeId && nodeLatency !== null) return nodeLatency;
    return null;
  };
  const latencies = nodes.map((node) => latencyOf(node.node_id, runtime.node_latency_ms));
  // 收尾句只属于本次会话的试用步骤流；重启后没有这个状态就不显示。
  const summary =
    trialSummary && trialSummary.configId === config?.config_id
      ? trialSummary
      : null;

  // 一次性预选：只认试用步骤流传来的那一次，自动测速与其他测速都不重新推导。
  // 应用后通知 Host 消费掉，切 destination 往返/重新挂载不会二次应用。
  useEffect(() => {
    if (!preselect || preselect.nonce === appliedPreselect.current) return;
    if (preselect.configId !== config?.config_id) return;
    if (!nodes.some((node) => node.node_id === preselect.nodeId)) return;
    appliedPreselect.current = preselect.nonce;
    setPickedId(preselect.nodeId);
    if (preselect.markFastest === true) setFastestMarkId(preselect.nodeId);
    onPreselectApplied?.(preselect.nonce);
  }, [preselect, config?.config_id, nodes, onPreselectApplied]);

  // current_node_id 被外部（例如 AI 的 NodeSwitch）改动时，丢掉本地预选让界面跟随；
  // 自己点连接/切换引起的变化不算外部。
  useEffect(() => {
    const current = config?.current_node_id ?? null;
    const previous = lastCurrentRef.current;
    lastCurrentRef.current = current;
    if (current === previous) return;
    const own = ownTargetRef.current;
    ownTargetRef.current = null;
    if (current !== null && current === own) return;
    setPickedId(null);
  }, [config?.current_node_id]);

  const probeRunning = nodeProbes.run !== null || nodeProbes.starting;
  /** 这一批的终态；换配置或没有批次时为 null。 */
  const probeFinishedForConfig =
    nodeProbes.finished && nodeProbes.finished.configId === config?.config_id
      ? nodeProbes.finished
      : null;
  /**
   * 整批未测是独立终态（method = "none"）：只说「这次没测成」，
   * 不得写成「都连不通」，也不把按钮换成「再试一次」。
   */
  const probeAllUntested =
    !probeRunning &&
    probeFinishedForConfig !== null &&
    probeFinishedForConfig.method === "none" &&
    probeFinishedForConfig.total > 0 &&
    probeFinishedForConfig.ok === 0 &&
    !probeFinishedForConfig.cancelled;
  /**
   * 只有真的测过且全失败才说「都没测通」。派生自本配置的终态，
   * 切配置时不会把上一套的结论带过来。failed === total 已等价于
   * 「ok = 0 且 untested = 0」。
   */
  const probeAllFailed =
    !probeRunning &&
    probeFinishedForConfig !== null &&
    !probeFinishedForConfig.cancelled &&
    probeFinishedForConfig.total > 0 &&
    probeFinishedForConfig.method !== "none" &&
    probeFinishedForConfig.failed === probeFinishedForConfig.total;
  /** 混合批里没测成的条数；控制层已归一，这里不再补算。 */
  const probeUntestedCount = probeFinishedForConfig ? probeFinishedForConfig.untested : 0;
  /** 混合批或部分未测：单独列没测成的数量，不写「都连不通」。 */
  const probeMixedUntested =
    !probeRunning &&
    probeFinishedForConfig !== null &&
    !probeFinishedForConfig.cancelled &&
    probeFinishedForConfig.method !== "none" &&
    probeUntestedCount > 0 &&
    !probeAllFailed;
  /** 一批测速的收尾结论：落在发起测速的那张卡上，另一张卡不重复。 */
  const probeBatchNote = probeAllFailed ? (
    <p className="stage-card__probe-note stage-card__probe-note--error">
      {t("console.probe.allFailed")}
    </p>
  ) : probeAllUntested ? (
    <p className="stage-card__probe-note stage-card__probe-note--error">
      {t("console.probe.allUntested")}
    </p>
  ) : probeMixedUntested ? (
    <p className="stage-card__probe-note stage-card__probe-note--error">
      {t("console.probe.mixed", { count: probeUntestedCount })}
    </p>
  ) : null;
  const canProbe =
    Boolean(onProbe) &&
    nodes.length > 0 &&
    !probeRunning &&
    switching === null &&
    !starting &&
    !stopping &&
    !helperPreparing;
  useEffect(() => {
    onProbeAvailabilityChange?.(canProbe);
  }, [canProbe, onProbeAvailabilityChange]);

  const manualProbeRef = useRef(false);
  const prevRunIdRef = useRef<string | null>(null);
  const lastFinishRef = useRef<NodeProbesController["finished"]>(null);

  // 新一批开始：手动测速等结果再重算标记；后台/自动测速只清标记，不移动。
  useEffect(() => {
    const runId = nodeProbes.run?.runId ?? null;
    if (runId && !prevRunIdRef.current) {
      if (!manualProbeRef.current) setFastestMarkId(null);
    }
    prevRunIdRef.current = runId;
  }, [nodeProbes.run?.runId]);

  // 一批结束：手动测速把「最快」移到本次最低的那台；并列保留原来那台。
  useEffect(() => {
    if (probeRunning) return;
    const finished = nodeProbes.finished;
    if (!finished || finished === lastFinishRef.current) return;
    lastFinishRef.current = finished;
    if (finished.configId !== config?.config_id) return;
    if (!manualProbeRef.current) return;
    manualProbeRef.current = false;
    if (finished.cancelled || finished.ok === 0) {
      setFastestMarkId(null);
      return;
    }
    let best = Number.POSITIVE_INFINITY;
    let candidates: string[] = [];
    for (const node of nodes) {
      const result = nodeProbes.results[node.node_id];
      // 只有 status=ok 的节点参与「最快」；untested / unreachable 都不算。
      if (!result || result.status !== "ok" || result.latency_ms === null) continue;
      if (result.latency_ms < best) {
        best = result.latency_ms;
        candidates = [node.node_id];
      } else if (result.latency_ms === best) {
        candidates.push(node.node_id);
      }
    }
    setFastestMarkId((current) => {
      if (candidates.length === 0) return null;
      if (current && candidates.includes(current)) return current;
      return candidates[0];
    });
  }, [
    probeRunning,
    nodeProbes.finished,
    nodeProbes.results,
    config?.config_id,
    nodes,
  ]);

  const localPick =
    pickedId !== null && nodes.some((node) => node.node_id === pickedId)
      ? pickedId
      : null;  // 已连接一律以实际当前节点为准；未连接本地预选优先，否则跟随当前节点。
  const selectedId = connected
    ? (config?.current_node_id ?? null)
    : (localPick ?? config?.current_node_id ?? null);
  const connectTargetId =
    selectedId ?? config?.current_node_id ?? nodes[0]?.node_id ?? null;
  /** 只有托管节点能诊断：其它来源的凭据不在我们手里，诊断给不出可执行的结论。 */
  const failedNode =
    nodes.find((node) => node.node_id === connectTargetId) ?? null;
  const canDiagnose =
    failed && onDiagnose !== undefined && failedNode?.source === "owned";

  const switchTo = async (nodeId: string) => {
    if (switching) return;
    // 用户换节点：旧的「最快」标记不再成立。
    setFastestMarkId(null);
    if (!connected) {
      // 未连接：只做本地选择，等点「连接」再发命令。
      setSwitchError(null);
      setPickedId(nodeId);
      return;
    }
    if (nodeId === selectedId) return;
    setSwitchError(null);
    // 已连接时选中态只看 current_node_id；失败不留本地选择，保证还能再点重试。
    setPickedId(null);
    ownTargetRef.current = nodeId;
    setSwitching(nodeId);
    const result = await onSwitchNode(nodeId);
    setSwitching(null);
    if (!result.ok) {
      ownTargetRef.current = null;
      setSwitchError(result.message ?? t("console.switchFailed"));
    }
  };

  const openRemoveConfirm = (node: NodeSummary, name: string) => {
    // 菜单项会随菜单卸载：先把焦点放回持久的「更多」按钮，trap 关闭时才归还得到。
    moreButtonRef.current?.focus();
    setMenuFor(null);
    setRemoveError(null);
    setConfirmFor({ id: node.node_id, name });
  };

  const closeRemoveConfirm = () => {
    // 移除在途时不能关：失败结果要能写回仍打开的确认区，不能被吞掉。
    if (removeBusy) return;
    setConfirmFor(null);
    setRemoveError(null);
    moreButtonRef.current?.focus();
  };

  const confirmRemove = async () => {
    if (!confirmFor || !onRemoveNode || removeBusy) return;
    const target = confirmFor;
    setRemoveBusy(true);
    setRemoveError(null);
    const result = await onRemoveNode(target.id);
    setRemoveBusy(false);
    if (!result.ok) {
      setRemoveError(result.message ?? t("console.node.removeFailed"));
      return;
    }
    setConfirmFor(null);
    if (removedTimerRef.current !== null) {
      window.clearTimeout(removedTimerRef.current);
    }
    setRemovedNotice(t("console.node.removed", { name: target.name }));
    removedTimerRef.current = window.setTimeout(
      () => setRemovedNotice(null),
      4000,
    );
  };

  /** 自定义节点的「⋯ → 编辑 / 移除」。托管 / 免费节点不给入口。 */
  const renderMore = (node: NodeSummary, name: string, managed = false) => {
    if (managed) return null;
    if (onEditNode === undefined && onRemoveNode === undefined) return null;
    if (node.source !== "url" && node.source !== "manual") return null;
    const open = menuFor === node.node_id;
    return (
      <span
        className="stage-node__more-wrap"
        ref={open ? menuWrapRef : undefined}
      >
        <button
          type="button"
          className="stage-node__more"
          aria-label={t("console.node.more", { name })}
          aria-haspopup="menu"
          aria-expanded={open}
          onClick={(event) => {
            event.stopPropagation();
            moreButtonRef.current = event.currentTarget;
            setConfirmFor(null);
            setRemoveError(null);
            if (open) {
              setMenuFor(null);
              return;
            }
            // 估计菜单高度（两项 + 分隔线 + 内边距）；放不下就向上开。
            const rect = event.currentTarget.getBoundingClientRect();
            const card = event.currentTarget
              .closest(".stage-card")
              ?.getBoundingClientRect();
            setMenuUp(card ? rect.bottom + 96 > card.bottom : false);
            setMenuFor(node.node_id);
          }}
          onKeyDown={(event) => {
            if (event.key !== "Escape") return;
            event.stopPropagation();
            setMenuFor(null);
          }}
        >
          ⋯
        </button>
        {open ? (
          <span
            className={`stage-node__menu${menuUp ? " stage-node__menu--up" : ""}`}
            role="menu"
            onMouseDown={(event) => event.stopPropagation()}
            onKeyDown={(event) => {
              if (event.key !== "Escape") return;
              event.stopPropagation();
              setMenuFor(null);
              moreButtonRef.current?.focus();
            }}
          >
            {onEditNode ? (
              <button
                type="button"
                role="menuitem"
                className="stage-node__menu-item"
                autoFocus
                onClick={(event) => {
                  event.stopPropagation();
                  setMenuFor(null);
                  onEditNode(node);
                }}
              >
                {t("console.node.edit")}
              </button>
            ) : null}
            {onEditNode && onRemoveNode ? (
              <span className="stage-node__menu-sep" role="separator" />
            ) : null}
            {onRemoveNode ? (
              <button
                type="button"
                role="menuitem"
                className="stage-node__menu-item"
                autoFocus={onEditNode === undefined}
                onClick={(event) => {
                  event.stopPropagation();
                  openRemoveConfirm(node, name);
                }}
              >
                {t("console.node.remove")}
              </button>
            ) : null}
          </span>
        ) : null}
      </span>
    );
  };

  const probeTitle = probeRunning
    ? t("console.probing")
    : switching !== null || starting || stopping || helperPreparing
      ? t("console.probeLocked")
      : undefined;

  /**
   * 测速入口的三种形态：空闲是「测速」；命令刚发出是禁用的「测速中」；
   * 批次在跑时换成「停止测速」——否则一批几十秒时用户只能干等。
   */
  const renderProbeControl = (nodeIds: string[], scope: "free" | TabSource) => {
    if (!onProbe || nodeIds.length === 0) return null;
    if (probeRunning) {
      if (nodeProbes.run !== null && onProbeCancel !== undefined) {
        return (
          <button
            type="button"
            className="stage-probe"
            onClick={() => {
              manualProbeRef.current = true;
              onProbeCancel();
            }}
          >
            {t("console.probe.stop")}
          </button>
        );
      }
      return (
        <button
          type="button"
          className="stage-probe"
          disabled
          title={probeTitle}
        >
          <span className="stage-step__dots" aria-hidden="true">
            <span />
            <span />
            <span />
          </span>
          {t("console.probing")}
        </button>
      );
    }
    return (
      <button
        type="button"
        className="stage-probe"
        disabled={!canProbe}
        title={probeTitle}
        onClick={() => {
          if (!canProbe) return;
          manualProbeRef.current = true;
          setProbeScope(scope);
          onProbe(nodeIds);
        }}
      >
        {noteHome === scope && probeAllFailed ? (
          t("console.probe.again")
        ) : (
          <>
            <SpeedIcon />
            <span className="sr-only">{t("console.probe.action")}</span>
          </>
        )}
      </button>
    );
  };

  /** hero 的「重新连接」：先清提示，再 stop → start，最后重测当前节点。 */
  const retryStaleConfig = async () => {
    onStaleConfigRetry?.();
    const nodeId = config?.current_node_id ?? runtime.node_id ?? null;
    const ok = onReconnectAndTest ? await onReconnectAndTest() : false;
    if (!ok || !nodeId) return;
    const configId = config?.config_id;
    if (configId) void nodeProbes.start(configId, [nodeId]);
  };

  const onPrimary = async () => {
    if (primaryDisabled) return;
    if (staleConfigNode && connected) {
      void retryStaleConfig();
      return;
    }
    // 隧道还在跑：只要没有能连的节点，主按钮就是唯一的出口——先断开。
    if (connected && (!noTraffic || !connectTargetUsable)) {
      onStop();
      return;
    }
    if (canDiagnose) {
      onDiagnose?.();
      return;
    }
    if (noTraffic) {
      onReconnect();
      return;
    }
    // 连接前先把界面选中的节点切过去；切换失败就停下，不假装在连接。
    if (connectTargetId && connectTargetId !== config?.current_node_id) {
      setSwitchError(null);
      ownTargetRef.current = connectTargetId;
      setSwitching(connectTargetId);
      const result = await onSwitchNode(connectTargetId);
      setSwitching(null);
      if (!result.ok) {
        ownTargetRef.current = null;
        setSwitchError(
          t("console.switchNodeFailed", {
            message: result.message ?? t("console.switchRetryShort"),
          }),
        );
        return;
      }
      setPickedId(connectTargetId);
    }
    onStart();
  };

  const stateText = noTraffic
    ? t("console.state.noTraffic")
    : failed
      ? t("console.state.failed")
      : stopping
        ? t("console.state.stopping")
        : starting
          ? t("console.state.starting")
          : t("console.state.idle");
  const stateTone = noTraffic || degraded
    ? "is-warn"
    : failed
      ? "is-err"
      : starting || stopping
        ? "is-connecting"
        : connected
          ? "is-ok"
          : "";

  const nodeEntries = nodes.map((node, index) => ({ node, index }));
  /** Veyl 试用归「我的服务器」tab：seed 与自有服务器同栏、单独成组。 */
  const seedEntries = nodeEntries.filter(({ node }) => node.source === "seed");
  const communityEntries = nodeEntries.filter(
    ({ node }) => node.source === "community",
  );
  const customEntries = nodeEntries.filter(
    ({ node }) => node.source === "url" || node.source === "manual",
  );
  /** 订阅下的节点按订阅分组渲染，不再出现在手动分组里。 */
  const managedNodeIds = useMemo(
    () =>
      new Set(
        subscriptions.details.flatMap((detail) =>
          detail.nodes.map((node) => node.node_id),
        ),
      ),
    [subscriptions.details],
  );
  /** 首载守卫：列表与详情都还没到、也没报错时，url 节点先不进手动分组，避免闪一份。 */
  const subsFirstLoad =
    bridge !== null &&
    subscriptions.loading &&
    subscriptions.list.length === 0 &&
    subscriptions.details.length === 0 &&
    subscriptions.loadError === null;
  const manualEntries = customEntries.filter(
    ({ node }) =>
      node.source === "manual" ||
      // 首载中先不把 url 节点放进手动组，避免订阅节点闪一份带删除入口的行。
      (!managedNodeIds.has(node.node_id) &&
        !(subsFirstLoad && node.source === "url")),
  );
  const ownedEntries = nodeEntries.filter(({ node }) => node.source === "owned");
  /**
   * 待接入行：与配置里的节点按 id 去重——attach 完成后同一节点只留正常行，
   * 不能既在「我的服务器」里可点、又灰显一份。
   */
  const pendingEntries = useMemo(() => {
    const configured = new Set((config?.nodes ?? []).map((node) => node.node_id));
    const seen = new Set<string>();
    const result: PendingServerNode[] = [];
    for (const pending of pendingServerNodes) {
      if (configured.has(pending.nodeId) || seen.has(pending.nodeId)) continue;
      seen.add(pending.nodeId);
      result.push(pending);
    }
    return result;
  }, [config?.nodes, pendingServerNodes]);
  const trialEnded = trialPhase(trialState, trialExpiresAt, now).kind === "ended";
  /** 空池：没有节点行、没有待接入行；config 为 null 也算。 */
  const poolEmpty = nodes.length === 0 && pendingEntries.length === 0;
  /** 空池也可能是自动准备进行中（含失败待重试、flow 尚未建立的一拍）：这种时候给准备行，其它空池一律落到期卡。 */
  const trialFlowInPool =
    trialState === "available" &&
    poolEmpty &&
    (trialFlow === null || trialFlow.phase !== "done");
  /**
   * 「我的服务器」列表还没读回来（首屏、刚登录 / 换账号，或这次读失败）：这时「有没有自有服务器」
   * 是未知，不是「没有」。列表要等控制面（实测约 1.2 秒），压在它上面的引导（到期卡、新建节点入口）
   * 必须等它读回来再判定，否则会先闪一张与事实相反的卡；这段窗口由 ownedLookupNote 说明。
   * 账户读不到（断网冷启动时 Host 会把「登录态读不到」当错误返回）同属这一类：列表压根没发请求。
   */
  const ownedServersUnknown =
    (serverLookupPending || serverLookupFailed) && !hasOwnServers;
  /** 确实没有自有服务器，才给「去建一台」的引导。 */
  const ownedGuidance = !hasOwnServers && !ownedServersUnknown;
  const showExpiryCard = trialEnded || (poolEmpty && !trialFlowInPool);
  /** 到期卡真的渲染出来：渲染处与自有栏搜索空态都引用它，别在两处各判一遍。 */
  const expiryCardVisible = showExpiryCard && ownedGuidance;

  /** 试用组标题右侧：与「我的服务器」空态共用同一条取整规则；已过期与无时间分开说。 */
  const trialHint = trialGroupHint(trialState, trialExpiresAt, now);
  /** 试用组标题右侧：`2 个节点 · 7 天试用` / `2 个节点 · 剩 X 天`；到期由批 2 的到期卡承担。 */
  const trialMeta =
    trialEnded || seedEntries.length === 0
      ? null
      : t("console.group.trialMeta", {
          count: seedEntries.length,
          hint:
            trialState === "available"
              ? t("console.group.trialDays")
              : trialHint,
        });

  /** 试用组：有行、流程未完成，或 available 空池等待自动准备的一拍才出现；空池兜底统一由到期卡承担。 */
  const trialGroupVisible =
    !showExpiryCard &&
    (seedEntries.length > 0 ||
      (trialFlow !== null && trialFlow.phase !== "done") ||
      (trialFlow === null && trialState === "available" && poolEmpty));

  /** 试用准备行：步骤流内联在试用组里，不再占整屏。 */
  const trialStepKey:
    | "trial.step.fetch"
    | "trial.step.join"
    | "trial.step.probe"
    | null =
    trialFlow?.phase === "fetch"
      ? "trial.step.fetch"
      : trialFlow?.phase === "join"
        ? "trial.step.join"
        : trialFlow?.phase === "probe"
          ? "trial.step.probe"
          : null;
  /** 准备中：流程进行时占位；available + 空池但 flow 尚未建立的一拍也占位，避免闪到期卡。 */
  const trialPreparingVisible =
    trialFlow !== null
      ? trialFlow.phase !== "done" && trialFlow.phase !== "failed"
      : trialState === "available" && poolEmpty;
  const trialPreparingRow = trialPreparingVisible ? (
    <div className="stage-trial-progress">
        <span className="stage-step__dots" aria-hidden="true">
          <span />
          <span />
          <span />
        </span>
        <span className="stage-trial-progress__text">
          <span className="stage-trial-progress__title">
            {t("trial.preparing.title")}
          </span>
          <span className="stage-trial-progress__steps">
            {(
              [
                "trial.step.fetch",
                "trial.step.join",
                "trial.step.probe",
              ] as const
            ).map((key, index) => (
              <span
                key={key}
                className={
                  key === trialStepKey
                    ? "stage-trial-progress__step is-current"
                    : "stage-trial-progress__step"
                }
                aria-current={key === trialStepKey ? "step" : undefined}
              >
                {index > 0 ? (
                  <span
                    className="stage-trial-progress__sep"
                    aria-hidden="true"
                  >
                    →
                  </span>
                ) : null}
                {t(key)}
              </span>
            ))}
          </span>
        </span>
        {/* live region 只播报「当前步骤」，整条文字随相位变化，读屏才逐步播报。 */}
        <p className="sr-only" role="status" aria-live="polite">
          {trialStepKey !== null
            ? t("console.trial.currentStep", { step: t(trialStepKey) })
            : null}
        </p>
      </div>
    ) : null;
  /** 失败：有行时也保留重试 / 跳过入口，行本身照常可点。 */
  const trialFailedRow = trialFlow?.phase === "failed" ? (
    <div
      className="stage-trial-progress stage-trial-progress--failed"
      role="status"
    >
      <p className="stage-trial-progress__title">{t("trial.failed.title")}</p>
      {trialFlow.error ? (
        <p className="stage-trial-progress__step">{trialFlow.error}</p>
      ) : null}
      <div className="stage-trial-progress__actions">
        {onRetryTrial ? (
          <button
            type="button"
            className="stage-note__link"
            onClick={onRetryTrial}
          >
            {t("trial.flow.retry")}
          </button>
        ) : null}
        {trialFlow.failedStep === "probe" &&
        seedEntries.length > 0 &&
        onSkipTrialProbe ? (
          <button
            type="button"
            className="stage-note__link"
            onClick={onSkipTrialProbe}
          >
            {t("trial.flow.skipProbe")}
          </button>
        ) : null}
      </div>
    </div>
  ) : null;

  /** 试用到期但 Host 还没清池（最多约 5 分钟）：免费行就地拒绝，避免先连上再被断开。 */
  const isExpiredSeed = (node: { source: string }) =>
    trialEnded && node.source === "seed";

  const connectTarget =
    nodes.find((node) => node.node_id === connectTargetId) ?? null;
  /** 选中的正是停机删除留下的节点：机器已经没了，不能拿它去连。 */
  const connectTargetDangling =
    connectTarget !== null && danglingNodeIds.has(connectTarget.node_id);
  /**
   * 当前目标能不能拿去连：没有目标行、已到期、已停机删除都不算。
   * 隧道还在跑而这个为 false 时，主按钮必须留「断开」——否则用户手上只有
   * 一个连不上的「重新连接」，就再也关不掉正在运行的隧道。
   */
  const connectTargetUsable =
    connectTarget !== null &&
    !isExpiredSeed(connectTarget) &&
    !connectTargetDangling;
  /** 池里还有真正点得动的行才允许说「换一个节点」：过期的、停机删除的都不算。 */
  const hasUsableNode = nodes.some(
    (node) => !isExpiredSeed(node) && !danglingNodeIds.has(node.node_id),
  );
  /**
   * 选中的自建节点这次真的测不通：没测成（untested / reachable 为 null）、
   * 免费节点、停机删除的悬挂节点都不算——它们各有自己的说法。
   */
  const selectedNode = nodes.find((node) => node.node_id === selectedId) ?? null;

  const groupLabel = (key: NodeSourceGroup): string =>
    key === "owned"
      ? t("console.group.owned")
      : key === "custom"
        ? t("console.group.custom")
        : t("console.group.free");
  const sourceOfNode = (node: { source: string }): NodeSourceGroup =>
    node.source === "owned" || node.source === "seed"
      ? "owned"
      : node.source === "community"
        ? "free"
        : "custom";

  /**
   * 用户刚导入的节点必须看得见：配置里冒出新的 url / manual 行时切到它所在的标签。
   * 基线以「该配置第一次可用」为准（空池也算），同一配置内只判新增；
   * 换配置重新取基线。种子与公开节点的批量刷新不抢标签。
   */
  const seenNodesRef = useRef<{ configId: string; ids: Set<string> } | null>(
    null,
  );
  useEffect(() => {
    const configId = config?.config_id ?? null;
    const ids = new Set(nodes.map((node) => node.node_id));
    if (configId === null) {
      seenNodesRef.current = null;
      return;
    }
    const seen = seenNodesRef.current;
    if (seen === null || seen.configId !== configId) {
      seenNodesRef.current = { configId, ids };
      return;
    }
    const added = nodes.filter(
      (node) =>
        !seen.ids.has(node.node_id) &&
        (node.source === "url" || node.source === "manual"),
    );
    seenNodesRef.current = { configId, ids };
    if (added.length === 0) return;
    const last = added[added.length - 1];
    setPickedSource(sourceOfNode(last));
    setNodeQuery("");
  }, [config?.config_id, nodes]);

  /** 试用是否已经开始：active / expired 算；状态没读回但时间已过也算（旧后端）。
      `unknown`（没时间可判）仍然不算已开始。 */
  const communityConsented = community?.consented === true;

  /** 三个来源并存；免费标签常驻，标签里再按「Veyl 试用 / 公开免费节点」分两组。 */
  const sourceGroups = [
    {
      key: "owned" as const,
      label: groupLabel("owned"),
      // 试用与自有同栏、单独成组；tab 计数只算自有服务器 + 待接入行。
      nodes: [...ownedEntries, ...seedEntries],
      pending: pendingEntries,
      count: ownedEntries.length + pendingEntries.length,
    },
    {
      key: "custom" as const,
      label: groupLabel("custom"),
      nodes: manualEntries,
      pending: [] as PendingServerNode[],
      count: manualEntries.length,
    },
    {
      key: "free" as const,
      label: groupLabel("free"),
      nodes: communityEntries,
      pending: [] as PendingServerNode[],
      count: communityEntries.length,
    },
  ];

  const selectedSource = selectedNode ? sourceOfNode(selectedNode) : null;
  /** 当前节点在哪个标签：只用来打「使用中」点；默认标签不跟随免费组（免得藏起自有行）。 */
  const selectedTabSource: TabSource | null = selectedSource;
  /**
   * 默认标签：当前节点在自有 / 自定义组就停在那组；否则落在第一个非空标签。
   */
  const followedTabSource: TabSource | null =
    selectedSource === "owned" || selectedSource === "custom"
      ? selectedSource
      : null;
  /** 没有任何行时：默认仍落在「我的服务器」（试用组在那里）。 */
  const firstNonEmpty =
    sourceGroups.find(
      (group) => group.nodes.length + group.pending.length > 0,
    )?.key ?? "owned";
  /** 用户选过的标签可能因撤销 / 到期而消失：失效时回落到跟随。 */
  const pickedValid =
    pickedSource !== null &&
    sourceGroups.some((group) => group.key === pickedSource)
      ? pickedSource
      : null;
  const activeSource: TabSource =
    pickedValid ?? followedTabSource ?? firstNonEmpty;
  const activeGroup =
    sourceGroups.find((group) => group.key === activeSource) ?? sourceGroups[0];

  /** 「新建节点」入口嵌在自有标签里：标签不在、入口不在，context 也不该列。 */
  const trialNewNodeAvailable =
    activeSource === "owned" &&
    Boolean(onNewNode) &&
    ownedGuidance &&
    (trialGroupVisible || showExpiryCard);
  useEffect(() => {
    onTrialNewNodeAvailabilityChange?.(trialNewNodeAvailable);
  }, [trialNewNodeAvailable, onTrialNewNodeAvailabilityChange]);
  /** 测速只覆盖当前标签里的节点：看到什么就测什么。
      自定义标签的节点来自手动组 + 订阅详情（按当前搜索过滤）。 */
  const subscriptionQuery = nodeQuery.trim().toLocaleLowerCase();
  const subscriptionVisibleIds =
    activeSource === "custom"
      ? subscriptions.details.flatMap((detail) =>
          detail.nodes
            .filter(
              (node) =>
                subscriptionQuery === "" ||
                node.name.toLocaleLowerCase().includes(subscriptionQuery),
            )
            .map((node) => node.node_id),
        )
      : [];
  const activeNodeIds = Array.from(
    new Set([
      ...(activeGroup?.nodes ?? []).map((entry) => entry.node.node_id),
      ...subscriptionVisibleIds,
    ]),
  );

  /** 当前组超过 12 个节点才值得给搜索；否则搜索框只是噪音。 */
  const subscriptionNodeTotal = subscriptions.details.reduce(
    (sum, detail) => sum + detail.nodes.length,
    0,
  );
  const activeRowCount =
    (activeGroup?.nodes.length ?? 0) +
    (activeGroup?.pending.length ?? 0) +
    (activeSource === "custom" ? subscriptionNodeTotal : 0);
  /** 测速反馈归属：手动测速落在发起的那一栏；自动测速落在有可见行的卡片上。 */
  const noteHome: TabSource | null =
    probeScope ?? (activeRowCount > 0 ? activeSource : null);
  /**
   * 没测成的原因是「运行配置里还没有它 / 还是旧凭据」：不是测速故障，
   * 单独说清楚要重新连接，别只写「N 个没测成」。原因由行内 title 给。
   */
  const reconnectNote = (ids: string[]) => {
    if (probeRunning) return null;
    const untested = ids
      .filter((id) => {
        const node = nodes.find((item) => item.node_id === id);
        // 到期、停机删除的行不可测，别拿旧结果给它们指路。
        return node !== undefined && !isExpiredSeed(node) && !danglingNodeIds.has(id);
      })
      .map((id) => nodeProbes.results[id])
      .filter(
        (result) =>
          result?.status === "untested" &&
          // 这次连接比结果新：运行配置已经重建，旧结论不再适用。
          !(
            connected &&
            Number.isFinite(connectedAt) &&
            result.checked_at > 0 &&
            result.checked_at < connectedAt
          ),
      );
    if (untested.length === 0) return null;
    const waitingForReconnect = untested.every(
      (result) =>
        result.error?.reason === "node_not_in_running_config" ||
        result.error?.reason === "running_config_stale",
    );
    if (!waitingForReconnect) return null;
    return (
      <p className="stage-card__probe-note">
        {untested.length === 1
          ? t("console.probe.needsReconnectOne", { count: untested.length })
          : t("console.probe.needsReconnect", { count: untested.length })}
      </p>
    );
  };
  const tabProbeNote =
    noteHome === activeSource
      ? reconnectNote(activeNodeIds) ?? probeBatchNote
      : null;
  const searchable = activeRowCount > 12;
  const normalizedQuery = nodeQuery.trim().toLocaleLowerCase();
  const matchesQuery = (name: string) =>
    normalizedQuery !== "" && name.toLocaleLowerCase().includes(normalizedQuery);
  const visibleNodes =
    normalizedQuery !== "" && activeGroup
      ? activeGroup.nodes.filter(
          ({ node, index }) =>
            matchesQuery(displayNames[index] ?? node.name) ||
            matchesQuery(node.name),
        )
      : (activeGroup?.nodes ?? []);
  const visiblePending =
    normalizedQuery !== "" && activeGroup
      ? activeGroup.pending.filter((pending) => matchesQuery(pending.name))
      : (activeGroup?.pending ?? []);
  /** 免费标签内两组各自的可见行：搜索同时过滤 Veyl 试用与公开节点。 */
  const matchesEntry = ({ node, index }: (typeof nodeEntries)[number]) =>
    normalizedQuery === "" ||
    matchesQuery(displayNames[index] ?? node.name) ||
    matchesQuery(node.name);
  const visibleSeed = seedEntries.filter(matchesEntry);
  const visibleCommunity = communityEntries
    .filter(matchesEntry)
    .filter(
      ({ node }) =>
        !onlyReachable || nodeProbes.results[node.node_id]?.status === "ok",
    );
  /** 「X 前更新」：刚刚 / 分钟 / 小时 / 天，向下取整；拿不到时间就不写。 */
  const minutesSince = (iso: string | null): number | null => {
    if (iso === null) return null;
    const at = Date.parse(iso);
    if (!Number.isFinite(at)) return null;
    return Math.max(0, Math.floor((now - at) / 60_000));
  };
  const agoText = (iso: string | null): string | null => {
    const minutes = minutesSince(iso);
    if (minutes === null) return null;
    if (minutes < 1) return t("console.community.agoJustNow");
    if (minutes < 60) {
      return t("console.community.agoMinutes", { count: Math.max(1, minutes) });
    }
    const hours = Math.floor(minutes / 60);
    if (hours < 24) return t("console.community.agoHours", { count: hours });
    return t("console.community.agoDays", { count: Math.floor(hours / 24) });
  };
  const communityCount = Math.max(community?.nodeCount ?? 0, communityEntries.length);
  const communityMinutes = minutesSince(community?.checkedAt ?? null);
  const communityUpdated = agoText(community?.checkedAt ?? null);
  /** 组标题右侧只留新鲜度：数量已经跟在标题里。 */
  const communityMeta: string | null = !communityConsented
    ? null
    : communityUpdated === null
      ? null
      : community?.lastError !== null &&
          community?.lastError !== undefined &&
          communityMinutes !== null &&
          communityMinutes >= 1
        ? t("console.community.metaStale", { ago: communityUpdated })
        : communityUpdated;
  /** 自有栏搜索判空：只有试用组在场时种子行才算命中；到期卡在场时空白归卡，没卡才由搜索空态接住。
      到期卡只渲染在自有栏，别的栏一律按自己可见的行判空。 */
  const ownedVisibleRowCount =
    visibleNodes.filter(
      ({ node }) => node.source !== "seed" || trialGroupVisible,
    ).length + visiblePending.length;
  const noMatches =
    activeSource === "owned"
      ? !expiryCardVisible &&
        normalizedQuery !== "" &&
        ownedVisibleRowCount === 0 &&
        subscriptionVisibleIds.length === 0
      : normalizedQuery !== "" &&
        // 免费标签只剩公开组：命中的行被「只显示可用」藏起来时，别留一片空白。
        (activeSource === "free"
          ? visibleCommunity.length === 0
          : visibleNodes.length === 0 &&
            visiblePending.length === 0 &&
            subscriptionVisibleIds.length === 0);
  const hasAnyNode = nodes.length > 0 || pendingEntries.length > 0;
  /** 自有栏里真正画出来的行：种子行由试用组或到期卡承载，不算自有行。 */
  const ownedRowsVisible =
    visibleNodes.some(({ node }) => node.source !== "seed") ||
    visiblePending.length > 0;
  /** 列表还没读回、自有栏一行都没有：给一句读取中（读失败就说读不到），别让这一栏空白说不出原因。 */
  const ownedLookupNote =
    activeSource === "owned" &&
    ownedServersUnknown &&
    !ownedRowsVisible &&
    !trialGroupVisible &&
    normalizedQuery === "";
  /** 有服务器但节点区没行（待接入只收已就绪的服务器）：给查看/等待说明，不再引导新建。 */
  const ownedEmptyNote =
    activeSource === "owned" &&
    hasOwnServers &&
    ownedEntries.length === 0 &&
    pendingEntries.length === 0 &&
    !trialGroupVisible &&
    normalizedQuery === "" &&
    !trialPreparingVisible;
  /** 空组：标签仍显示（让来源边界稳定），列表里给一句空态；免费栏自己处理空态。 */
  const emptyGroup =
    hasAnyNode &&
    activeSource !== "free" &&
    activeRowCount === 0 &&
    normalizedQuery === "" &&
    !ownedEmptyNote &&
    !(activeSource === "custom" && bridge !== null);
  const emptyGroupText = (key: "owned" | "custom"): string =>
    key === "owned"
      ? t("console.group.empty.owned")
      : t("console.group.empty.custom");

  const selectedIndex = selectedNode
    ? nodes.findIndex((node) => node.node_id === selectedNode.node_id)
    : -1;
  const selectedName =
    selectedNode !== null
      ? (displayNames[selectedIndex] ?? selectedNode.name)
      : null;

  const selectSource = (key: TabSource) => {
    setPickedSource(key);
    setNodeQuery("");
  };

  /** 当前节点：切回它所在的标签，把那一行带进视野。 */
  const locateCurrent = () => {
    if (selectedNode === null) return;
    const source = sourceOfNode(selectedNode);
    // 「只显示可用」可能把当前节点藏起来：先取消过滤，否则定位静默失效。
    if (
      selectedNode.source === "community" &&
      onlyReachable &&
      nodeProbes.results[selectedNode.node_id]?.status !== "ok"
    ) {
      setOnlyReachable(false);
    }
    if (source !== activeSource) selectSource(source);
    else setNodeQuery("");
    window.requestAnimationFrame(() => {
      nodeListRef.current
        ?.querySelector<HTMLElement>(`[data-node-id="${selectedNode.node_id}"]`)
        ?.scrollIntoView?.({ block: "nearest" });
    });
  };

  /** 当前节点名跟着状态词显示；点它回到所在分组。 */
  const stateNodeLabel =
    selectedNode !== null && selectedName !== null ? (
      <button
        type="button"
        className="state-line__node"
        onClick={locateCurrent}
        title={t("console.current.locateAria", { name: selectedName })}
        aria-label={t("console.current.locateAria", { name: selectedName })}
      >
        {selectedName}
      </button>
    ) : null;

  const onSourceKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (sourceGroups.length < 2 || activeSource === null) return;
    const index = sourceGroups.findIndex((group) => group.key === activeSource);
    if (index < 0) return;
    const last = sourceGroups.length - 1;
    let next = index;
    if (event.key === "ArrowRight") next = index === last ? 0 : index + 1;
    else if (event.key === "ArrowLeft") next = index === 0 ? last : index - 1;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = last;
    else return;
    event.preventDefault();
    const key = sourceGroups[next].key;
    selectSource(key);
    window.requestAnimationFrame(() => {
      document.getElementById(`stage-tab-${key}`)?.focus();
    });
  };

  /** 托管机器的线路提示只属于「我的服务器」；自定义节点不归我们修，不给这句。 */
  const selfOwnedUnreachable =
    selectedNode !== null &&
    selectedNode.source === "owned" &&
    !danglingNodeIds.has(selectedNode.node_id) &&
    nodeProbes.results[selectedNode.node_id]?.reachable === false;
  /**
   * 不通时的指路：跟着页面上真能做的事走。目标可用就按原文案重连；
   * 目标不可用但池里还有别的节点，断完能换一个；一个都没有就别提换节点。
   */
  const noTrafficAction = connectTargetUsable
    ? t("console.noTrafficAction")
    : hasUsableNode
      ? t("console.noTrafficOtherNode")
      : t("console.noTrafficNoNode");
  // 原因句只说归因，指路仍交给上面的动作句；未知（null / 旧后端缺字段）不显示原因。
  const noTrafficCause = nodeUnreachable(runtime, now)
    ? t("console.noTrafficCauseNodeDown")
    : nodeReachable(runtime, now)
      ? t("console.noTrafficCauseExit")
      : "";

  const primaryKind:
    | "connecting"
    | "disconnecting"
    | "disconnect"
    | "diagnose"
    | "reconnect"
    | "connect" = helperPreparing || starting
    ? "connecting"
    : stopping
      ? "disconnecting"
      : connected && (!noTraffic || !connectTargetUsable)
        ? "disconnect"
        : canDiagnose
          ? "diagnose"
          : failed || noTraffic
            ? "reconnect"
            : "connect";
  const primaryLabel = t(
    primaryKind === "connecting"
      ? "console.primary.connecting"
      : primaryKind === "disconnecting"
        ? "console.primary.disconnecting"
        : primaryKind === "disconnect"
          ? "console.primary.disconnect"
          : primaryKind === "diagnose"
            ? "console.primary.diagnose"
            : primaryKind === "reconnect"
              ? "console.primary.reconnect"
              : "console.primary.connect",
  );
  const connectBlocked =
    (primaryKind === "connect" || primaryKind === "reconnect") &&
    connectTarget !== null &&
    (isExpiredSeed(connectTarget) || connectTargetDangling);
  const primaryDisabled =
    starting ||
    stopping ||
    helperPreparing ||
    switching !== null ||
    connectBlocked ||
    // 没有任何节点行可当目标：「连接 / 重新连接」只会空转，按规则禁用。
    ((primaryKind === "connect" || primaryKind === "reconnect") &&
      connectTarget === null);

  /** 周期同步发现当前连接节点的配置变了：hero 主按钮切成「重新连接」。 */
  const showStaleConfig = staleConfigNode === true && connected;
  const heroKind = showStaleConfig ? "reconnect" : primaryKind;
  const heroLabel = showStaleConfig
    ? t("console.primary.reconnect")
    : primaryLabel;

  const renderNode = (
    { node, index }: (typeof nodeEntries)[number],
    managed = false,
  ) => {
    const latency = latencies[index];
    const active = node.node_id === selectedId;
    const expired = isExpiredSeed(node);
    const dangling = danglingNodeIds.has(node.node_id);
    const probe = nodeProbes.results[node.node_id];
    /** 契约上可达必有数值；真遇到「可达却没数值」按测不通处理，别冒称「未测」。
        untested（reachable === null）保持「未测」，不能掉进失败态。 */
    const probeBad =
      probe !== undefined &&
      (probe.reachable === false ||
        (probe.reachable === true && probe.latency_ms === null));
    // 没测成也可能带原因（例如临时运行时起不来）：有就放 title，没有不编。
    const probeUntested = probe?.status === "untested";
    const probeError =
      probeBad || probeUntested ? probe?.error?.message ?? null : null;
    /** 未知状态用字符串枚举而不是比文案：英文界面下比较中文会失效。 */
    const msState =
      switching === node.node_id
        ? "switching"
        : nodeProbes.probing.has(node.node_id)
          ? "probing"
          : latency !== null
            ? "latency"
            : probeBad
              ? "bad"
              : "untested";
    const msText =
      msState === "switching"
        ? t("console.node.switching")
        : msState === "probing"
          ? t("console.probing")
          : msState === "latency" && latency !== null
            ? formatLatency(latency)
            : msState === "bad"
              ? t("console.node.unreachable")
              : t("console.node.untested");
    // 「测不通 / 未测」是文字不是读数：小一档，但右端仍对齐。
    const msMuted = msState === "bad" || msState === "untested";
    const serverId = serverIdForNode?.(node.node_id) ?? null;
    /** 没测成不是不通：运行配置里还没有它 / 还是旧凭据，同样要能进诊断去同步或重连。 */
    const staleConfig =
      msState === "untested" &&
      (probe?.error?.reason === "node_not_in_running_config" ||
        probe?.error?.reason === "running_config_stale");
    /** 自有节点测不通、或配置过期没测成：只给一个「智能分析」。 */
    const canAnalyze =
      (msState === "bad" || staleConfig) &&
      !expired &&
      !dangling &&
      node.source === "owned" &&
      serverId !== null &&
      onAnalyzeNode !== undefined;
    /** 行内「问 AI」只留给托管节点；自定义与免费节点没有诊断入口。 */
    const canAskInRow =
      msState === "bad" &&
      !expired &&
      !dangling &&
      !canAnalyze &&
      !serverLookupPending &&
      node.source === "owned" &&
      Boolean(onAskAi || onAskAiAboutNode);
    /** 行内要放真按钮，容器不能再用 <button>（不能嵌套）。 */
    const rowLocked = switching !== null || expired || dangling;
    return (
      <div
        key={node.node_id}
        data-node-id={node.node_id}
        aria-disabled={rowLocked || undefined}
        className={`stage-node ${active ? "is-selected" : ""} ${
          expired ? "is-expired" : ""
        } ${dangling ? "is-dangling" : ""}`}
        onClick={() => {
          if (!rowLocked) void switchTo(node.node_id);
        }}
      >
        {/* 行主体是真正的按钮：承担选中与 Enter/Space，行内操作按钮作为兄弟节点放在行尾，
            不再把按钮嵌进 role="option"（P1-06）。按钮 reset 复用现有 stage-sub__toggle。 */}
        <button
          type="button"
          className={`stage-sub__toggle stage-node__name stage-node__select${
            expired || dangling ? " has-sub" : ""
          }`}
          title={node.name}
          aria-current={active ? "true" : undefined}
          aria-disabled={rowLocked || undefined}
          tabIndex={rowLocked ? -1 : undefined}
          onKeyDown={(event) => {
            if (event.key !== "Enter" && event.key !== " ") return;
            event.preventDefault();
            if (!rowLocked) void switchTo(node.node_id);
          }}
        >
          <span className="stage-node__name-text">
            {displayNames[index] ?? node.name}
          </span>
          {!managed && (node.source === "url" || node.source === "manual") ? (
            <span className="stage-node__custom">{t("console.node.custom")}</span>
          ) : null}
          {node.source === "seed" ? (
            <span className="stage-node__trial">{t("console.node.trial")}</span>
          ) : null}
          {fastestMarkId === node.node_id ? (
            <span className="stage-node__fastest">{t("console.node.fastest")}</span>
          ) : null}
          {expired ? (
            <span className="stage-node__sub">{t("console.node.expired")}</span>
          ) : null}
          {dangling ? (
            <span className="stage-node__sub">{nodeTombstoneWord()}</span>
          ) : null}
        </button>
        {canAnalyze ? (
          <span className="stage-node__actions">
            <span
              className={`stage-node__ms is-muted${msState === "bad" ? " is-bad" : ""}`}
              aria-label={probeBad ? t("console.node.probeFailedAria") : undefined}
              title={probeError || undefined}
            >
              {msText}
            </span>
            <button
              type="button"
              className="stage-node__repair"
              aria-label={t("diagnosis.entryAria", {
                name: displayNames[index] ?? node.name,
              })}
              onClick={(event) => {
                event.stopPropagation();
                if (!serverId) return;
                onAnalyzeNode?.({
                  serverId,
                  nodeName: displayNames[index] ?? node.name,
                });
              }}
            >
              {t("diagnosis.entry")}
            </button>
            {renderMore(node, displayNames[index] ?? node.name, managed)}
          </span>
        ) : canAskInRow ? (
          <span className="stage-node__actions">
            <button
              type="button"
              className="stage-node__ask"
              aria-label={t("connection.repair.ariaAsk", {
                name: displayNames[index] ?? node.name,
              })}
              onClick={(event) => {
                event.stopPropagation();
                const prompt = nodeUnreachableAsk(
                  displayNames[index] ?? node.name,
                );
                if (onAskAiAboutNode) {
                  onAskAiAboutNode(node.node_id, prompt);
                } else {
                  onAskAi?.(prompt);
                }
              }}
            >
              {t("console.node.askAi")}
            </button>
            {renderMore(node, displayNames[index] ?? node.name, managed)}
            <span
              className="stage-node__ms is-muted is-bad"
              aria-label={probeBad ? t("console.node.probeFailedAria") : undefined}
              title={probeError || undefined}
            >
              {t("console.node.unreachable")}
            </span>
          </span>
        ) : dangling ? null : (
          <span className="stage-node__tail">
            {renderMore(node, displayNames[index] ?? node.name, managed)}
            <span
              className={`stage-node__ms${msMuted ? " is-muted" : ""}${
                msState === "bad" ? " is-bad" : ""
              }`}
              aria-label={probeBad ? t("console.node.probeFailedAria") : undefined}
              title={probeError || undefined}
            >
              {msText}
            </span>
          </span>
        )}
      </div>
    );
  };

  /** 待接入行：不可选、不可点；右侧的时延位置写清楚什么时候能用。 */
  const renderPendingNode = (pending: PendingServerNode) => (
    <div
      key={pending.nodeId}
      aria-disabled="true"
      className="stage-node is-pending"
      title={pending.name}
    >
      <span className="stage-node__name">
        <span className="stage-node__name-text">{pending.name}</span>
      </span>
      <span className="stage-node__note">{t("console.node.pendingNote")}</span>
    </div>
  );

  /** 订阅组的元信息：节点数 + 上次成功更新时间；失败态把原因放 title。 */
  /** 失败 reason → 人话：状态点 title 与刷新提示共用同一套。 */
  const subscriptionReasonText = (reason: string | null | undefined): string => {
    switch (reason) {
      case "timeout":
      case "offline":
      case "fetch_failed":
        return t("console.subscription.reason.network");
      case "secret_unavailable":
        return t("console.subscription.reason.secret");
      case "invalid_url":
        return t("console.subscription.reason.invalidUrl");
      case "not_subscription":
      case "not_node_text":
        return t("console.subscription.reason.content");
      default:
        return t("console.subscription.reason.unknown");
    }
  };

  const subscriptionMeta = (
    sub: SubscriptionSummary,
  ): { text: string; title?: string; tone: "ok" | "warn" | "idle" } => {
    if (sub.last_result === "never") {
      return { text: t("console.subscription.metaNever"), tone: "idle" };
    }
    if (sub.last_result === "offline" || sub.last_result === "invalid") {
      return {
        text: t("console.subscription.metaFailed"),
        title: subscriptionReasonText(sub.last_reason),
        tone: "warn",
      };
    }
    const ago = agoText(sub.last_success_at ?? sub.last_checked_at);
    return {
      text:
        ago !== null
          ? t("console.subscription.meta", { count: sub.node_count, ago })
          : t("console.subscription.metaCount", { count: sub.node_count }),
      tone: sub.enabled ? "ok" : "idle",
    };
  };

  /** create 的失败原因：契约给了稳定 reason，逐条翻成人话。 */
  const subscriptionErrorMessage = (error: unknown): string => {
    const reason =
      error instanceof BridgeError
        ? (error.details?.reason as string | undefined)
        : undefined;
    switch (reason) {
      case "insecure_url":
        return t("console.subscription.error.insecureUrl");
      case "invalid_url":
        return t("console.subscription.error.invalidUrl");
      case "not_subscription":
        return t("console.subscription.error.notSubscription");
      case "not_node_text":
        return t("console.subscription.error.notNodeText");
      case "fetch_failed":
        return t("console.subscription.error.fetchFailed");
      case "timeout":
        return t("console.subscription.error.timeout");
      case "invalid_name":
        return t("console.subscription.error.invalidName");
      default:
        return errorText(
          error,
          t("console.subscription.error.generic"),
        );
    }
  };

  const openCreateSubscription = () => {
    setSubUrl("");
    setSubName("");
    setSubError(null);
    setSubMenuFor(null);
    setSubDialog({ kind: "create" });
  };

  const closeSubscriptionDialog = () => {
    if (subBusy) return;
    setSubDialog(null);
    setSubError(null);
  };

  const submitCreateSubscription = async () => {
    if (subBusy) return;
    setSubBusy(true);
    setSubError(null);
    try {
      await subscriptions.create(subUrl, subName.trim() || undefined);
      setSubDialog(null);
      setSubUrl("");
      setSubName("");
    } catch (error) {
      setSubError(subscriptionErrorMessage(error));
    } finally {
      setSubBusy(false);
    }
  };

  const submitRenameSubscription = async (id: string) => {
    if (subBusy) return;
    setSubBusy(true);
    setSubError(null);
    try {
      await subscriptions.rename(id, subName);
      setSubDialog(null);
      setSubName("");
    } catch (error) {
      setSubError(subscriptionErrorMessage(error));
    } finally {
      setSubBusy(false);
    }
  };

  const confirmDeleteSubscription = async (id: string) => {
    if (subBusy) return;
    setSubBusy(true);
    setSubError(null);
    try {
      const data = await subscriptions.remove(id);
      setSubDialog(null);
      const parts = [
        t("console.subscription.deleted", {
          removed: data.removed_nodes,
          kept: data.kept_nodes,
        }),
      ];
      if (data.current_node_changed) {
        parts.push(
          data.replacement_node_name !== null
            ? t("console.subscription.currentSwitched", {
                name: data.replacement_node_name,
              })
            : t("console.subscription.currentCleared"),
        );
      }
      setSubNotice(parts.join(" "));
    } catch (error) {
      setSubError(subscriptionErrorMessage(error));
    } finally {
      setSubBusy(false);
    }
  };

  const refreshSubscription = async (id: string) => {
    setSubMenuFor(null);
    setSubNotice(null);
    try {
      const data = await subscriptions.refresh(id);
      if (data === null) {
        // CONFLICT / refresh_in_progress：已经在更新，行内会显示「更新中」；
        // 事件回来后列表会重拉，不再留一条永远不消失的提示。
        return;
      }
      const parts: string[] = [];
      if (data.state === "updated") {
        parts.push(
          t("console.subscription.updated", {
            added: data.added,
            removed: data.removed,
          }),
        );
      } else if (data.state === "unchanged") {
        parts.push(t("console.subscription.unchanged"));
      } else {
        parts.push(
          t("console.subscription.updateFailed", {
            reason: subscriptionReasonText(data.reason),
          }),
        );
      }
      if (data.current_node_changed) {
        parts.push(
          data.replacement_node_name !== null
            ? t("console.subscription.currentSwitched", {
                name: data.replacement_node_name,
              })
            : t("console.subscription.currentCleared"),
        );
      }
      setSubNotice(parts.join(" "));
    } catch (error) {
      setSubNotice(subscriptionErrorMessage(error));
    }
  };

  const toggleSubscription = (id: string) => {
    setCollapsedSubs((previous) => {
      const next = new Set(previous);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  /** 订阅节点行：只给改名（连接参数锁定），不给逐节点编辑参数 / 删除入口。 */
  const renderSubscriptionNode = (node: SubscriptionNode) => {
    const active = node.node_id === selectedId;
    const probe = nodeProbes.results[node.node_id];
    const latency = probe?.latency_ms ?? null;
    const locked = switching !== null;
    const configNode =
      nodes.find((item) => item.node_id === node.node_id) ?? null;
    const canRename = configNode !== null && onEditNode !== undefined;
    const msText =
      latency !== null
        ? formatLatency(latency)
        : switching === node.node_id
          ? t("console.node.switching")
          : t("console.node.untested");
    return (
      <div
        key={node.node_id}
        data-node-id={node.node_id}
        aria-disabled={locked || undefined}
        className={`stage-node ${active ? "is-selected" : ""}`}
        onClick={() => {
          if (!locked) void switchTo(node.node_id);
        }}
      >
        <button
          type="button"
          className="stage-sub__toggle stage-node__name stage-node__select"
          title={node.name}
          aria-current={active ? "true" : undefined}
          aria-disabled={locked || undefined}
          tabIndex={locked ? -1 : undefined}
          onKeyDown={(event) => {
            if (event.key !== "Enter" && event.key !== " ") return;
            event.preventDefault();
            if (!locked) void switchTo(node.node_id);
          }}
        >
          <span className="stage-node__name-text">{node.name}</span>
        </button>
        <span className="stage-node__tail">
          {canRename && configNode !== null ? (
            <button
              type="button"
              className="stage-node__rename"
              onClick={(event) => {
                event.stopPropagation();
                onEditNode?.(configNode);
              }}
            >
              {t("console.subscription.rename")}
            </button>
          ) : null}
          <span
            className={`stage-node__ms${latency === null ? " is-muted" : ""}`}
            title={probe?.error?.message ?? undefined}
          >
            {msText}
          </span>
        </span>
      </div>
    );
  };

  /**
   * 自定义节点标签的内容：订阅子分组在上、手动节点在下。
   * 没有订阅时不出现订阅子分组，只在手动分组标题右侧给「添加订阅」。
   */
  const renderCustomGroups = () => {
    const query = normalizedQuery;
    const matches = (name: string) =>
      query === "" || name.toLocaleLowerCase().includes(query);
    const visibleManual = manualEntries.filter(matchesEntry);
    return (
      <>
        {subscriptions.loadError !== null &&
        subscriptions.list.length === 0 ? (
          <p className="stage-subgroup__notice" role="alert">
            <span>{t("console.subscription.loadFailed")}</span>{" "}
            <button
              type="button"
              className="stage-note__link"
              onClick={() => void subscriptions.reload()}
            >
              {t("console.subscription.retry")}
            </button>
          </p>
        ) : null}
        {subNotice !== null ? (
          <p className="stage-subgroup__notice" role="status">
            {subNotice}
          </p>
        ) : null}
        {subscriptions.list.length > 0 ? (
          <section
            className="stage-subgroup"
            aria-label={t("console.subscription.group")}
          >
            <header className="stage-subgroup__head">
              <h3 className="stage-subgroup__title">
                {t("console.subscription.group")}
              </h3>
              <button
                type="button"
                className="stage-group-head__action stage-group-head__action--add"
                onClick={(event) => {
                  event.currentTarget.focus();
                  openCreateSubscription();
                }}
              >
                {t("console.subscription.add")}
              </button>
            </header>
            {subscriptions.details.map((sub) => {
              const meta = subscriptionMeta(sub);
              const open = !collapsedSubs.has(sub.id);
              const busy = subscriptions.pending === sub.id;
              const detailFailed = subscriptions.failedDetails.has(sub.id);
              const nodes = detailFailed
                ? []
                : sub.nodes.filter((node) => matches(node.name));
              return (
                <div className="stage-sub" key={sub.id}>
                  <div className="stage-sub__head">
                    <button
                      type="button"
                      className="stage-sub__toggle"
                      aria-expanded={open}
                      onClick={() => toggleSubscription(sub.id)}
                    >
                      <span
                        className={`stage-sub__chevron${open ? " is-open" : ""}`}
                        aria-hidden="true"
                      />
                      <span
                        className={`stage-sub__dot is-${meta.tone}`}
                        aria-hidden="true"
                      />
                      <span className="stage-sub__name">{sub.name}</span>
                    </button>
                    <span className="stage-sub__meta" title={meta.title}>
                      {busy ? t("console.subscription.refreshing") : meta.text}
                    </span>
                    <span className="stage-sub__actions">
                      <button
                        type="button"
                        className="stage-group-head__action"
                        disabled={busy}
                        onClick={() => void refreshSubscription(sub.id)}
                      >
                        {busy
                          ? t("console.subscription.refreshing")
                          : t("console.subscription.refresh")}
                      </button>
                      <span className="stage-sub__more-wrap">
                        <button
                          type="button"
                          className="stage-sub__more"
                          aria-label={t("console.subscription.more", {
                            name: sub.name,
                          })}
                          aria-haspopup="menu"
                          aria-expanded={subMenuFor === sub.id}
                          onClick={(event) => {
                            subMenuTriggerRef.current = event.currentTarget;
                            setSubMenuFor((current) =>
                              current === sub.id ? null : sub.id,
                            );
                          }}
                        >
                          ⋯
                        </button>
                        {subMenuFor === sub.id ? (
                          <span className="stage-sub__menu" role="menu">
                            <button
                              type="button"
                              role="menuitem"
                              className="stage-node__menu-item"
                              onClick={() => {
                                subMenuTriggerRef.current?.focus();
                                setSubMenuFor(null);
                                setSubName(sub.name);
                                setSubError(null);
                                setSubDialog({
                                  kind: "rename",
                                  id: sub.id,
                                  name: sub.name,
                                });
                              }}
                            >
                              {t("console.subscription.rename")}
                            </button>
                            <button
                              type="button"
                              role="menuitem"
                              className="stage-node__menu-item"
                              disabled={busy}
                              onClick={() => {
                                setSubMenuFor(null);
                                setSubNotice(null);
                                void subscriptions
                                  .setEnabled(sub.id, !sub.enabled)
                                  .catch((error) =>
                                    setSubNotice(
                                      subscriptionErrorMessage(error),
                                    ),
                                  );
                              }}
                            >
                              {sub.enabled
                                ? t("console.subscription.disable")
                                : t("console.subscription.enable")}
                            </button>
                            <span
                              className="stage-node__menu-sep"
                              role="separator"
                            />
                            <button
                              type="button"
                              role="menuitem"
                              className="stage-node__menu-item stage-node__menu-item--danger"
                              onClick={() => {
                                subMenuTriggerRef.current?.focus();
                                setSubMenuFor(null);
                                setSubError(null);
                                setSubDialog({
                                  kind: "delete",
                                  id: sub.id,
                                  name: sub.name,
                                  count: sub.node_count,
                                });
                              }}
                            >
                              {t("console.subscription.delete")}
                            </button>
                          </span>
                        ) : null}
                      </span>
                    </span>
                  </div>
                  {open ? (
                    detailFailed ? (
                      <p className="stage-group-empty">
                        {t("console.subscription.detailFailed")}
                      </p>
                    ) : nodes.length > 0 ? (
                      <div
                        className="stage-sub__nodes"
                        role="group"
                        aria-label={sub.name}
                      >
                        {nodes.map(renderSubscriptionNode)}
                      </div>
                    ) : (
                      <p className="stage-group-empty">
                        {query !== ""
                          ? t("console.search.empty")
                          : t("console.subscription.empty")}
                      </p>
                    )
                  ) : null}
                </div>
              );
            })}
          </section>
        ) : null}

        <section
          className="stage-subgroup"
          aria-label={t("console.group.manual")}
        >
          <header className="stage-subgroup__head">
            <h3 className="stage-subgroup__title">
              {t("console.group.manual")}
            </h3>
            <span className="stage-subgroup__actions">
              {onAddNode ? (
                <button
                  type="button"
                  className="stage-group-head__action stage-group-head__action--add"
                  onClick={onAddNode}
                >
                  {t("settings.import.title")}
                </button>
              ) : null}
              {subscriptions.list.length === 0 ? (
                <button
                  type="button"
                  className="stage-group-head__action stage-group-head__action--add"
                  onClick={(event) => {
                    event.currentTarget.focus();
                    openCreateSubscription();
                  }}
                >
                  {t("console.subscription.add")}
                </button>
              ) : null}
            </span>
          </header>
          {visibleManual.length > 0 ? (
            <div>
              {visibleManual.map((entry) =>
                renderNode(
                  entry,
                  // 详情失败时 url 节点可能归错组：先不给删除入口，孤儿节点也仍可见。
                  entry.node.source === "url" &&
                    subscriptions.failedDetails.size > 0,
                ),
              )}
            </div>
          ) : query === "" ? (
            <p className="stage-group-empty">
              {t("console.group.empty.custom")}
            </p>
          ) : null}
        </section>
      </>
    );
  };

  return (
    <main className="connection-stage" aria-label={t("console.aria.main")}>
      <div className="connection-stage__col">
        <div className="stage-top">
        {update && update.snapshot.status === "ready" && !update.dismissed ? (
          <UpdateBanner
            version={update.snapshot.version}
            onInstall={update.install}
            onLater={update.dismiss}
          />
        ) : null}
        <div className="stage-hero">
          <section className="stage-band" aria-live="polite">
            <p className="sr-only" role="status">
              {connected
                ? noTraffic
                  ? t("console.srNoTraffic", {
                      cause: noTrafficCause,
                      action: noTrafficAction,
                    })
                  : degraded
                    ? t("console.state.degraded")
                    : t("console.state.connected")
                : stateText}
            </p>
            {connected && !noTraffic ? (
              <span className="state-line">
                <span
                  className={`state-line__label ${degraded ? "is-warn" : ""}`}
                >
                  <span
                    className={`led ${degraded ? "is-warn" : "is-ok"}`}
                    aria-hidden
                  />
                  {degraded
                    ? t("console.state.degraded")
                    : t("console.state.connected")}
                </span>
                {stateNodeLabel}
                {showTimer ? (
                  <span className="timecode num">{formatClock(seconds)}</span>
                ) : null}
              </span>
            ) : (
              <h1 className="state-word">
                <span className={`led ${stateTone}`} aria-hidden />
                {stateText}
              </h1>
            )}
            {connected && !noTraffic ? null : stateNodeLabel}
          </section>

          <button
            type="button"
            className="stage-primary"
            onClick={onPrimary}
            disabled={primaryDisabled}
            aria-label={
              heroKind === "disconnect"
                ? t("console.primary.disconnectAria")
                : heroKind === "connect"
                  ? t("console.primary.connectAria")
                  : heroLabel
            }
          >
            {heroLabel}
          </button>

          {/* 只有连接试用节点才会起算试用（note_trial_connection 只认 seed）；按真正会连的目标判断。 */}
          {!connected &&
          trialState === "available" &&
          (connectTarget?.source === "seed" ||
            (connectTarget === null && trialPreparingVisible)) ? (
            <p className="stage-note">{t("console.trial.firstConnect")}</p>
          ) : null}

          {connectBlocked ? (
            <p className="stage-note">
              {connectTargetDangling
                ? hasUsableNode
                  ? t("console.blocked.danglingHasOther")
                  : t("console.blocked.danglingNoOther")
                : hasUsableNode
                  ? t("console.blocked.expiredHasOther")
                  : t("console.blocked.expiredNoOther")}
            </p>
          ) : null}

          {showStaleConfig ? (
            <p className="stage-note">{t("console.staleConfig")}</p>
          ) : null}

          {failed ? (
            <button
              type="button"
              className="stage-secondary"
              onClick={onStart}
              disabled={!connectTargetUsable}
            >
              {t("console.reconnect")}
            </button>
          ) : null}

          {failed ? (
            <p className="stage-note stage-note--error">
              {failureHeadline(failedAfterConnected)}
              {runtime.last_error ? ` ${errorText(runtime.last_error, "")}` : ""}
              {onReportProblem ? (
                <button
                  type="button"
                  className="stage-note__link"
                  onClick={onReportProblem}
                  disabled={reportBusy}
                >
                  {t("stage.reportProblem")}
                </button>
              ) : null}
            </p>
          ) : noTraffic ? (
            <p className="stage-note">
              {noTrafficCause}
              {noTrafficAction}
              {onReportProblem ? (
                <button
                  type="button"
                  className="stage-note__link"
                  onClick={onReportProblem}
                  disabled={reportBusy}
                >
                  {t("stage.reportProblem")}
                </button>
              ) : null}
            </p>
          ) : null}

          {config && nodes.length > 0 && onSetConnectMode && onSetRoutingMode ? (
            <StageQuickToggles
              connectMode={config.connect_mode}
              routingMode={routingMode}
              connected={connected}
              modeLocked={starting || stopping}
              helperPreparing={helperPreparing}
              onSetConnectMode={onSetConnectMode}
              onSetRoutingMode={onSetRoutingMode}
              onReportProblem={failed || noTraffic ? undefined : onReportProblem}
              reportBusy={reportBusy}
              onAskAi={onAskAi}
            />
          ) : null}

          {balanceRunway &&
          balanceRunway.remainingDays !== null &&
          balanceRunway.remainingDays < BALANCE_RUNWAY_WARN_DAYS ? (
            <button
              type="button"
              className="stage-runway"
              onClick={onOpenAccount}
            >
              {balanceRunway.remainingDays > 0
                ? withMonoDigits(
                    t("console.balanceRunway", {
                      amount: formatUsdCents(balanceRunway.dailyCents),
                      days: balanceRunway.remainingDays,
                    }),
                  )
                : t("console.balanceRunwayEmpty")}
            </button>
          ) : null}
        </div>
        </div>

        <div className="stage-content">
        <div className="stage-nodes">
          {switchError || summary ? (
            <p
              className={`stage-note${switchError ? " stage-note--error" : ""}${
                !switchError && summary ? " stage-note--summary" : ""
              }`}
              role={switchError ? "alert" : undefined}
            >
              {switchError ??
                (summary
                  ? manualProbed || summary.fastestMs === null
                    ? t("console.summary.joined", { count: summary.count })
                    : t("console.summary.fastest", {
                        base: t("console.summary.joined", {
                          count: summary.count,
                        }),
                        ms: Math.round(summary.fastestMs),
                      })
                  : null)}
            </p>
          ) : null}

          {removedNotice ? (
            <p className="stage-note" role="status">
              {removedNotice}
            </p>
          ) : null}

          {communityNotice ? (
            <p className="stage-note" role="status">
              {communityNotice}
            </p>
          ) : null}

          <section className="stage-card" aria-label={t("console.aria.nodes")}>
            <header className="stage-card__head">
              <div className="stage-card__titlerow">
                <h2 className="stage-card__title">{t("console.title.nodes")}</h2>
                <p className="stage-card__sub">
                  {t("console.nodes.count", { count: nodes.length })}
                </p>
                <div className="stage-card__actions">
                  {renderProbeControl(activeNodeIds, activeSource)}
                </div>
              </div>
            </header>

            <div
              className="stage-tabs"
              role="tablist"
              aria-orientation="horizontal"
              aria-label={t("console.sources.aria")}
              onKeyDown={onSourceKeyDown}
            >
              {sourceGroups.map((group) => (
                <button
                  key={group.key}
                  type="button"
                  role="tab"
                  id={`stage-tab-${group.key}`}
                  aria-selected={group.key === activeSource}
                  aria-controls="stage-node-list"
                  tabIndex={group.key === activeSource ? 0 : -1}
                  className={`stage-tabs__tab ${
                    group.key === activeSource ? "is-selected" : ""
                  }`}
                  onClick={() => selectSource(group.key)}
                >
                  {group.key === selectedTabSource ? (
                    <span
                      className="stage-tabs__inuse"
                      role="img"
                      aria-label={
                        connected
                          ? t("console.inUse")
                          : t("console.current.label")
                      }
                    />
                  ) : null}
                  <span className="stage-tabs__label">{group.label}</span>
                  {/* 计数为 0 不显示，避免「0 + 组内 2 行」被读成矛盾。 */}
                  {group.count > 0 ? (
                    <span className="stage-tabs__count num">{group.count}</span>
                  ) : null}
                </button>
              ))}
            </div>

            {searchable ? (
              <div className="stage-search">
                <input
                  type="search"
                  className="stage-search__input"
                  value={nodeQuery}
                  onChange={(event) => setNodeQuery(event.target.value)}
                  placeholder={t("console.search.placeholder")}
                  aria-label={t("console.search.placeholder")}
                />
              </div>
            ) : null}

            {tabProbeNote ? (
              <div className="stage-card__probe-row">{tabProbeNote}</div>
            ) : null}

            {activeSource === "owned" && selfOwnedUnreachable ? (
              <div className="stage-card__probe-row">
                <p className="stage-card__probe-note">
                  {t("console.selfOwnedUnreachable")}
                </p>
              </div>
            ) : null}

            <div
              className="stage-card__nodes"
              id="stage-node-list"
              role="tabpanel"
              aria-labelledby={`stage-tab-${activeSource}`}
              ref={nodeListRef}
            >
              {activeSource === "custom" && bridge !== null
                ? renderCustomGroups()
                : null}

              {activeSource === "owned" && activeGroup ? (
                <>
                  {ownedRowsVisible ? (
                    <div
                      className="stage-node-group"
                      role="group"
                      aria-label={activeGroup.label}
                    >
                      {visibleNodes
                        .filter(({ node }) => node.source !== "seed")
                        .map((entry) => renderNode(entry))}
                      {visiblePending.map(renderPendingNode)}
                    </div>
                  ) : null}

                  {/* Veyl 试用：与自有服务器同栏、单独成组，组头吸顶；不计入 tab 计数。
                      空池兜底与到期（含 Host 还没清池）统一换成到期卡，不列已失效的行；
                      已有自有服务器、或列表还没读回来时不渲染这张卡（showExpiryCard 本身保留，
                      用来抑制试用组复活；后一种情况这一栏由 ownedLookupNote 说明）。 */}
                  {expiryCardVisible ? (
                    <div
                      className="stage-trial-card"
                      role="group"
                      aria-label={t("trial.expired.title")}
                    >
                      <h3 className="stage-trial-card__title">
                        {t("trial.expired.title")}
                      </h3>
                      <p className="stage-trial-card__note">
                        {t("trial.expired.note")}
                      </p>
                      {onNewNode ? (
                        <button
                          type="button"
                          className="stage-note__link stage-trial-card__action"
                          onClick={onNewNode}
                        >
                          {t("trial.expired.newNode")}
                        </button>
                      ) : null}
                    </div>
                  ) : trialGroupVisible ? (
                    <div
                      className="stage-node-group stage-node-group--trial"
                      role="group"
                      aria-label={t("console.group.official")}
                    >
                      <header className="stage-group-head stage-group-head--sticky">
                        <h3 className="stage-group-head__title">
                          {t("console.group.official")}
                        </h3>
                        {trialMeta !== null ? (
                          <span className="stage-group-head__meta">
                            {trialMeta}
                          </span>
                        ) : null}
                      </header>
                      {trialFailedRow}
                      {trialState === "available" && seedEntries.length === 0 ? (
                        trialFlow?.phase === "failed"
                          ? null
                          : trialPreparingRow
                      ) : trialState === "active" && seedEntries.length === 0 ? (
                        trialFlow?.phase === "failed" ? null : (
                          trialPreparingRow ?? (
                            <p className="stage-group-empty">
                              {t("console.trial.preparing")}
                            </p>
                          )
                        )
                      ) : (
                        <>
                          {visibleSeed.map((entry) => renderNode(entry))}
                        </>
                      )}
                      {onNewNode && ownedGuidance ? (
                        <button
                          type="button"
                          className="stage-trial-guide"
                          onClick={onNewNode}
                        >
                          <IconPlus
                            size={14}
                            className="stage-trial-guide__icon"
                          />
                          <span className="stage-trial-guide__text">
                            <span className="stage-trial-guide__label">
                              {t("console.trial.guide")}
                            </span>
                            <span className="stage-trial-guide__sub">
                              {t("console.trial.guideSub")}
                            </span>
                          </span>
                          <IconChevronRight
                            size={14}
                            className="stage-trial-guide__chevron"
                          />
                        </button>
                      ) : null}
                    </div>
                  ) : null}
                </>
              ) : null}

              {activeSource === "custom" &&
              bridge === null &&
              activeGroup &&
              activeRowCount > 0 ? (
                <div
                  className="stage-node-group"
                  role="group"
                  aria-label={activeGroup.label}
                >
                  {visibleNodes.map((entry) => renderNode(entry))}
                  {visiblePending.map(renderPendingNode)}
                </div>
              ) : null}

              {activeSource === "free" ? (
                <div
                  className="stage-node-group stage-node-group--free"
                  role="group"
                  aria-label={t("console.group.community")}
                >
                    <header className="stage-group-head">
                      <h3 className="stage-group-head__title">
                        {t("console.group.community")}
                        {communityConsented ? (
                          <span className="stage-group-head__count">
                            {t("console.group.count", {
                              count: communityCount,
                            })}
                          </span>
                        ) : null}
                      </h3>
                      {communityMeta ? (
                        <span className="stage-group-head__meta">
                          {communityMeta}
                        </span>
                      ) : null}
                      {communityConsented && communityEntries.length > 0 ? (
                        <label className="stage-group-head__filter">
                          <input
                            type="checkbox"
                            checked={onlyReachable}
                            onChange={(event) =>
                              setOnlyReachable(event.target.checked)
                            }
                          />
                          {t("console.community.onlyReachable")}
                        </label>
                      ) : null}
                      {communityConsented && onCommunityRevoke ? (
                        <button
                          type="button"
                          className="stage-group-head__action stage-community-close"
                          disabled={community?.pending != null}
                          onClick={(event) => {
                            event.currentTarget.focus();
                            setRevokeConfirm(true);
                          }}
                        >
                          {t("console.community.close")}
                        </button>
                      ) : null}
                    </header>
                    {communityConsented ? (
                      <p className="stage-community-hint">
                        {t("console.community.riskHint")}
                      </p>
                    ) : null}
                    {revokeConfirm ? (
                      <div
                        ref={revokeConfirmRef}
                        className="stage-node-confirm"
                        role="alertdialog"
                        aria-labelledby="stage-community-close-title"
                        aria-describedby="stage-community-close-body"
                        onMouseDown={(event) => event.stopPropagation()}
                        onKeyDown={(event) => {
                          if (isComposingEvent(event)) return;
                          if (event.key !== "Escape") return;
                          event.preventDefault();
                          setRevokeConfirm(false);
                        }}
                      >
                        <p
                          id="stage-community-close-title"
                          className="stage-node-confirm__title"
                        >
                          {t("console.community.closeTitle")}
                        </p>
                        <p
                          id="stage-community-close-body"
                          className="stage-node-confirm__body"
                        >
                          {t("console.community.closeBody")}
                        </p>
                        <div className="stage-node-confirm__actions">
                          <button
                            type="button"
                            className="btn btn--ghost"
                            disabled={community?.pending === "revoke"}
                            onClick={() => setRevokeConfirm(false)}
                          >
                            {t("common.cancel")}
                          </button>
                          <button
                            type="button"
                            className="btn btn--danger-ghost"
                            disabled={community?.pending === "revoke"}
                            onClick={() => {
                              setRevokeConfirm(false);
                              onCommunityRevoke?.();
                            }}
                          >
                            {community?.pending === "revoke"
                              ? t("console.community.closing")
                              : t("console.community.closeConfirm")}
                          </button>
                        </div>
                      </div>
                    ) : null}
                    {communityConsented && communityRevokeFailed ? (
                      <p className="stage-group-empty" role="alert">
                        {t("console.community.revokeFailed")}
                      </p>
                    ) : null}
                    {!communityConsented ? (
                      <div className="stage-community-gate">
                        <p className="stage-community-gate__text">
                          {t("console.community.warning")}
                        </p>
                        <button
                          type="button"
                          className="btn btn--primary"
                          disabled={
                            community?.pending === "consent" ||
                            !onCommunityConsent
                          }
                          onClick={onCommunityConsent}
                        >
                          {community?.pending === "consent"
                            ? t("console.community.consenting")
                            : t("console.community.ack")}
                        </button>
                      </div>
                    ) : onlyReachable &&
                      communityEntries.length > 0 &&
                      visibleCommunity.length === 0 &&
                      normalizedQuery === "" ? (
                      <p className="stage-group-empty">
                        {t("console.community.onlyReachableEmpty")}
                      </p>
                    ) : community?.lastError != null &&
                      visibleCommunity.length === 0 ? (
                      <p className="stage-group-empty">
                        <span>{t("console.community.offline")}</span>
                        {onCommunityRefresh ? (
                          <button
                            type="button"
                            className="stage-note__link"
                            disabled={community?.pending != null}
                            onClick={onCommunityRefresh}
                          >
                            {t("console.community.retry")}
                          </button>
                        ) : null}
                      </p>
                    ) : communityEntries.length === 0 &&
                      normalizedQuery === "" ? (
                      <p className="stage-group-empty">
                        <span>{t("console.community.empty")}</span>
                        {onCommunityRefresh ? (
                          <button
                            type="button"
                            className="stage-note__link"
                            disabled={community?.pending != null}
                            onClick={onCommunityRefresh}
                          >
                            {t("console.community.refresh")}
                          </button>
                        ) : null}
                      </p>
                    ) : (
                      <div>
                        {visibleCommunity.map((entry) => renderNode(entry))}
                      </div>
                    )}
                  </div>
              ) : null}
            </div>

            {emptyGroup ? (
              <p className="stage-group-empty">
                <span>
                  {emptyGroupText(activeSource === "owned" ? "owned" : "custom")}
                </span>
              </p>
            ) : null}

            {ownedEmptyNote ? (
              <p className="stage-group-empty">
                <span>
                  {installingServerCount > 0
                    ? t("console.owned.preparing")
                    : t("console.owned.empty")}
                </span>
              </p>
            ) : null}

            {ownedLookupNote ? (
              <p className="stage-group-empty" role="status">
                <span>
                  {t(
                    serverLookupFailed
                      ? "console.owned.unread"
                      : "console.owned.loading",
                  )}
                </span>
              </p>
            ) : null}

            {noMatches ? (
              <p className="stage-search__empty">
                <span>{t("console.search.empty")}</span>
                <button
                  type="button"
                  className="stage-note__link"
                  onClick={() => setNodeQuery("")}
                >
                  {t("console.search.clear")}
                </button>
              </p>
            ) : null}

            {confirmFor ? (
              <div
                ref={removeConfirmRef}
                className="stage-node-confirm"
                role="alertdialog"
                aria-labelledby="stage-node-remove-title"
                aria-describedby="stage-node-remove-body"
                onMouseDown={(event) => event.stopPropagation()}
                onKeyDown={(event) => {
                  if (isComposingEvent(event)) return;
                  if (event.key !== "Escape") return;
                  event.preventDefault();
                  closeRemoveConfirm();
                }}
              >
                <p
                  id="stage-node-remove-title"
                  className="stage-node-confirm__title"
                >
                  {t("console.node.removeTitle", { name: confirmFor.name })}
                </p>
                <p
                  id="stage-node-remove-body"
                  className="stage-node-confirm__body"
                >
                  {t("console.node.removeBody")}
                </p>
                {selectedId === confirmFor.id ? (
                  <p className="stage-node-confirm__body">
                    {t("console.node.removeCurrent")}
                  </p>
                ) : null}
                {removeError ? (
                  <p className="stage-node-confirm__error" role="alert">
                    {removeError}
                  </p>
                ) : null}
                <div className="stage-node-confirm__actions">
                  <button
                    type="button"
                    className="btn btn--ghost"
                    disabled={removeBusy}
                    onClick={closeRemoveConfirm}
                  >
                    {t("common.cancel")}
                  </button>
                  <button
                    type="button"
                    className="btn btn--danger-ghost"
                    disabled={removeBusy}
                    onClick={() => void confirmRemove()}
                  >
                    {removeBusy
                      ? t("console.node.removing")
                      : t("console.node.removeConfirm")}
                  </button>
                </div>
              </div>
            ) : null}
            {subDialog !== null ? (
              <div
                className="modal-backdrop modal-backdrop--top"
                onMouseDown={closeSubscriptionDialog}
              >
                <div
                  ref={subDialogRef}
                  className="modal modal--confirm"
                  role="dialog"
                  aria-modal="true"
                  aria-labelledby="stage-sub-dialog-title"
                  onMouseDown={(event) => event.stopPropagation()}
                  onKeyDown={(event) => {
                    if (isComposingEvent(event)) return;
                    if (event.key !== "Escape") return;
                    event.preventDefault();
                    closeSubscriptionDialog();
                  }}
                >
                  <header className="modal__head">
                    <h2 id="stage-sub-dialog-title" className="modal__title">
                      {subDialog.kind === "create"
                        ? t("console.subscription.createTitle")
                        : subDialog.kind === "rename"
                          ? t("console.subscription.renameTitle")
                          : t("console.subscription.deleteTitle", {
                              name: subDialog.name,
                            })}
                    </h2>
                    <button
                      type="button"
                      className="modal__close"
                      aria-label={t("common.close")}
                      disabled={subBusy}
                      onClick={closeSubscriptionDialog}
                    >
                      ×
                    </button>
                  </header>

                  {subDialog.kind === "delete" ? (
                    <p className="confirm__text">
                      {t("console.subscription.deleteBody", {
                        count: subDialog.count,
                      })}
                    </p>
                  ) : (
                    <form
                      className="sub-form"
                      noValidate
                      onSubmit={(event) => {
                        event.preventDefault();
                        if (subDialog.kind === "create") {
                          void submitCreateSubscription();
                        } else {
                          void submitRenameSubscription(subDialog.id);
                        }
                      }}
                    >
                      {subDialog.kind === "create" ? (
                        <div className="sub-form__field">
                          <label htmlFor="stage-sub-url">
                            {t("console.subscription.urlLabel")}
                          </label>
                          <input
                            ref={subUrlInputRef}
                            id="stage-sub-url"
                            type="url"
                            value={subUrl}
                            disabled={subBusy}
                            autoCapitalize="off"
                            autoCorrect="off"
                            spellCheck={false}
                            placeholder={t("console.subscription.urlPlaceholder")}
                            onChange={(event) => setSubUrl(event.target.value)}
                          />
                        </div>
                      ) : null}
                      <div className="sub-form__field">
                        <label htmlFor="stage-sub-name">
                          {subDialog.kind === "create"
                            ? t("console.subscription.nameLabel")
                            : t("console.subscription.renameLabel")}
                        </label>
                        <input
                          ref={subNameInputRef}
                          id="stage-sub-name"
                          value={subName}
                          disabled={subBusy}
                          autoCapitalize="off"
                          autoCorrect="off"
                          spellCheck={false}
                          placeholder={
                            subDialog.kind === "create"
                              ? t("console.subscription.namePlaceholder")
                              : undefined
                          }
                          onChange={(event) => setSubName(event.target.value)}
                        />
                      </div>
                    </form>
                  )}

                  {subError !== null ? (
                    <p className="sub-form__error" role="alert">
                      {subError}
                    </p>
                  ) : null}

                  <div className="confirm__actions">
                    <button
                      ref={subCancelRef}
                      type="button"
                      className="btn btn--ghost"
                      disabled={subBusy}
                      onClick={closeSubscriptionDialog}
                    >
                      {t("common.cancel")}
                    </button>
                    {subDialog.kind === "delete" ? (
                      <button
                        type="button"
                        className="btn btn--danger-ghost"
                        disabled={subBusy}
                        onClick={() =>
                          void confirmDeleteSubscription(subDialog.id)
                        }
                      >
                        {subBusy
                          ? t("console.subscription.deleting")
                          : t("console.subscription.deleteConfirm")}
                      </button>
                    ) : (
                      <button
                        type="button"
                        className="btn btn--primary"
                        disabled={
                          subBusy ||
                          (subDialog.kind === "create" &&
                            subUrl.trim() === "")
                        }
                        onClick={() =>
                          subDialog.kind === "create"
                            ? void submitCreateSubscription()
                            : void submitRenameSubscription(subDialog.id)
                        }
                      >
                        {subBusy
                          ? subDialog.kind === "create"
                            ? t("console.subscription.creating")
                            : t("console.subscription.saving")
                          : subDialog.kind === "create"
                            ? t("console.subscription.createConfirm")
                            : t("console.subscription.renameConfirm")}
                      </button>
                    )}
                  </div>
                </div>
              </div>
            ) : null}
          </section>
        </div>

        <div className="stage-flow">
          {actionCards.map((card) => (
            <section className="action-card" key={card.id} aria-label={card.title}>
              <h3 className="action-card__title">{card.title}</h3>
              {card.detail ? (
                <p className="action-card__detail">{card.detail}</p>
              ) : null}
              <div className="action-card__actions">
                {card.actions.map((action) => (
                  <button
                    key={action.id}
                    type="button"
                    className={
                      action.kind === "primary"
                        ? "btn btn--primary action-card__btn"
                        : "btn btn--ghost action-card__btn"
                    }
                    onClick={() => onActionCardAction?.(action)}
                  >
                    {action.label}
                  </button>
                ))}
              </div>
            </section>
          ))}
        </div>
        </div>
      </div>
    </main>
  );
}
