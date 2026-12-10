import { describe, expect, it } from "vitest";
import { emptyRuntimeView } from "../agent/bridge";
import {
  dataPlaneDown,
  nodeReachable,
  nodeUnreachable,
  DATA_PLANE_FRESH_MS,
} from "./dataPlane";

const NOW = Date.parse("2026-11-12T08:00:00.000Z");

function runtime(over: {
  state?: "running" | "degraded" | "idle";
  data_plane?: boolean;
  checkedAt?: string;
} = {}) {
  const view = emptyRuntimeView();
  return {
    ...view,
    state: over.state ?? "running",
    health: {
      ...view.health,
      data_plane: over.data_plane ?? false,
      checked_at: over.checkedAt ?? new Date(NOW - 1_000).toISOString(),
    },
  };
}

describe("dataPlaneDown", () => {
  it("running 且探测失败、快照新鲜时成立", () => {
    expect(dataPlaneDown(runtime(), NOW)).toBe(true);
  });

  it("快照超过 30 秒即视为未知，不再停留在这个结论上", () => {
    const stale = new Date(NOW - DATA_PLANE_FRESH_MS - 1).toISOString();
    expect(dataPlaneDown(runtime({ checkedAt: stale }), NOW)).toBe(false);
  });

  it("degraded 不进这个状态，交给「连接不稳定」", () => {
    expect(dataPlaneDown(runtime({ state: "degraded" }), NOW)).toBe(false);
  });

  it("探测恢复正常就不成立", () => {
    expect(dataPlaneDown(runtime({ data_plane: true }), NOW)).toBe(false);
  });

  it("checked_at 读不出来时按未知处理", () => {
    expect(dataPlaneDown(runtime({ checkedAt: "" }), NOW)).toBe(false);
  });
});

/** 给基线快照补 node_reachable；undefined 表示旧后端缺字段（整键删除）。 */
function withReachability(
  view: ReturnType<typeof runtime>,
  value: boolean | null | undefined,
) {
  if (value === undefined) {
    const health = { ...view.health };
    delete health.node_reachable;
    return { ...view, health };
  }
  return {
    ...view,
    health: { ...view.health, node_reachable: value },
  };
}

describe("nodeUnreachable / nodeReachable", () => {
  it("归因 false 时只有 nodeUnreachable 成立", () => {
    const view = withReachability(runtime(), false);
    expect(nodeUnreachable(view, NOW)).toBe(true);
    expect(nodeReachable(view, NOW)).toBe(false);
  });

  it("归因 true 时只有 nodeReachable 成立", () => {
    const view = withReachability(runtime(), true);
    expect(nodeUnreachable(view, NOW)).toBe(false);
    expect(nodeReachable(view, NOW)).toBe(true);
  });

  it("归因未知或旧后端缺字段时两者都不成立", () => {
    for (const value of [null, undefined] as const) {
      const view = withReachability(runtime(), value);
      expect(nodeUnreachable(view, NOW)).toBe(false);
      expect(nodeReachable(view, NOW)).toBe(false);
    }
  });

  it("超过 30 秒新鲜度后两者都回到未知", () => {
    const stale = new Date(NOW - DATA_PLANE_FRESH_MS - 1).toISOString();
    for (const value of [false, true]) {
      const view = withReachability(runtime({ checkedAt: stale }), value);
      expect(nodeUnreachable(view, NOW)).toBe(false);
      expect(nodeReachable(view, NOW)).toBe(false);
    }
  });

  it("数据面正常时归因不参与判定", () => {
    for (const value of [false, true]) {
      const view = withReachability(runtime({ data_plane: true }), value);
      expect(nodeUnreachable(view, NOW)).toBe(false);
      expect(nodeReachable(view, NOW)).toBe(false);
    }
  });
});
