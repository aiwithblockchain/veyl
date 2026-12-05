/** 自动刷新间隔：只在打开 App / 回前台时检查，不做后台定时任务。 */

export const REFRESH_INTERVAL_KEY = "veyl.refreshIntervalMinutes";

export const REFRESH_INTERVAL_HOURS = [4, 6, 12, 24] as const;

export type RefreshIntervalHours = (typeof REFRESH_INTERVAL_HOURS)[number];

export const DEFAULT_REFRESH_INTERVAL_HOURS: RefreshIntervalHours = 6;

function isAllowed(hours: number): hours is RefreshIntervalHours {
  return (REFRESH_INTERVAL_HOURS as readonly number[]).includes(hours);
}

export function readRefreshIntervalHours(): RefreshIntervalHours {
  try {
    const raw = window.localStorage.getItem(REFRESH_INTERVAL_KEY);
    if (raw === null) return DEFAULT_REFRESH_INTERVAL_HOURS;
    const hours = Number(raw) / 60;
    return isAllowed(hours) ? hours : DEFAULT_REFRESH_INTERVAL_HOURS;
  } catch {
    return DEFAULT_REFRESH_INTERVAL_HOURS;
  }
}

export function writeRefreshIntervalHours(hours: RefreshIntervalHours): void {
  try {
    window.localStorage.setItem(REFRESH_INTERVAL_KEY, String(hours * 60));
  } catch {
    // 偏好写不进去只影响下次启动，不打断当前操作。
  }
}
