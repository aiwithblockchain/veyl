import { useCallback, useEffect, useMemo, useState } from "react";
import { toBridgeError } from "../agent/errors";
import { getAppUpdateClient } from "./client";
import type { AppUpdateController, AppUpdateEvent, AppUpdateSnapshot } from "./types";
import { EMPTY_UPDATE_SNAPSHOT } from "./types";

function applyEvent(
  snapshot: AppUpdateSnapshot,
  event: AppUpdateEvent,
): AppUpdateSnapshot {
  switch (event.type) {
    case "progress":
      // 已经就绪或正在安装：迟到的进度事件不能把提示打回下载中。
      if (snapshot.status === "ready" || snapshot.status === "installing") {
        return snapshot;
      }
      return { ...snapshot, status: "downloading", percent: event.percent };
    case "ready":
      return {
        ...snapshot,
        status: "ready",
        version: event.version,
        notes: event.notes,
        size: event.size > 0 ? event.size : snapshot.size,
        percent: 100,
        error: null,
      };
    case "failed":
      if (event.manual) {
        return {
          ...snapshot,
          status: "error",
          error: event.message,
        };
      }
      // 就绪之后不存在的失败不把提示打回；安装中的静默失败要放行，不能继续锁屏。
      if (snapshot.status === "ready") return snapshot;
      return { ...snapshot, status: "idle", percent: null, error: null };
  }
}

/** 命令返回的快照可能比事件旧：就绪 / 安装中不能被迟到的查询打回下载中。 */
function preferNewer(
  current: AppUpdateSnapshot,
  next: AppUpdateSnapshot,
): AppUpdateSnapshot {
  const currentTerminal =
    current.status === "ready" || current.status === "installing";
  const nextTerminal = next.status === "ready" || next.status === "installing";
  return currentTerminal && !nextTerminal ? current : next;
}

function errorReason(error: unknown): string {
  const normalized = toBridgeError(error);
  return normalized.hasMessage ? normalized.message : "";
}

/** 主界面首帧最多等这么久；IPC 卡住时不能把整个应用锁在启动态。 */
const STATUS_TIMEOUT_MS = 1_500;
/** 安装锁的上限：安装完成但重启没发生（后端已知缺陷）时，不能把用户永远锁在一屏。 */
const INSTALLING_TIMEOUT_MS = 30_000;

/**
 * 自动升级的全局状态。启动时读一次快照并订阅事件；
 * 下载完成（ready）之前不产生任何可见提示，是否显示由各界面自己判断。
 */
export function useAppUpdate(): AppUpdateController {
  const client = useMemo(() => getAppUpdateClient(), []);
  const [snapshot, setSnapshot] = useState<AppUpdateSnapshot>(EMPTY_UPDATE_SNAPSHOT);
  const [loaded, setLoaded] = useState(false);
  const [dismissedVersion, setDismissedVersion] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    // 超时按 idle 放行；迟到的快照与后续事件仍然会更新状态。
    const timer = setTimeout(() => {
      if (alive) setLoaded(true);
    }, STATUS_TIMEOUT_MS);
    client
      .status()
      .then((next) => {
        if (alive) setSnapshot((current) => preferNewer(current, next));
      })
      .catch(() => {
        // 命令缺失（后端未就绪）或读取失败：降级为 idle，不打扰用户。
      })
      .finally(() => {
        clearTimeout(timer);
        if (alive) setLoaded(true);
      });
    const unsubscribe = client.subscribe((event) => {
      if (!alive) return;
      setSnapshot((current) => applyEvent(current, event));
    });
    return () => {
      alive = false;
      clearTimeout(timer);
      unsubscribe();
    };
  }, [client]);

  // installing 是整屏锁：超时按 idle 放行主界面；期间任何新状态都立刻接管。
  useEffect(() => {
    if (snapshot.status !== "installing") return;
    const timer = setTimeout(() => {
      setSnapshot((current) =>
        current.status === "installing"
          ? { ...current, status: "idle", percent: null }
          : current,
      );
    }, INSTALLING_TIMEOUT_MS);
    return () => clearTimeout(timer);
  }, [snapshot.status]);

  const check = useCallback(
    (manual: boolean) => {
      if (manual) {
        setSnapshot((current) => ({ ...current, status: "checking", error: null }));
      }
      client
        .check(manual)
        .then((next) => {
          setSnapshot((current) => preferNewer(current, next));
        })
        .catch((error) => {
          setSnapshot((current) =>
            manual
              ? { ...current, status: "error", error: errorReason(error) }
              : { ...current, status: "idle", percent: null, error: null },
          );
        });
    },
    [client],
  );

  const install = useCallback(() => {
    setSnapshot((current) => ({ ...current, status: "installing" }));
    client.install().catch(() => {
      // 安装失败后端会清掉待安装标记；界面退回 idle，等下次检查。
      setSnapshot({ ...EMPTY_UPDATE_SNAPSHOT });
    });
  }, [client]);

  const dismiss = useCallback(() => {
    setDismissedVersion(snapshot.version);
  }, [snapshot.version]);

  return {
    snapshot,
    loaded,
    dismissed:
      snapshot.version !== null && dismissedVersion === snapshot.version,
    check,
    install,
    dismiss,
  };
}
