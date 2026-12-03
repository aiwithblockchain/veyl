import { useEffect, useRef, type ReactNode } from "react";
import { useFocusTrap } from "../ui/focus";
import { isComposingEvent } from "../ui/ime";
import { useT } from "../i18n";

interface Props {
  onClose: () => void;
  /** 上层弹层（如后台助手授权引导）开着：让出焦点陷阱与 Esc，免得一次按键关两层。 */
  trapPaused?: boolean;
  children: ReactNode;
}

/**
 * 窄屏下的助手浮层：和其他对话框一样是「role=dialog + aria-modal + 焦点陷阱」，
 * Esc 与点遮罩都能收起。
 */
export function AssistantOverlay({ onClose, trapPaused = false, children }: Props) {
  const t = useT();
  const panelRef = useRef<HTMLDivElement>(null);
  useFocusTrap(!trapPaused, panelRef);

  useEffect(() => {
    if (trapPaused) return;
    const onKeyDown = (event: KeyboardEvent) => {
      // 输入法取消候选词的 Esc 不能冒到关浮层：否则草稿随 AiPanel 一起卸载。
      if (isComposingEvent(event)) return;
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClose, trapPaused]);

  return (
    <div
      className="assistant-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={t("assistant.panelAria")}
      onMouseDown={onClose}
    >
      <div
        ref={panelRef}
        className="assistant-overlay__panel"
        onMouseDown={(event) => event.stopPropagation()}
      >
        {children}
      </div>
    </div>
  );
}
