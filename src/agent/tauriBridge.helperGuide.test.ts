import { beforeEach, describe, expect, it, vi } from "vitest";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));

import { AGENT_EVENTS, APP_EVENT_NAMES } from "./protocol";
import { TauriAgentBridge } from "./tauriBridge";

beforeEach(() => {
  invoke.mockReset();
});

describe("helper_guide_cancel（commands.md §7.42）", () => {
  it("命令名与 camelCase 的 requestId 参数", async () => {
    invoke.mockResolvedValueOnce({ ok: true });
    const bridge = new TauriAgentBridge();
    await bridge.helperGuideCancel("guide_1");
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("helper_guide_cancel", {
      requestId: "guide_1",
    });
  });
});

describe("后台助手引导事件已纳入订阅范围", () => {
  it("requested / settled 都在 APP_EVENT_NAMES 里", () => {
    expect(APP_EVENT_NAMES).toContain(AGENT_EVENTS.helperGuideRequested);
    expect(APP_EVENT_NAMES).toContain(AGENT_EVENTS.helperGuideSettled);
  });
});
