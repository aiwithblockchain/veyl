import { speedLabel, speedTone } from "../utils/speed";
import { zh } from "../i18n/zh";
import type { SpeedEntry } from "../types";

type Props = {
  entry: SpeedEntry | null | undefined;
  /** 未连接时的缓存结果：加「上次」并转灰，避免看着像当前可用。 */
  cached?: boolean;
};

/** 节点延迟 chip：绿 = 测得延迟，红 = 测不通，灰 = 未测 / 测速中 / 上次缓存。 */
export function SpeedBadge({ entry, cached = false }: Props) {
  const hasResult =
    entry !== undefined &&
    entry !== null &&
    entry.state !== "untested" &&
    entry.state !== "testing";
  if (cached && hasResult) {
    return (
      <span className="speed-badge">
        {zh.android.lastLatency(speedLabel(entry))}
      </span>
    );
  }
  const tone = speedTone(entry);
  return (
    <span className={`speed-badge${tone}`}>{speedLabel(entry)}</span>
  );
}
