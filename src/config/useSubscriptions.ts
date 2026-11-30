import { useCallback, useEffect, useRef, useState } from "react";
import type { AgentBridge } from "../agent/bridge";
import type {
  SubscriptionDeleteData,
  SubscriptionDetail,
  SubscriptionRefreshData,
  SubscriptionSummary,
} from "../agent/protocol";
import { AGENT_EVENTS } from "../agent/protocol";

/** 订阅管理的数据与动作：命令返回 snake_case，这里原样保存。 */
export interface SubscriptionsController {
  list: SubscriptionSummary[];
  /** 列表里每条订阅的节点明细（`subscription_get`）；加载失败时缺省为空。 */
  details: SubscriptionDetail[];
  /** 详情拉取失败的订阅 id：这些组不把节点落进手动分组，也不给删除入口。 */
  failedDetails: ReadonlySet<string>;
  loading: boolean;
  /** 最近一次加载失败；页面只用它决定是否给错误提示。 */
  loadError: unknown | null;
  /** 正在跑的命令：`create` 或订阅 id；null 表示空闲。 */
  pending: string | null;
  reload(): Promise<void>;
  create(url: string, name?: string): Promise<SubscriptionDetail>;
  rename(subscriptionId: string, name: string): Promise<void>;
  setEnabled(subscriptionId: string, enabled: boolean): Promise<void>;
  /** 返回 null 表示后端已经在刷新这一条（CONFLICT / refresh_in_progress），不算失败。 */
  refresh(subscriptionId: string): Promise<SubscriptionRefreshData | null>;
  remove(subscriptionId: string): Promise<SubscriptionDeleteData>;
}

function conflictReason(error: unknown): string | null {
  if (typeof error !== "object" || error === null) return null;
  const details = (error as { details?: unknown }).details;
  if (typeof details !== "object" || details === null) return null;
  const reason = (details as { reason?: unknown }).reason;
  return typeof reason === "string" ? reason : null;
}

const EMPTY: SubscriptionsController = {
  list: [],
  details: [],
  failedDetails: new Set<string>(),
  loading: false,
  loadError: null,
  pending: null,
  reload: async () => {},
  create: async () => {
    throw new Error("订阅命令未接入");
  },
  rename: async () => {},
  setEnabled: async () => {},
  refresh: async () => null,
  remove: async () => ({
    removed_nodes: 0,
    kept_nodes: 0,
    current_node_changed: false,
    replacement_node_name: null,
  }),
};

export function useSubscriptions(
  bridge: AgentBridge | null | undefined,
): SubscriptionsController {
  const [list, setList] = useState<SubscriptionSummary[]>([]);
  const [details, setDetails] = useState<SubscriptionDetail[]>([]);
  const [failedDetails, setFailedDetails] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<unknown | null>(null);
  const [pending, setPending] = useState<string | null>(null);
  const generation = useRef(0);
  const reloadTimer = useRef<number | null>(null);
  /** 上一次成功的详情：单条详情拉取失败时沿用它，订阅节点不会因此掉进手动分组。 */
  const detailsRef = useRef<SubscriptionDetail[]>([]);

  const reload = useCallback(async () => {
    if (!bridge) return;
    const mine = ++generation.current;
    setLoading(true);
    try {
      const data = await bridge.subscriptionList();
      const items = data.subscriptions;
      // 一条订阅读失败不拖垮整组：缺的那条按空节点渲染，并记下 id 供界面标注。
      const failed = new Set<string>();
      const loaded = await Promise.all(
        items.map(async (summary) => {
          try {
            return await bridge.subscriptionGet(summary.id);
          } catch {
            failed.add(summary.id);
            // 有上一份详情就沿用：节点仍归属这条订阅，不把手动分组搞出假入口。
            const previous = detailsRef.current.find(
              (detail) => detail.id === summary.id,
            );
            return previous ?? { ...summary, nodes: [] };
          }
        }),
      );
      if (generation.current !== mine) return;
      setList(items);
      setDetails(loaded);
      detailsRef.current = loaded;
      setFailedDetails(failed);
      setLoadError(null);
    } catch (error) {
      if (generation.current !== mine) return;
      setLoadError(error);
    } finally {
      if (generation.current === mine) setLoading(false);
    }
  }, [bridge]);

  /** 事件与命令成功后的重拉合并成一次：定时批量 K 条时别放大成 K² 次 IPC。 */
  const scheduleReload = useCallback(() => {
    if (reloadTimer.current !== null) window.clearTimeout(reloadTimer.current);
    reloadTimer.current = window.setTimeout(() => {
      reloadTimer.current = null;
      void reload();
    }, 350);
  }, [reload]);

  useEffect(() => {
    void reload();
  }, [reload]);

  useEffect(
    () => () => {
      if (reloadTimer.current !== null) {
        window.clearTimeout(reloadTimer.current);
        reloadTimer.current = null;
      }
    },
    [],
  );

  useEffect(() => {
    if (!bridge) return;
    return bridge.subscribe((event) => {
      if (event.name === AGENT_EVENTS.subscriptionChanged) scheduleReload();
    });
  }, [bridge, scheduleReload]);

  const create = useCallback(
    async (url: string, name?: string) => {
      if (!bridge) throw new Error("订阅命令未接入");
      setPending("create");
      try {
        const detail = await bridge.subscriptionCreate(url, name);
        scheduleReload();
        return detail;
      } finally {
        setPending(null);
      }
    },
    [bridge, scheduleReload],
  );

  const rename = useCallback(
    async (subscriptionId: string, name: string) => {
      if (!bridge) return;
      setPending(subscriptionId);
      try {
        await bridge.subscriptionUpdate(subscriptionId, name);
        scheduleReload();
      } finally {
        setPending(null);
      }
    },
    [bridge, scheduleReload],
  );

  const setEnabled = useCallback(
    async (subscriptionId: string, enabled: boolean) => {
      if (!bridge) return;
      setPending(subscriptionId);
      try {
        await bridge.subscriptionSetEnabled(subscriptionId, enabled);
        scheduleReload();
      } finally {
        setPending(null);
      }
    },
    [bridge, scheduleReload],
  );

  const refresh = useCallback(
    async (subscriptionId: string) => {
      if (!bridge) return null;
      setPending(subscriptionId);
      try {
        const data = await bridge.subscriptionRefresh(subscriptionId);
        scheduleReload();
        return data;
      } catch (error) {
        if (conflictReason(error) === "refresh_in_progress") {
          // 已经在刷新：不弹错，结束本地 pending 等事件把列表带回来。
          return null;
        }
        throw error;
      } finally {
        setPending(null);
      }
    },
    [bridge, scheduleReload],
  );

  const remove = useCallback(
    async (subscriptionId: string) => {
      if (!bridge) {
        return {
          removed_nodes: 0,
          kept_nodes: 0,
          current_node_changed: false,
          replacement_node_name: null,
        };
      }
      setPending(subscriptionId);
      try {
        const data = await bridge.subscriptionDelete(subscriptionId);
        scheduleReload();
        return data;
      } finally {
        setPending(null);
      }
    },
    [bridge, scheduleReload],
  );

  if (!bridge) return EMPTY;
  return {
    list,
    details,
    failedDetails,
    loading,
    loadError,
    pending,
    reload,
    create,
    rename,
    setEnabled,
    refresh,
    remove,
  };
}
