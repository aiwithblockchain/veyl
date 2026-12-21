import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { AgentBridge, OsPlatform, TunHelperInfo } from "../agent/bridge";
import { toBridgeError } from "../agent/errors";
import { cachedPlatform, rememberPlatform } from "../agent/platform";
import { useT } from "../i18n";
import { uiLog } from "../log/uiLog";
import { useFocusTrap } from "../ui/focus";
import { isComposingEvent } from "../ui/ime";
import { IconClose } from "./icons";

interface Props {
  open: boolean;
  bridge: AgentBridge;
  onClose: () => void;
  onOpenSettings: () => Promise<void>;
  /** Windows 后台服务装好后的回调：App 关闭引导并重试一次连接。 */
  onInstalled?: () => void;
  /** AI 工具发起的引导：用户在等它自己继续，界面不得重试或取消。 */
  toolOrigin?: boolean;
  /** Windows 服务过期（二进制旧 / 客户端哈希钉住失配）：文案与主按钮改成「更新并连接」。 */
  updateMode?: boolean;
  /** 系统设置打开成功后的处理；默认回落 onClose。 */
  onHandoff?: () => void;
  /** 用户动作来源：就绪后自动继续一次（App 负责关闭弹层并重试原动作）。 */
  onReady?: () => void;
}

/** 用户动作来源的等待：每秒查一次就绪结论，最多等 5 分钟。 */
const READY_POLL_INTERVAL_MS = 1000;
const READY_POLL_TIMEOUT_MS = 5 * 60 * 1000;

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
  onInstalled,
  toolOrigin = false,
  updateMode = false,
  onHandoff,
  onReady,
}: Props) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** null：平台还没解析完，正文与主按钮都不渲染，避免首帧显示错平台的操作。 */
  const [platform, setPlatform] = useState<OsPlatform | null>(null);
  /** 用户动作来源等满 5 分钟仍未就绪：停止轮询，提示可以关闭后重试。 */
  const [timedOut, setTimedOut] = useState(false);
  const busyRef = useRef(false);
  const dialogRef = useRef<HTMLDivElement>(null);
  const primaryRef = useRef<HTMLButtonElement>(null);
  const onReadyRef = useRef(onReady);
  useEffect(() => {
    onReadyRef.current = onReady;
  }, [onReady]);

  useEffect(() => {
    if (!open) return;
    busyRef.current = false;
    setBusy(false);
    setError(null);
    setTimedOut(false);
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

  // 声明在主按钮聚焦 effect 之前：trap 先落首个关闭按钮，随后的布局 effect 再把初始焦点改到主按钮。
  useFocusTrap(open && platform !== null, dialogRef);

  useLayoutEffect(() => {
    if (open && platform !== null) primaryRef.current?.focus();
  }, [open, platform]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busyRef.current && !isComposingEvent(event)) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  // 用户动作来源：等用户完成系统操作，就绪后交给 App 关闭弹层并重试一次。
  // 工具来源不轮询：它由 helper-guide-settled 收尾，工具自己重试。
  useEffect(() => {
    if (!open || platform === null || toolOrigin) return;
    let stopped = false;
    let ticks = 0;
    let timer: number | null = null;
    // 上一次查完再排下一次：XPC 慢时不叠加并发查询。
    const tick = async () => {
      ticks += 1;
      let info: TunHelperInfo | null = null;
      try {
        info = await bridge.tunHelperInfo();
      } catch {
        info = null;
      }
      if (stopped) return;
      // approval / install / update 会阻塞；旧 Host 缺 readiness 时按平台回落。
      let ready: boolean;
      if (info === null) {
        ready = false;
      } else if (info.readiness !== undefined) {
        ready =
          info.readiness !== "approval" &&
          info.readiness !== "install" &&
          info.readiness !== "update";
      } else if (platform === "windows") {
        // 旧 Host 的 Windows registration 恒为 unsupported：只能看服务三态。
        try {
          const status = await bridge.tunServiceStatus();
          ready = status.installed && status.running && !status.stale;
        } catch {
          ready = false;
        }
      } else {
        ready = !(
          info.registration === "requires_approval" && info.state !== "file_invalid"
        );
      }
      if (stopped) return;
      if (ready) {
        stopped = true;
        onReadyRef.current?.();
        return;
      }
      if (ticks >= READY_POLL_TIMEOUT_MS / READY_POLL_INTERVAL_MS) {
        stopped = true;
        uiLog("debug", "helper_dialog readiness poll timeout", "tun-service");
        setTimedOut(true);
        return;
      }
      timer = window.setTimeout(() => void tick(), READY_POLL_INTERVAL_MS);
    };
    timer = window.setTimeout(() => void tick(), READY_POLL_INTERVAL_MS);
    return () => {
      stopped = true;
      if (timer !== null) window.clearTimeout(timer);
    };
  }, [open, platform, toolOrigin, bridge]);

  if (!open || platform === null) return null;

  const isWindows = platform === "windows";

  const openSettings = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      await onOpenSettings();
      if (toolOrigin) {
        // 工具来源：只交接，工具继续等并在批准后自己收尾。
        onHandoff?.();
        return;
      }
      // 用户来源：不关闭弹层，停在上面等轮询自动继续。
      busyRef.current = false;
      setBusy(false);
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
        ref={dialogRef}
        className="modal modal--confirm"
        role="dialog"
        aria-modal="true"
        aria-labelledby="helper-permission-title"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <header className="modal__head">
          <h2 id="helper-permission-title" className="modal__title">
            {isWindows
              ? updateMode
                ? t("helper.win.updateTitle")
                : t("helper.win.title")
              : t("helper.title")}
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
            ? updateMode
              ? t("helper.win.updateBody")
              : t("helper.win.body")
            : t("helper.body.tool")}
        </p>
        {timedOut ? (
          <p className="confirm__text" role="status">
            {t("helper.timeout")}
          </p>
        ) : null}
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
                ? updateMode
                  ? t("helper.win.updating")
                  : t("helper.win.installing")
                : updateMode
                  ? t("helper.win.updateAndConnect")
                  : t("helper.win.install")
              : t("helper.openSettings")}
          </button>
        </div>
      </div>
    </div>
  );
}
