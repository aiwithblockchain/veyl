import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { AgentBridge, CoreInfo, CoreUpdateCandidate } from "../agent/bridge";
import { toBridgeError } from "../agent/errors";
import { formatByteSize } from "../format";
import { t, useT } from "../i18n";
import { AGENT_EVENTS } from "../agent/protocol";
import type {
  CoreUpgradeFinishedPayload,
  CoreUpgradeProgressPayload,
} from "../agent/protocol";

type UpgradePhase =
  | { kind: "loading" }
  | { kind: "unsupported" }
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "up_to_date" }
  | { kind: "available"; candidate: CoreUpdateCandidate }
  | { kind: "unreachable"; network: "unreachable" | "source_error" }
  | {
      kind: "downloading";
      targetVersion: string;
      received: number;
      total: number | null;
    }
  | { kind: "verifying"; targetVersion: string }
  | { kind: "installing"; targetVersion: string }
  | { kind: "working"; targetVersion: string }
  | { kind: "done"; version: string | null; restartRequired: boolean }
  | {
      kind: "failed";
      operation: "upgrade" | "rollback";
      code: string | null;
      targetVersion: string | null;
    };

type CopyState = "idle" | "ok" | "error";

/** jobId 返回前收到的升级事件，按到达顺序暂存，拿到 id 后回放。 */
type BufferedCoreEvent =
  | { kind: "progress"; payload: CoreUpgradeProgressPayload }
  | { kind: "finished"; payload: CoreUpgradeFinishedPayload };

export interface RuntimeUpgradeController {
  phase: UpgradePhase;
  info: CoreInfo | null;
  note: string | null;
  copyState: CopyState;
  /** 命令不存在时的只读降级：保留版本展示，不显示任何动作。 */
  readOnly: boolean;
  /** 当前任务由对话发起；设置页在任务尾部标注来源。 */
  fromChat: boolean;
  /** 当前有连接在跑；决定升级成功后的生效时机文案。 */
  connected: boolean;
  startCheck: () => void;
  startUpgrade: () => void;
  cancelUpgrade: () => void;
  rollback: () => void;
  retry: () => void;
  dismiss: () => void;
  copyDiagnostics: () => void;
}

const COPY_FLASH_MS = 2000;

function isMissingCommand(error: unknown): boolean {
  const { code, message } = toBridgeError(error);
  // 不能用 NOT_FOUND：core_upgrade / core_rollback 的正常业务错误也用这个码。
  return (
    code === "UNSUPPORTED" ||
    /not found|unknown command|not allowed|no such command/i.test(message)
  );
}

function pickLatest(candidates: CoreUpdateCandidate[]): CoreUpdateCandidate | null {
  if (candidates.length === 0) return null;
  return [...candidates].sort((a, b) =>
    b.version.localeCompare(a.version, undefined, { numeric: true }),
  )[0];
}

/** 任务由对话发起时，设置页在任务尾部标注来源。 */
function isChatOrigin(origin: string | null | undefined): boolean {
  if (typeof origin !== "string") return false;
  const value = origin.toLowerCase();
  return ["assistant", "ai", "agent", "chat", "conversation", "dialog", "llm"].includes(
    value,
  );
}

function normalizePhase(phase: string): "download" | "verify" | "install" | "working" {  const value = phase.toLowerCase();
  if (value.includes("download") || value.includes("fetch")) return "download";
  if (value.includes("verify") || value.includes("checksum") || value.includes("validat")) {
    return "verify";
  }
  // unpacking / activating 都是「安装中」对用户可见的阶段。
  if (
    value.includes("install") ||
    value.includes("apply") ||
    value.includes("unpack") ||
    value.includes("activat")
  ) {
    return "install";
  }
  return "working";
}

