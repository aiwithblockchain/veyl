/** @vitest-environment jsdom */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { normalizeSnapshot } from "./client";

beforeEach(() => {
  localStorage.clear();
  vi.resetModules();
});

async function mockClient() {
  const { getAppUpdateClient } = await import("./client");
  return getAppUpdateClient();
}

describe("升级快照归一化", () => {
  it("认识的字段原样保留，越界的百分比被夹到 0–100", () => {
    const snapshot = normalizeSnapshot({
      status: "downloading",
      currentVersion: "1.1.0",
      version: "1.2.0",
      notes: null,
      size: 68_000_000,
      percent: 143.6,
      error: null,
    });
    expect(snapshot.status).toBe("downloading");
    expect(snapshot.currentVersion).toBe("1.1.0");
    expect(snapshot.version).toBe("1.2.0");
    expect(snapshot.size).toBe(68_000_000);
    expect(snapshot.percent).toBe(100);
  });

  it("未知状态与坏数据降级为 idle，不把界面卡在中间态", () => {
    const snapshot = normalizeSnapshot({
      status: "exploded",
      current_version: "1.1.0",
      size: -3,
      percent: "42",
    });
    expect(snapshot.status).toBe("idle");
    expect(snapshot.currentVersion).toBe("1.1.0");
    expect(snapshot.size).toBeNull();
    expect(snapshot.percent).toBeNull();
  });

  it("非对象载荷回 empty，不抛错", () => {
    expect(normalizeSnapshot(null).status).toBe("idle");
    expect(normalizeSnapshot("oops").status).toBe("idle");
  });
});

describe("浏览器 mock", () => {
  it("默认完全静默：idle，没有版本号", async () => {
    const client = await mockClient();
    const snapshot = await client.status();
    expect(snapshot.status).toBe("idle");
    expect(snapshot.version).toBeNull();
  });

  it("ready 场景给已就绪快照与安装包大小", async () => {
    localStorage.setItem("veyl.mock.update", "ready");
    const client = await mockClient();
    const snapshot = await client.status();
    expect(snapshot.status).toBe("ready");
    expect(snapshot.version).toBe("1.2.0");
    expect(snapshot.size).toBeGreaterThan(0);
  });

  it("installing 场景用于验收启动首帧", async () => {
    localStorage.setItem("veyl.mock.update", "installing");
    const client = await mockClient();
    expect((await client.status()).status).toBe("installing");
  });

  it("error 场景下手动检查返回 error 快照（与真命令一致，不抛错）", async () => {
    localStorage.setItem("veyl.mock.update", "error");
    const client = await mockClient();
    const snapshot = await client.check(true);
    expect(snapshot.status).toBe("error");
    expect(snapshot.error).toContain("签名校验失败");
  });
});
