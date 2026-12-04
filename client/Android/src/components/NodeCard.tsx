import { zh } from "../i18n/zh";
import type { SpeedEntry, TunnelNode } from "../types";

type Props = {
  node: TunnelNode | null;
  nodeCount: number;
  latency: SpeedEntry | null;
  /** 已连接且连接的就是当前配置：延迟算当前值，否则是上次测速的缓存。 */
  latencyLive: boolean;
  loading: boolean;
  disabled: boolean;
  onOpenNodes: () => void;
};

function latencyLabel(
  entry: SpeedEntry | null,
  loading: boolean,
  live: boolean,
): string {
  if (loading) return zh.android.nodeLoading;
  if (!entry || entry.state === "untested") return zh.android.nodeUntested;
  if (entry.state === "testing") return zh.speed.testing;
  const measured =
    entry.state === "ok" && entry.delayMs !== null
      ? `${entry.delayMs} ms`
      : zh.android.nodeUnreachable;
  return live ? measured : zh.android.lastLatency(measured);
}

function latencyTone(entry: SpeedEntry | null, live: boolean): string {
  if (!live || !entry) return "";
  if (entry.state === "ok") return "is-ok";
  if (entry.state === "testing" || entry.state === "untested") return "";
  return "is-bad";
}

export function NodeCard({
  node,
  nodeCount,
  latency,
  latencyLive,
  loading,
  disabled,
  onOpenNodes,
}: Props) {
  const name =
    node?.name ??
    (nodeCount === 0 ? zh.android.nodeNone : zh.android.nodeUnselected);

  return (
    <section className="card node-card" aria-label={zh.android.nodeLabel}>
      <div className="node-card__row">
        <span className="node-card__label">{zh.android.nodeLabel}</span>
        <span className="node-card__name">{name}</span>
        <span
          className={`node-card__latency ${latencyTone(
            latency,
            latencyLive,
          )}`.trim()}
        >
          {latencyLabel(latency, loading, latencyLive)}
        </span>
      </div>
      <button
        type="button"
        className="btn btn--ghost node-card__action"
        onClick={onOpenNodes}
        disabled={disabled || loading || (nodeCount === 0 && !node)}
      >
        {zh.home.nodeHint}
      </button>
    </section>
  );
}
