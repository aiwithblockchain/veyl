// 防复发守卫：奖励金额是 30 分（$0.30）。30 分不是 300 分，写错会变成 $3，
// 一笔 $6 首充的推荐单直接亏钱。界面文案与两侧配置必须互相钉住。
import { readFileSync } from "node:fs";

import { describe, expect, it } from "vitest";

import { readReferralConfig } from "../src/referral";

const WRANGLER = readFileSync(new URL("../wrangler.jsonc", import.meta.url), "utf8");
const ZH = readFileSync(new URL("../../../src/i18n/zh.ts", import.meta.url), "utf8");
const EN = readFileSync(new URL("../../../src/i18n/en.ts", import.meta.url), "utf8");

function wranglerRewardCents(): string[] {
  return [...WRANGLER.matchAll(/"REFERRAL_REWARD_CENTS"\s*:\s*"(\d+)"/g)].map((match) => match[1]);
}

/** 取某个 key 后面紧跟的那段文案里的美元金额；en.ts 有折行，所以取 key 之后的一段而不是整行。 */
function amountAfter(source: string, key: string): string {
  const at = source.indexOf(`"${key}"`);
  expect(at, key).toBeGreaterThanOrEqual(0);
  const match = source.slice(at, at + 200).match(/\$(\d+\.\d{2})/);
  expect(match, key).not.toBeNull();
  return match![1];
}

describe("推荐奖励配置守卫", () => {
  it("wrangler.jsonc 里 REFERRAL_REWARD_CENTS = 30 分 = $0.30（顶层 + env.dev 恰两处）", () => {
    const values = wranglerRewardCents();
    expect(values).toHaveLength(2);
    expect(values).toEqual(["30", "30"]);
  });

  it("控制面默认值同样是 30 分", () => {
    expect(readReferralConfig({ REFERRAL_ENABLED: "true" }).rewardCents).toBe(30);
  });

  it("界面承诺金额 = 配置分值（30 分 = $0.30），任一侧写错都会红", () => {
    const keys = ["referral.bind.bound", "referral.invite.hint", "referral.own.hint"];
    const amounts = [ZH, EN].flatMap((source) => keys.map((key) => amountAfter(source, key)));
    // 三处文案（中英文共六处）必须说同一个金额。
    expect(new Set(amounts)).toEqual(new Set(["0.30"]));
    const [configured] = wranglerRewardCents();
    expect(Number(amounts[0]) * 100).toBe(Number(configured));
  });
});
