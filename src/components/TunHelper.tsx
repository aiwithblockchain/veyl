import { useCallback, useEffect, useRef, useState } from "react";
import type {
  AgentBridge,
  OsPlatform,
  TunHelperInfo,
  TunHelperReadiness,
  TunServiceStatus,
} from "../agent/bridge";
import { toBridgeError } from "../agent/errors";
import { cachedPlatform, rememberPlatform } from "../agent/platform";
import { useT } from "../i18n";

export interface TunHelperController {
  loading: boolean;
  info: TunHelperInfo | null;
  available: boolean;
  busy: boolean;
  failure: string | null;
  hint: string | null;
  adminHint: boolean;
  /** 为空表示还没解析出来（按 macOS 旧路径渲染）。 */
  platform: OsPlatform | null;
  /** Windows 的后台服务状态；macOS 为 null。 */
  service: TunServiceStatus | null;
  restart: () => void;
  install: () => void;
  openSettings: () => void;
  /** unregistered：重新注册一次后刷新状态。 */
  retryRegister: () => void;
}

function isMissingCommand(error: unknown): boolean {
  const bridgeError = toBridgeError(error);
  return (
    bridgeError.code === "UNSUPPORTED" ||
    /not found|unknown command|not allowed|no such command/i.test(bridgeError.message)
  );
}

function isDenied(error: unknown): boolean {
  const bridgeError = toBridgeError(error);
  if (["AUTH_DENIED", "PERMISSION_DENIED", "USER_CANCELLED", "CANCELLED"].includes(bridgeError.code)) {
    return true;
  }
  const reason = String(bridgeError.details?.reason ?? "");
  if (/denied|cancel|authoriz|admin/i.test(reason)) return true;
  return /拒绝|取消|未授权|没有授权|authoriz|denied|cancel/i.test(bridgeError.message);
}

function isBusy(error: unknown): boolean {
  const bridgeError = toBridgeError(error);
  const reason = String(bridgeError.details?.reason ?? "").toLowerCase();
  return (
    (bridgeError.code === "PRECONDITION_FAILED" && bridgeError.retryable) ||
    bridgeError.code.toUpperCase() === "HELPER_BUSY" ||
    reason === "helper_busy"
  );
}

