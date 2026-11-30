import type { NodeListChangedPayload } from "../agent/protocol";

/** 会让「当前连接节点」过期的后台刷新：同步改了凭据，或公开节点刷新换了集合。
    撤销不加：撤销会先停隧道，不靠这条提示。 */
const STALE_REASONS: ReadonlyArray<NodeListChangedPayload["reason"]> = [
  "node_synced",
  "community_refreshed",
];

/** 周期同步发现「当前连接的节点」配置变了：两边的 id 都是本地节点 id（nod_…）。 */
export function staleConfigNodeId(
  payload: Pick<NodeListChangedPayload, "reason" | "changed_node_ids">,
  runtime: { state: string; node_id: string | null },
): string | null {
  if (!STALE_REASONS.includes(payload.reason)) return null;
  if (runtime.state !== "running" && runtime.state !== "degraded") return null;
  if (runtime.node_id === null) return null;
  return payload.changed_node_ids.includes(runtime.node_id)
    ? runtime.node_id
    : null;
}
