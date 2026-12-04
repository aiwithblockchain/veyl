import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";

import { zh } from "../i18n/zh";
import { connectionApi, normalizeSnapshot } from "./connectionApi";
import { toCommandError } from "./profileApi";
import type {
  CommandError,
  ConnectionSnapshot,
  Profile,
  TunnelNode,
} from "../types";

type Options = {
  /** 切换成功后重新拉配置，让 selected_node 跟上后端偏好。 */
  onProfilesChanged: () => void;
  onNotice: (text: string) => void;
};

/** 切换结果：热切换 / 回退重启 / 回退后连接仍在 / 仅改选中 / 失败。 */
export type SwitchOutcome =
  | "hot"
  | "restart"
  | "recovered"
  | "selected"
  | "failed";

const IDLE: ConnectionSnapshot = {
  state: "idle",
  profileId: null,
  node: null,
  since: null,
  error: null,
};

/** 地址型 tag 全被打码时展示名会重复，用序号让它们可区分。 */
function uniqueNodeNames(list: TunnelNode[]): TunnelNode[] {
  const counts = new Map<string, number>();
  for (const node of list) {
    counts.set(node.name, (counts.get(node.name) ?? 0) + 1);
  }
  return list.map((node, index) => {
    const duplicated = (counts.get(node.name) ?? 0) > 1;
    if (node.name.trim() === "" || duplicated) {
      return { ...node, name: `节点 ${index + 1}` };
    }
    return node;
  });
}

