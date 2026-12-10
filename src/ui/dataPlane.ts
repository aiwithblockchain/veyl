import type { RuntimeView } from "../agent/protocol";

/** 健康快照的有效期；超过就当作结论未知（runtime.md §4.3）。 */
export const DATA_PLANE_FRESH_MS = 30_000;

/**
 * 已连接但没有流量。判定只在这里做一次，组件里不各写 `!health.data_plane`。
 * `degraded` 不算：它有自己的「连接不稳定」与自动重启，两个词不叠加
 * （connected-no-traffic.md §1）。
 */
export function dataPlaneDown(runtime: RuntimeView, now = Date.now()): boolean {
  if (runtime.state !== "running") return false;
  if (runtime.health.data_plane !== false) return false;
  const at = Date.parse(runtime.health.checked_at);
  return Number.isFinite(at) && now - at <= DATA_PLANE_FRESH_MS;
}

/**
 * 节点不可达：数据面已失败，且归因明确指向当前节点。
 * 未知（null / 旧后端缺字段）不猜——只有 false 才算。
 */
export function nodeUnreachable(runtime: RuntimeView, now = Date.now()): boolean {
  return dataPlaneDown(runtime, now) && runtime.health.node_reachable === false;
}

/**
 * 节点可达但流量没出去：问题只可能在本机的隧道 / 路由 / DNS 路径。
 * 与 `nodeUnreachable` 互斥，且共用 `dataPlaneDown` 的 30s 新鲜度。
 */
export function nodeReachable(runtime: RuntimeView, now = Date.now()): boolean {
  return dataPlaneDown(runtime, now) && runtime.health.node_reachable === true;
}
