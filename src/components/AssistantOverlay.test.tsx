/** @vitest-environment jsdom */
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AssistantOverlay } from "./AssistantOverlay";

afterEach(cleanup);

describe("AssistantOverlay", () => {
  it("打开时焦点进入面板，Tab 在内部循环", () => {
    const { getByText } = render(
      <AssistantOverlay onClose={() => {}}>
        <button type="button">第一个</button>
        <button type="button">第二个</button>
      </AssistantOverlay>,
    );
    const first = getByText("第一个");
    const second = getByText("第二个");

    expect(document.activeElement).toBe(first);

    second.focus();
    fireEvent.keyDown(document, { key: "Tab" });
    expect(document.activeElement).toBe(first);

    first.focus();
    fireEvent.keyDown(document, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(second);
  });

  it("Esc 收起，并且是带 aria-modal 的 dialog", () => {
    const onClose = vi.fn();
    const { container } = render(
      <AssistantOverlay onClose={onClose}>
        <button type="button">唯一</button>
      </AssistantOverlay>,
    );
    const dialog = container.querySelector(".assistant-overlay");
    expect(dialog?.getAttribute("role")).toBe("dialog");
    expect(dialog?.getAttribute("aria-modal")).toBe("true");

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("组合态（isComposing）的 Esc 不关闭浮层", () => {
    const onClose = vi.fn();
    render(
      <AssistantOverlay onClose={onClose}>
        <button type="button">唯一</button>
      </AssistantOverlay>,
    );

    const composing = new KeyboardEvent("keydown", {
      key: "Escape",
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(composing, "isComposing", { value: true });
    window.dispatchEvent(composing);

    expect(onClose).not.toHaveBeenCalled();
  });

  it("组合态（keyCode 229）的 Esc 不关闭浮层", () => {
    const onClose = vi.fn();
    render(
      <AssistantOverlay onClose={onClose}>
        <button type="button">唯一</button>
      </AssistantOverlay>,
    );

    fireEvent.keyDown(window, { key: "Escape", keyCode: 229 });

    expect(onClose).not.toHaveBeenCalled();
  });

  it("trapPaused：不抢焦点、Tab 不被拉回、Esc 不关浮层", () => {
    const onClose = vi.fn();
    const { getByText } = render(
      <AssistantOverlay onClose={onClose} trapPaused>
        <button type="button">第一个</button>
        <button type="button">第二个</button>
      </AssistantOverlay>,
    );
    const first = getByText("第一个");
    const second = getByText("第二个");
    // 焦点没被浮层接管：上层弹层自己的焦点留在外面。
    expect(document.activeElement).not.toBe(first);

    second.focus();
    fireEvent.keyDown(document, { key: "Tab" });
    expect(document.activeElement).not.toBe(first);

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
  });

  it("trapPaused 解除后，焦点陷阱与 Esc 恢复", () => {
    const onClose = vi.fn();
    const body = (
      <>
        <button type="button">第一个</button>
        <button type="button">第二个</button>
      </>
    );
    const { getByText, rerender } = render(
      <AssistantOverlay onClose={onClose} trapPaused>
        {body}
      </AssistantOverlay>,
    );
    expect(document.activeElement).not.toBe(getByText("第一个"));

    rerender(<AssistantOverlay onClose={onClose}>{body}</AssistantOverlay>);
    expect(document.activeElement).toBe(getByText("第一个"));

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
