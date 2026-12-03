export type SyncState = "ok" | "failed" | "unauthorized" | "never";
export type TrafficScope = "smart" | "global";

/**
 * 与 profiles.json 的存储模型同形（client-apps-technical §6.1）。
 * `source` 含令牌，不下发到前端；Android 只有 TUN，没有接管方式字段。
 */
export type Profile = {
  id: string;
  name: string;
  node_count: number;
  last_synced_at: number | null;
  sync_state: SyncState;
  sync_error: string | null;
  created_at: number;
  /** 用户选过的节点 tag；随配置持久化，未连接也要保留。 */
  selected_node: string | null;
  /** 与 PC 同名；Android 主页提供智能 / 全局控件。 */
  traffic_scope: TrafficScope;
};

/** 节点展示名由 Rust 对地址型 tag 打码后下发；UI 不自行截断或改写。 */
export type TunnelNode = {
  /** 可直接传给 switch_node 的 tag。 */
  id: string;
  name: string;
};

export type SpeedEntryState =
  | "untested"
  | "testing"
  | "ok"
  | "unavailable"
  | "timeout"
  | "failed";

/** 测速结果只活在内存里，按 profile 缓存。 */
export type SpeedEntry = {
  state: SpeedEntryState;
  delayMs: number | null;
  error: CommandError | null;
  testedAt: number | null;
};

export type SpeedProgress = { done: number; total: number };

/** Rust 侧的 AppError 形状：发生了什么 / 为什么 / 现在做什么。 */
export type CommandError = {
  code: string;
  message: string;
  reason: string;
  hint: string;
};

export function isCommandError(value: unknown): value is {
  code: string;
  message: string;
  reason?: string;
  hint?: string;
} {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.code === "string" &&
    typeof candidate.message === "string" &&
    (candidate.reason === undefined ||
      typeof candidate.reason === "string") &&
    (candidate.hint === undefined || typeof candidate.hint === "string")
  );
}

export type ConnectionPhase =
  | "idle"
  | "connecting"
  | "connected"
  | "disconnecting"
  | "failed";

/** connecting 的子状态：首次授权 / 启动隧道期间出现。 */
export type ConnectionSubstate =
  | "requesting_permission"
  | "starting_service";

/**
 * 与 Rust / Kotlin 的边界类型，字段名对齐 android-technical §6 的
 * `connection-changed` 事件载荷（camelCase）。`since` 是 ISO 字符串，
 * UI 用 Date.parse 计算时长；`node` 为展示名、可能为空。
 * `error` 只在 failed 或切换回退时出现。
 */
export type ConnectionSnapshot = {
  state: ConnectionPhase;
  substate?: ConnectionSubstate;
  profileId: string | null;
  node: string | null;
  since: string | null;
  error: CommandError | null;
};

/** 导入已完成、但随后选中失败时，两者要分开提示。 */
export type ImportResult = {
  profile: Profile;
  selectError: CommandError | null;
};
