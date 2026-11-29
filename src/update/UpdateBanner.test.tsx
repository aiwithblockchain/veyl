/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UpdateBanner } from "./UpdateBanner";

afterEach(cleanup);

describe("更新提示条", () => {
  it("写明版本与「重启会断开当前连接」，两个动作都在", () => {
    const onInstall = vi.fn();
    const onLater = vi.fn();
    render(
      <UpdateBanner version="1.2.0" onInstall={onInstall} onLater={onLater} />,
    );

    expect(screen.getByText("新版本 v1.2.0 已就绪")).toBeTruthy();
    expect(screen.getByText("重启会断开当前连接。")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "重启并更新" }));
    expect(onInstall).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "稍后" }));
    expect(onLater).toHaveBeenCalledTimes(1);
  });

  it("后端没给版本号时退回不带版本的文案", () => {
    render(<UpdateBanner version={null} onInstall={vi.fn()} onLater={vi.fn()} />);
    expect(screen.getByText("新版本已就绪")).toBeTruthy();
  });
});
