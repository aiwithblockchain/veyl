import { useEffect, useId, useRef, type ReactNode } from "react";

import { zh } from "../i18n/zh";
import { CloseIcon } from "./icons";

type Props = {
  title: string;
  onClose: () => void;
  children: ReactNode;
  /** 标题右侧的图标动作，例如导入。 */
  actions?: ReactNode;
  closeDisabled?: boolean;
};

/** 移动端底部弹层：遮罩、安全区、Esc 关闭、打开期间锁滚动。 */
export function Sheet({
  title,
  onClose,
  children,
  actions,
  closeDisabled = false,
}: Props) {
  const titleId = useId();
  const sheetRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        if (!closeDisabled) onClose();
        return;
      }
      // Tab 只在弹层内循环，焦点不跑到后面的主界面上。
      if (event.key !== "Tab") return;
      const focusable = sheetRef.current?.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
      );
      if (!focusable || focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    if (!sheetRef.current?.contains(document.activeElement)) {
      sheetRef.current?.focus();
    }
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.body.style.overflow = previousOverflow;
    };
  }, [onClose, closeDisabled]);

  return (
    <div
      className="overlay"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !closeDisabled) onClose();
      }}
    >
      <div
        className="sheet"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        ref={sheetRef}
        tabIndex={-1}
      >
        <div className="sheet__handle" aria-hidden="true" />
        <header className="sheet__head">
          <h2 className="sheet__title" id={titleId}>
            {title}
          </h2>
          <div className="sheet__actions">
            {actions}
            <button
              type="button"
              className="btn btn--icon"
              onClick={onClose}
              disabled={closeDisabled}
              aria-label={zh.actions.close}
            >
              <CloseIcon />
            </button>
          </div>
        </header>
        <div className="sheet__body">{children}</div>
      </div>
    </div>
  );
}
