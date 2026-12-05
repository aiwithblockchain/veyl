const STORAGE_KEY = "veyl.refreshIntervalMinutes";

/** 分钟数；最短 4 小时，不提供关闭。 */
export const REFRESH_INTERVAL_OPTIONS = [240, 360, 720, 1440];

export const DEFAULT_REFRESH_INTERVAL_MINUTES = 360;

export function readRefreshIntervalMinutes(): number {
  const raw = window.localStorage.getItem(STORAGE_KEY);
  const minutes = raw === null ? NaN : Number(raw);
  return REFRESH_INTERVAL_OPTIONS.includes(minutes)
    ? minutes
    : DEFAULT_REFRESH_INTERVAL_MINUTES;
}

export function writeRefreshIntervalMinutes(minutes: number): number {
  const value = REFRESH_INTERVAL_OPTIONS.includes(minutes)
    ? minutes
    : DEFAULT_REFRESH_INTERVAL_MINUTES;
  window.localStorage.setItem(STORAGE_KEY, String(value));
  return value;
}
