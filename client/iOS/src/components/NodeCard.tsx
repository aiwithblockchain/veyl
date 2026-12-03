import { zh } from "../i18n/zh";
import type { SpeedEntry, TunnelNode } from "../types";
import { formatAgo } from "../utils/time";
import { ChevronRight } from "./icons";

type Props = {
  node: TunnelNode | null;
  nodeCount: number;
  loading: boolean;
  disabled: boolean;
  /** 已连接的是另一套配置时，这一行是「查看的配置」而不是「当前节点」。 */
  connectedElsewhere: boolean;
  latency: SpeedEntry | null;
  onOpen: () => void;
};

/** 未连接时的节点行：整行点开节点列表，延迟只显示「上次测得」时间或未测提示。 */
export function NodeCard({
  node,
  nodeCount,
  loading,
  disabled,
  connectedElsewhere,
  latency,
  onOpen,
}: Props) {
  const name = loading
    ? zh.nodes.loading
    : (node?.name ?? (nodeCount === 0 ? zh.nodes.empty : zh.home.nodeHint));
  const caption = connectedElsewhere
    ? zh.home.viewedConfig
    : zh.home.nodeCaption;
  const testedAt =
    latency !== null &&
    (latency.state === "ok" || latency.state === "timeout")
      ? latency.testedAt
      : null;
  const hint =
    node && testedAt !== null
      ? zh.speed.lastTestedAgo(formatAgo(testedAt))
      : node
        ? zh.speed.autoTestHintOff
        : null;
  const more =
    nodeCount > 1
      ? zh.home.nodeCountHint(nodeCount)
      : nodeCount === 1
        ? zh.home.viewNodes
        : null;

  return (
    <section className="nodecard" aria-label={caption}>
      <span className="nodecard__caption">{caption}</span>
      <button
        type="button"
        className="nodecard__entry"
        disabled={nodeCount === 0 || disabled}
        aria-label={
          more !== null
            ? zh.home.nodeEntryAria(caption, name, more)
            : `${caption}：${name}`
        }
        onClick={onOpen}
      >
        <span className="nodecard__dot" aria-hidden="true" />
        <span className="nodecard__text">
          <span className="nodecard__name">{name}</span>
          {hint ? <span className="nodecard__hint">{hint}</span> : null}
        </span>
        {more !== null ? (
          <span className="nodecard__more" aria-hidden="true">
            {more}
            <ChevronRight />
          </span>
        ) : null}
      </button>
    </section>
  );
}
