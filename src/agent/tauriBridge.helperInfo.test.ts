import { beforeEach, describe, expect, it, vi } from "vitest";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));

import { TauriAgentBridge } from "./tauriBridge";

beforeEach(() => {
  invoke.mockReset();
});

const READINESS_VALUES = [
  "none",
  "approval",
  "install",
  "update",
  "restart",
  "reinstall",
  "unregistered",
  "unsupported",
];

describe("tun_helper_info 的 readiness", () => {
  it.each(READINESS_VALUES)("合法值 %s 原样保留", async (readiness) => {
    invoke.mockResolvedValueOnce({
      state: "running",
      registration: "enabled",
      readiness,
    });
    const info = await new TauriAgentBridge().tunHelperInfo();
    expect(info.readiness).toBe(readiness);
  });

  it("旧 Host 缺字段：readiness 保持 undefined，不默认成 unsupported", async () => {
    invoke.mockResolvedValueOnce({ state: "running", registration: "enabled" });
    const info = await new TauriAgentBridge().tunHelperInfo();
    expect(info.readiness).toBeUndefined();
  });

  it("未知取值：按缺失处理，readiness 为 undefined", async () => {
    invoke.mockResolvedValueOnce({
      state: "running",
      registration: "enabled",
      readiness: "approval_pending",
    });
    const info = await new TauriAgentBridge().tunHelperInfo();
    expect(info.readiness).toBeUndefined();
  });
});