/** 后台组件状态与「更新」；状态放在设置页顶层，切换分区不丢失。 */
export function useTunHelper({
  bridge,
  enabled,
}: {
  bridge: AgentBridge;
  enabled: boolean;
}): TunHelperController {
  const t = useT();
  const [loading, setLoading] = useState(true);
  const [info, setInfo] = useState<TunHelperInfo | null>(null);
  const [available, setAvailable] = useState(true);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [adminHint, setAdminHint] = useState(false);
  const [platform, setPlatform] = useState<OsPlatform | null>(
    cachedPlatform(bridge) ?? null,
  );
  const [service, setService] = useState<TunServiceStatus | null>(null);

  const mounted = useRef(true);
  const seq = useRef(0);
  const busyRef = useRef(false);
  /** 新 Host（readiness 存在）没有 available 降级态：读不到时改为行内 failure。 */
  const readinessRef = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  /** 命令缺失：旧 Host 降级为只读；新 Host 没有该降级态，改成行内一句说明。 */
  const reportUnavailable = useCallback(() => {
    if (readinessRef.current) setFailure(t("tunHelper.unavailable"));
    else setAvailable(false);
  }, [t]);

  const load = useCallback(
    async (showLoading: boolean) => {
      const id = ++seq.current;
      if (showLoading) setLoading(true);
      try {
        let os = cachedPlatform(bridge);
        if (!os) {
          try {
            os = await bridge.osPlatform();
            rememberPlatform(bridge, os);
          } catch {
            // 取不到平台（旧 Host）：按 macOS 的旧路径继续。
            os = "macos";
          }
        }
        if (!mounted.current || id !== seq.current) return;
        setPlatform(os);
        if (os === "windows") {
          // 新 Host 的 tun_helper_info 带 readiness；旧 Host 没有，继续走服务三态。
          let helper: TunHelperInfo | null = null;
          try {
            helper = await bridge.tunHelperInfo();
          } catch {
            helper = null;
          }
          if (!mounted.current || id !== seq.current) return;
          const status = await bridge.tunServiceStatus();
          if (!mounted.current || id !== seq.current) return;
          setService(status);
          const next = helper?.readiness !== undefined ? helper : null;
          readinessRef.current = next !== null;
          setInfo(next);
          setAvailable(true);
          setAdminHint(false);
          return;
        }
        const next = await bridge.tunHelperInfo();
        if (!mounted.current || id !== seq.current) return;
        readinessRef.current = next.readiness !== undefined;
        setInfo(next);
        setAvailable(true);
        setAdminHint(next.needsAdminRestart);
      } catch (error) {
        if (!mounted.current || id !== seq.current) return;
        readinessRef.current = false;
        if (isMissingCommand(error)) {
          setInfo(null);
          setAvailable(false);
        } else {
          setInfo(null);
        }
      } finally {
        if (mounted.current && id === seq.current) setLoading(false);
      }
    },
    [bridge],
  );

  useEffect(() => {
    if (!enabled) return;
    setFailure(null);
    setHint(null);
    void load(true);
  }, [enabled, load]);

  const restart = useCallback(async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setFailure(null);
    setHint(null);
    try {
      const result = await bridge.tunHelperRestart();
      if (!mounted.current) return;
      setAdminHint(result.needsAdminRestart);
      if (!result.ok) {
        setFailure(
          result.needsAdminRestart
            ? t("tunHelper.denied")
            : t("tunHelper.updateFailed"),
        );
        return;
      }
      setHint(t("tunHelper.updated"));
      await load(false);
    } catch (error) {
      if (!mounted.current) return;
      if (isMissingCommand(error)) {
        reportUnavailable();
        return;
      }
      if (isBusy(error)) {
        setHint(t("tunHelper.preparing"));
        return;
      }
      const reason = String(toBridgeError(error).details?.reason ?? "");
      if (reason === "tun_running") {
        setFailure(t("tunHelper.tunRunning"));
        return;
      }
      setFailure(
        isDenied(error) ? t("tunHelper.denied") : t("tunHelper.updateFailed"),
      );
    } finally {
      busyRef.current = false;
      if (mounted.current) setBusy(false);
    }
  }, [bridge, load, reportUnavailable, t]);

  const openSettings = useCallback(async () => {
    setFailure(null);
    try {
      await bridge.tunHelperOpenSettings();
    } catch (error) {
      if (isMissingCommand(error)) {
        reportUnavailable();
        return;
      }
      setFailure(t("tunHelper.openSettingsFailed"));
    }
  }, [bridge, reportUnavailable, t]);

  /** Windows：装后台服务。成功判定与授权引导一致：ok 且已安装且在运行。 */
  const install = useCallback(async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setFailure(null);
    setHint(null);
    try {
      const result = await bridge.installTunService();
      if (!mounted.current) return;
      if (result.ok && result.installed && result.running) {
        setHint(t("tunHelper.win.installedHint"));
        await load(false);
        return;
      }
      if (result.ok && result.installed) {
        setFailure(t("helper.win.notRunning"));
        return;
      }
      setFailure(
        result.exitCode === 5
          ? t("helper.win.installBusy")
          : result.exitCode > 0
            ? t("helper.win.installFailedCode", { code: result.exitCode })
            : t("helper.win.installFailed"),
      );
    } catch (error) {
      if (!mounted.current) return;
      const problem = toBridgeError(error);
      const code = problem.code.toLowerCase();
      setFailure(
        code === "cancelled" || code === "user_cancelled"
          ? t("helper.win.cancelled")
          : problem.message || t("helper.win.installFailed"),
      );
    } finally {
      busyRef.current = false;
      if (mounted.current) setBusy(false);
    }
  }, [bridge, load]);

  /** unregistered：只补一次注册，然后重读状态；失败行内说明。 */
  const retryRegister = useCallback(async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setFailure(null);
    setHint(null);
    try {
      if (bridge.tunHelperPrepare) await bridge.tunHelperPrepare();
      if (!mounted.current) return;
      await load(false);
    } catch (error) {
      if (!mounted.current) return;
      if (isMissingCommand(error)) {
        reportUnavailable();
        return;
      }
      setFailure(t("tunHelper.registerFailed"));
    } finally {
      busyRef.current = false;
      if (mounted.current) setBusy(false);
    }
  }, [bridge, load, reportUnavailable, t]);

  return {
    loading,
    info,
    available,
    busy,
    failure,
    hint,
    adminHint,
    platform,
    service,
    restart,
    install: () => void install(),
    openSettings: () => void openSettings(),
    retryRegister: () => void retryRegister(),
  };
}

