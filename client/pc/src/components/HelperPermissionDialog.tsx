import { useEffect, useRef, useState } from "react";

type Props = {
  open: boolean;
  onClose: () => void;
  onOpenSettings: () => Promise<void>;
};

/**
 * 后台助手没被系统放行时的引导：只说明去哪、怎么放行，**不替用户重试**——
 * 系统开关没打开之前，再连一次还是同一个结果。
 */
export function HelperPermissionDialog({
  open,
  onClose,
  onOpenSettings,
}: Props) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const primaryRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    setBusy(false);
    setError(null);
    primaryRef.current?.focus();
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, busy, onClose]);

  if (!open) return null;

  const openSettings = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await onOpenSettings();
      onClose();
    } catch {
      // 打不开系统设置不算致命：把手动路径写清楚，人自己也能走过去。
      setError("没能打开系统设置，请手动打开「系统设置 › 通用 › 登录项与扩展」。");
      setBusy(false);
    }
  };

  return (
    <div
      className="overlay"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
    >
      <div
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="helper-permission-title"
      >
        <h2 className="dialog__title" id="helper-permission-title">
          需要允许后台助手
        </h2>
        <p className="dialog__body">
          接管全部流量需要你在系统设置里允许 veyl-cli 的后台助手：
          系统设置 › 通用 › 登录项与扩展。允许后回到这里，再点一次「连接」。
        </p>
        {error ? (
          <p className="error__message" role="alert">
            {error}
          </p>
        ) : null}
        <div className="dialog__actions dialog__actions--end">
          <button
            type="button"
            className="btn btn--ghost"
            onClick={onClose}
            disabled={busy}
          >
            取消
          </button>
          <button
            ref={primaryRef}
            type="button"
            className="btn btn--primary"
            onClick={() => void openSettings()}
            disabled={busy}
          >
            打开系统设置
          </button>
        </div>
      </div>
    </div>
  );
}
