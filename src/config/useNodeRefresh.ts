import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  AgentBridge,
  NodeRefreshClassResult,
  NodeRefreshReport,
  NodeRefreshSettings,
  ServerSyncChanged,
  ServerSyncData,
  ServerSyncFailure,
} from "../agent/bridge";
import { AGENT_EVENTS } from "../agent/protocol";
import type {
  NodeRefreshProgressPayload,
  NodeRefreshSource,
} from "../agent/protocol";

export const NODE_REFRESH_SOURCES: readonly NodeRefreshSource[] = [
  "servers",
  "seed",
  "community",
  "subscriptions",
];

export type NodeRefreshRowPhase = "waiting" | "running" | "done";

export interface NodeRefreshRow {
  phase: NodeRefreshRowPhase;
  result: NodeRefreshClassResult | null;
}

export type NodeRefreshSummary =
  | { kind: "background" }
  | { kind: "updated"; added: number; removed: number }
  | { kind: "failed"; count: number }
  | { kind: "skipped" }
  | { kind: "unchanged" };

export type NodeRefreshSwitch =
  | "servers_enabled"
  | "seed_enabled"
  | "subscriptions_enabled";

export interface NodeRefreshController {
  settings: NodeRefreshSettings | null;
  /** 读 / 写开关失败；行内给一句，不拦手动同步。 */
  settingsError: unknown | null;
  /** 最近一轮的完整报告；设置页重新打开时也靠它恢复。 */
  report: NodeRefreshReport | null;
  rows: Record<NodeRefreshSource, NodeRefreshRow>;
  /** 是否已经有一轮可展示（进行中或已结束）。 */
  hasRound: boolean;
  /** 本轮是否还在跑（手动或后台）。 */
  active: boolean;
  /** 手动调用撞上后台轮：总结行显示「后台同步中…」。 */
  background: boolean;
  busy: boolean;
  summary: NodeRefreshSummary | null;
  /** `node_refresh_all` 命令级错误（store 不可用）。 */
  error: unknown | null;
  pendingSwitch: NodeRefreshSwitch | null;
  reloadSettings(): Promise<void>;
  setEnabled(key: NodeRefreshSwitch, enabled: boolean): Promise<void>;
  sync(): Promise<void>;
}

interface Options {
  /** 托管类完成：手动用 `data.servers` 落地；定时轮没有列表，调用方自行重拉。 */
  onServersSynced?: (result: {
    data: ServerSyncData | null;
    changed: ServerSyncChanged[];
    failed: ServerSyncFailure[];
  }) => void;
}

/** 定时轮的跳过的类不发事件，没有「全部结束」信号：最后一条之后再等一会儿算收尾。 */
const IDLE_DONE_MS = 1500;

type Rows = Record<NodeRefreshSource, NodeRefreshRow>;

function emptyRows(phase: NodeRefreshRowPhase): Rows {
  return {
    servers: { phase, result: null },
    seed: { phase, result: null },
    community: { phase, result: null },
    subscriptions: { phase, result: null },
  };
}

function rowsFromReport(report: NodeRefreshReport): Rows {
  return {
    servers: { phase: "done", result: report.servers },
    seed: { phase: "done", result: report.seed },
    community: { phase: "done", result: report.community },
    subscriptions: { phase: "done", result: report.subscriptions },
  };
}

function skippedResult(): NodeRefreshClassResult {
  return { state: "skipped", reason: null, node_count: 0, added: 0, removed: 0 };
}

interface RoundRef {
  runId: string;
  trigger: "manual" | "scheduled";
  done: boolean;
  /** 本轮首个事件的 emitted_at；定时轮没有命令返回，报告时间靠它。 */
  startedAt: string;
  /** 本轮最后一个事件的 emitted_at。 */
  finishedAt: string;
}

