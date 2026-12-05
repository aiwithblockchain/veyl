import { syncLabel, zh } from "../i18n/zh";
import type { Profile } from "../types";

/** 紧凑时间：今天只给时刻，当年给「MM-DD HH:mm」，跨年带年份避免歧义。 */
export function compactSyncTime(millis: number): string {
  const date = new Date(millis);
  const now = new Date();
  const pad = (value: number) => String(value).padStart(2, "0");
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}`;
  const sameYear = date.getFullYear() === now.getFullYear();
  if (
    sameYear &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate()
  ) {
    return zh.settings.syncToday(time);
  }
  const day = `${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  return sameYear ? `${day} ${time}` : `${date.getFullYear()}-${day} ${time}`;
}

/** 同步状态行：有 sync_error 时显示具体原因（401/403/429/网络）。 */
export function syncLine(profile: Profile): string {
  if (profile.sync_error) {
    return profile.sync_state === "failed"
      ? `${zh.settings.syncFailed} · ${profile.sync_error}`
      : profile.sync_error;
  }
  if (profile.sync_state === "never") return syncLabel("never");
  if (profile.sync_state === "unauthorized") {
    return syncLabel("unauthorized");
  }
  if (profile.last_synced_at === null) return zh.settings.neverSynced;
  return compactSyncTime(profile.last_synced_at);
}