function StatusLine({
  info,
  activeConnection,
}: {
  info: TunHelperInfo;
  activeConnection: boolean;
}) {
  const t = useT();
  // 等批准优先于「未运行」：否则用户会以为只是没启动，不知道该去系统设置。
  // 文件校验失败例外——授权帮不上忙，仍按重装建议显示。
  if (info.registration === "requires_approval" && info.state !== "file_invalid") {
    return <p className="tun-helper__status">{t("tunHelper.awaitingApproval")}</p>;
  }
  switch (info.state) {
    case "running":
      return (
        <p className="tun-helper__status">
          {info.helperVersion
            ? t("tunHelper.latestWith", { version: info.helperVersion })
            : t("tunHelper.latest")}
        </p>
      );
    case "not_running":
      return <p className="tun-helper__status">{t("tunHelper.notRunning")}</p>;
    case "stale":
      return (
        <p className="tun-helper__status">
          {activeConnection
            ? t("tunHelper.updateDisconnect")
            : t("tunHelper.updateNextConnect")}
        </p>
      );
    case "start_failed":
      return (
        <p className="tun-helper__status is-error">
          {t("tunHelper.startFailed")}
        </p>
      );
    case "file_invalid":
      return (
        <p className="tun-helper__status is-error">
          {t("tunHelper.fileInvalid")}
        </p>
      );
    default:
      return <p className="tun-helper__status">{t("tunHelper.unavailable")}</p>;
  }
}

function WindowsStatus({ service }: { service: TunServiceStatus }) {
  const t = useT();
  // 静默升级后二进制换了、服务还是旧 exe：先报需要更新，别显示成一切正常。
  if (service.installed && service.stale) {
    return <p className="tun-helper__status is-error">{t("tunHelper.win.stale")}</p>;
  }
  if (service.installed && service.running) {
    return <p className="tun-helper__status">{t("tunHelper.win.running")}</p>;
  }
  if (service.installed) {
    return <p className="tun-helper__status is-error">{t("tunHelper.win.stopped")}</p>;
  }
  return <p className="tun-helper__status is-error">{t("tunHelper.win.missing")}</p>;
}

function ReadinessStatus({
  info,
  readiness,
  platform,
  service,
  activeConnection,
}: {
  info: TunHelperInfo;
  readiness: TunHelperReadiness;
  platform: OsPlatform;
  service: TunServiceStatus | null;
  activeConnection: boolean;
}) {
  const t = useT();
  if (readiness === "none") {
    if (platform === "windows" && service) return <WindowsStatus service={service} />;
    return <StatusLine info={info} activeConnection={activeConnection} />;
  }
  switch (readiness) {
    case "approval":
      return <p className="tun-helper__status">{t("tunHelper.awaitingApproval")}</p>;
    case "install":
      return <p className="tun-helper__status is-error">{t("tunHelper.win.missing")}</p>;
    case "update":
      return <p className="tun-helper__status is-error">{t("tunHelper.win.stale")}</p>;
    case "restart":
      // restart 不止「没在运行」：stale 与 needs_admin_restart 时进程可能在跑。
      if (info.state === "stale" || info.stale) {
        return (
          <p className="tun-helper__status">
            {activeConnection
              ? t("tunHelper.updateDisconnect")
              : t("tunHelper.updateNextConnect")}
          </p>
        );
      }
      if (info.state === "running" && info.needsAdminRestart) {
        return <p className="tun-helper__status">{t("tunHelper.need")}</p>;
      }
      return <p className="tun-helper__status">{t("tunHelper.notRunning")}</p>;
    case "reinstall":
      return <p className="tun-helper__status is-error">{t("tunHelper.fileInvalid")}</p>;
    case "unregistered":
      return <p className="tun-helper__status is-error">{t("tunHelper.unregistered")}</p>;
    default:
      return <p className="tun-helper__status">{t("tunHelper.unavailable")}</p>;
  }
}

