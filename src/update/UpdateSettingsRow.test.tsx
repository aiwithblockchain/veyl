/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AppUpdateController, AppUpdateSnapshot } from "./types";
import { EMPTY_UPDATE_SNAPSHOT } from "./types";
import { UpdateSettingsRow } from "./UpdateSettingsRow";

afterEach(cleanup);

function controller(snapshot: Partial<AppUpdateSnapshot>): AppUpdateController {
  return {
    snapshot: { ...EMPTY_UPDATE_SNAPSHOT, ...snapshot },
    loaded: true,
    dismissed: false,
    check: vi.fn(),
    install: vi.fn(),
    dismiss: vi.fn(),
  };
}

describe("设置 › 高级 › 版本行的更新动作", () => {
  it("idle：只给「检查更新」，点了走手动检查", () => {
    const update = controller({ status: "idle" });
    render(<UpdateSettingsRow update={update} />);

    fireEvent.click(screen.getByRole("button", { name: "检查更新" }));
    expect(update.check).toHaveBeenCalledWith(true);
  });

  it("下载中：只显示进度，没有按钮", () => {
    render(<UpdateSettingsRow update={controller({ status: "downloading", percent: 42 })} />);
    expect(screen.getByText("正在下载更新 42%")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
    const bar = screen.getByRole("progressbar", { name: "正在下载更新…" });
    expect(bar.getAttribute("aria-valuenow")).toBe("42");
  });

  it("percent 为 null：进度条走不确定态，不编造百分比", () => {
    render(<UpdateSettingsRow update={controller({ status: "downloading", percent: null })} />);
    expect(screen.getByText("正在下载更新…")).toBeTruthy();
    const bar = screen.getByRole("progressbar", { name: "正在下载更新…" });
    expect(bar.getAttribute("aria-valuenow")).toBeNull();
    expect(bar.getAttribute("aria-valuetext")).toBe("正在下载更新…");
  });

  it("已就绪：「新版本已就绪」+「重启并更新」", () => {
    const update = controller({ status: "ready", version: "1.2.0" });
    render(<UpdateSettingsRow update={update} />);

    expect(screen.getByText("新版本已就绪")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重启并更新" }));
    expect(update.install).toHaveBeenCalledTimes(1);
  });

  it("安装中：提示正在完成更新，不给动作", () => {
    render(<UpdateSettingsRow update={controller({ status: "installing" })} />);
    expect(screen.getByText("正在完成更新…")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("检查失败：保留「检查更新」让用户重试", () => {
    const update = controller({ status: "error", error: "签名校验失败" });
    render(<UpdateSettingsRow update={update} />);

    fireEvent.click(screen.getByRole("button", { name: "检查更新" }));
    expect(update.check).toHaveBeenCalledWith(true);
  });
});
