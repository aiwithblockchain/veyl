import { speedLabel, speedTone } from "../utils/speed";
import type { SpeedEntry } from "../types";

type Props = {
  entry: SpeedEntry | null | undefined;
};

/** 节点延迟 chip：绿 = 测得延迟，红 = 测不通，灰 = 未测 / 测速中。 */
export function SpeedBadge({ entry }: Props) {
  const tone = speedTone(entry);
  return (
    <span className={`speed-badge${tone}`}>{speedLabel(entry)}</span>
  );
}