/** 状态提升到 Settings 层：切换设置分区时升级进度不丢。 */
export function useRuntimeUpgrade({
  bridge,
  enabled,
  connected,
}: {
  bridge: AgentBridge;
  enabled: boolean;
  connected: boolean;
}): RuntimeUpgradeController {
  const [phase, setPhaseState] = useState<UpgradePhase>({ kind: "loading" });
  const [info, setInfo] = useState<CoreInfo | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [copyState, setCopyState] = useState<CopyState>("idle");
  const [readOnly, setReadOnly] = useState(false);
  const [fromChat, setFromChat] = useState(false);

  const phaseRef = useRef<UpgradePhase>(phase);
  const jobRef = useRef<string | null>(null);
  const endedJobRef = useRef<string | null>(null);
  const targetRef = useRef<string | null>(null);
  const candidateRef = useRef<CoreUpdateCandidate | null>(null);
  const checkEpochRef = useRef(0);
  const cancelRequestedRef = useRef(false);
  const awaitingJobRef = useRef(false);
  const bufferedEventsRef = useRef<BufferedCoreEvent[]>([]);
  const copyTimerRef = useRef<number | null>(null);

  // phaseRef 必须和 state 同步写入：用 effect 同步会晚于提交，按钮已渲染成
  // 「可用」时点下去仍读到上一帧（checking），点击会被静默吞掉。
  const setPhase = useCallback((next: UpgradePhase) => {
    phaseRef.current = next;
    setPhaseState(next);
  }, []);

  useEffect(
    () => () => {
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    },
    [],
  );

  const refreshInfo = useCallback(
    async (markUnsupported = false): Promise<CoreInfo | null> => {
      try {
        const next = await bridge.coreInfo();
        setInfo(next);
        return next;
      } catch {
        const settled =
          phaseRef.current.kind === "loading" || phaseRef.current.kind === "idle";
        if (markUnsupported && settled) setPhase({ kind: "unsupported" });
        return null;
      }
    },
    [bridge],
  );

  // 每次打开设置刷新一次版本；升级进行中只更新版本信息，不动进度。
  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    void (async () => {
      const next = await refreshInfo(true);
      if (!alive || !next) return;
      const current = phaseRef.current;
      setPhase(
        current.kind === "loading" || current.kind === "unsupported"
          ? { kind: "idle" }
          : current,
      );
    })();
    return () => {
      alive = false;
    };
  }, [enabled, refreshInfo, setPhase]);

  const applyProgress = useCallback((payload: CoreUpgradeProgressPayload) => {
    const stage = normalizePhase(payload.phase);
    const targetVersion = targetRef.current ?? "";
    if (stage === "download") {
      setPhase({
        kind: "downloading",
        targetVersion,
        received: payload.received ?? 0,
        total: payload.total ?? null,
      });
    } else if (stage === "verify") {
      setPhase({ kind: "verifying", targetVersion });
    } else if (stage === "install") {
      setPhase({ kind: "installing", targetVersion });
    } else {
      setPhase({ kind: "working", targetVersion });
    }
  }, []);

  const applyFinished = useCallback(
    (payload: CoreUpgradeFinishedPayload) => {
      if (!jobRef.current || payload.job_id !== jobRef.current) return;
      endedJobRef.current = payload.job_id;
      jobRef.current = null;
      setNote(null);
      // 后端取消时可能只发 ok:false 而不带 code，用本地取消标记兜底。
      const cancelled =
        payload.code === "CANCELLED" ||
        (cancelRequestedRef.current && !payload.code);
      cancelRequestedRef.current = false;
      if (payload.ok) {
        if (payload.version) targetRef.current = payload.version;
        const version = payload.version ?? targetRef.current;
        // 生效方式由 restart_required 决定，等 core_info 回来再展示，避免先闪错分支。
        void (async () => {
          const next = await refreshInfo();
          setPhase({
            kind: "done",
            version,
            restartRequired: next?.restartRequired ?? true,
          });
        })();
      } else if (cancelled) {
        // 用户取消：回到可升级态，不展示失败。
        const candidate =
          candidateRef.current && candidateRef.current.version === targetRef.current
            ? candidateRef.current
            : targetRef.current
              ? { version: targetRef.current, size: 0 }
              : null;
        setPhase(candidate ? { kind: "available", candidate } : { kind: "idle" });
        void refreshInfo();
      } else {
        setPhase({
          kind: "failed",
          operation: "upgrade",
          code: payload.code ?? null,
          targetVersion: targetRef.current,
        });
        void refreshInfo();
      }
    },
    [refreshInfo],
  );

  useEffect(() => {
    return bridge.subscribe((event) => {
      if (event.name === AGENT_EVENTS.coreUpgradeProgress) {
        const payload = event.payload;
        // job_id 回来之前先暂存：后端常先 spawn 再返回 id，快速失败会抢跑。
        if (awaitingJobRef.current) {
          bufferedEventsRef.current.push({ kind: "progress", payload });
          return;
        }
        if (!jobRef.current) {
          // 设置页没发起这次升级：可能是对话发起的任务，接管后才能显示进度与取消。
          if (endedJobRef.current === payload.job_id) return;
          jobRef.current = payload.job_id;
          targetRef.current = "";
          candidateRef.current = null;
          cancelRequestedRef.current = false;
          endedJobRef.current = null;
          checkEpochRef.current += 1;
          setNote(null);
          setFromChat(isChatOrigin(payload.origin));
        } else if (payload.job_id !== jobRef.current) {
          return;
        }
        if (isChatOrigin(payload.origin)) setFromChat(true);
        applyProgress(payload);
        return;
      }

      if (event.name === AGENT_EVENTS.coreUpgradeFinished) {
        const payload = event.payload;
        if (awaitingJobRef.current) {
          bufferedEventsRef.current.push({ kind: "finished", payload });
          return;
        }
        if (!jobRef.current) {
          if (endedJobRef.current === payload.job_id) return;
          jobRef.current = payload.job_id;
          targetRef.current = "";
          candidateRef.current = null;
          cancelRequestedRef.current = false;
          setFromChat(isChatOrigin(payload.origin));
        }
        if (payload.job_id !== jobRef.current) return;
        if (isChatOrigin(payload.origin)) setFromChat(true);
        applyFinished(payload);
      }
    });
  }, [bridge, applyProgress, applyFinished]);

  const startCheck = useCallback(() => {
    const epoch = checkEpochRef.current + 1;
    checkEpochRef.current = epoch;
    cancelRequestedRef.current = false;
    setNote(null);
    setPhase({ kind: "checking" });
    void (async () => {
      try {
        const result = await bridge.coreCheckUpdates();
        if (checkEpochRef.current !== epoch) return;
        // 联网失败一律按「继续用自带的版本」处理，不拿缓存结果提供升级。
        if (result.network !== "ok") {
          setPhase({ kind: "unreachable", network: result.network });
          return;
        }
        const best = pickLatest(result.candidates);
        if (best) {
          candidateRef.current = best;
          setPhase({ kind: "available", candidate: best });
        } else {
          setPhase({ kind: "up_to_date" });
        }
      } catch (error) {
        if (checkEpochRef.current !== epoch) return;
        if (isMissingCommand(error)) {
          setReadOnly(true);
          setPhase({ kind: "idle" });
          setNote(t("upgrade.note.checkUnsupported"));
        } else {
          setPhase({ kind: "unreachable", network: "unreachable" });
        }
      }
    })();
  }, [bridge]);

  // 打开这一页时自动检查一次：只取版本清单，不下载。
  const autoCheckedRef = useRef(false);
  useEffect(() => {
    if (!enabled) {
      autoCheckedRef.current = false;
      return;
    }
    if (autoCheckedRef.current) return;
    if (
      phase.kind !== "idle" &&
      phase.kind !== "up_to_date" &&
      phase.kind !== "unreachable"
    ) {
      return;
    }
    autoCheckedRef.current = true;
    startCheck();
  }, [enabled, phase.kind, startCheck]);

  const cancelUpgrade = useCallback(() => {
    const jobId = jobRef.current;
    if (!jobId) {
      // job_id 还没回来：先记下取消意图，拿到 id 后补发。
      if (awaitingJobRef.current) {
        cancelRequestedRef.current = true;
        setNote(t("upgrade.note.cancelling"));
      }
      return;
    }
    cancelRequestedRef.current = true;
    void (async () => {
      try {
        const { cancelled } = await bridge.coreCancelUpgrade(jobId);
        // 任务已经结束时不抢状态，等 core-upgrade-finished 收尾。
        if (!cancelled) return;
        cancelRequestedRef.current = false;
        jobRef.current = null;
        endedJobRef.current = jobId;
        setNote(null);
        const target = targetRef.current;
        const candidate =
          candidateRef.current && candidateRef.current.version === target
            ? candidateRef.current
            : target
              ? { version: target, size: 0 }
              : null;
        setPhase(candidate ? { kind: "available", candidate } : { kind: "idle" });
      } catch (error) {
        if (isMissingCommand(error)) setNote(t("upgrade.note.cancelUnsupported"));
      }
    })();
  }, [bridge]);

  const runUpgrade = useCallback(
    (candidate: CoreUpdateCandidate) => {
      candidateRef.current = candidate;
      targetRef.current = candidate.version;
      cancelRequestedRef.current = false;
      awaitingJobRef.current = true;
      bufferedEventsRef.current = [];
      endedJobRef.current = null;
      setFromChat(false);
      setNote(null);
      setPhase({
        kind: "downloading",
        targetVersion: candidate.version,
        received: 0,
        total: candidate.size > 0 ? candidate.size : null,
      });
      void (async () => {
        try {
          const { jobId } = await bridge.coreUpgrade(candidate.version);
          if (!jobId) {
            awaitingJobRef.current = false;
            bufferedEventsRef.current = [];
            setPhase({
              kind: "failed",
              operation: "upgrade",
              code: null,
              targetVersion: candidate.version,
            });
            return;
          }
          jobRef.current = jobId;
          awaitingJobRef.current = false;

          // 回放先到的事件；同一 job 的 finished 只处理第一条。
          const buffered = bufferedEventsRef.current;
          bufferedEventsRef.current = [];
          let ended = false;
          for (const item of buffered) {
            if (item.payload.job_id !== jobId) continue;
            if (item.kind === "finished") {
              if (ended) continue;
              ended = true;
              applyFinished(item.payload);
            } else if (!ended) {
              applyProgress(item.payload);
            }
          }

          // 等 id 期间点过取消：现在补发，避免取消按钮失效。
          if (cancelRequestedRef.current && jobRef.current) {
            cancelUpgrade();
          }
        } catch (error) {
          awaitingJobRef.current = false;
          bufferedEventsRef.current = [];
          if (isMissingCommand(error)) {
            setReadOnly(true);
            setPhase({ kind: "idle" });
            setNote(t("upgrade.note.upgradeUnsupported"));
          } else {
            setPhase({
              kind: "failed",
              operation: "upgrade",
              code: toBridgeError(error).code,
              targetVersion: candidate.version,
            });
          }
        }
      })();
    },
    [applyFinished, applyProgress, bridge, cancelUpgrade],
  );

  const startUpgrade = useCallback(() => {
    const current = phaseRef.current;
    if (current.kind === "available") runUpgrade(current.candidate);
  }, [runUpgrade]);

  const runRollback = useCallback(async () => {
    setNote(null);
    setFromChat(false);
    try {
      await bridge.coreRollback();
      setInfo((current) =>
        current
          ? {
              ...current,
              activeVersion: current.bundledVersion,
              activeSource: "bundled",
            }
          : current,
      );
      setPhase({ kind: "idle" });
      void refreshInfo();
    } catch (error) {
      if (isMissingCommand(error)) {
        setReadOnly(true);
        setNote(t("upgrade.note.rollbackUnsupported"));
        return;
      }
      const { code } = toBridgeError(error);
      if (code === "NOT_FOUND") {
        // 没有可回退的版本，等价于已经在用自带的版本。
        setInfo((current) =>
          current
            ? { ...current, activeVersion: current.bundledVersion, activeSource: "bundled" }
            : current,
        );
        setPhase({ kind: "idle" });
        void refreshInfo();
        return;
      }
      setPhase({
        kind: "failed",
        operation: "rollback",
        code,
        targetVersion: null,
      });
    }
  }, [bridge, refreshInfo]);

  const rollback = useCallback(() => {
    void runRollback();
  }, [runRollback]);

  const retry = useCallback(() => {
    const current = phaseRef.current;
    if (current.kind !== "failed") return;
    if (current.operation === "rollback") {
      void runRollback();
      return;
    }
    const version = current.targetVersion ?? candidateRef.current?.version;
    if (!version) {
      startCheck();
      return;
    }
    const candidate =
      candidateRef.current?.version === version
        ? candidateRef.current
        : { version, size: 0 };
    runUpgrade(candidate);
  }, [runRollback, runUpgrade, startCheck]);

  const dismiss = useCallback(() => {
    setNote(null);
    setPhase({ kind: "idle" });
  }, []);

  const copyDiagnostics = useCallback(() => {
    const current = phaseRef.current;
    const payload = {
      bundledVersion: info?.bundledVersion ?? null,
      activeVersion: info?.activeVersion ?? null,
      activeSource: info?.activeSource ?? null,
      restartRequired: info?.restartRequired ?? null,
      stage: current.kind,
      targetVersion: targetRef.current,
      code: current.kind === "failed" ? current.code : null,
    };
    navigator.clipboard
      .writeText(JSON.stringify(payload, null, 2))
      .then(() => {
        setCopyState("ok");
      })
      .catch(() => {
        setCopyState("error");
      })
      .finally(() => {
        if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
        copyTimerRef.current = window.setTimeout(() => setCopyState("idle"), COPY_FLASH_MS);
      });
  }, [info]);

  return {
    phase,
    info,
    note,
    copyState,
    readOnly,
    fromChat,
    connected,
    startCheck,
    startUpgrade,
    cancelUpgrade,
    rollback,
    retry,
    dismiss,
    copyDiagnostics,
  };
}

