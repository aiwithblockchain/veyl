/** @vitest-environment jsdom */
import { describe, expect, it } from "vitest";
import type { DefaultProfileStatus } from "../agent/bridge";
import { seedAgeLabel, seedSummary } from "./Settings";

const NOW = Date.now();

function profile(overrides: Record<string, unknown> = {}): DefaultProfileStatus {
  return {
    packageId: "veyl_seed",
    version: "3",
    appliedAt: new Date(NOW - 3 * 3_600_000).toISOString(),
    newVersionAvailable: false,
    nodeCount: 12,
    checkedAt: new Date(NOW - 3 * 3_600_000).toISOString(),
    source: "cache" as const,
    changed: false,
    reason: null,
    added: 0,
    removed: 0,
    ...overrides,
  } as unknown as DefaultProfileStatus;
}

describe("免费节点纯函数", () => {
  it("相对时间按分钟、小时、天分档", () => {
    const now = 10 * 86_400_000;
    expect(seedAgeLabel(now - 30_000, now)).toBe("刚刚");
    expect(seedAgeLabel(now - 12 * 60_000, now)).toBe("12 分钟前");
    expect(seedAgeLabel(now - 3 * 3_600_000, now)).toBe("3 小时前");
    expect(seedAgeLabel(now - 2 * 86_400_000, now)).toBe("2 天前");
    expect(seedAgeLabel(null, now)).toBe("从未");
  });

  it("摘要说明来源、节点数与检查时间，不再显示版本号", () => {
    expect(seedSummary(profile())).toBe("12 个节点 · 3 小时前检查过");
    expect(
      seedSummary({
        packageId: "veyl_seed",
        version: null,
        appliedAt: null,
        newVersionAvailable: false,
        nodeCount: 0,
        checkedAt: null,
      } as unknown as DefaultProfileStatus),
    ).toBe("还没有试用节点 · 从未检查过");
  });
});
