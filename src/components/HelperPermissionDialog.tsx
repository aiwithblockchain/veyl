import { useEffect, useRef, useState } from "react";
import type { AgentBridge, OsPlatform } from "../agent/bridge";
import { toBridgeError } from "../agent/errors";
import { useT } from "../i18n";
import { IconClose } from "./icons";

interface Props {
  open: boolean;
  bridge: AgentBridge;
  onClose: () => void;
  onOpenSettings: () => Promise<void>;
  /** Windows 后台服务装好后的回调：App 关闭引导并重试一次连接。 */
  onInstalled?: () => void;
}

/** 平台只会变一次（运行中不会换系统）：按桥缓存，避免每次打开都走 IPC。 */
const platformCache = new WeakMap<AgentBridge, OsPlatform>();

/**
 * 后台助手没被系统允许时的引导。
 * macOS：说明去哪放行，交给系统设置；不替用户重试。
 * Windows：Tun 依赖后台服务，就地装一次（会请求一次管理员权限）。
 */
export function HelperPermissionDialog({
  open,
  bridge,
  onClose,
  onOpenSettings,
  onInstalled,
}: Props) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** null：平台还没解析完，正文与主按钮都不渲染，避免首帧显示错平台的操作。 */
  const [platform, setPlatform] = useState<OsPlatform | null>(null);
  const busyRef = useRef(false);
  const primaryRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    busyRef.current = false;
    setBusy(false);
    setError(null);
    const cached = platformCache.get(bridge);
    if (cached) {
      setPlatform(cached);
      return;
    }
    // 平台只在打开时取一次，不跟每次渲染走。
    let cancelled = false;
    void bridge
      .osPlatform()
      .then((value) => {
        platformCache.set(bridge, value);
        if (!cancelled) setPlatform(value);
      })
      .catch(() => {
        // 取不到平台：按 macOS 的既有引导处理；失败不缓存，下次重新问。
        if (!cancelled) setPlatform("macos");
      });
    return () => {
      cancelled = true;
    };
  }, [open, bridge]);

  useEffect(() => {
    if (open && platform !== null) primaryRef.current?.focus();
  }, [open, platform]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busyRef.current) onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  if (!open || platform === null) return null;

  const isWindows = platform === "windows";

  const openSettings = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      await onOpenSettings();
      onClose();
    } catch {
      setError(t("helper.error"));
      busyRef.current = false;
      setBusy(false);
    }
  };

  const install = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      const result = await bridge.installTunService();
      if (result.ok && result.installed && result.running) {
        onInstalled?.();
        return;
      }
      if (result.ok && result.installed) {
        // 装上了但服务没起来：留在原地，用户可以重试或重启电脑。
        setError(t("helper.win.notRunning"));
        return;
      }
      setError(
        result.exitCode > 0
          ? t("helper.win.installFailedCode", { code: result.exitCode })
          : t("helper.win.installFailed"),
      );
    } catch (installError) {
      const problem = toBridgeError(installError);
      const code = problem.code.toLowerCase();
      setError(
        code === "cancelled" || code === "user_cancelled"
          ? t("helper.win.cancelled")
          : problem.message || t("helper.win.installFailed"),
      );
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  return (
    <div
      className="modal-backdrop"
      onMouseDown={() => {
        if (!busyRef.current) onClose();
      }}
    >
      <div
        className="modal modal--confirm"
        role="dialog"
        aria-modal="true"
        aria-labelledby="helper-permission-title"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <header className="modal__head">
          <h2 id="helper-permission-title" className="modal__title">
            {isWindows ? t("helper.win.title") : t("helper.title")}
          </h2>
          <button
            type="button"
            className="modal__close"
            onClick={onClose}
            aria-label={t("common.close")}
            disabled={busy}
          >
            <IconClose size={14} />
          </button>
        </header>
        <p className="confirm__text">
          {isWindows ? t("helper.win.body") : t("helper.body")}
        </p>
        {error ? (
          <p className="confirm__error" role="alert">
            {error}
          </p>
        ) : null}
        <div className="confirm__actions">
          <button type="button" className="btn btn--ghost" onClick={onClose} disabled={busy}>
            {t("common.cancel")}
          </button>
          <button
            ref={primaryRef}
            type="button"
            className="btn btn--primary"
            onClick={() => void (isWindows ? install() : openSettings())}
            disabled={busy}
          >
            {isWindows
              ? busy
                ? t("helper.win.installing")
                : t("helper.win.install")
              : t("helper.openSettings")}
          </button>
        </div>
      </div>
    </div>
  );
}
