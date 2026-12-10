import { t } from "../i18n";

/** hero 计时器：HH:MM:SS。 */
export function formatClock(totalSeconds: number): string {
  if (!Number.isFinite(totalSeconds) || totalSeconds < 0) return "00:00:00";
  const seconds = Math.floor(totalSeconds);
  const pad = (value: number) => String(value).padStart(2, "0");
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  return `${pad(hours)}:${pad(minutes)}:${pad(seconds % 60)}`;
}

/** 延迟读数右侧的「刚刚检测 / N 秒前检测」。 */
export function formatCheckedAgo(iso: string | null, now: number): string {
  const at = iso ? Date.parse(iso) : Number.NaN;
  if (!Number.isFinite(at)) return t("format.checking");
  const seconds = Math.max(0, Math.floor((now - at) / 1000));
  if (seconds < 5) return t("format.checkedJustNow");
  if (seconds < 60) return t("format.checkedSecondsAgo", { count: seconds });
  const minutes = Math.floor(seconds / 60);
  return minutes < 60
    ? t("format.checkedMinutesAgo", { count: minutes })
    : t("format.checkedLongAgo");
}
