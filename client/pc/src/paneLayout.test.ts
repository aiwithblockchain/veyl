import { describe, expect, it } from "vitest";

import {
  RAIL_DEFAULT,
  RAIL_MAX,
  RAIL_MIN,
  RAIL_WIDTH_KEY,
  parseStoredWidth,
  railMaxFor,
  readRailPref,
  resolveRailWidth,
  writeRailWidth,
} from "./paneLayout";

function storage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial));
  return {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => void data.set(key, value),
  };
}

describe("paneLayout", () => {
  it("读取存量宽度：缺失、空串、非数字都退回默认", () => {
    expect(parseStoredWidth(null)).toBeNull();
    expect(parseStoredWidth("")).toBeNull();
    expect(parseStoredWidth("   ")).toBeNull();
    expect(parseStoredWidth("abc")).toBeNull();
    expect(parseStoredWidth("Infinity")).toBeNull();
  });

  it("读取存量宽度：合法值取整并钳到名义范围", () => {
    expect(parseStoredWidth("300")).toBe(300);
    expect(parseStoredWidth("  300.4  ")).toBe(300);
    expect(parseStoredWidth("120")).toBe(RAIL_MIN);
    expect(parseStoredWidth("900")).toBe(RAIL_MAX);
  });

  it("存下来的宽度按 key 读写，存储报错时不抛", () => {
    const store = storage();
    writeRailWidth(store, 268.6);
    expect(store.getItem(RAIL_WIDTH_KEY)).toBe("269");
    expect(readRailPref(store)).toBe(269);

    const broken = {
      getItem() {
        throw new Error("no storage");
      },
      setItem() {
        throw new Error("no storage");
      },
    };
    expect(readRailPref(broken)).toBeNull();
    expect(() => writeRailWidth(broken, 300)).not.toThrow();
  });

  it("上限跟着窗口走：主区保底 480，最小不低于 220", () => {
    expect(railMaxFor(1568)).toBe(360);
    expect(railMaxFor(900)).toBe(360);
    expect(railMaxFor(840)).toBe(360);
    expect(railMaxFor(720)).toBe(240);
    expect(railMaxFor(600)).toBe(220);
  });

  it("没拖过用默认宽度，拖过一用到底", () => {
    expect(resolveRailWidth(1568, null).rail).toBe(RAIL_DEFAULT);
    expect(resolveRailWidth(1568, 320).rail).toBe(320);
  });

  it("窗口缩到吃不下时把左栏压回去，放大回来恢复用户宽度", () => {
    const narrow = resolveRailWidth(720, 340);
    expect(narrow.railMax).toBe(240);
    expect(narrow.rail).toBe(240);

    expect(resolveRailWidth(1568, 340).rail).toBe(340);
  });

  it("偏好值越界也被钳住", () => {
    expect(resolveRailWidth(1568, 120).rail).toBe(RAIL_MIN);
    expect(resolveRailWidth(1568, 900).rail).toBe(RAIL_MAX);
  });
});