function statusText(phase: UpgradePhase, info: CoreInfo | null, connected: boolean): string {
  switch (phase.kind) {
    case "loading":
      return t("upgrade.loading");
    case "unsupported":
      return t("upgrade.unavailable");
    case "idle":
      if (!info) return t("upgrade.unavailable");
      if (info.activeSource === "installed") {
        const bundled = info.bundledVersion
          ? t("upgrade.idle.installedBundled", { version: info.bundledVersion })
          : "";
        return `${t("upgrade.idle.using", {
          version: info.activeVersion || t("upgrade.idle.installedVersion"),
        })}${bundled}`;
      }
      return info.activeVersion
        ? t("upgrade.idle.using", { version: info.activeVersion })
        : t("upgrade.idle.usingBundled");
    case "checking":
      return t("upgrade.checking");
    case "up_to_date":
      return info?.activeVersion
        ? t("upgrade.upToDateVersion", { version: info.activeVersion })
        : t("upgrade.upToDate");
    case "available": {
      const size = formatByteSize(phase.candidate.size);
      return t("upgrade.available", {
        version: phase.candidate.version,
        size: size ? t("upgrade.availableSize", { size }) : "",
      });
    }
    case "unreachable":
      return t("upgrade.unreachable");
    case "downloading": {
      const ratio =
        phase.total && phase.total > 0 ? phase.received / phase.total : null;
      const percent =
        ratio === null ? null : Math.min(100, Math.max(0, Math.floor(ratio * 100)));
      return percent === null
        ? t("upgrade.downloading")
        : t("upgrade.downloadingPercent", { percent });
    }
    case "verifying":
      return t("upgrade.verifying");
    case "installing":
      return t("upgrade.installing");
    case "working":
      return t("upgrade.working");
    case "done":
      return t(
        phase.restartRequired
          ? "upgrade.done.restart"
          : connected
            ? "upgrade.done.reconnect"
            : "upgrade.done.nextConnect",
      );
    case "failed":
      return "";
  }
}

