/** @vitest-environment jsdom */
import { describe, expect, it, vi } from "vitest";
import type { AgentBridge, TunHelperInfo, TunHelperReadiness } from "../agent/bridge";
import { helperAwaitingApproval, helperReadiness } from "./useVpnSession";

function helperInfo(overrides: Partial<TunHelperInfo> = {}): TunHelperInfo {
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

function makeBridge(overrides: Record<string, unknown> = {}): AgentBridge {
  return {
    osPlatform: vi.fn(async () => "macos"),
    tunServiceStatus: vi.fn(async () => ({ installed: true, running: true, stale: false })),
    tunHelperInfo: vi.fn(async () => helperInfo()),
    ...overrides,
  } as unknown as AgentBridge;
}

describe("helperAwaitingApproval 的 readiness 分支", () => {
  it.each(["approval", "install", "update"])(
    "readiness=%s 值得引导",
    async (readiness) => {
      const bridge = makeBridge({
        tunHelperInfo: vi.fn(async () => helperInfo({ readiness: readiness as TunHelperReadiness })),
      });
      await expect(helperAwaitingApproval(bridge)).resolves.toBe(true);
    },
  );

  it.each(["none", "restart", "reinstall", "unregistered", "unsupported"])(
    "readiness=%s 不引导",
    async (readiness) => {
      const bridge = makeBridge({
        tunHelperInfo: vi.fn(async () => helperInfo({ readiness: readiness as TunHelperReadiness })),
      });
      await expect(helperAwaitingApproval(bridge)).resolves.toBe(false);
    },
  );

  it("readiness 优先于平台判断：Windows 服务未装但 readiness=restart 也不引导", async () => {
    const bridge = makeBridge({
      osPlatform: vi.fn(async () => "windows"),
      tunServiceStatus: vi.fn(async () => ({ installed: false, running: false, stale: false })),
      tunHelperInfo: vi.fn(async () => helperInfo({ readiness: "restart" })),
    });
    await expect(helperAwaitingApproval(bridge)).resolves.toBe(false);
  });
});

describe("helperAwaitingApproval 的旧 Host 回退", () => {
  it("macOS 等批准：引导", async () => {
    const bridge = makeBridge({
      tunHelperInfo: vi.fn(async () => helperInfo({ registration: "requires_approval" })),
    });
    await expect(helperAwaitingApproval(bridge)).resolves.toBe(true);
  });

  it("macOS 等批准但文件校验失败：不引导", async () => {
    const bridge = makeBridge({
      tunHelperInfo: vi.fn(async () =>
        helperInfo({ registration: "requires_approval", state: "file_invalid" }),
      ),
    });
    await expect(helperAwaitingApproval(bridge)).resolves.toBe(false);
  });

  it("macOS 已注册：不引导", async () => {
    await expect(helperAwaitingApproval(makeBridge())).resolves.toBe(false);
  });

  it("Windows 服务未运行：引导", async () => {
    const bridge = makeBridge({
      osPlatform: vi.fn(async () => "windows"),
      tunServiceStatus: vi.fn(async () => ({ installed: true, running: false, stale: false })),
    });
    await expect(helperAwaitingApproval(bridge)).resolves.toBe(true);
  });

  it("Windows 服务运行且不 stale：不引导", async () => {
    const bridge = makeBridge({ osPlatform: vi.fn(async () => "windows") });
    await expect(helperAwaitingApproval(bridge)).resolves.toBe(false);
  });

  it("Windows 服务二进制过期：引导", async () => {
    const bridge = makeBridge({
      osPlatform: vi.fn(async () => "windows"),
      tunServiceStatus: vi.fn(async () => ({ installed: true, running: true, stale: true })),
    });
    await expect(helperAwaitingApproval(bridge)).resolves.toBe(true);
  });

  it("读取失败时按否处理，不再重查第二次", async () => {
    const tunHelperInfo = vi.fn(async () => {
      throw { code: "INTERNAL", message: "boom" };
    });
    const bridge = makeBridge({ tunHelperInfo });
    await expect(helperAwaitingApproval(bridge)).resolves.toBe(false);
    expect(tunHelperInfo).toHaveBeenCalledTimes(1);
  });
});

describe("helperReadiness", () => {
  it("返回后台助手给的结论", async () => {
    const bridge = makeBridge({
      tunHelperInfo: vi.fn(async () => helperInfo({ readiness: "install" })),
    });
    await expect(helperReadiness(bridge)).resolves.toBe("install");
  });

  it("旧 Host 缺字段：返回 null", async () => {
    await expect(helperReadiness(makeBridge())).resolves.toBeNull();
  });

  it("查询失败：返回 null", async () => {
    const bridge = makeBridge({
      tunHelperInfo: vi.fn(async () => {
        throw { code: "INTERNAL", message: "boom" };
      }),
    });
    await expect(helperReadiness(bridge)).resolves.toBeNull();
  });
});
