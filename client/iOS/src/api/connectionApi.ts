import { invoke } from "@tauri-apps/api/core";

import type {
  CommandError,
  ConnectionSnapshot,
  ConnectionSubstate,
  ConnectionPhase,
  TunnelNode,
} from "../types";

type RawSnapshot = {
  state?: ConnectionPhase;
  substate?: ConnectionSubstate | null;
  profileId?: string | null;
  node?: string | null;
  since?: string | null;
  error?: {
    code?: string;
    message?: string;
    reason?: string | null;
    hint?: string | null;
  } | null;
};

/**
 * Rust 的快照字段用 skip_serializing_if，缺省字段不会出现在 JSON 里；
 * 这里统一补成 null，界面只处理一种形状。
 */
export function normalizeSnapshot(raw: unknown): ConnectionSnapshot {
  const value = (raw ?? {}) as RawSnapshot;
  const error: CommandError | null =
    value.error &&
    typeof value.error.code === "string" &&
    typeof value.error.message === "string"
      ? {
          code: value.error.code,
          message: value.error.message,
          reason: value.error.reason ?? "",
          hint: value.error.hint ?? "",
        }
      : null;

  return {
    state: value.state ?? "idle",
    substate: value.substate ?? undefined,
    profileId: value.profileId ?? null,
    node: value.node ?? null,
    since: value.since ?? null,
    error,
  };
}

export const connectionApi = {
  connect: (profileId: string) => invoke<void>("connect", { profileId }),
  disconnect: () => invoke<void>("disconnect"),
  switchNode: (profileId: string, tag: string) =>
    invoke<void>("switch_node", { profileId, tag }),
  status: async (): Promise<ConnectionSnapshot> =>
    normalizeSnapshot(await invoke<unknown>("connection_status")),
  nodes: (profileId: string) =>
    invoke<TunnelNode[]>("profile_nodes", { profileId }),
};
