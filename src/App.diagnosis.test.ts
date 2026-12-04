/** @vitest-environment jsdom */
import { describe, expect, it } from "vitest";
import type { TunHelperInfo } from "./agent/bridge";
import { helperDiagnosisState } from "./App";

function info(overrides: Partial<TunHelperInfo> = {}): TunHelperInfo {
  return {
    runningBuild: null,
    helperVersion: null,
    expectedBuild: "2026.11.1",
    stale: false,
    state: "not_running",
    needsAdminRestart: false,
    registration: "enabled",
    ...overrides,
  };
}

describe("诊断的 helperState 优先 readiness", () => {
  it.each(["approval", "install", "update", "reinstall", "unregistered"] as const)(
    "%s 判 blocked（即使进程在跑）",
    (readiness) => {
      expect(helperDiagnosisState(info({ state: "running", readiness }))).toBe(
        "blocked",
      );
    },
  );

  it("none 判 ok（即使进程没跑）", () => {
    expect(
      helperDiagnosisState(info({ state: "not_running", readiness: "none" })),
    ).toBe("ok");
  });

  it("restart 不判 blocked：连接会尝试启动它", () => {
    expect(
      helperDiagnosisState(info({ state: "not_running", readiness: "restart" })),
    ).toBe("ok");
  });

  it("Windows readiness=approval 判 blocked", () => {
    expect(
      helperDiagnosisState(
        info({ state: "not_running", registration: "unsupported", readiness: "approval" }),
      ),
    ).toBe("blocked");
  });

  it("旧 Host 缺 readiness：沿用运行态判断", () => {
    expect(helperDiagnosisState(info({ state: "running" }))).toBe("ok");
    expect(helperDiagnosisState(info({ state: "not_running" }))).toBe("blocked");
    expect(helperDiagnosisState(info({ state: "unknown" }))).toBe("unknown");
  });

  it("unsupported：沿用运行态判断", () => {
    expect(
      helperDiagnosisState(info({ state: "running", readiness: "unsupported" })),
    ).toBe("ok");
    expect(
      helperDiagnosisState(info({ state: "not_running", readiness: "unsupported" })),
    ).toBe("blocked");
  });
});