export function useNodeRefresh(
  bridge: AgentBridge | null,
  { onServersSynced }: Options = {},
): NodeRefreshController {
  const [settings, setSettings] = useState<NodeRefreshSettings | null>(null);
  const [settingsError, setSettingsError] = useState<unknown | null>(null);
  const [rows, setRows] = useState<Rows>(() => emptyRows("waiting"));
  const [report, setReport] = useState<NodeRefreshReport | null>(null);
  const [active, setActive] = useState(false);
  const [background, setBackground] = useState(false);
  const [pendingSync, setPendingSync] = useState(false);
  const [pendingSwitch, setPendingSwitch] = useState<NodeRefreshSwitch | null>(
    null,
  );
  const [error, setError] = useState<unknown | null>(null);

  const roundRef = useRef<RoundRef | null>(null);
  const doneTimer = useRef<number | null>(null);
  const pendingSyncRef = useRef(false);
  const onServersRef = useRef(onServersSynced);
  onServersRef.current = onServersSynced;
  const rowsRef = useRef(rows);
  rowsRef.current = rows;

  const clearDoneTimer = useCallback(() => {
    if (doneTimer.current !== null) {
      window.clearTimeout(doneTimer.current);
      doneTimer.current = null;
    }
  }, []);

  /** 收尾：没收到事件的类按「已跳过」落位，避免行永远停在「同步中」。 */
  const finishRound = useCallback(() => {
    clearDoneTimer();
    setRows((prev) => {
      const next = { ...prev };
      for (const source of NODE_REFRESH_SOURCES) {
        if (next[source].phase !== "done") {
          next[source] = { phase: "done", result: skippedResult() };
        }
      }
      return next;
    });
    if (roundRef.current) roundRef.current.done = true;
    setActive(false);
    setBackground(false);
  }, [clearDoneTimer]);

  const scheduleIdleDone = useCallback(
    (runId: string) => {
      clearDoneTimer();
      doneTimer.current = window.setTimeout(() => {
        doneTimer.current = null;
        if (roundRef.current?.runId === runId) finishRound();
      }, IDLE_DONE_MS);
    },
    [clearDoneTimer, finishRound],
  );

  // 一轮结束时把逐类结果拼成「最近一轮报告」，离开设置页也不丢。
  useEffect(() => {
    if (active) return;
    const round = roundRef.current;
    if (!round || round.done !== true) return;
    if (!NODE_REFRESH_SOURCES.every((source) => rows[source].phase === "done")) {
      return;
    }
    const classOf = (source: NodeRefreshSource): NodeRefreshClassResult =>
      rows[source].result ?? skippedResult();
    setReport((prev) => ({
      run_id: round.runId,
      trigger: round.trigger,
      // 时间只取本轮：本轮没收到事件时留空，不沿用上一轮。
      started_at: round.startedAt,
      finished_at: round.finishedAt,
      servers: { ...classOf("servers"), data: prev?.servers.data ?? null },
      seed: classOf("seed"),
      community: classOf("community"),
      subscriptions: {
        ...classOf("subscriptions"),
        items: prev?.subscriptions.items ?? [],
      },
    }));
  }, [active, rows]);

  const handleProgress = useCallback(
    (payload: NodeRefreshProgressPayload) => {
      const sameRun = roundRef.current?.runId === payload.run_id;
      if (!sameRun) {
        roundRef.current = {
          runId: payload.run_id,
          trigger: payload.trigger,
          done: false,
          startedAt: payload.emitted_at,
          finishedAt: payload.emitted_at,
        };
        clearDoneTimer();
        setRows(emptyRows("waiting"));
        setActive(true);
        setBackground(payload.trigger === "scheduled");
      } else if (roundRef.current) {
        if (!roundRef.current.startedAt) {
          roundRef.current.startedAt = payload.emitted_at;
        }
        roundRef.current.finishedAt = payload.emitted_at;
      }
      if (payload.phase === "started") {
        // 有类真的在跑：空闲收尾计时作废，等它的 finished。
        clearDoneTimer();
        setRows((prev) => ({
          ...prev,
          [payload.source]: { phase: "running", result: null },
        }));
        return;
      }
      const result: NodeRefreshClassResult = {
        state: payload.state ?? "error",
        reason: payload.reason,
        node_count: payload.node_count,
        added: payload.added,
        removed: payload.removed,
      };
      setRows((prev) => ({
        ...prev,
        [payload.source]: { phase: "done", result },
      }));
      // 托管类真正跑过：没有命令返回值时（定时轮 / 撞车）用事件里的变化重拉列表。
      if (
        payload.source === "servers" &&
        !pendingSyncRef.current &&
        (result.state === "updated" ||
          result.state === "unchanged" ||
          result.state === "error")
      ) {
        onServersRef.current?.({
          data: null,
          changed: payload.changed ?? [],
          failed: payload.failed ?? [],
        });
      }
      // 订阅是最后一类：它的 finished 就是本轮结束。
      if (payload.source === "subscriptions") {
        finishRound();
      } else {
        scheduleIdleDone(payload.run_id);
      }
    },
    [clearDoneTimer, finishRound, scheduleIdleDone],
  );

  useEffect(() => {
    if (!bridge) return;
    return bridge.subscribe((event) => {
      if (event.name === AGENT_EVENTS.nodeRefreshProgress) {
        handleProgress(event.payload);
      }
    });
  }, [bridge, handleProgress]);

  useEffect(() => clearDoneTimer, [clearDoneTimer]);

  const reloadSettings = useCallback(async () => {
    if (!bridge) return;
    try {
      setSettings(await bridge.nodeRefreshSettingsGet());
      setSettingsError(null);
    } catch (failure) {
      setSettingsError(failure);
    }
  }, [bridge]);

  useEffect(() => {
    void reloadSettings();
  }, [reloadSettings]);

  const setEnabled = useCallback(
    async (key: NodeRefreshSwitch, enabled: boolean) => {
      if (!bridge || pendingSwitch !== null) return;
      setPendingSwitch(key);
      try {
        const patch =
          key === "servers_enabled"
            ? { servers_enabled: enabled }
            : key === "seed_enabled"
              ? { seed_enabled: enabled }
              : { subscriptions_enabled: enabled };
        const next = await bridge.nodeRefreshSettingsSet(patch);
        setSettings(next);
        setSettingsError(null);
      } catch (failure) {
        setSettingsError(failure);
      } finally {
        setPendingSwitch(null);
      }
    },
    [bridge, pendingSwitch],
  );

  const sync = useCallback(async () => {
    if (!bridge || pendingSyncRef.current) return;
    pendingSyncRef.current = true;
    setPendingSync(true);
    setError(null);
    // 手动开始时先把四行置为「等待」；撞上一轮正在跑的保持它的现场。
    if (!roundRef.current || roundRef.current.done) {
      setRows(emptyRows("waiting"));
      setActive(true);
    }
    try {
      const result = await bridge.nodeRefreshAll();
      const inFlight = NODE_REFRESH_SOURCES.every(
        (source) =>
          result[source].state === "skipped" &&
          result[source].reason === "in_flight",
      );
      if (inFlight) {
        // 后台已经在跑：挂到那一轮的事件上，不排队、也不把它当失败。
        if (roundRef.current?.runId !== result.run_id) {
          roundRef.current = {
            runId: result.run_id,
            trigger: result.trigger,
            done: false,
            startedAt: "",
            finishedAt: "",
          };
          setRows(emptyRows("running"));
        }
        setActive(true);
        setBackground(true);
        // 正在跑的那一类会自己发 finished 并重排收尾；只有事件已经走完才立即兜底。
        if (
          NODE_REFRESH_SOURCES.every(
            (source) => rowsRef.current[source].phase === "done",
          )
        ) {
          scheduleIdleDone(result.run_id);
        }
        return;
      }
      clearDoneTimer();
      roundRef.current = {
        runId: result.run_id,
        trigger: result.trigger,
        done: true,
        startedAt: result.started_at,
        finishedAt: result.finished_at,
      };
      setRows(rowsFromReport(result));
      setReport(result);
      setActive(false);
      setBackground(false);
      if (result.servers.data !== null) {
        onServersRef.current?.({
          data: result.servers.data,
          changed: result.servers.data.changed,
          failed: result.servers.data.failed,
        });
      }
    } catch (failure) {
      setError(failure);
      setActive(false);
      setRows(report ? rowsFromReport(report) : emptyRows("waiting"));
    } finally {
      pendingSyncRef.current = false;
      setPendingSync(false);
    }
  }, [bridge, clearDoneTimer, report, scheduleIdleDone]);

  const summary = useMemo<NodeRefreshSummary | null>(() => {
    if (active) return background ? { kind: "background" } : null;
    if (!report) return null;
    const classes = [
      report.servers,
      report.seed,
      report.community,
      report.subscriptions,
    ];
    const updated = classes.filter((item) => item.state === "updated");
    if (updated.length > 0) {
      // 用本轮增删，不用 node_count（订阅类那是去重总量，会虚高）。
      const added = updated.reduce((sum, item) => sum + Math.max(0, item.added), 0);
      const removed = updated.reduce(
        (sum, item) => sum + Math.max(0, item.removed),
        0,
      );
      return { kind: "updated", added, removed };
    }
    const failed = classes.filter(
      (item) =>
        item.state === "offline" ||
        item.state === "invalid" ||
        item.state === "error",
    );
    if (failed.length > 0) return { kind: "failed", count: failed.length };
    if (classes.every((item) => item.state === "skipped")) {
      return { kind: "skipped" };
    }
    return { kind: "unchanged" };
  }, [active, background, report]);

  return {
    settings,
    settingsError,
    report,
    rows,
    hasRound: active || report !== null,
    active,
    background,
    busy: pendingSync || active,
    summary,
    error,
    pendingSwitch,
    reloadSettings,
    setEnabled,
    sync,
  };
}
