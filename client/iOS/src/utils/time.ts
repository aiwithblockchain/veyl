import { zh } from "../i18n/zh";

/** 最近同步时间：YYYY-MM-DD HH:MM；从未同步返回固定文案。 */
export function formatSyncTime(millis: number | null): string {
  if (millis === null) return zh.settings.neverSynced;
  const date = new Date(millis);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(
    date.getDate(),
  )} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}
