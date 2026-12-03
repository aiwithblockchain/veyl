import { zh } from "../i18n/zh";
import type { SpeedEntry, TunnelNode } from "../types";

export type FastestNode = { node: TunnelNode; entry: SpeedEntry };

/** 在已测出延迟的节点里取最快的一个；没有可用结果返回 null。 */
export function fastestNode(
  nodes: TunnelNode[],
  results: Record<string, SpeedEntry>,
): FastestNode | null {
  let fastest: FastestNode | null = null;
  for (const node of nodes) {
    const entry = results[node.id];
    if (!entry || entry.state !== "ok" || entry.delayMs === null) continue;
    if (fastest === null || entry.delayMs < (fastest.entry.delayMs ?? 0)) {
      fastest = { node, entry };
    }
  }
  return fastest;
}

/** 延迟位文案：未测 / 测速中 / 123 ms / 不可用 / 超时 / 测速失败。 */
export function speedLabel(entry: SpeedEntry | null | undefined): string {
  if (!entry || entry.state === "untested") return zh.speed.untested;
  switch (entry.state) {
    case "testing":
      return zh.speed.testing;
    case "ok":
      return entry.delayMs !== null
        ? `${entry.delayMs} ms`
        : zh.speed.failed;
    case "unavailable":
      return zh.speed.unavailable;
    case "timeout":
      return zh.speed.timeout;
    case "failed":
      return zh.speed.failed;
  }
}

export function speedTone(entry: SpeedEntry | null | undefined): string {
  if (!entry) return "";
  switch (entry.state) {
    case "ok":
      return " is-ok";
    case "unavailable":
      return " is-unavailable";
    case "timeout":
      return " is-timeout";
    case "failed":
      return " is-failed";
    default:
      return "";
  }
}

/** 主页合并控件：未测显示「测速」，有结果显示「466 ms · 重测」。 */
export function speedActionLabel(
  entry: SpeedEntry | null | undefined,
): string {
  if (!entry || entry.state === "untested") return zh.speed.test;
  if (entry.state === "testing") return zh.speed.testing;
  return zh.speed.retestMerged(speedLabel(entry));
}