/** 只随阶段变化：进度百分比变化不触发 aria-live 重复播报。 */
function announceText(
  phase: UpgradePhase,
  info: CoreInfo | null,
  connected: boolean,
): string {
  switch (phase.kind) {
    case "loading":
      return t("upgrade.announce.loading");
    case "unsupported":
      return t("upgrade.announce.unavailable");
    case "idle":
      return statusText(phase, info, connected);
    case "checking":
      return t("upgrade.announce.checking");
    case "up_to_date":
      return t("upgrade.upToDate");
    case "available":
      return t("upgrade.announce.available", { version: phase.candidate.version });
    case "unreachable":
      return statusText(phase, info, connected);
    case "downloading":
      return t("upgrade.announce.downloading");
    case "verifying":
      return t("upgrade.announce.verifying");
    case "installing":
      return t("upgrade.announce.installing");
    case "working":
      return t("upgrade.announce.working");
    case "done":
      return statusText(phase, info, connected);
    case "failed":
      // 失败块用 role="alert" 播报，避免重复。
      return "";
  }
}

/** 升级任务本身才标注来源；检查、可升级、回滚结果都不标注。 */
function showsOrigin(phase: UpgradePhase): boolean {
  return (
    phase.kind === "downloading" ||
    phase.kind === "verifying" ||
    phase.kind === "installing" ||
    phase.kind === "working" ||
    phase.kind === "done" ||
    (phase.kind === "failed" && phase.operation === "upgrade")
  );
}

