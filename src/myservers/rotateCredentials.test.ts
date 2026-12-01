import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge } from "../agent/bridge";
import {
  ROTATE_TIMEOUT_REFRESH_MS,
  ROTATE_TIMEOUT_REFRESH_RETRY_MS,
  rotateFailureReason,
  scheduleCredentialRefresh,
} from "./rotateCredentials";

afterEach(() => vi.useRealTimers());

describe("rotateFailureReason", () => {
  it("Host 没接命令：UNSUPPORTED 原样透传，不落成 unknown", () => {
    expect(
      rotateFailureReason({
        code: "UNSUPPORTED",
        message: "",
        retryable: false,
      }),
    ).toBe("UNSUPPORTED");
  });
});

describe("scheduleCredentialRefresh", () => {
  it("30 秒后刷新一次凭据并回调；到点前不动", async () => {
    vi.useFakeTimers();
    const myServerCredentials = vi.fn(async () => ({}));
    const onRefreshed = vi.fn();
    scheduleCredentialRefresh(
      { myServerCredentials } as unknown as AgentBridge,
      "srv_1",
      onRefreshed,
    );

    await vi.advanceTimersByTimeAsync(ROTATE_TIMEOUT_REFRESH_MS - 1);
    expect(myServerCredentials).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(myServerCredentials).toHaveBeenCalledWith("srv_1");
    expect(onRefreshed).toHaveBeenCalledTimes(1);

    // 第二次（也是最后一次）补刷：120 秒，不再无限循环。
    await vi.advanceTimersByTimeAsync(
      ROTATE_TIMEOUT_REFRESH_RETRY_MS - ROTATE_TIMEOUT_REFRESH_MS,
    );
    expect(myServerCredentials).toHaveBeenCalledTimes(2);
    expect(onRefreshed).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(ROTATE_TIMEOUT_REFRESH_RETRY_MS);
    expect(myServerCredentials).toHaveBeenCalledTimes(2);
  });

  it("控制面还没确认时静默，不回调也不重试", async () => {
    vi.useFakeTimers();
    const myServerCredentials = vi.fn(async () => {
      throw new Error("not ready");
    });
    const onRefreshed = vi.fn();
    scheduleCredentialRefresh(
      { myServerCredentials } as unknown as AgentBridge,
      "srv_1",
      onRefreshed,
    );

    await vi.advanceTimersByTimeAsync(ROTATE_TIMEOUT_REFRESH_RETRY_MS);
    expect(myServerCredentials).toHaveBeenCalledTimes(2);
    expect(onRefreshed).not.toHaveBeenCalled();
  });

  it("同一服务器重复调度：旧的定时器被清掉，只刷一组", async () => {
    vi.useFakeTimers();
    const first = vi.fn(async () => ({}));
    const second = vi.fn(async () => ({}));
    scheduleCredentialRefresh(
      { myServerCredentials: first } as unknown as AgentBridge,
      "srv_dedupe",
      vi.fn(),
    );
    scheduleCredentialRefresh(
      { myServerCredentials: second } as unknown as AgentBridge,
      "srv_dedupe",
      vi.fn(),
    );

    await vi.advanceTimersByTimeAsync(ROTATE_TIMEOUT_REFRESH_MS);
    expect(first).not.toHaveBeenCalled();
    expect(second).toHaveBeenCalledTimes(1);
  });

  it("返回的取消函数会清掉两次定时器", async () => {
    vi.useFakeTimers();
    const myServerCredentials = vi.fn(async () => ({}));
    const cancel = scheduleCredentialRefresh(
      { myServerCredentials } as unknown as AgentBridge,
      "srv_cancel",
      vi.fn(),
    );
    cancel();
    await vi.advanceTimersByTimeAsync(ROTATE_TIMEOUT_REFRESH_RETRY_MS);
    expect(myServerCredentials).not.toHaveBeenCalled();
  });

  it("第一次刷新无论成败都会通知完成，供界面解锁", async () => {
    vi.useFakeTimers();
    const onFinished = vi.fn();
    scheduleCredentialRefresh(
      { myServerCredentials: vi.fn(async () => ({})) } as unknown as AgentBridge,
      "srv_ok",
      vi.fn(),
      onFinished,
    );
    await vi.advanceTimersByTimeAsync(ROTATE_TIMEOUT_REFRESH_MS);
    expect(onFinished).toHaveBeenCalledTimes(1);

    const onFailed = vi.fn();
    scheduleCredentialRefresh(
      {
        myServerCredentials: vi.fn(async () => {
          throw new Error("not ready");
        }),
      } as unknown as AgentBridge,
      "srv_fail",
      vi.fn(),
      onFailed,
    );
    await vi.advanceTimersByTimeAsync(ROTATE_TIMEOUT_REFRESH_MS);
    expect(onFailed).toHaveBeenCalledTimes(1);
  });
});
