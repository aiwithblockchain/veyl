import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";

import {
  normalizeSpeedResult,
  normalizeSpeedSnapshot,
  speedApi,
  type SpeedSnapshotData,
} from "./speedApi";
import { toCommandError } from "./profileApi";
import { zh } from "../i18n/zh";
import type {
  CommandError,
  Profile,
  SpeedEntry,
  SpeedProgress,
  TunnelNode,
} from "../types";

const BATCH_SIZE = 4;
const BATCH_TIMEOUT_MS = 20_000;

type SpeedCache = Record<string, Record<string, SpeedEntry>>;
type BatchOutcome = "done" | "not_ready";

const UNTESTED: SpeedEntry = {
  state: "untested",
  delayMs: null,
  error: null,
  testedAt: null,
};

function timeoutError(): CommandError {
  return {
    code: "SPEED_TIMEOUT",
    message: zh.speed.timeoutError,
    reason: "",
    hint: "",
  };
}

/** 单批请求 20s；超时后不采用迟到的响应。 */
function withTimeout<T>(promise: Promise<T>, millis: number): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = window.setTimeout(() => reject(timeoutError()), millis);
    promise.then(
      (value) => {
        window.clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        window.clearTimeout(timer);
        reject(error);
      },
    );
  });
}

export function useSpeedTest(
  activeProfile: Profile | null,
  nodes: TunnelNode[],
  nodesLoading: boolean,
  canTest: boolean,
  connectedSince: string | null,
) {
  const [cache, setCache] = useState<SpeedCache>({});
  /** 每个 profile 最近一次测速时间（毫秒），用于「上次测速 HH:mm」。 */
  const [updatedAt, setUpdatedAt] = useState<Record<string, number>>({});
  const updatedAtRef = useRef(updatedAt);
  updatedAtRef.current = updatedAt;
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState<SpeedProgress | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const cacheRef = useRef(cache);
  cacheRef.current = cache;
  const runIdRef = useRef(0);
  const cancelRef = useRef(false);
  const busyRef = useRef(false);
  const keysRef = useRef<Record<string, string>>({});
  const canTestRef = useRef(canTest);
  canTestRef.current = canTest;

  const profileId = activeProfile?.id ?? null;
  const nodeKey = nodes.map((node) => node.id).join("|");

  const setEntries = useCallback(
    (targetProfileId: string, updates: Record<string, SpeedEntry>) => {
      setCache((current) => ({
        ...current,
        [targetProfileId]: {
          ...(current[targetProfileId] ?? {}),
          ...updates,
        },
      }));
    },
    [],
  );

  /** 宿主推来的快照只回填，不覆盖本地正在测速的节点。 */
  const applyEntries = useCallback(
    (targetProfileId: string, entries: Record<string, SpeedEntry>) => {
      const tags = Object.keys(entries);
      if (tags.length === 0) return;
      setCache((current) => {
        const existing = current[targetProfileId] ?? {};
        const merged = { ...existing };
        let changed = false;
        for (const tag of tags) {
          if (existing[tag]?.state === "testing") continue;
          merged[tag] = entries[tag];
          changed = true;
        }
        return changed
          ? { ...current, [targetProfileId]: merged }
          : current;
      });
    },
    [],
  );

  const noteUpdatedAt = useCallback(
    (targetProfileId: string, millis: number | null) => {
      if (millis === null) return;
      setUpdatedAt((current) => {
        const previous = current[targetProfileId];
        if (previous !== undefined && millis <= previous) return current;
        return { ...current, [targetProfileId]: millis };
      });
    },
    [],
  );

  /** 时间戳早于本地结果的快照不回灌，避免旧数据盖掉刚测的结果。 */
  const applySnapshot = useCallback(
    (snapshot: SpeedSnapshotData) => {
      if (!snapshot.profileId) return;
      const known = updatedAtRef.current[snapshot.profileId] ?? 0;
      if (snapshot.updatedAt !== null && snapshot.updatedAt < known) return;
      applyEntries(snapshot.profileId, snapshot.entries);
      noteUpdatedAt(snapshot.profileId, snapshot.updatedAt);
    },
    [applyEntries, noteUpdatedAt],
  );

  /** 节点弹层打开 / 连接变化时，从宿主内存缓存回填一次。 */
  const syncFromHost = useCallback(async () => {
    if (!profileId) return;
    try {
      applySnapshot(
        normalizeSpeedSnapshot(await speedApi.snapshot(profileId)),
      );
    } catch {
      // 快照只作回填，读不到不影响本地测速。
    }
  }, [profileId, applySnapshot]);

  useEffect(() => {
    void syncFromHost();
  }, [syncFromHost, canTest]);

  // Kotlin 服务落盘的测速结果由 Rust 经 Channel 转成 speeds-changed；挂载期常驻订阅。
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    listen<unknown>("speeds-changed", (event) => {
      if (disposed) return;
      applySnapshot(normalizeSpeedSnapshot(event.payload));
    })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [applySnapshot]);

  const stopRunning = useCallback(() => {
    runIdRef.current += 1;
    cancelRef.current = true;
    busyRef.current = false;
    setRunning(false);
    setProgress(null);
  }, []);

  // 配置刷新 / 节点集合变化：清空该 profile 的结果，并停掉进行中的测速。
  useEffect(() => {
    if (!profileId || nodesLoading) return;
    const key = `${activeProfile?.last_synced_at ?? "null"}|${nodeKey}`;
    const previous = keysRef.current[profileId];
    keysRef.current[profileId] = key;
    if (previous === undefined || previous === key) return;
    stopRunning();
    setNotice(null);
    setCache((current) => ({ ...current, [profileId]: {} }));
    setUpdatedAt((current) => {
      if (!(profileId in current)) return current;
      const next = { ...current };
      delete next[profileId];
      return next;
    });
  }, [
    profileId,
    activeProfile?.last_synced_at,
    nodeKey,
    nodesLoading,
    stopRunning,
  ]);

  // 切换查看的配置时停掉旧测速，并把遗留的「测速中」清成未测速。
  useEffect(() => {
    stopRunning();
    setNotice(null);
    setCache((current) => {
      let changed = false;
      const next: SpeedCache = {};
      for (const [pid, entries] of Object.entries(current)) {
        const cleaned: Record<string, SpeedEntry> = {};
        for (const [tag, entry] of Object.entries(entries)) {
          if (entry.state === "testing") {
            cleaned[tag] = { ...UNTESTED };
            changed = true;
          } else {
            cleaned[tag] = entry;
          }
        }
        next[pid] = cleaned;
      }
      return changed ? next : current;
    });
  }, [profileId, stopRunning]);

  useEffect(() => {
    setNotice(null);
  }, [canTest]);

  const runBatch = useCallback(
    async (
      runId: number,
      targetProfileId: string,
      tags: string[],
    ): Promise<BatchOutcome> => {
      if (runIdRef.current !== runId) return "done";

      // NOT_READY 时要把这一批还原到测速前的状态，而不是涂成失败。
      const previous: Record<string, SpeedEntry | undefined> = {};
      for (const tag of tags) {
        previous[tag] = cacheRef.current[targetProfileId]?.[tag];
      }

      const testing: Record<string, SpeedEntry> = {};
      for (const tag of tags) {
        testing[tag] = {
          state: "testing",
          delayMs: null,
          error: null,
          testedAt: null,
        };
      }
      setEntries(targetProfileId, testing);

      try {
        const raw = await withTimeout(
          speedApi.test(targetProfileId, tags),
          BATCH_TIMEOUT_MS,
        );
        if (runIdRef.current !== runId) return "done";

        const byTag = new Map(raw.map((item) => [item.tag, item]));
        const updates: Record<string, SpeedEntry> = {};
        for (const tag of tags) {
          const found = byTag.get(tag);
          updates[tag] = found
            ? normalizeSpeedResult(found)
            : {
                state: "failed",
                delayMs: null,
                error: {
                  code: "SPEED_MISSING",
                  message: zh.speed.missingResult,
                  reason: "",
                  hint: "",
                },
                testedAt: null,
              };
        }
        setEntries(targetProfileId, updates);
        let newest = 0;
        for (const entry of Object.values(updates)) {
          if (entry.testedAt !== null && entry.testedAt > newest) {
            newest = entry.testedAt;
          }
        }
        noteUpdatedAt(targetProfileId, newest > 0 ? newest : Date.now());
        return "done";
      } catch (failure) {
        if (runIdRef.current !== runId) return "done";
        const error = toCommandError(failure);

        if (error.code === "NOT_READY") {
          const restore: Record<string, SpeedEntry> = {};
          for (const tag of tags) {
            restore[tag] = previous[tag] ?? { ...UNTESTED };
          }
          setEntries(targetProfileId, restore);
          setNotice(zh.speed.autoTestHintOff);
          return "not_ready";
        }

        const state =
          error.code === "SPEED_TIMEOUT" || error.code === "TIMEOUT"
            ? "timeout"
            : "failed";
        const updates: Record<string, SpeedEntry> = {};
        for (const tag of tags) {
          updates[tag] = {
            state,
            delayMs: null,
            error,
            testedAt: null,
          };
        }
        setEntries(targetProfileId, updates);
        noteUpdatedAt(targetProfileId, Date.now());
        return "done";
      }
    },
    [setEntries, noteUpdatedAt],
  );

  const testAll = useCallback(async () => {
    if (!activeProfile || !canTest || busyRef.current || nodes.length === 0) {
      return;
    }
    setNotice(null);
    const targetProfileId = activeProfile.id;
    const tags = nodes.map((node) => node.id);
    const runId = ++runIdRef.current;
    cancelRef.current = false;
    busyRef.current = true;
    setRunning(true);
    setProgress({ done: 0, total: tags.length });

    let done = 0;
    for (let offset = 0; offset < tags.length; offset += BATCH_SIZE) {
      if (
        cancelRef.current ||
        runIdRef.current !== runId ||
        !canTestRef.current
      ) {
        break;
      }
      const batch = tags.slice(offset, offset + BATCH_SIZE);
      const outcome = await runBatch(runId, targetProfileId, batch);
      if (runIdRef.current !== runId) return;
      if (outcome === "not_ready") break;
      done += batch.length;
      setProgress({ done, total: tags.length });
    }

    if (runIdRef.current !== runId) return;
    busyRef.current = false;
    setRunning(false);
    setProgress(null);
  }, [activeProfile, canTest, nodes, runBatch]);

  // 连接建立后自动测一轮；同一配置 + 同步版本 + 节点集合只自动跑一次，
  // 之后由用户「全部测速」或逐节点「重测」触发。
  const autoTestedRef = useRef<string | null>(null);
  useEffect(() => {
    if (!canTest || !profileId || nodesLoading || nodes.length === 0) return;
    const key = `${profileId}|${connectedSince ?? ""}|${activeProfile?.last_synced_at ?? "null"}|${nodeKey}`;
    if (autoTestedRef.current === key) return;
    autoTestedRef.current = key;
    void testAll();
  }, [
    canTest,
    profileId,
    connectedSince,
    activeProfile?.last_synced_at,
    nodeKey,
    nodesLoading,
    nodes.length,
    testAll,
  ]);

  const testOne = useCallback(
    async (tag: string) => {
      if (!activeProfile || !canTest || busyRef.current) return;
      setNotice(null);
      const targetProfileId = activeProfile.id;
      const runId = ++runIdRef.current;
      cancelRef.current = false;
      busyRef.current = true;
      setRunning(true);
      await runBatch(runId, targetProfileId, [tag]);
      if (runIdRef.current !== runId) return;
      busyRef.current = false;
      setRunning(false);
    },
    [activeProfile, canTest, runBatch],
  );

  const cancel = useCallback(() => {
    cancelRef.current = true;
  }, []);

  const forgetProfile = useCallback(
    (targetProfileId: string) => {
      setCache((current) => {
        if (!(targetProfileId in current)) return current;
        const next = { ...current };
        delete next[targetProfileId];
        return next;
      });
      delete keysRef.current[targetProfileId];
      setUpdatedAt((current) => {
        if (!(targetProfileId in current)) return current;
        const next = { ...current };
        delete next[targetProfileId];
        return next;
      });
      if (profileId === targetProfileId) stopRunning();
    },
    [profileId, stopRunning],
  );

  const results = profileId ? (cache[profileId] ?? {}) : {};
  const lastTestedAt = profileId ? (updatedAt[profileId] ?? null) : null;

  return {
    results,
    lastTestedAt,
    running,
    progress,
    notice,
    testAll,
    testOne,
    cancel,
    forgetProfile,
    syncFromHost,
  };
}
