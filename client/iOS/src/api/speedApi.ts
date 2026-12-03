import { invoke } from "@tauri-apps/api/core";

import { zh } from "../i18n/zh";
import type { CommandError, SpeedEntry } from "../types";

export type RawSpeedResult = {
  tag?: string;
  state?: string;
  delayMs?: number | null;
  error?: string | null;
  testedAt?: number | null;
};

export const speedApi = {
  test: (profileId: string, tags: string[]) =>
    invoke<RawSpeedResult[]>("speed_test", { profileId, tags }),
};

type SpeedCode = "TIMEOUT" | "UNREACHABLE" | "URLTEST_FAILED" | "NOT_READY";

function parseCode(error: string): SpeedCode | null {
  const value = error.toUpperCase();
  if (value.includes("TIMEOUT") || value.includes("超时")) return "TIMEOUT";
  if (value.includes("UNREACHABLE") || value.includes("不可用")) {
    return "UNREACHABLE";
  }
  if (
    value.includes("URLTEST_FAILED") ||
    value.includes("测速失败")
  ) {
    return "URLTEST_FAILED";
  }
  if (value.includes("NOT_READY") || value.includes("连接后可测")) {
    return "NOT_READY";
  }
  return null;
}

function errorEntry(code: string, message: string): CommandError {
  // 原始码只留在 code 里供排查，界面只读 message。
  return { code, message, reason: "", hint: "" };
}

/**
 * 后端 SpeedState 只有 ok / unreachable / untested，具体原因在 error 里。
 * 错误码优先于 state：unreachable+TIMEOUT 显示超时，untested+URLTEST_FAILED
 * 显示测速失败；原始码不上屏。
 */
export function normalizeSpeedResult(raw: RawSpeedResult): SpeedEntry {
  const testedAt =
    typeof raw.testedAt === "number" ? raw.testedAt : null;
  const rawError = typeof raw.error === "string" ? raw.error.trim() : "";
  const code = rawError === "" ? null : parseCode(rawError);
  const state =
    typeof raw.state === "string" ? raw.state.toLowerCase() : "";
  const delayOk =
    typeof raw.delayMs === "number" && raw.delayMs > 0;
  const delay = delayOk ? (raw.delayMs as number) : null;

  if (code === "TIMEOUT") {
    return {
      state: "timeout",
      delayMs: null,
      error: errorEntry(rawError || "TIMEOUT", zh.speed.timeoutError),
      testedAt,
    };
  }
  if (code === "UNREACHABLE") {
    return {
      state: "unavailable",
      delayMs: null,
      error: errorEntry(
        rawError || "UNREACHABLE",
        zh.speed.unavailableError,
      ),
      testedAt,
    };
  }
  if (code === "URLTEST_FAILED") {
    return {
      state: "failed",
      delayMs: null,
      error: errorEntry(rawError || "URLTEST_FAILED", zh.speed.failed),
      testedAt,
    };
  }
  if (code === "NOT_READY") {
    return { state: "untested", delayMs: null, error: null, testedAt };
  }

  if (state === "ok") {
    if (delayOk) {
      return { state: "ok", delayMs: delay, error: null, testedAt };
    }
    // ok 但没有有效延迟：按失败显示，不造假 0 或「良好」。
    return {
      state: "failed",
      delayMs: null,
      error: errorEntry("SPEED_INVALID", zh.speed.invalidResult),
      testedAt,
    };
  }
  if (state === "unreachable") {
    return {
      state: "unavailable",
      delayMs: null,
      error: errorEntry("UNREACHABLE", zh.speed.unavailableError),
      testedAt,
    };
  }
  if (state === "untested") {
    return { state: "untested", delayMs: null, error: null, testedAt };
  }
  if (state === "timeout") {
    return {
      state: "timeout",
      delayMs: null,
      error: errorEntry("TIMEOUT", zh.speed.timeoutError),
      testedAt,
    };
  }
  if (state === "failed") {
    return {
      state: "failed",
      delayMs: null,
      error: errorEntry("URLTEST_FAILED", zh.speed.failed),
      testedAt,
    };
  }
  return {
    state: "failed",
    delayMs: null,
    error: errorEntry("SPEED_FAILED", zh.speed.failed),
    testedAt,
  };
}
