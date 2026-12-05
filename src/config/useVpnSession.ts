import { useCallback, useEffect, useRef, useState } from "react";
import type {
  AgentBridge,
  ConfigCreateInput,
  NodeAttachInput,
  OsPlatform,
  TunHelperInfo,
  TunHelperReadiness,
} from "../agent/bridge";
import { toBridgeError } from "../agent/errors";
import { cachedPlatform, rememberPlatform } from "../agent/platform";
import { errorText } from "../i18n/errorText";
import { t as translate } from "../i18n";
import { AGENT_EVENTS } from "../agent/protocol";
import type {
  ConfigDetail,
  ConfigSummary,
  NodeSummary,
  RuntimeSnapshot,
} from "../agent/protocol";
import { createMockConfig, MOCK_CONFIG_STORAGE_KEY, rememberMockNode, resolveMockNodes, summarizeConfig } from "./model";
import { createRuntimeAuthority, runtimePhase } from "./runtimeAuthority";
import type { RuntimeAuthority } from "./runtimeAuthority";
import { uiLog } from "../log/uiLog";
import { deleteConfigWithDisconnect, shouldDisconnectOnDelete, withoutConfig } from "./deleteConfig";

export type VpnConnectionState = "idle" | "starting" | "connected" | "stopping";

export interface ActionResult {
  ok: boolean;
  activated?: boolean;
  /** 新建配置的 id（createConfig 成功时给）：已连接场景要先切过去再启动。 */
  configId?: string;
  message?: string;
  /** 这次 start 真的把运行时连上了（不是重入、取消或被作废的空返回）。 */
  connected?: boolean;
  /** 这次 stop 真的把运行时断开了（不是重入或失败的返回）。 */
  stopped?: boolean;
  /** 后端 `details.reason`；界面需要按原因分支时用，不解析 message。 */
  reason?: string;
  /** 后台组件就绪结论（`helper_requires_approval` 时）：界面据此选「安装」或「更新」文案。 */
  readiness?: TunHelperReadiness;
}

export interface ProbeResult {
  ok: boolean;
  latencyMs: number | null;
  message?: string;
  /** 命令成功但节点不可达；命令本身失败时为 false。 */
  unreachable: boolean;
}

export interface VpnSession {
  configs: ConfigSummary[];
  activeConfigId: string | null;
  activeConfig: ConfigDetail | null;
  connection: VpnConnectionState;
  connectedConfigId: string | null;
  /** 正在启动的那套配置；starting 期间取，其余状态为 null。 */
  startingConfigId: string | null;
  loading: boolean;
  error: string | null;
  /** 重新读取配置列表与详情；左栏错误态就地重试用。 */
  reload: () => void;
  /**
   * 服务端快照对账：连接态与快照分叉时以快照为准修正。
   *
   * 与事件路径（`runtime-state-changed` 自带快照）不同，这里**不**按
   * 「快照时刻早于本地标记就丢弃」：`runtime_status` 是刚读到的服务端事实，
   * `last_transition_at` 是连接的起始时刻，不是数据新旧。典型用途是
   * 「界面已断开、内核其实在跑」与「界面已连接、内核已被外部停掉」的对账。
   * 在途的 start / stop 结果仍然优先。
   */
  reconcile: (snapshot: RuntimeSnapshot) => void;
  /** 后端还没实现命令时，界面不再让用户点到必然失败的按钮。 */
  nodeSwitchAvailable: boolean;
  nodeProbeAvailable: boolean;
  /** 连接「全部流量」前正在更新后台组件：系统即将请求一次授权。 */
  preparingHelper: boolean;
  /** 正在查后台组件状态（还没开始连接），遮罩据此说明当前阶段。 */
  checkingHelper: boolean;
  createConfig: (input: ConfigCreateInput) => Promise<ActionResult>;
  /** 把已存在的节点绑进全局配置；池子为空时由 Host 懒创建。 */
  attachNodes: (input: NodeAttachInput) => Promise<ActionResult>;
  /** 只改名字；成功后左栏就地更新，不整表重载。 */
  renameConfig: (configId: string, name: string) => Promise<ActionResult>;
  /** @deprecated 全局单配置后 UI 不再删除配置；保留实现只为兼容旧测试。 */
  deleteConfig: (configId: string) => Promise<ActionResult>;
  /** @deprecated 全局单配置后不再切换配置；保留实现只为兼容旧测试。 */
  selectConfig: (configId: string) => Promise<ActionResult>;
  switchNode: (nodeId: string, configId?: string) => Promise<ActionResult>;
  start: () => Promise<ActionResult>;
  stop: () => Promise<ActionResult>;
  probe: (nodeId: string) => Promise<ProbeResult>;
}

interface MockStore {
  configs: ConfigDetail[];
  activeId: string | null;
}

// demo：浏览器里没有种子包，config_create(source=seed) 用这两个节点顶替。
const MOCK_FREE_NODES: NodeSummary[] = [
  {
    node_id: "mock_free_tokyo_01",
    name: "东京 01",
    server: "203.0.113.10",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "seed",
    created_at: 0,
  },
  {
    node_id: "mock_free_singapore_01",
    name: "新加坡 01",
    server: "203.0.113.11",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "seed",
    created_at: 0,
  },
];

const MOCK_STORAGE_KEY = MOCK_CONFIG_STORAGE_KEY;