function statusTone(phase: UpgradePhase): string {  if (phase.kind === "failed") return "is-error";
  if (phase.kind === "unreachable") return "is-warn";
  if (phase.kind === "done") return "is-ok";
  if (phase.kind === "unsupported") return "is-muted";
  return "";
}

function failureReason(phase: Extract<UpgradePhase, { kind: "failed" }>): string {
  if (phase.operation === "rollback") return t("upgrade.failure.rollback");
  const code = (phase.code ?? "").toUpperCase();
  if (code.includes("HASH") || code.includes("CHECKSUM") || code.includes("INTEGRITY")) {
    return t("upgrade.failure.hash");
  }
  if (code.includes("SOURCE")) return t("upgrade.failure.source");
  if (code.includes("DISK")) return t("upgrade.failure.disk");
  if (code.includes("BUSY")) return t("upgrade.failure.busy");
  if (code.includes("NOT_FOUND")) return t("upgrade.failure.notFound");
  if (code.includes("DOWNLOAD") || code.includes("NETWORK") || code.includes("UNREACH")) {
    return t("upgrade.failure.download");
  }
  if (code.includes("INSTALL") || code.includes("PERMISSION")) {
    return t("upgrade.failure.install");
  }
  return t("upgrade.failure.generic");
}

export function RuntimeUpgradeRow({
  controller,
}: {
  controller: RuntimeUpgradeController;
}) {
  const t = useT();
  const { phase, info, note, copyState, fromChat, connected } = controller;
  const actionsRef = useRef<HTMLDivElement>(null);

  // 点击后按钮会随状态换掉；焦点掉到 body 时接回新出现的第一个动作。
  useLayoutEffect(() => {
    if (typeof document === "undefined") return;
    if (document.activeElement !== document.body) return;
    actionsRef.current?.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
  }, [phase.kind]);

  const text = statusText(phase, info, connected);
  const progress =
    phase.kind === "downloading" && phase.total && phase.total > 0
      ? Math.min(100, Math.max(0, Math.floor((phase.received / phase.total) * 100)))
      : null;
  const indeterminate =
    phase.kind === "verifying" ||
    phase.kind === "installing" ||
    phase.kind === "working" ||
    (phase.kind === "downloading" && progress === null);

  return (
    <div className="settings-row core-upgrade">
      <div className="core-upgrade__main">
        <div className="settings-row__label">{t("upgrade.row.label")}</div>
        <div className="settings-row__value">{t("upgrade.row.help")}</div>

        <p className="sr-only" role="status" aria-live="polite">
          {announceText(phase, info, connected)}
        </p>

        {phase.kind === "failed" ? (
          <div className="core-upgrade__fail" role="alert">
            <p>{failureReason(phase)}</p>
            <p>
              {phase.operation === "rollback"
                ? t("upgrade.failure.keptRollback")
                : t("upgrade.failure.keptUpgrade")}
            </p>
            <p>
              {phase.operation === "rollback"
                ? t("upgrade.failure.nextRollback")
                : t("upgrade.failure.nextUpgrade")}
            </p>
          </div>
        ) : (
          <p className={`core-upgrade__status ${statusTone(phase)}`}>{text}</p>
        )}

        {fromChat && showsOrigin(phase) ? (
          <p className="core-upgrade__origin">{t("upgrade.origin")}</p>
        ) : null}

        {phase.kind === "idle" && info?.restartRequired ? (
          <p className="core-upgrade__note">{t("upgrade.note.restart")}</p>
        ) : null}
        {note ? <p className="core-upgrade__note">{note}</p> : null}

        {phase.kind === "downloading" ||
        phase.kind === "verifying" ||
        phase.kind === "installing" ||
        phase.kind === "working" ? (
          <div
            className={`core-upgrade__bar ${indeterminate ? "is-indeterminate" : ""}`}
            role="progressbar"
            aria-label={t("upgrade.progressAria")}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={progress ?? undefined}
          >
            <span style={progress === null ? undefined : { width: `${progress}%` }} />
          </div>
        ) : null}
      </div>

      {controller.readOnly ? null : (
        <div className="settings-row__aside core-upgrade__actions" ref={actionsRef}>
        {(phase.kind === "idle" || phase.kind === "up_to_date") &&
        info?.activeSource === "installed" ? (
          <button type="button" className="btn btn--ghost" onClick={controller.rollback}>
            {t("upgrade.action.rollback")}
          </button>
        ) : null}

        {phase.kind === "available" ? (
          <button type="button" className="btn btn--primary" onClick={controller.startUpgrade}>
            {t("upgrade.action.upgrade")}
          </button>
        ) : null}

        {phase.kind === "unreachable" ? (
          <button type="button" className="btn btn--ghost" onClick={controller.startCheck}>
            {t("console.probe.again")}
          </button>
        ) : null}

        {phase.kind === "downloading" || phase.kind === "verifying" ? (
          <button type="button" className="btn btn--ghost" onClick={controller.cancelUpgrade}>
            {t("common.cancel")}
          </button>
        ) : null}

        {phase.kind === "done" ? (
          <button type="button" className="btn btn--ghost" onClick={controller.dismiss}>
            {t("common.close")}
          </button>
        ) : null}

        {phase.kind === "failed" ? (
          <>
            <button type="button" className="btn btn--ghost" onClick={controller.retry}>
              {t("trial.flow.retry")}
            </button>
            <button type="button" className="btn btn--link" onClick={controller.copyDiagnostics}>
              {copyState === "ok"
                ? t("chat.copy.copied")
                : copyState === "error"
                  ? t("chat.copy.failed")
                  : t("upgrade.action.copyDiagnostics")}
            </button>
          </>
        ) : null}
        </div>
      )}
    </div>
  );
}
