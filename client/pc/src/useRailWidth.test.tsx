/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { PaneHandle } from "./components/PaneHandle";
import { RAIL_MIN, RAIL_WIDTH_KEY } from "./paneLayout";
import { useRailWidth } from "./useRailWidth";

function Harness({ width = 1568 }: { width?: number }) {
  const rail = useRailWidth(width);
  return (
    <div>
      <span data-testid="rail-width">{rail.rail}</span>
      <PaneHandle
        label="调整列表宽度"
        controls="config-rail"
        value={rail.rail}
        min={RAIL_MIN}
        max={rail.railMax}
        dragging={rail.dragging}
        {...rail.handleProps}
      />
    </div>
  );
}

const handle = () => screen.getByRole("separator", { name: "调整列表宽度" });
const railWidth = () => screen.getByTestId("rail-width").textContent;

/** 交到 PaneHandle 上的 onKeyDown 直接读 key / shiftKey，这里只喂这两个字段。 */
function press(name: string, shift = false): void {
  fireEvent.keyDown(handle(), { key: name, shiftKey: shift });
}

beforeEach(() => {
  localStorage.clear();
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    callback(0);
    return 1;
  });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  Element.prototype.setPointerCapture = vi.fn();
  Element.prototype.releasePointerCapture = vi.fn();
  Element.prototype.hasPointerCapture = vi.fn(() => true);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
  delete document.body.dataset.resizing;
});

describe("useRailWidth 拖动", () => {
  it("默认宽度与旧版一致，上限按窗口算出", () => {
    render(<Harness />);
    expect(railWidth()).toBe("240");
    expect(handle().getAttribute("aria-valuemin")).toBe("220");
    expect(handle().getAttribute("aria-valuemax")).toBe("360");
    expect(handle().getAttribute("aria-valuetext")).toBe("240 像素");
  });

  it("拖右变宽，松手持久化", () => {
    render(<Harness />);
    const target = handle();

    fireEvent.pointerDown(target, { button: 0, pointerId: 1, clientX: 300 });
    expect(Element.prototype.setPointerCapture).toHaveBeenCalledWith(1);
    expect(document.body.dataset.resizing).toBe("true");

    fireEvent.pointerMove(target, { pointerId: 1, clientX: 340 });
    expect(railWidth()).toBe("280");
    expect(target.getAttribute("aria-valuenow")).toBe("280");

    fireEvent.pointerUp(target, { pointerId: 1, clientX: 340 });
    expect(localStorage.getItem(RAIL_WIDTH_KEY)).toBe("280");
    expect(document.body.dataset.resizing).toBeUndefined();
  });

  it("拖过边界按最小 / 最大钳制", () => {
    render(<Harness />);
    const target = handle();

    fireEvent.pointerDown(target, { pointerId: 2, clientX: 300 });
    fireEvent.pointerMove(target, { pointerId: 2, clientX: -2000 });
    expect(railWidth()).toBe("220");
    fireEvent.pointerUp(target, { pointerId: 2, clientX: -2000 });

    fireEvent.pointerDown(target, { pointerId: 3, clientX: 300 });
    fireEvent.pointerMove(target, { pointerId: 3, clientX: 5000 });
    expect(railWidth()).toBe("360");
    fireEvent.pointerUp(target, { pointerId: 3, clientX: 5000 });
  });

  it("窗口缩窄时上限跟着降，左栏被压回去", () => {
    const { rerender } = render(<Harness />);
    const target = handle();

    fireEvent.pointerDown(target, { pointerId: 4, clientX: 300 });
    fireEvent.pointerMove(target, { pointerId: 4, clientX: 380 });
    fireEvent.pointerUp(target, { pointerId: 4, clientX: 380 });
    expect(localStorage.getItem(RAIL_WIDTH_KEY)).toBe("320");

    rerender(<Harness width={720} />);
    expect(handle().getAttribute("aria-valuemax")).toBe("240");
    expect(railWidth()).toBe("240");

    // 放大回来恢复用户宽度，而不是停在被压过的值。
    rerender(<Harness width={1568} />);
    expect(railWidth()).toBe("320");
  });

  it("没有移动的单击不写存储", () => {
    render(<Harness />);
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const target = handle();

    fireEvent.pointerDown(target, { pointerId: 5, clientX: 300 });
    fireEvent.pointerUp(target, { pointerId: 5, clientX: 300 });

    expect(railWidth()).toBe("240");
    expect(setItem).not.toHaveBeenCalledWith(RAIL_WIDTH_KEY, expect.anything());
  });

  it("Esc 与 pointercancel 取消这次拖拽，不写存储", () => {
    render(<Harness />);
    const target = handle();

    fireEvent.pointerDown(target, { pointerId: 6, clientX: 300 });
    fireEvent.pointerMove(target, { pointerId: 6, clientX: 340 });
    expect(railWidth()).toBe("280");
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    });
    expect(railWidth()).toBe("240");
    expect(localStorage.getItem(RAIL_WIDTH_KEY)).toBeNull();

    fireEvent.pointerDown(target, { pointerId: 7, clientX: 300 });
    fireEvent.pointerMove(target, { pointerId: 7, clientX: 340 });
    fireEvent.pointerCancel(target, { pointerId: 7 });
    expect(railWidth()).toBe("240");
    expect(document.body.dataset.resizing).toBeUndefined();
  });

  it("键盘调整：方向键走 16 / Shift 走 64，Home 与 End 到两端", () => {
    render(<Harness />);

    act(() => press("ArrowRight"));
    expect(railWidth()).toBe("256");
    expect(localStorage.getItem(RAIL_WIDTH_KEY)).toBe("256");

    act(() => press("ArrowRight", true));
    expect(railWidth()).toBe("320");

    act(() => press("End"));
    expect(railWidth()).toBe("360");
    act(() => press("ArrowRight"));
    expect(railWidth()).toBe("360");

    act(() => press("Home"));
    expect(railWidth()).toBe("220");
    act(() => press("ArrowLeft"));
    expect(railWidth()).toBe("220");
  });

  it("双击复位到默认宽度", () => {
    render(<Harness />);
    const target = handle();

    act(() => press("End"));
    expect(railWidth()).toBe("360");

    fireEvent.doubleClick(target);
    expect(railWidth()).toBe("240");
    expect(localStorage.getItem(RAIL_WIDTH_KEY)).toBe("240");
  });

  it("存下来的宽度重启后照旧生效", () => {
    localStorage.setItem(RAIL_WIDTH_KEY, "300");
    render(<Harness />);
    expect(railWidth()).toBe("300");
  });
});