function readMock(): MockStore {
  try {
    const raw = localStorage.getItem(MOCK_STORAGE_KEY);
    if (!raw) return { configs: [], activeId: null };
    const parsed = JSON.parse(raw) as Partial<MockStore>;
    if (!Array.isArray(parsed.configs)) return { configs: [], activeId: null };
    const configs = parsed.configs.filter(
      (config): config is ConfigDetail =>
        Boolean(config) && typeof config.config_id === "string" && Array.isArray(config.nodes),
    );
    const activeId = configs.some((config) => config.config_id === parsed.activeId)
      ? parsed.activeId ?? null
      : configs[0]?.config_id ?? null;
    return { configs, activeId };
  } catch {
    return { configs: [], activeId: null };
  }
}

function toConnectionState(state: RuntimeSnapshot["state"]): VpnConnectionState {
  return runtimePhase(state);
}

function actionMessage(error: unknown, fallback: string): string {
  return errorText(error, fallback);
}

function actionReason(error: unknown): string | undefined {
  const reason = toBridgeError(error).details?.reason;
  return typeof reason === "string" ? reason : undefined;
}

/** 全局单配置相关错误码的人话；后端 message 优先。 */
function attachMessage(error: unknown): string {
  const bridgeError = toBridgeError(error);
  const reason =
    typeof bridgeError.details?.reason === "string"
      ? bridgeError.details.reason
      : null;
  if (reason === "source_required") return translate("vpn.error.sourceRequired");
  if (reason === "source_and_node_ids_conflict") {
    return translate("vpn.error.sourceConflict");
  }
  if (reason === "invalid_source") return translate("vpn.error.invalidSource");
  if (reason === "not_global_config") return translate("vpn.error.notGlobalConfig");
  if (reason === "switch_in_progress") {
    return translate("vpn.error.switchInProgress");
  }
  return errorText(error, translate("vpn.error.addFailed"));
}

/** Tauri 对未注册命令的报错形如 `Command node_probe not found`。 */
function isMissingCommand(error: unknown): boolean {
  const message = toBridgeError(error).message;
  return /unknown command/i.test(message) || /command\s+\S+\s+not\s+found/i.test(message);
}

/** Windows：已安装的服务是否过期（二进制旧或客户端哈希钉住失配）。 */
async function serviceUpdateRequired(bridge: AgentBridge): Promise<boolean> {
  try {
    const status = await bridge.tunServiceStatus();
    return status.installed && status.stale;
  } catch {
    // 旧 Host 没有这条命令：按「不确定」放行，由真实连接报错。
    return false;
  }
}

/**
 * 连接「全部流量」前的后台组件预检。
 *
 * - `updateRequired`：服务过期（二进制旧 / 客户端哈希钉住失配）。服务端会
 *   直接断开哈希不符的客户端，拿旧服务去连必然失败——**不发起连接**，转成
 *   既有的「更新组件」引导（提权重装服务后自动重连）。
 * - `needsAdmin`：只决定遮罩文案（系统即将弹一次授权），不影响连接。
 *
 * 新 Host 的 `readiness` 是唯一结论；旧 Host 缺该字段时按平台回落：
 * Windows 查服务三态，与 `helperAwaitingApproval` 同源。
 */
async function helperPreflight(
  bridge: AgentBridge,
): Promise<{ needsAdmin: boolean; updateRequired: boolean }> {
  let info: TunHelperInfo | null = null;
  try {
    info = await bridge.tunHelperInfo();
  } catch {
    info = null;
  }
  // 文件校验失败只能重装，授权帮不上忙，不要许诺一个不会出现的弹窗。
  const needsAdmin =
    info !== null && info.needsAdminRestart && info.state !== "file_invalid";
  if (info?.readiness === "update") {
    return { needsAdmin, updateRequired: true };
  }
  if (info?.readiness !== undefined) {
    return { needsAdmin, updateRequired: false };
  }
  let platform: OsPlatform | null = cachedPlatform(bridge) ?? null;
  if (platform === null) {
    try {
      platform = await bridge.osPlatform();
      rememberPlatform(bridge, platform);
    } catch {
      // 取不到平台（旧 Host 没有这条命令）：按 macOS 的既有判断继续。
      platform = null;
    }
  }
  if (platform !== "windows") {
    return { needsAdmin, updateRequired: false };
  }
  return { needsAdmin, updateRequired: await serviceUpdateRequired(bridge) };
}

/** 没有更细的 reason 时，权限类错误码按「这次没授权」处理。 */
function isHelperAdminFailure(error: unknown): boolean {
  return ["AUTH_DENIED", "PERMISSION_DENIED", "USER_CANCELLED", "CANCELLED"].includes(
    toBridgeError(error).code,
  );
}

/**
 * `helper_missing` 只在一种情况下值得引导：
 * 新 Host 的 readiness 为 approval / install / update（能靠用户动作修好）；
 * 旧 Host 没有 readiness 时回落到平台判断：macOS 是后台助手已注册、等批准，
 * Windows 是后台服务未安装或未运行，需要管理员权限装一次。
 * 读不到状态按否处理；文件校验失败只能重装，也不弹授权引导。
 */
