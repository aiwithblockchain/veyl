import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "../agent/bridge";
import type { AppUpdateEvent, AppUpdateSnapshot, AppUpdateStatus } from "./types";
import { EMPTY_UPDATE_SNAPSHOT } from "./types";

export interface AppUpdateClient {
  status(): Promise<AppUpdateSnapshot>;
  check(manual: boolean): Promise<AppUpdateSnapshot>;
  install(): Promise<void>;
  /** 订阅 `app-update-*` 事件；返回取消订阅函数。 */
  subscribe(handler: (event: AppUpdateEvent) => void): () => void;
}

const STATUSES: readonly AppUpdateStatus[] = [
  "idle",
  "checking",
  "downloading",
  "ready",
  "installing",
  "error",
];

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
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

/** 后端字段一律 camelCase；snake_case 只作兼容兜底，不改变契约。 */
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
    currentVersion:
      readString(record.currentVersion, record.current_version) ?? "",
    version: readString(record.version),
    notes: readString(record.notes),
    size: size !== null && size > 0 ? size : null,
    percent:
      percent !== null
        ? Math.min(100, Math.max(0, Math.round(percent)))
        : null,
    error: readString(record.error),
  };
}

function parseProgress(raw: unknown): AppUpdateEvent | null {
  const record = asRecord(raw);
  if (!record) return null;
  // percent 为 null 是合法值：没有 Content-Length 时按不确定进度展示，不能丢掉这条事件。
  const rawPercent = record.percent;
  const percent =
    typeof rawPercent === "number" && Number.isFinite(rawPercent)
      ? Math.min(100, Math.max(0, Math.round(rawPercent)))
      : null;
  return {
    type: "progress",
    percent,
    downloaded: readNumber(record.downloaded) ?? 0,
    total: readNumber(record.total) ?? 0,
  };
}

function parseReady(raw: unknown): AppUpdateEvent | null {
  const record = asRecord(raw);
  if (!record) return null;
  const version = readString(record.version);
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
    manual: record.manual === true,
  };
}

const tauriClient: AppUpdateClient = {
  async status() {
    return normalizeSnapshot(await invoke<unknown>("app_update_status"));
  },
  async check(manual) {
    return normalizeSnapshot(
      await invoke<unknown>("app_update_check", { manual }),
    );
  },
  async install() {
    await invoke<unknown>("app_update_install");
  },
  subscribe(handler) {
    let disposed = false;
    let unlisten: Array<() => void> = [];
    void Promise.all([
      listen<unknown>("app-update-progress", (event) => {
        const parsed = parseProgress(event.payload);
        if (parsed) handler(parsed);
      }),
      listen<unknown>("app-update-ready", (event) => {
        const parsed = parseReady(event.payload);
        if (parsed) handler(parsed);
      }),
      listen<unknown>("app-update-failed", (event) => {
        const parsed = parseFailed(event.payload);
        if (parsed) handler(parsed);
      }),
    ]).then((stops) => {
      if (disposed) stops.forEach((stop) => stop());
      else unlisten = stops;
    });
    return () => {
      disposed = true;
      unlisten.forEach((stop) => stop());
      unlisten = [];
    };
  },
};

/**
 * 浏览器预览用的 mock。默认什么都不做；用 localStorage 选场景：
 *   veyl.mock.update = "ready" | "downloading" | "installing" | "error"
 * 验收完记得删掉这个键。
 */
const MOCK_KEY = "veyl.mock.update";
const MOCK_VERSION = "1.2.0";
const MOCK_SIZE = 68_000_000;

type MockScenario = "ready" | "downloading" | "installing" | "error" | null;

function mockScenario(): MockScenario {
  try {
    const value =
      typeof localStorage === "undefined" ? null : localStorage.getItem(MOCK_KEY);
    return value === "ready" ||
      value === "downloading" ||
      value === "installing" ||
      value === "error"
      ? value
      : null;
  } catch {
    return null;
  }
}

function mockSnapshot(scenario: MockScenario, percent: number | null): AppUpdateSnapshot {
  if (scenario === "ready") {
    return {
      status: "ready",
      currentVersion: "1.1.0",
      version: MOCK_VERSION,
      notes: null,
      size: MOCK_SIZE,
      percent: 100,
      error: null,
    };
  }
  if (scenario === "downloading") {
    return {
      status: "downloading",
      currentVersion: "1.1.0",
      version: MOCK_VERSION,
      notes: null,
      size: MOCK_SIZE,
      percent,
      error: null,
    };
  }
  if (scenario === "installing") {
    return {
      status: "installing",
      currentVersion: "1.1.0",
      version: MOCK_VERSION,
      notes: null,
      size: MOCK_SIZE,
      percent: 100,
      error: null,
    };
  }
  return {
    ...EMPTY_UPDATE_SNAPSHOT,
    currentVersion: "1.1.0",
    version: scenario === "error" ? MOCK_VERSION : null,
  };
}

class MockUpdateClient implements AppUpdateClient {
  private readonly listeners = new Set<(event: AppUpdateEvent) => void>();

  async status() {
    const scenario = mockScenario();
    return mockSnapshot(scenario, scenario === "downloading" ? 42 : null);
  }

  async check(manual: boolean) {
    if (mockScenario() === "error") {
      // 与真命令一致：失败用 error 快照返回，只有 IPC 真的失败才抛错。
      return {
        ...EMPTY_UPDATE_SNAPSHOT,
        status: manual ? ("error" as const) : ("idle" as const),
        currentVersion: "1.1.0",
        version: MOCK_VERSION,
        error: manual ? "签名校验失败，更新已丢弃。" : null,
      };
    }
    void manual;
    return this.status();
  }

  async install() {
    // mock 里没有真正的安装与重启：点完就停在这里，验收以界面状态为准。
  }

  subscribe(handler: (event: AppUpdateEvent) => void) {
    this.listeners.add(handler);
    return () => {
      this.listeners.delete(handler);
    };
  }
}

let client: AppUpdateClient | null = null;

/** 单例：Tauri 窗口里走命令 + 事件，浏览器预览里走 mock。 */
export function getAppUpdateClient(): AppUpdateClient {
  if (!client) {
    client = isTauri() ? tauriClient : new MockUpdateClient();
  }
  return client;
}