export function useConnection(activeProfile: Profile | null, options: Options) {
  const [connection, setConnection] = useState<ConnectionSnapshot>(IDLE);
  const [statusLoading, setStatusLoading] = useState(true);
  const [switching, setSwitching] = useState(false);
  const [requestError, setRequestError] = useState<CommandError | null>(null);
  const [nodes, setNodes] = useState<TunnelNode[]>([]);
  const [nodesProfileId, setNodesProfileId] = useState<string | null>(null);
  const [nodesLoading, setNodesLoading] = useState(false);
  const [nodesError, setNodesError] = useState<CommandError | null>(null);
  const [nodesReloadKey, setNodesReloadKey] = useState(0);

  const switchingRef = useRef(false);
  const pendingSwitchRef = useRef(false);
  const switchStartedRef = useRef(false);
  const switchRestartedRef = useRef(false);
  const switchGraceTimerRef = useRef<number | null>(null);
  // 回退提示在状态文件里会保留一段时间；同一段连接只提示一次。
  const recoveredKeyRef = useRef<string | null>(null);
  const onProfilesChangedRef = useRef(options.onProfilesChanged);
  const onNoticeRef = useRef(options.onNotice);
  onProfilesChangedRef.current = options.onProfilesChanged;
  onNoticeRef.current = options.onNotice;

  const endSwitching = useCallback(() => {
    switchingRef.current = false;
    setSwitching(false);
  }, []);

  const clearSwitchGrace = useCallback(() => {
    if (switchGraceTimerRef.current !== null) {
      window.clearTimeout(switchGraceTimerRef.current);
      switchGraceTimerRef.current = null;
    }
  }, []);

  useEffect(() => clearSwitchGrace, [clearSwitchGrace]);

  const applySnapshot = useCallback(
    (snapshot: ConnectionSnapshot) => {
      setConnection(snapshot);
      // stop 失败会先报命令错误、再推一个带 error 的 idle；后者不能被清掉。
      if (snapshot.error == null) setRequestError(null);

      const transitioning =
        snapshot.state === "connecting" ||
        snapshot.state === "disconnecting";

      if (pendingSwitchRef.current && transitioning) {
        switchStartedRef.current = true;
        switchRestartedRef.current = true;
        clearSwitchGrace();
        setSwitching(true);
        return;
      }

      if (switchStartedRef.current) {
        if (transitioning) {
          switchRestartedRef.current = true;
          setSwitching(true);
          return;
        }
        switchStartedRef.current = false;
        pendingSwitchRef.current = false;
        clearSwitchGrace();
        endSwitching();
        if (snapshot.state === "connected") {
          if (snapshot.error?.code === "switch_failed") {
            const key = `${snapshot.since ?? ""}|${snapshot.node ?? ""}`;
            if (recoveredKeyRef.current !== key) {
              recoveredKeyRef.current = key;
              onNoticeRef.current(zh.connection.switchRecovered);
            }
          } else {
            onProfilesChangedRef.current();
          }
        }
        return;
      }

      if (snapshot.state === "connected") {
        if (snapshot.error?.code !== "switch_failed") {
          recoveredKeyRef.current = null;
        }
      } else if (snapshot.state === "failed" || snapshot.state === "idle") {
        recoveredKeyRef.current = null;
        endSwitching();
      }
    },
    [endSwitching, clearSwitchGrace],
  );

  // 先订阅事件，再取初值，避免两次调用之间漏掉状态变化。
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    const pull = async () => {
      try {
        const snapshot = await connectionApi.status();
        if (!disposed) applySnapshot(snapshot);
      } catch (failure) {
        if (!disposed) setRequestError(toCommandError(failure));
      }
    };

    const start = async () => {
      let listenFailure: CommandError | null = null;
      try {
        unlisten = await listen<unknown>("connection-changed", (event) => {
          if (!disposed) {
            applySnapshot(normalizeSnapshot(event.payload));
          }
        });
        if (disposed) {
          // 订阅在卸载之后才返回：立刻退订，别留悬挂监听。
          unlisten();
          unlisten = undefined;
          return;
        }
      } catch (failure) {
        listenFailure = toCommandError(failure);
      }

      await pull();
      // pull 成功会清掉 requestError；订阅失败要单独留下。
      if (!disposed && listenFailure) setRequestError(listenFailure);
      if (!disposed) setStatusLoading(false);
    };
    void start();

    const onVisibility = () => {
      if (document.visibilityState !== "visible") return;
      // TODO(A1 真机): 验证 Android WebView 的 visibilitychange 是否可靠；
      // 不稳定时改用 Tauri 的应用 / 窗口生命周期事件。
      void pull();
    };
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", onVisibility);
      unlisten?.();
    };
  }, [applySnapshot]);

  // 节点列表跟随当前查看的配置。
  useEffect(() => {
    if (!activeProfile) {
      setNodes([]);
      setNodesProfileId(null);
      setNodesLoading(false);
      setNodesError(null);
      return;
    }
    let cancelled = false;
    setNodesProfileId(activeProfile.id);
    setNodes([]);
    setNodesError(null);
    setNodesLoading(true);
    connectionApi
      .nodes(activeProfile.id)
      .then((list) => {
        if (!cancelled) setNodes(uniqueNodeNames(list));
      })
      .catch((failure) => {
        if (cancelled) return;
        setNodes([]);
        setNodesError(toCommandError(failure));
      })
      .finally(() => {
        if (!cancelled) setNodesLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [
    activeProfile?.id,
    activeProfile?.node_count,
    activeProfile?.last_synced_at,
    nodesReloadKey,
  ]);

  // 切换配置的第一帧里 nodes 还是上一套的；用 nodesProfileId 挡住，
  // 避免节点卡/测速缓存把旧节点当成新配置的节点。
  const nodesMatch =
    activeProfile !== null && nodesProfileId === activeProfile.id;
  const visibleNodes = nodesMatch ? nodes : [];
  const visibleNodesLoading = activeProfile
    ? !nodesMatch || nodesLoading
    : false;

  const selectedNode = activeProfile
    ? (visibleNodes.find(
        (node) => node.id === activeProfile.selected_node,
      ) ??
      visibleNodes[0] ??
      null)
    : null;
  const selectedId = selectedNode?.id ?? null;

  const connect = useCallback(async (profileId: string): Promise<boolean> => {
    setRequestError(null);
    try {
      await connectionApi.connect(profileId);
      return true;
    } catch (failure) {
      setRequestError(toCommandError(failure));
      return false;
    }
  }, []);

  const disconnect = useCallback(async (): Promise<boolean> => {
    setRequestError(null);
    try {
      await connectionApi.disconnect();
      return true;
    } catch (failure) {
      setRequestError(toCommandError(failure));
      return false;
    }
  }, []);

  const switchNode = useCallback(
    async (tag: string): Promise<SwitchOutcome> => {
      const profileId = activeProfile?.id;
      if (!profileId) return "failed";

      // 未连接（或连接的是别的配置）时后端只写偏好，不碰隧道。
      const wasLive =
        connection.state === "connected" &&
        connection.profileId === profileId;

      setRequestError(null);
      clearSwitchGrace();
      pendingSwitchRef.current = true;
      switchStartedRef.current = false;
      switchRestartedRef.current = false;

      try {
        // 是否真的重启隧道由后端按 profileId 判断；UI 不预判。
        await connectionApi.switchNode(profileId, tag);
        // 后端回退重启时会在命令返回前推 disconnecting/connecting。
        if (switchRestartedRef.current) {
          pendingSwitchRef.current = false;
          return "restart";
        }
        // 没有隧道状态变化时，后端只写了偏好；给事件一点时间再收尾。
        switchGraceTimerRef.current = window.setTimeout(() => {
          switchGraceTimerRef.current = null;
          if (switchStartedRef.current) return;
          pendingSwitchRef.current = false;
          endSwitching();
          onProfilesChangedRef.current();
        }, 400);
        return wasLive ? "hot" : "selected";
      } catch (failure) {
        clearSwitchGrace();
        pendingSwitchRef.current = false;
        switchStartedRef.current = false;
        switchRestartedRef.current = false;
        endSwitching();

        const error = toCommandError(failure);
        // 回退成功时命令可能报 switch_failed，但快照仍是 connected。
        if (error.code === "switch_failed") {
          try {
            const snapshot = await connectionApi.status();
            if (snapshot.state === "connected") {
              recoveredKeyRef.current = `${snapshot.since ?? ""}|${
                snapshot.node ?? ""
              }`;
              onNoticeRef.current(zh.connection.switchRecovered);
              return "recovered";
            }
          } catch {
            // 状态也读不到，按普通错误处理。
          }
        }
        setRequestError(error);
        return "failed";
      }
    },
    [
      activeProfile?.id,
      connection.state,
      connection.profileId,
      endSwitching,
      clearSwitchGrace,
    ],
  );

  const clearRequestError = useCallback(() => setRequestError(null), []);
  const clearNodesError = useCallback(() => setNodesError(null), []);
  const reloadNodes = useCallback(
    () => setNodesReloadKey((current) => current + 1),
    [],
  );

  return {
    connection,
    statusLoading,
    switching,
    requestError,
    nodes: visibleNodes,
    nodesLoading: visibleNodesLoading,
    nodesError,
    selectedNode,
    selectedId,
    connect,
    disconnect,
    switchNode,
    clearRequestError,
    // 只清命令错误，不动快照里的 error（失败态会随重试/状态变化自己消失）。
    dismissError: clearRequestError,
    clearNodesError,
    reloadNodes,
  };
}
