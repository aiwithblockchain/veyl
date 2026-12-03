import { useEffect, useRef, useState } from "react";
import type { AgentBridge, OsPlatform } from "../agent/bridge";
import { toBridgeError } from "../agent/errors";
import { cachedPlatform, rememberPlatform } from "../agent/platform";
import { useT } from "../i18n";
import { uiLog } from "../log/uiLog";
import { IconClose } from "./icons";

interface Props {
  open: boolean;
  bridge: AgentBridge;
  onClose: () => void;
  onOpenSettings: () => Promise<void>;
  /** 引导来源：切模式时让用户回来说「再点一次 Tun 模式」，别指到启动 VPN。 */
  reason?: "connect" | "mode";
  /** Windows 后台服务装好后的回调：App 关闭引导并重试一次连接。 */
  onInstalled?: () => void;
  /** AI 工具发起的引导：用户在等它自己继续，界面不得重试或取消。 */
  toolOrigin?: boolean;
  /** 系统设置打开成功后的处理；默认回落 onClose。 */
  onHandoff?: () => void;
}

/** 平台解析：与设置页共用缓存，取不到不缓存。 */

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
  reason = "connect",
  onInstalled,
  toolOrigin = false,
  onHandoff,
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
    const cached = cachedPlatform(bridge);
    if (cached) {
      uiLog("debug", `helper_dialog platform=${cached} cached=true`, "tun-service");
      setPlatform(cached);
      return;
    }
    // 平台只在打开时取一次，不跟每次渲染走。
    let cancelled = false;
    void bridge
      .osPlatform()
      .then((value) => {
        rememberPlatform(bridge, value);
        uiLog("debug", `helper_dialog platform=${value}`, "tun-service");
        if (!cancelled) setPlatform(value);
      })
      .catch(() => {
        // 取不到平台：按 macOS 的既有引导处理；失败不缓存，下次重新问。
        uiLog("debug", "helper_dialog platform=unknown fallback=macos", "tun-service");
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
      // 工具来源：只交接，不取消等待；界面自己发起的仍按关闭处理。
      (onHandoff ?? onClose)();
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
    uiLog("debug", "install click", "tun-service");
    try {
      const result = await bridge.installTunService();
      uiLog(
        "debug",
        `install result ok=${result.ok} installed=${result.installed} running=${result.running} exitCode=${result.exitCode}`,
        "tun-service",
      );
      if (result.ok && result.installed && result.running) {
        uiLog("debug", "install decision=installed onInstalled=true", "tun-service");
        onInstalled?.();
        return;
      }
      if (result.ok && result.installed) {
        // 装上了但服务没起来：留在原地，用户可以重试或重启电脑。
        uiLog("debug", "install decision=not_running notify=error", "tun-service");
        setError(t("helper.win.notRunning"));
        return;
      }
      uiLog("debug", "install decision=failed notify=error", "tun-service");
      setError(
        result.exitCode === 5
          ? t("helper.win.installBusy")
          : result.exitCode > 0
            ? t("helper.win.installFailedCode", { code: result.exitCode })
            : t("helper.win.installFailed"),
      );
    } catch (installError) {
      const problem = toBridgeError(installError);
      const code = problem.code.toLowerCase();
      const cancelledInstall = code === "cancelled" || code === "user_cancelled";
      uiLog(
        "debug",
        `install decision=${cancelledInstall ? "cancelled" : "error"} code=${problem.code}`,
        "tun-service",
      );
      setError(
        cancelledInstall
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
          {isWindows
            ? t("helper.win.body")
            : toolOrigin
              ? t("helper.body.tool")
              : t(reason === "mode" ? "helper.body.mode" : "helper.body")}
        </p>
        {isWindows ? (
          <p className="confirm__text">{t("helper.win.proxyHint")}</p>
        ) : null}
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
