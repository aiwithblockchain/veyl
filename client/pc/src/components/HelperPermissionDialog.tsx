import { useEffect, useRef, useState } from "react";

type Props = {
  open: boolean;
  onClose: () => void;
  onOpenSettings: () => Promise<void>;
  /** 系统设置打开后每秒查一次；返回 true 表示已放行。 */
  isApproved?: () => Promise<boolean>;
  /** 已放行：由调用方关掉弹层并重试原动作（连接 / 切模式）。 */
  onReady?: () => void;
};

/** 放行后就自动继续，用户不用回来再点一次。 */
const POLL_INTERVAL_MS = 1000;
const POLL_TIMEOUT_MS = 5 * 60 * 1000;

/**
 * 后台助手没被系统放行时的引导。
 *
 * 调用方能轮询（`isApproved` + `onReady` 都给）时，弹层一打开就开始每秒查一次：
 * 后端在失败时已经把系统设置带到前台，用户只要在列表里打开开关，这里就自动
 * 继续；「打开系统设置」按钮只负责再唤出一次面板。不能轮询时（启动预查）仍是
 * 一次性引导：打开面板后关闭弹层，由用户自己回来操作。
 *
 * 系统设置不提供定位到单个条目的接口（2026-12-08 核实），所以文案写清路径与
 * 条目名，由用户自己找。
 */
export function HelperPermissionDialog({
  open,
  onClose,
  onOpenSettings,
  isApproved,
  onReady,
}: Props) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [timedOut, setTimedOut] = useState(false);
  const busyRef = useRef(false);
  const deadlineRef = useRef(0);
  const primaryRef = useRef<HTMLButtonElement>(null);
  const onReadyRef = useRef(onReady);
  const isApprovedRef = useRef(isApproved);
  const auto = Boolean(isApproved && onReady);

  useEffect(() => {
    onReadyRef.current = onReady;
  }, [onReady]);

  useEffect(() => {
    isApprovedRef.current = isApproved;
  }, [isApproved]);

  useEffect(() => {
    if (!open) return;
    busyRef.current = false;
    setBusy(false);
    setError(null);
    setTimedOut(false);
    deadlineRef.current = 0;
    primaryRef.current?.focus();
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busyRef.current) onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  useEffect(() => {
    if (!open || !auto || timedOut) return;
    if (deadlineRef.current === 0) {
      deadlineRef.current = Date.now() + POLL_TIMEOUT_MS;
    }
    let cancelled = false;
    let timer = 0;
    const tick = async () => {
      let approved = false;
      const probe = isApprovedRef.current;
      if (!probe) return;
      try {
        approved = await probe();
      } catch {
        // 查不到不算放行；下一轮再查。
      }
      if (cancelled) return;
      if (approved) {
        onReadyRef.current?.();
        return;
      }
      if (Date.now() >= deadlineRef.current) {
        setTimedOut(true);
        return;
      }
      timer = window.setTimeout(tick, POLL_INTERVAL_MS);
    };
    timer = window.setTimeout(tick, POLL_INTERVAL_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [open, auto, timedOut]);

  if (!open) return null;

  const openSettings = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    setTimedOut(false);
    try {
      await onOpenSettings();
      if (auto) {
        // 只是重新唤出面板：弹层留着继续等，超时计时重新开始。
        busyRef.current = false;
        setBusy(false);
        deadlineRef.current = Date.now() + POLL_TIMEOUT_MS;
      } else {
        onClose();
      }
    } catch {
      // 打不开系统设置不算致命：把手动路径写清楚，人自己也能走过去。
      setError("没能打开系统设置，请手动打开「系统设置 › 通用 › 登录项与扩展」。");
      busyRef.current = false;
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
          系统设置 › 通用 › 登录项与扩展 › 允许在后台，找到带 veyl-cli
          图标的条目并打开。
          {auto && !timedOut
            ? "允许后这里会自动继续。"
            : "打开开关后返回这里，再点一次「连接」。"}
        </p>
        {auto && !timedOut ? (
          <p className="dialog__body" role="status">
            等你允许；打开开关后这里会自动继续。
          </p>
        ) : null}
        {timedOut ? (
          <p className="dialog__body">
            还没看到系统放行。开关打开后关掉这里，再点一次连接。
          </p>
        ) : null}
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
