import { invoke } from "@tauri-apps/api/core";

export type SyncState = "ok" | "failed" | "unauthorized" | "never";
export type KernelCheck = "passed" | "unavailable";
/** 接管方式。system_proxy 走系统代理；tun 走特权 helper。 */
export type ConnectMode = "tun" | "system_proxy";
/** 流量范围。smart 用服务端分流；global 全部走当前节点。 */
export type TrafficScope = "smart" | "global";

export type ProfileSource =
  | { kind: "subscription"; host: string }
  | { kind: "file"; path: string; name?: string };

export type Profile = {
  id: string;
  name: string;
  source: ProfileSource;
  node_count: number;
  last_synced_at: number | null;
  sync_state: SyncState;
  sync_error: string | null;
  created_at: number;
  kernel_check: KernelCheck;
  connect_mode: ConnectMode;
  traffic_scope: TrafficScope;
};

export type NodeBrief = {
  tag: string;
  kind: string;
};

/** 一次节点延迟测试的结果。失败时 delay_ms 为 null。 */
export type NodeDelay = {
  tag: string;
  delay_ms: number | null;
  error: string | null;
};

/** 连接期间的实时速率（字节/秒）与累计字节。 */
export type Traffic = {
  up: number;
  down: number;
  up_total: number;
  down_total: number;
};

export type ProfileDetail = {
  profile: Profile;
  nodes: NodeBrief[];
  source_label: string;
  /** 这套配置是否支持切换智能/全局。 */
  scope_supported: boolean;
};

/** Rust 侧的 AppError 形状：发生了什么 / 为什么 / 现在做什么。 */
export type CommandError = {
  code: string;
  message: string;
  reason: string;
  hint: string;
};

export function isCommandError(value: unknown): value is CommandError {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Partial<CommandError>;
  return typeof candidate.code === "string" && typeof candidate.message === "string";
}

export async function toCommandError(value: unknown): Promise<CommandError> {
  if (isCommandError(value)) return value;
  // invoke 抛字符串时也归一化，界面只需要一种形状。
  const message = value instanceof Error ? value.message : String(value);
  return { code: "INTERNAL", message, reason: "", hint: "" };
}

export const api = {
  list: () => invoke<Profile[]>("profiles_list"),
  active: () => invoke<string | null>("profiles_active"),
  select: (id: string) => invoke<void>("profile_select", { id }),
  importUrl: (url: string) => invoke<Profile>("profile_import_url", { url }),
  /** 这条链接是否已经导入过；是就返回那条配置，让界面先问一句。 */
  findDuplicateUrl: (url: string) =>
    invoke<Profile | null>("profile_find_duplicate_url", { url }),
  importFile: (path: string) => invoke<Profile>("profile_import_file", { path }),
  /** 这份文件是否已经导入过；是就返回那条配置，让界面先问一句。 */
  findDuplicateFile: (path: string) =>
    invoke<Profile | null>("profile_find_duplicate_file", { path }),
  refresh: (id: string) => invoke<Profile>("profile_refresh", { id }),
  rename: (id: string, name: string) =>
    invoke<Profile>("profile_rename", { id, name }),
  remove: (id: string) => invoke<void>("profile_remove", { id }),
  detail: (id: string) => invoke<ProfileDetail>("profile_detail", { id }),
  setTrafficScope: (id: string, scope: TrafficScope) =>
    invoke<ConnectionSnapshot>("profile_set_traffic_scope", { id, scope }),
  setConnectMode: (id: string, mode: ConnectMode) =>
    invoke<ConnectionSnapshot>("profile_set_connect_mode", { id, mode }),
  testNodes: (id: string) => invoke<NodeDelay[]>("nodes_test", { id }),
};

export type ConnectionState =
  | { state: "idle" }
  | { state: "connecting"; config_id: string }
  | { state: "connected"; config_id: string; pid: number; since?: string; node: string | null }
  | { state: "disconnecting" }
  | { state: "failed"; code: string; message: string; reason: string; hint: string };

export type ConnectionSnapshot = ConnectionState & {
  uptime_seconds: number | null;
  /** 用户选中的节点；未连接时也有，界面据此高亮。 */
  selected_node?: string | null;
  /** system proxy 模式下的本机代理地址。 */
  proxy_endpoint?: string | null;
};

export const connectionApi = {
  connect: (id: string) => invoke<ConnectionSnapshot>("connect", { id }),
  disconnect: () => invoke<ConnectionSnapshot>("disconnect"),
  status: () => invoke<ConnectionSnapshot>("connection_status"),
  switchNode: (tag: string) => invoke<ConnectionSnapshot>("switch_node", { tag }),
};

export type LogSource = "app" | "helper" | "singbox";

export type LogFile = {
  source: LogSource;
  name: string;
  size: number;
  modified: number;
};

export type SettingsInfo = {
  version: string;
  identifier: string;
  autostart: boolean;
  auto_connect: boolean;
  helper_status:
    | "enabled"
    | "requires_approval"
    | "not_registered"
    | "not_found"
    | "unsupported";
  data_dir: string;
  app_logs_dir: string;
  helper_logs_dir: string;
};

export const settingsApi = {
  get: () => invoke<SettingsInfo>("settings_get"),
  setAutostart: (enabled: boolean) =>
    invoke<void>("settings_set_autostart", { enabled }),
  setAutoConnect: (enabled: boolean) =>
    invoke<void>("settings_set_auto_connect", { enabled }),
  openLoginItems: () => invoke<void>("settings_open_login_items"),
  logs: () => invoke<LogFile[]>("logs_list"),
  tail: (source: LogSource, name: string, lines?: number) =>
    invoke<string[]>("logs_tail", { source, name, lines }),
  openLogFolder: (source: LogSource) =>
    invoke<void>("logs_open_folder", { source }),
};
