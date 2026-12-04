import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** 应用自动升级的前端契约：与 Rust 端 app_update_* 命令、app-update-* 事件一一对应。 */
export type AppUpdateStatus =
  | "idle"
  | "checking"
  | "downloading"
  | "ready"
  | "installing"
  | "restart_required"
  | "error";

export type AppUpdateSnapshot = {
  status: AppUpdateStatus;
  /** 当前安装的版本。 */
  currentVersion: string;
  /** 新版本号；没有新版本时为 null。 */
  version: string | null;
  notes: string | null;
  /** 安装包字节数。 */
  size: number | null;
  /** 0–100，仅 downloading 及之后有意义。 */
  percent: number | null;
  /** 仅手动检查失败时非空。 */
  error: string | null;
};

export const EMPTY_UPDATE_SNAPSHOT: AppUpdateSnapshot = {
  status: "idle",
  currentVersion: "",
  version: null,
  notes: null,
  size: null,
  percent: null,
  error: null,
};

export type AppUpdateEvent =
  | { type: "progress"; percent: number | null }
  | { type: "ready"; version: string; notes: string | null; size: number }
  | { type: "failed"; code: string; message: string }
  | { type: "restart_required"; version: string };

const STATUSES: readonly AppUpdateStatus[] = [
  "idle",
  "checking",
  "downloading",
  "ready",
  "installing",
  "restart_required",
  "error",
];

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function readString(...values: unknown[]): string | null {
  for (const value of values) {
    if (typeof value === "string") return value;
  }
  return null;
}

function readNumber(...values: unknown[]): number | null {
  for (const value of values) {
    if (typeof value === "number" && Number.isFinite(value)) return value;
  }
  return null;
}

function clampPercent(value: number): number {
  return Math.min(100, Math.max(0, Math.round(value)));
}

/** 快照解析：字段缺失 / 类型不对一律降级，不抛——界面宁停在不完整的状态上。 */
export function normalizeSnapshot(raw: unknown): AppUpdateSnapshot {
  const record = asRecord(raw);
  if (!record) return { ...EMPTY_UPDATE_SNAPSHOT };
  const status = readString(record.status);
  const percent = readNumber(record.percent);
  const size = readNumber(record.size);
  return {
    status: STATUSES.includes(status as AppUpdateStatus)
      ? (status as AppUpdateStatus)
      : "idle",
    currentVersion: readString(record.currentVersion) ?? "",
    version: readString(record.version),
    notes: readString(record.notes),
    size: size !== null && size > 0 ? size : null,
    percent: percent !== null ? clampPercent(percent) : null,
    error: readString(record.error),
  };
}

export const appUpdateApi = {
  status: async () =>
    normalizeSnapshot(await invoke<unknown>("app_update_status")),
  check: async (manual: boolean) =>
    normalizeSnapshot(await invoke<unknown>("app_update_check", { manual })),
  install: () => invoke<void>("app_update_install"),
};

function parseProgress(raw: unknown): AppUpdateEvent | null {
  const record = asRecord(raw);
  if (!record) return null;
  // percent 缺失 / 类型不对时降级为 null（不确定进度）：事件本身仍要把状态推进到下载中。
  const percent = readNumber(record.percent);
  return {
    type: "progress",
    percent: percent !== null ? clampPercent(percent) : null,
  };
}

function parseReady(raw: unknown): AppUpdateEvent | null {
  const record = asRecord(raw);
  if (!record) return null;
  const version = readString(record.version);
  // 不知道是哪个版本就没法提示「发现新版本 vX」，丢弃这条事件。
  if (!version) return null;
  const size = readNumber(record.size);
  return {
    type: "ready",
    version,
    notes: readString(record.notes),
    size: size !== null && size > 0 ? size : 0,
  };
}

function parseFailed(raw: unknown): AppUpdateEvent | null {
  const record = asRecord(raw);
  if (!record) return null;
  return {
    type: "failed",
    code: readString(record.code) ?? "UNKNOWN",
    message: readString(record.message) ?? "",
  };
}

function parseRestartRequired(raw: unknown): AppUpdateEvent | null {
  const record = asRecord(raw);
  if (!record) return null;
  const version = readString(record.version);
  if (!version) return null;
  return { type: "restart_required", version };
}

/**
 * 事件驱动的快照演进。事件可能先于初始快照到达（快照请求还在路上），用空快照兜底。
 * ready / installing / restart_required 是流程后段，error 是已收敛的失败——落在它们
 * 上面的迟到进度帧直接忽略：进度事件按 100ms 节流，ready 或失败之后仍可能收到
 * 下载期的末帧，否则界面会被拉回「下载中」并停在那里。
 */
export function applyAppUpdateEvent(
  current: AppUpdateSnapshot | null,
  event: AppUpdateEvent,
): AppUpdateSnapshot {
  const base = current ?? EMPTY_UPDATE_SNAPSHOT;
  switch (event.type) {
    case "progress":
      if (
        base.status === "ready" ||
        base.status === "installing" ||
        base.status === "restart_required" ||
        base.status === "error"
      ) {
        return base;
      }
      return { ...base, status: "downloading", percent: event.percent };
    case "ready":
      return {
        ...base,
        status: "ready",
        version: event.version,
        notes: event.notes,
        size: event.size > 0 ? event.size : base.size,
        percent: 100,
        error: null,
      };
    case "failed":
      return { ...base, status: "error", error: event.message };
    case "restart_required":
      return {
        ...base,
        status: "restart_required",
        version: event.version,
        percent: 100,
        error: null,
      };
  }
}

/**
 * 订阅 app-update-* 四个事件；返回取消订阅函数，随时可调、可重复调。
 * 四个订阅各自独立收敛：单个 listen 注册失败不影响其余事件的注销（逐个
 * 保存已成功的 unlisten），注册还没完成时取消，注册完成后再补一次注销。
 */
export function subscribeAppUpdate(
  handler: (event: AppUpdateEvent) => void,
): () => void {
  let disposed = false;
  const stops: Array<() => void> = [];
  const register = (
    name: string,
    parse: (raw: unknown) => AppUpdateEvent | null,
  ) => {
    void listen<unknown>(name, (event) => {
      const parsed = parse(event.payload);
      if (parsed) handler(parsed);
    }).then(
      (stop) => {
        if (disposed) stop();
        else stops.push(stop);
      },
      () => {
        // 单个事件订阅失败不影响其余订阅：另外三个照常工作。
      },
    );
  };
  register("app-update-progress", parseProgress);
  register("app-update-ready", parseReady);
  register("app-update-failed", parseFailed);
  register("app-update-restart-required", parseRestartRequired);
  return () => {
    disposed = true;
    stops.forEach((stop) => stop());
    stops.length = 0;
  };
}
