/** 左栏（配置列表）宽度：偏好值来自用户拖动，实际宽度再按窗口算出。 */

export const RAIL_MIN = 220;
export const RAIL_MAX = 360;
/** 没拖过时的宽度，与旧版写死的列宽一致。 */
export const RAIL_DEFAULT = 240;
/** 中间主区保底宽度：窗口不够时先压左栏。 */
export const CONSOLE_MIN = 480;

/** 宽度偏好单独带版本，换版式时旧值不参与计算。 */
export const RAIL_WIDTH_KEY = "veyl.ui.railWidth.v1";

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export function clampWidth(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

/** 读取存下来的宽度：缺失或非法返回 null（走默认宽度），合法值钳到名义范围。 */
export function parseStoredWidth(raw: string | null): number | null {
  if (raw === null) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const value = Number(trimmed);
  if (!Number.isFinite(value)) return null;
  return Math.round(clampWidth(value, RAIL_MIN, RAIL_MAX));
}

export function readRailPref(storage: StorageLike): number | null {
  try {
    return parseStoredWidth(storage.getItem(RAIL_WIDTH_KEY));
  } catch {
    return null;
  }
}

/** 只写宽度偏好，不碰其它存储，也不写数据库。 */
export function writeRailWidth(storage: StorageLike, value: number): void {
  try {
    storage.setItem(RAIL_WIDTH_KEY, String(Math.round(value)));
  } catch {
    // 存不了就只在本次会话里记住。
  }
}

/** 拖左栏时允许的最大宽度：主区保住 CONSOLE_MIN，左栏那一侧不动。 */
export function railMaxFor(windowWidth: number): number {
  return Math.max(RAIL_MIN, Math.min(RAIL_MAX, windowWidth - CONSOLE_MIN));
}

export interface RailWidth {
  rail: number;
  railMax: number;
}

/**
 * 同一窗口宽度对应唯一宽度。
 * - 没拖过就跟随默认宽度；拖过就一直用用户宽度。
 * - 窗口缩到主区吃不下时，左栏按上限压回去；放大回来恢复用户宽度。
 */
export function resolveRailWidth(
  windowWidth: number,
  pref: number | null,
): RailWidth {
  const width = Math.max(0, windowWidth);
  const railMax = railMaxFor(width);
  return {
    rail: clampWidth(pref ?? RAIL_DEFAULT, RAIL_MIN, railMax),
    railMax,
  };
}
