import { zh } from "../i18n/zh";
import type { TunnelNode } from "../types";
import { ChevronRight } from "./icons";

type Props = {
  node: TunnelNode | null;
  nodeCount: number;
  loading: boolean;
  disabled: boolean;
  onOpen: () => void;
};

export function NodeCard({
  node,
  nodeCount,
  loading,
  disabled,
  onOpen,
}: Props) {
  const name = loading
    ? zh.nodes.loading
    : (node?.name ?? (nodeCount === 0 ? zh.nodes.empty : zh.home.nodeHint));
  return (
    <section className="nodecard" aria-label={zh.home.nodeCaption}>
      <span className="nodecard__caption">{zh.home.nodeCaption}</span>
      <button
        type="button"
        className="nodecard__row"
        disabled={nodeCount === 0 || disabled}
        onClick={onOpen}
      >
        <span
          className={`nodecard__dot${node ? " is-on" : ""}`}
          aria-hidden="true"
        />
        <span className="nodecard__text">
          <span className="nodecard__name">{name}</span>
          <span className="nodecard__meta">
            {node ? zh.home.nodeAddressMasked : ""}
          </span>
        </span>
        {node ? (
          <span className="nodecard__latency">
            {zh.speed.untested}
          </span>
        ) : null}
        <ChevronRight />
      </button>
    </section>
  );
}