export async function helperAwaitingApproval(bridge: AgentBridge): Promise<boolean> {
  let info: TunHelperInfo | null = null;
  try {
    info = await bridge.tunHelperInfo();
  } catch {
    info = null;
  }
  // 新 Host 用 readiness 收敛判断；只有缺失（旧 Host）时才去问平台。
  if (info?.readiness !== undefined) {
    const guide =
      info.readiness === "approval" ||
      info.readiness === "install" ||
      info.readiness === "update";
    uiLog(
      "debug",
      `helper_missing readiness=${info.readiness} decision=${guide ? "guide" : "error"}`,
      "tun-service",
    );
    return guide;
  }
  let platform: string | null = null;
  try {
    platform = await bridge.osPlatform();
  } catch {
    // 取不到平台（旧 Host 没有这条命令）：按 macOS 的旧判断继续，别把引导丢掉。
    platform = null;
  }
  try {
    if (platform === "windows") {
      const status = await bridge.tunServiceStatus();
      // stale：静默升级只跑了旧卸载器，服务仍是旧二进制，需要重装替换。
      const guide = !status.installed || !status.running || status.stale;
      uiLog(
        "debug",
        `helper_missing platform=windows installed=${status.installed} running=${status.running} stale=${status.stale} decision=${guide ? "guide" : "error"}`,
        "tun-service",
      );
      return guide;
    }
    if (info === null) {
      // 命令不存在或读取失败：不再重查第二次。
      uiLog(
        "debug",
        `helper_missing platform=${platform ?? "unknown"} decision=error query_failed`,
        "tun-service",
      );
      return false;
    }
    const guide =
      info.registration === "requires_approval" && info.state !== "file_invalid";
    uiLog(
      "debug",
      `helper_missing platform=${platform ?? "unknown"} registration=${info.registration} state=${info.state} decision=${guide ? "guide" : "error"}`,
      "tun-service",
    );
    return guide;
  } catch {
    uiLog(
      "debug",
      `helper_missing platform=${platform ?? "unknown"} decision=error query_failed`,
      "tun-service",
    );
    return false;
  }
}

/**
 * 读后台助手的就绪结论；返回 null 只表示「旧 Host 缺该字段」或「查询失败」，
 * 不代表 unsupported。下一批用它做轮询时不要把 null 当成不支持。
 */
export async function helperReadiness(
  bridge: AgentBridge,
): Promise<TunHelperReadiness | null> {
  try {
    const info = await bridge.tunHelperInfo();
    return info.readiness ?? null;
  } catch {
    return null;
  }
}

/**
 * 权限类失败按 reason 决定怎么引导。
 * `settings`：去系统设置允许后台助手，界面弹引导，不用 toast；
 * `retry`：只是这次没授权，普通提示再试一次。
 * 新 reason 由后端给出后在这里加一行，不改下面的分支。
 * 缺组件、装不上、未打包的调试进程都不是「点允许」能解决的，不要加进来。
 */
type HelperPermissionOutcome = "settings" | "retry";

const HELPER_PERMISSION_REASONS: Record<string, HelperPermissionOutcome> = {
  tun_denied: "settings",
  // helper_missing 不能静态映射：连失败后再查一次注册状态，只有「等批准」才走引导。
  helper_requires_approval: "settings",
  helper_admin_cancelled: "retry",
};

function helperPermissionOutcome(
  reason: string | undefined,
): HelperPermissionOutcome | null {
  return reason === undefined ? null : HELPER_PERMISSION_REASONS[reason] ?? null;
}

export function isHelperPermissionReason(reason: string | undefined): boolean {
  return helperPermissionOutcome(reason) === "settings";
}

/**
 * 等浏览器把 React 这次更新画到屏幕上。
 * 系统弹窗会一直阻塞到用户处理完；如果先发请求，用户看到的就只有一个
 * 不知道是谁弹的密码框。窗口被切走时 rAF 可能停住，用 50ms 兜底，
 * 不能因为等一帧把连接挂起。
 */
function nextPaint(): Promise<void> {
  return new Promise((resolve) => {
    let settled = false;
    const done = () => {
      if (settled) return;
      settled = true;
      window.clearTimeout(timer);
      resolve();
    };
    const timer = window.setTimeout(done, 50);
    if (typeof requestAnimationFrame === "function") {
      requestAnimationFrame(done);
    } else {
      done();
    }
  });
}

/**
 * 配置与连接状态。默认走真实命令；`mock` 只在 VITE_MOCK=1（或浏览器里的
 * mock 通道）时启用，供离线 mock 与测试用。
 */