type ReadinessAction = "settings" | "install" | "restart" | "register";

function readinessAction(readiness: TunHelperReadiness): ReadinessAction | null {
  switch (readiness) {
    case "approval":
      return "settings";
    case "install":
    case "update":
      return "install";
    case "restart":
      return "restart";
    case "unregistered":
      return "register";
    default:
      return null;
  }
}

interface RowProps {
  controller: TunHelperController;
  activeConnection: boolean;
}

export function TunHelperRow({ controller, activeConnection }: RowProps) {
  const {
    loading,
    info,
    available,
    busy,
    failure,
    hint,
    adminHint,
    platform,
    service,
    restart,
    install,
    openSettings,
    retryRegister,
  } = controller;
  const t = useT();

  // 平台还没解析出来：只放占位，先不渲染 macOS 的状态行，免得 Windows 闪一下错文案。
  if (platform === null) {
    return (
      <div className="settings-row settings-row--stack">
        <div className="tun-helper">
          <div className="settings-row__label">{t("tunHelper.label")}</div>
          <div className="settings-row__value">{t("tunHelper.help")}</div>
          <p className="settings-note tun-helper__status">{t("tunHelper.loading")}</p>
        </div>
      </div>
    );
  }

  // 新 Host：readiness 是唯一结论，状态与按钮都由它决定，不再按平台各拼一套。
  const readiness = info?.readiness;
  if (readiness !== undefined && info !== null) {
    const action = readinessAction(readiness);
    const proxyGuardPending =
      platform !== "windows" &&
      info.proxyGuardRegistration === "requires_approval" &&
      readiness !== "approval";
    return (
      <div className="settings-row settings-row--stack">
        <div className="tun-helper">
          <div className="settings-row__label">{t("tunHelper.label")}</div>
          <div className="settings-row__value">{t("tunHelper.help")}</div>
          {loading ? (
            <p className="settings-note tun-helper__status">{t("tunHelper.loading")}</p>
          ) : (
            <ReadinessStatus
              info={info}
              readiness={readiness}
              platform={platform}
              service={service}
              activeConnection={activeConnection}
            />
          )}
          {proxyGuardPending ? (
            <p className="settings-note">{t("tunHelper.proxyGuardAwaitingApproval")}</p>
          ) : null}
          {readiness === "restart" &&
          adminHint &&
          !(info.state === "running" && info.needsAdminRestart) ? (
            <p className="settings-note">{t("tunHelper.adminNeeded")}</p>
          ) : null}
          {failure ? (
            <p className="settings-feedback settings-feedback--error" role="alert">
              {failure}
            </p>
          ) : null}
          {hint ? <p className="settings-feedback settings-feedback--ok">{hint}</p> : null}
        </div>
        {!loading && action ? (
          <div className="settings-row__aside">
            {action === "settings" ? (
              <button type="button" className="btn btn--ghost" onClick={openSettings}>
                {t("helper.openSettings")}
              </button>
            ) : null}
            {action === "install" ? (
              <button
                type="button"
                className="btn btn--ghost"
                disabled={busy}
                onClick={install}
              >
                {busy
                  ? t("helper.win.installing")
                  : readiness === "update"
                    ? t("helper.win.update")
                    : t("helper.win.install")}
              </button>
            ) : null}
            {action === "restart" ? (
              <button
                type="button"
                className="btn btn--ghost"
                disabled={busy}
                onClick={restart}
              >
                {busy ? t("tunHelper.restarting") : t("tunHelper.restart")}
              </button>
            ) : null}
            {action === "register" ? (
              <button
                type="button"
                className="btn btn--ghost"
                disabled={busy}
                onClick={retryRegister}
              >
                {busy ? t("tunHelper.registering") : t("tunHelper.retryRegister")}
              </button>
            ) : null}
          </div>
        ) : null}
      </div>
    );
  }

  // Windows：没有 SMAppService 那套注册/批准，只报服务状态、按需装一次。
  if (platform === "windows") {
    return (
      <div className="settings-row settings-row--stack">
        <div className="tun-helper">
          <div className="settings-row__label">{t("tunHelper.label")}</div>
          <div className="settings-row__value">{t("tunHelper.help")}</div>
          {loading ? (
            <p className="settings-note tun-helper__status">{t("tunHelper.loading")}</p>
          ) : service ? (
            <WindowsStatus service={service} />
          ) : (
            <p className="settings-note tun-helper__status">{t("tunHelper.unavailable")}</p>
          )}
          {failure ? (
            <p className="settings-feedback settings-feedback--error" role="alert">
              {failure}
            </p>
          ) : null}
          {hint ? <p className="settings-feedback settings-feedback--ok">{hint}</p> : null}
        </div>
        {!loading && service && (!(service.installed && service.running) || service.stale) ? (
          <div className="settings-row__aside">
            <button
              type="button"
              className="btn btn--ghost"
              disabled={busy}
              onClick={install}
            >
              {busy
                ? t("helper.win.installing")
                : service.installed && service.stale
                  ? t("helper.win.update")
                  : t("helper.win.install")}
            </button>
          </div>
        ) : null}
      </div>
    );
  }

  const showAdmin = adminHint && available && !loading && info?.state !== "file_invalid";
  // 「已是最新」和「文件校验失败」不需要这个入口：前者没事可做，后者只能重装。
  // stale 也不给：它已经有「下次连接自动完成」的说明，再放跳转入口语义冲突。
  // 等批准时必须给：用户只能去系统设置放行。
  const showSettings =
    !loading &&
    available &&
    info !== null &&
    (["not_running", "start_failed"].includes(info.state) ||
      info.proxyGuardRegistration === "requires_approval" ||
      (info.registration === "requires_approval" && info.state !== "file_invalid"));

  // helper 本身就在等批准时，第一行已经说明去哪放行；代理看门狗单独一句只在
  // 它自己待批准、而 helper 没在等的时候出现，避免同一行重复两遍。
  // 「没在等」的判定与状态行一致：文件校验失败时授权帮不上忙，不算在等批准。
  const helperAwaitingApproval =
    info?.registration === "requires_approval" && info?.state !== "file_invalid";
  const proxyGuardPending =
    !loading &&
    info?.proxyGuardRegistration === "requires_approval" &&
    !helperAwaitingApproval;

  return (
    <div className="settings-row settings-row--stack">
      <div className="tun-helper">
        <div className="settings-row__label">{t("tunHelper.label")}</div>
        <div className="settings-row__value">{t("tunHelper.help")}</div>

        {loading ? <p className="settings-note tun-helper__status">{t("tunHelper.loading")}</p> : null}
        {!loading && info ? (
          <StatusLine info={info} activeConnection={activeConnection} />
        ) : null}
        {!loading && !info ? (
          <p className="settings-note tun-helper__status">{t("tunHelper.unavailable")}</p>
        ) : null}

        {proxyGuardPending ? (
          <p className="settings-note">{t("tunHelper.proxyGuardAwaitingApproval")}</p>
        ) : null}

        {showAdmin ? (
          <p className="settings-note">{t("tunHelper.need")}</p>
        ) : null}

        {failure ? (
          <p className="settings-feedback settings-feedback--error" role="alert">
            {failure}
          </p>
        ) : null}
        {hint ? <p className="settings-feedback settings-feedback--ok">{hint}</p> : null}
      </div>

      {showAdmin || showSettings ? (
        <div className="settings-row__aside">
          {showSettings ? (
            <button type="button" className="btn btn--ghost" onClick={openSettings}>
              {t("helper.openSettings")}
            </button>
          ) : null}
          {showAdmin ? (
            <button
              type="button"
              className="btn btn--ghost"
              disabled={busy}
              onClick={() => void restart()}
            >
              {busy ? t("tunHelper.updating") : t("tunHelper.update")}
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