export function useVpnSession(
  bridge: AgentBridge,
  mock: boolean,
  authority?: RuntimeAuthority,
): VpnSession {
  const [configs, setConfigs] = useState<ConfigSummary[]>([]);
  const [activeConfigId, setActiveConfigId] = useState<string | null>(null);
  const [activeConfig, setActiveConfig] = useState<ConfigDetail | null>(null);
  const [connection, setConnection] = useState<VpnConnectionState>("idle");
  const [connectedConfigId, setConnectedConfigId] = useState<string | null>(null);
  const [startingConfigId, setStartingConfigId] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [nodeSwitchAvailable, setNodeSwitchAvailable] = useState(true);
  const [nodeProbeAvailable, setNodeProbeAvailable] = useState(true);
  const [preparingHelper, setPreparingHelper] = useState(false);
  const [checkingHelper, setCheckingHelper] = useState(false);

  const mockStore = useRef<MockStore>({ configs: [], activeId: null });
  const timer = useRef<number | null>(null);
  const pendingConfigIdRef = useRef<string | null>(null);
  const disposed = useRef(false);
  // 同一帧里的第二次点击等不到按钮禁用，这里直接挡住重入。
  // 但目标是另一套配置时允许接管：用户在启动 A 的过程中点了「连接 B」。
  const startingRef = useRef(false);
  const startingTargetRef = useRef<string | null>(null);
  // start / stop 各推进一个序号：start 每次 await 回来先确认自己还是有效的。
  const startSeqRef = useRef(0);
  const cancelSeqRef = useRef(0);
  const stopSeqRef = useRef(0);
  // 断开命令返回前，迟到的 online 事件不能把连接态推回已连接。
  const stopPendingRef = useRef(false);
  // 已知的运行时状态与时刻：状态事件、stop()/start() 的本地结果共同维护。
  // 快照比它旧、或状态类别不同时只当陈旧数据，不覆盖连接态。
  // App 会传入与它共用的一份，避免两个实例的时钟分叉。
  const runtimeAuthority = useRef(authority ?? createRuntimeAuthority());

  const clearTimer = () => {
    if (timer.current !== null) {
      window.clearTimeout(timer.current);
      timer.current = null;
    }
  };

  useEffect(() => clearTimer, []);

  const applySnapshot = useCallback(
    (snap: RuntimeSnapshot | null, options: { identity?: boolean } = {}) => {
      const identity = options.identity ?? true;
      if (!snap) {
        setConnection("idle");
        setConnectedConfigId(null);
        setStartingConfigId(null);
        return;
      }
      const online = snap.state === "running" || snap.state === "degraded";
      setConnection(toConnectionState(snap.state));
      if (identity) setConnectedConfigId(online ? snap.config_id : null);
      // starting / restarting 期间快照可能还不带 config_id：保留本地 start 记下的那套。
      setStartingConfigId((current) =>
        snap.state === "starting" || snap.state === "restarting"
          ? (snap.config_id ?? current)
          : null,
      );
    },
    [],
  );

  /**
   * 对账入口：服务端快照说了算。
   *
   * 绕过 `runtimeAuthority.acceptsSnapshot` 的「快照时刻早于本地标记就丢弃」：
   * 那个判断防的是断开收尾时的滞后 running 快照，而 `runtime_status` 是刚读到
   * 的服务端事实（TUN 的快照时刻就是连接起始时刻，可以很旧）。在途动作仍优先：
   * 断开返回前不接在线快照，连接流程结束前不接离线快照。
   */
  const reconcile = useCallback(
    (snap: RuntimeSnapshot) => {
      const online = snap.state === "running" || snap.state === "degraded";
      if (stopPendingRef.current && online) return;
      if (startingRef.current && !online) return;
      runtimeAuthority.current.markSnapshot(snap);
      applySnapshot(snap);
    },
    [applySnapshot],
  );

  const applyMock = useCallback(
    (store: MockStore) => {
      setConfigs(store.configs.map((config) => summarizeConfig(config, store.activeId)));
      setActiveConfigId(store.activeId);
      const active =
        store.configs.find((config) => config.config_id === store.activeId) ?? null;
      setActiveConfig(active);
      // 浏览器 mock 没有配置库：把节点登记给 mock 桥，批量测速才有东西可测。
      if (mock) {
        (
          bridge as AgentBridge & {
            registerProbeNodes?: (configId: string | null, nodeIds: string[]) => void;
          }
        ).registerProbeNodes?.(
          active?.config_id ?? null,
          active?.nodes.map((node) => node.node_id) ?? [],
        );
      }
    },
    [bridge, mock],
  );

  const commitMock = useCallback(
    (store: MockStore) => {
      mockStore.current = store;
      try {
        localStorage.setItem(MOCK_STORAGE_KEY, JSON.stringify(store));
      } catch {
        // 存不了就只在本次会话里保留。
      }
      applyMock(store);
    },
    [applyMock],
  );

  const refreshReal = useCallback(async () => {
    try {
      const list = await bridge.configList();
      if (disposed.current) return;
      setConfigs(list.configs);
      setActiveConfigId(list.active_config_id);

      let detail: ConfigDetail | null = null;
      if (list.active_config_id) {
        try {
          detail = await bridge.configDetail(list.active_config_id);
        } catch {
          if (!disposed.current) setError(translate("vpn.error.detailFailed"));
        }
      }
      if (disposed.current) return;
      setActiveConfig(detail);

      const snap = await bridge.getRuntimeSnapshot();
      if (!disposed.current) {
        const authority = runtimeAuthority.current;
        if (authority.current() === null) {
          // 首次挂载、还没收到任何状态事件：快照就是起点。
          if (snap) authority.markSnapshot(snap);
          else authority.markLocal("idle", 0);
          applySnapshot(snap);
        } else if (snap && authority.acceptsSnapshot(snap)) {
          authority.markSnapshot(snap);
          applySnapshot(snap);
        }
      }
      if (detail !== null || list.active_config_id === null) setError(null);
    } catch (err) {
      if (!disposed.current) setError(actionMessage(err, translate("vpn.error.loadConfig")));
    }
  }, [bridge, applySnapshot]);

  useEffect(() => {
    disposed.current = false;
    setLoading(true);
    if (mock) {
      const store = readMock();
      mockStore.current = store;
      applyMock(store);
      setLoading(false);
      return () => {
        disposed.current = true;
      };
    }

    void refreshReal().finally(() => {
      if (!disposed.current) setLoading(false);
    });
    return () => {
      disposed.current = true;
    };
  }, [mock, refreshReal, applyMock]);

  // 左栏「重新读取」：和首次加载走同一条路径。
  const reload = useCallback(() => {
    if (mock) {
      const store = readMock();
      mockStore.current = store;
      applyMock(store);
      // 当前节点被移除后活动配置已经没有可连的节点：演示里的连接态跟着落回未连接。
      const active = store.configs.find(
        (config) => config.config_id === store.activeId,
      );
      if (
        connectedConfigId !== null &&
        connectedConfigId === store.activeId &&
        !active?.current_node_id
      ) {
        clearTimer();
        pendingConfigIdRef.current = null;
        setConnection("idle");
        setConnectedConfigId(null);
        setStartingConfigId(null);
      }
      return;
    }
    setLoading(true);
    setError(null);
    void refreshReal().finally(() => {
      if (!disposed.current) setLoading(false);
    });
  }, [mock, applyMock, refreshReal, connectedConfigId]);

  useEffect(() => {
    if (mock) return;
    return bridge.subscribe((event) => {
      if (event.name === AGENT_EVENTS.runtimeStateChanged) {
        if (
          stopPendingRef.current &&
          (event.payload.to === "running" || event.payload.to === "degraded")
        ) {
          // 断开还没结束：迟到的在线事件以 stop 的结果为准。
          return;
        }
        // 状态事件自带完整快照，直接落；不再拉 runtime_status（events.md §4.1）。
        // 比已知状态旧的事件（Tauri 不保证跨 emit 顺序）由共享权威判断丢弃。
        const fresh = runtimeAuthority.current.isNewer(event.payload);
        if (!runtimeAuthority.current.acceptEvent(event.payload)) return;
        applySnapshot(event.payload.snapshot, { identity: fresh });
        return;
      }
      if (event.name === AGENT_EVENTS.layoutUpdated) {
        // 事件带全量布局，不重拉 config_detail；只认当前配置、只认更新的 revision。
        const { config_id, revision, layout } = event.payload;
        setActiveConfig((current) => {
          if (!current || current.config_id !== config_id) return current;
          const known = current.layout_revision ?? 0;
          if (!Number.isFinite(revision) || revision <= known) return current;
          return { ...current, layout: layout ?? null, layout_revision: revision };
        });
        return;
      }
      if (event.name === AGENT_EVENTS.myServerRenamed) {
        // 改名事件只带一个节点名：就地替换，不重拉配置。
        const { local_node_id, name } = event.payload;
        if (local_node_id) {
          setActiveConfig((current) => {
            if (!current?.nodes?.some((n) => n.node_id === local_node_id)) {
              return current;
            }
            return {
              ...current,
              nodes: current.nodes.map((n) =>
                n.node_id === local_node_id ? { ...n, name } : n,
              ),
            };
          });
        }
        return;
      }
      if (
        event.name === AGENT_EVENTS.configChanged ||
        event.name === AGENT_EVENTS.nodeListChanged ||
        event.name === AGENT_EVENTS.nodeSwitched
      ) {
        void refreshReal();
      }
    });
  }, [bridge, mock, applySnapshot, refreshReal]);

  const createConfig = async (input: ConfigCreateInput): Promise<ActionResult> => {
    if (mock) {
      // demo：浏览器里没有种子包，source=seed 用两个固定的免费节点顶替。
      const nodeIds =
        input.source === "seed" && !input.nodeIds?.length
          ? [MOCK_FREE_NODES[0], MOCK_FREE_NODES[1]].map((node) => {
              rememberMockNode(node);
              return node.node_id;
            })
          : input.nodeIds;
      const detail = createMockConfig(input.name, input.connectMode, {
        routingMode: input.routingMode,
        nodeIds,
        source: input.source,
      });
      const store = mockStore.current;
      const connected = connection === "connected" || connection === "starting";
      const activate = !connected || store.activeId === null;
      commitMock({
        configs: [...store.configs, detail],
        activeId: activate ? detail.config_id : store.activeId,
      });
      return { ok: true, activated: activate, configId: detail.config_id };
    }

    try {
      const created = await bridge.configCreate(input);
      await refreshReal();
      return { ok: true, activated: created.is_active, configId: created.config_id };
    } catch (err) {
      // 全新安装时种子里还没有节点：先刷新一次种子再重试，避免「新建配置」直接撞墙。
      if (toBridgeError(err).details?.reason === "seed_unavailable") {
        try {
          await bridge.defaultProfileRefresh();
          const created = await bridge.configCreate(input);
          await refreshReal();
          return { ok: true, activated: created.is_active, configId: created.config_id };
        } catch (retryErr) {
          return {
            ok: false,
            message: actionMessage(retryErr, translate("vpn.error.createConfig")),
            reason: actionReason(retryErr),
          };
        }
      }
      return {
        ok: false,
        message: actionMessage(err, translate("vpn.error.createConfig")),
        reason: actionReason(err),
      };
    }
  };

  const attachNodes = async (input: NodeAttachInput): Promise<ActionResult> => {
    if (mock) {
      const store = mockStore.current;
      let configs = [...store.configs];
      let activeId = store.activeId;
      let target = activeId
        ? configs.find((config) => config.config_id === activeId) ?? null
        : null;
      if (!target) target = configs[0] ?? null;
      // 全局单配置：池子为空时按契约懒创建默认行。
      if (!target) {
        target = createMockConfig("默认配置", "system_proxy", {
          routingMode: "direct",
        });
        configs = [...configs, target];
        activeId = target.config_id;
      }
      let ids: string[];
      if (input.source === "seed") {
        MOCK_FREE_NODES.forEach(rememberMockNode);
        ids = MOCK_FREE_NODES.map((node) => node.node_id);
      } else if (input.nodeIds?.length) {
        ids = input.nodeIds;
      } else {
        return {
          ok: false,
          message: translate("vpn.error.sourceRequired"),
          reason: "source_required",
        };
      }
      const existing = new Set(target.nodes.map((node) => node.node_id));
      const added = resolveMockNodes(ids.filter((id) => !existing.has(id)));
      const next: ConfigDetail = {
        ...target,
        nodes: [...target.nodes, ...added],
        node_count: target.nodes.length + added.length,
        // attach 不改当前节点，等用户连接或显式切节点。
        current_node_id: target.current_node_id,
        updated_at: Date.now(),
      };
      configs = configs.map((config) =>
        config.config_id === next.config_id ? next : config,
      );
      commitMock({ configs, activeId });
      return { ok: true, configId: next.config_id, activated: true };
    }

    try {
      const attached = await bridge.nodeAttach(input);
      await refreshReal();
      return { ok: true, configId: attached.config_id, activated: true };
    } catch (err) {
      // 全新安装时种子里还没有节点：先刷新一次种子再重试。
      if (actionReason(err) === "seed_unavailable") {
        try {
          await bridge.defaultProfileRefresh();
          const retried = await bridge.nodeAttach(input);
          await refreshReal();
          return { ok: true, configId: retried.config_id, activated: true };
        } catch (retryErr) {
          return {
            ok: false,
            message: attachMessage(retryErr),
            reason: actionReason(retryErr),
          };
        }
      }
      return {
        ok: false,
        message: attachMessage(err),
        reason: actionReason(err),
      };
    }
  };

  const selectConfig = async (configId: string): Promise<ActionResult> => {
    if (mock) {
      const store = mockStore.current;
      if (store.activeId === configId) return { ok: true };
      if (!store.configs.some((config) => config.config_id === configId)) {
        return { ok: false, message: translate("vpn.error.configGone") };
      }
      // 只换 active：模拟「连接保持原样」，断开只发生在下次启动。
      commitMock({ ...store, activeId: configId });
      return { ok: true };
    }

    try {
      await bridge.configActivate(configId);
      await refreshReal();
      return { ok: true };
    } catch (err) {
      return { ok: false, message: actionMessage(err, translate("vpn.error.switchConfig")) };
    }
  };

  const switchNode = async (nodeId: string, configId?: string): Promise<ActionResult> => {
    if (mock) {
      const store = mockStore.current;
      const targetId = configId ?? store.activeId;
      if (!targetId) return { ok: false, message: translate("vpn.error.noConfig") };
      commitMock({
        ...store,
        configs: store.configs.map((config) =>
          config.config_id === targetId
            ? { ...config, current_node_id: nodeId }
            : config,
        ),
      });
      return { ok: true };
    }

    const targetConfigId = configId ?? activeConfigId;
    if (!targetConfigId)
      return { ok: false, message: translate("vpn.error.noConfig") };
    try {
      await bridge.nodeSwitch(targetConfigId, nodeId);
      await refreshReal();
      return { ok: true };
    } catch (err) {
      await refreshReal();
      if (isMissingCommand(err)) {
        setNodeSwitchAvailable(false);
        return { ok: false, message: translate("vpn.error.nodeSwitchUnsupported") };
      }
      const reason = actionReason(err);
      if (reason === "config_launching") {
        const another = startingConfigId !== null && startingConfigId !== activeConfigId;
        return {
          ok: false,
          message: another
            ? translate("vpn.error.otherConfigConnecting")
            : translate("vpn.error.thisConfigConnecting"),
          reason,
        };
      }
      if (reason === "config_not_running") {
        // 连的是另一套：节点属于这套配置，等这套连上才能热切换。
        return {
          ok: false,
          message: translate("vpn.error.otherConnected"),
          reason,
        };
      }
      return { ok: false, message: actionMessage(err, translate("vpn.error.switchNode")) };
    }
  };

  const start = async (): Promise<ActionResult> => {
    if (!activeConfigId)
      return { ok: false, message: translate("vpn.error.noConfig") };
    if (!activeConfig || activeConfig.node_count === 0) {
      return { ok: false, message: translate("vpn.error.noNodes") };
    }
    // 同一意图的重复触发：首次还在跑，这里按成功返回，调用方不会弹错误。
    // 首次失败时自己会报错，重复这次不再重复报。
    if (startingRef.current && startingTargetRef.current === activeConfigId) {
      return { ok: true };
    }
    startingRef.current = true;
    startingTargetRef.current = activeConfigId;
    const startSeq = ++startSeqRef.current;
    const cancelSeq = cancelSeqRef.current;
    // 新一轮 start 接管：还没结束的 stop 不要再把界面按已断开收尾。
    stopSeqRef.current += 1;
    stopPendingRef.current = false;
    // 新一轮 start 或 stop 都会让这次 start 作废。
    const stale = () =>
      startSeqRef.current !== startSeq || cancelSeqRef.current !== cancelSeq;

    // 先把「点到了」画出来：下面查后台组件可能卡十秒以上，这段界面必须有反应。
    setConnection("starting");
    setConnectedConfigId(null);
    setStartingConfigId(activeConfigId);
    // 还没开始连，先查后台组件：遮罩要说明是检查阶段，不能拿残留的健康快照
    // 显示成「正在建立连接」或「正在确认出口」。
    const willCheckHelper = !mock && activeConfig.connect_mode === "tun";
    if (willCheckHelper) setCheckingHelper(true);

    try {
      if (mock) {
        clearTimer();
        const configId = activeConfigId;
        pendingConfigIdRef.current = configId;
        // 同时驱动 mock 运行时的状态事件，让面板按真实事件流更新。
        void bridge.runtimeStart(configId).catch(() => undefined);
        timer.current = window.setTimeout(() => {
          timer.current = null;
          pendingConfigIdRef.current = null;
          setConnection("connected");
          // startingConfigId 留给运行时事件收尾：mock 的 running 事件稍后才到，
          // 先清掉会让过渡态短暂说不清「正在连接的是哪套」。
          setConnectedConfigId(configId);
        }, 700);
        return { ok: true };
      }

      // 接管全部流量先查后台组件：服务过期（含客户端哈希钉住失配）时
      // 不发起连接，直接进入既有的「更新组件」引导（提权重装后自动重连）。
      // 旧组件需要一次管理员授权时只决定遮罩文案，不影响连接本身。
      let needsAdmin = false;
      if (willCheckHelper) {
        const preflight = await helperPreflight(bridge);
        // 查询期间被取消：不发起连接，状态由 stop() 负责收尾。
        if (stale()) return { ok: true };
        setCheckingHelper(false);
        if (preflight.updateRequired) {
          uiLog(
            "debug",
            "connect preflight: helper update required, skip runtimeStart",
            "tun-service",
          );
          // 什么都没连：把点按后的「连接中」收回到空闲，交给界面弹引导。
          setConnection((current) => (current === "starting" ? "idle" : current));
          setStartingConfigId(null);
          return { ok: false, reason: "helper_requires_approval", readiness: "update" };
        }
        needsAdmin = preflight.needsAdmin;
      }
      if (needsAdmin) {
        setPreparingHelper(true);
        // 系统弹窗会一直阻塞到用户处理完；先让这一句画出来，再发请求。
        await nextPaint();
        if (stale()) return { ok: true };
      }

      const started = await bridge.runtimeStart(activeConfigId);
      if (startSeqRef.current !== startSeq) {
        // 已被新一轮 start 接管：运行时交给新一轮处理，不能把它停掉。
        return { ok: true };
      }
      if (cancelSeqRef.current !== cancelSeq) {
        // runtimeStart 已经发出去了才被取消：补一次 stop，别留下跑着的运行时。
        await bridge.runtimeStop().catch(() => undefined);
        await refreshReal();
        return { ok: true };
      }
      await refreshReal();
      if (stale()) return { ok: true };
      // 后端幂等命中（同一套正在启动）：返回的是 starting 快照，不能当成已连接。
      if (started?.state === "starting" || started?.state === "restarting") {
        setConnection("starting");
        setStartingConfigId(started.config_id ?? activeConfigId);
        setConnectedConfigId(null);
        return { ok: true };
      }
      // runtimeStart 返回成功就是连上了。刷新快照可能晚一拍（甚至拿不到），
      // 不能再拿它的结果否定这次成功，否则界面会停在未连接。
      runtimeAuthority.current.markLocal("running");
      setConnection("connected");
      setStartingConfigId(null);
      setConnectedConfigId(activeConfigId);
      return { ok: true, connected: true };
    } catch (err) {
      // 主动取消或已被新一轮接管：不报错、也不改连接状态。
      if (stale()) return { ok: true };
      await refreshReal();
      setConnection((current) => (current === "starting" ? "idle" : current));
      setStartingConfigId(null);
      const reason = actionReason(err);
      // 后端把这代 start 作废（断开 / 换配置抢先）：静默收尾，不弹错误。
      if (reason === "cancelled") return { ok: true };
      // Windows 服务端拒绝哈希不符的客户端时直接断开、不回包：客户端只能看到
      // 管道中断（tun_start_failed / timeout）。失败后重查服务状态，过期就转成
      // 更新引导——这是「哈希拒绝」到可操作提示的映射，不让用户对着通用错误重试。
      if (
        willCheckHelper &&
        (reason === "tun_start_failed" || reason === "timeout") &&
        (await serviceUpdateRequired(bridge))
      ) {
        if (stale()) return { ok: true };
        uiLog(
          "debug",
          "connect failure: helper stale, route to update guide",
          "tun-service",
        );
        return { ok: false, reason: "helper_requires_approval", readiness: "update" };
      }
      // helper_missing 原本只给一行错误；只有注册确实在等批准时才切成引导路径。
      if (reason === "helper_missing" && (await helperAwaitingApproval(bridge))) {
        if (stale()) return { ok: true };
        return { ok: false, reason: "helper_requires_approval" };
      }
      const permission = helperPermissionOutcome(reason);
      if (permission === "settings") {
        // 需要用户去系统里允许后台助手：交给调用方弹引导，不用 toast。
        return { ok: false, reason };
      }
      if (permission === "retry" || isHelperAdminFailure(err)) {
        return {
          ok: false,
          message: translate("vpn.error.noPermission"),
          reason,
        };
      }
      return { ok: false, message: actionMessage(err, translate("vpn.error.startFailed")), reason };
    } finally {
      if (startSeqRef.current === startSeq) {
        startingRef.current = false;
        startingTargetRef.current = null;
        setCheckingHelper(false);
        setPreparingHelper(false);
      }
    }
  };

  const stop = async (): Promise<ActionResult> => {
    // 取消还在进行的 start：它后续 await 回来会发现序号失效，不再往下走。
    cancelSeqRef.current += 1;
    startingRef.current = false;
    startingTargetRef.current = null;
    setCheckingHelper(false);
    setPreparingHelper(false);
    const stopSeq = ++stopSeqRef.current;
    const wasConnected = connection === "connected";
    const wasConfigId = connectedConfigId;
    stopPendingRef.current = true;
    setStartingConfigId(null);

    if (mock) {
      clearTimer();
      pendingConfigIdRef.current = null;
      setConnection("stopping");
      void bridge.runtimeStop().catch(() => undefined);
      timer.current = window.setTimeout(() => {
        timer.current = null;
        stopPendingRef.current = false;
        setConnection("idle");
        setConnectedConfigId(null);
      }, 400);
      return { ok: true };
    }

    setConnection("stopping");
    try {
      await bridge.runtimeStop();
      await refreshReal();
      // 被新一轮 start 接管：停止结果不能覆盖新一轮。
      if (stopSeqRef.current !== stopSeq) return { ok: true };
      stopPendingRef.current = false;
      runtimeAuthority.current.markLocal("idle");
      // runtimeStop 成功就是断开了。快照可能还停在 running，不能让它否定这次结果。
      setConnection("idle");
      setConnectedConfigId(null);
      return { ok: true, stopped: true };
    } catch (err) {
      // 被接管时静默让位；否则断开失败必须保持原状态并报错。
      if (stopSeqRef.current !== stopSeq) return { ok: true };
      await refreshReal();
      stopPendingRef.current = false;
      runtimeAuthority.current.markLocal(wasConnected ? "running" : "idle");
      setConnection(wasConnected ? "connected" : "idle");
      setConnectedConfigId(wasConnected ? wasConfigId : null);
      return { ok: false, message: actionMessage(err, translate("vpn.error.stopFailed")) };
    }
  };

  const renameConfig = async (
    configId: string,
    name: string,
  ): Promise<ActionResult> => {
    if (mock) {
      const store = mockStore.current;
      if (!store.configs.some((config) => config.config_id === configId)) {
        return { ok: true };
      }
      commitMock({
        ...store,
        configs: store.configs.map((config) =>
          config.config_id === configId ? { ...config, name } : config,
        ),
      });
      return { ok: true };
    }

    try {
      const detail = await bridge.configUpdate({ configId, name });
      setConfigs((current) =>
        current.map((config) =>
          config.config_id === configId ? { ...config, name: detail.name } : config,
        ),
      );
      setActiveConfig((current) =>
        current && current.config_id === configId
          ? { ...current, name: detail.name }
          : current,
      );
      return { ok: true };
    } catch (err) {
      return { ok: false, message: actionMessage(err, translate("vpn.error.renameFailed")) };
    }
  };

  const deleteConfig = async (configId: string): Promise<ActionResult> => {
    if (mock) {
      const store = mockStore.current;
      if (!store.configs.some((config) => config.config_id === configId)) {
        return { ok: true };
      }
      if (
        shouldDisconnectOnDelete({
          configId,
          connectedConfigId,
          pendingConfigId: pendingConfigIdRef.current,
        })
      ) {
        clearTimer();
        pendingConfigIdRef.current = null;
        setConnection("idle");
        setConnectedConfigId(null);
      }
      const next = withoutConfig(store.configs, store.activeId, configId);
      commitMock({ configs: next.configs, activeId: next.activeId });
      return { ok: true };
    }

    return deleteConfigWithDisconnect({
      configId,
      connectedConfigId,
      disconnect: stop,
      remove: async () => {
        const result = await bridge.configDelete(configId);
        setActiveConfigId(result.active_config_id);
        if (result.active_config_id === null) setActiveConfig(null);
        await refreshReal();
        return result;
      },
    });
  };

  const probe = async (nodeId: string): Promise<ProbeResult> => {
    if (mock) {
      await new Promise((resolve) => window.setTimeout(resolve, 600));
      const node = activeConfig?.nodes.find((item) => item.node_id === nodeId);
      return { ok: true, latencyMs: 32 + ((node?.port ?? 80) % 41), unreachable: false };
    }

    try {
      const result = await bridge.nodeProbe(nodeId);
      return {
        ok: result.reachable === true,
        latencyMs: result.latency_ms,
        message: result.error?.message,
        // untested（null）两边都不算：既不是可用，也不是连不上。
        unreachable: result.reachable === false,
      };
    } catch (err) {
      if (isMissingCommand(err)) {
        setNodeProbeAvailable(false);
        return {
          ok: false,
          latencyMs: null,
          message: translate("vpn.error.probeUnsupported"),
          unreachable: false,
        };
      }
      return {
        ok: false,
        latencyMs: null,
        message: actionMessage(err, translate("vpn.error.probeFailed")),
        unreachable: false,
      };
    }
  };

  return {
    configs,
    activeConfigId,
    activeConfig,
    connection,
    connectedConfigId,
    startingConfigId,
    loading,
    error,
    reload,
    reconcile,
    nodeSwitchAvailable,
    nodeProbeAvailable,
    preparingHelper,
    checkingHelper,
    createConfig,
    attachNodes,
    renameConfig,
    deleteConfig,
    selectConfig,
    switchNode,
    start,
    stop,
    probe,
  };
}
