// 防复发守卫（referral-rewards.md 第三版 §6）：奖励分值是两张券的一半真源。
// 210 分 = $2.10（最低档 7 天），30 分 = $0.30（最低档 1 天），写错会直接亏钱。
import { readFileSync } from "node:fs";

import { describe, expect, it } from "vitest";

import { readReferralConfig } from "../src/referral";

const WRANGLER = readFileSync(new URL("../wrangler.jsonc", import.meta.url), "utf8");

function wranglerCents(name: string): string[] {
  const pattern = new RegExp(`"${name}"\\s*:\\s*"(\\d+)"`, "g");
  return [...WRANGLER.matchAll(pattern)].map((match) => match[1]);
}

describe("推荐奖励配置守卫", () => {
  it("wrangler.jsonc：推荐人 210 分 / 充值人 30 分（顶层 + env.dev 各恰两处）", () => {
    const referrer = wranglerCents("REFERRAL_REFERRER_REWARD_CENTS");
    const referee = wranglerCents("REFERRAL_REFEREE_REWARD_CENTS");
    expect(referrer).toHaveLength(2);
    expect(referee).toHaveLength(2);
    expect(referrer).toEqual(["210", "210"]);
    expect(referee).toEqual(["30", "30"]);
  });

  it("控制面默认值同样是 210 / 30", () => {
    const config = readReferralConfig({ REFERRAL_ENABLED: "true" });
    expect(config.referrerRewardCents).toBe(210);
    expect(config.refereeRewardCents).toBe(30);
  });

  // TODO（C 批更新文案 key 后补回）：把界面承诺金额（$2.10 / $0.30）与这里的配置分值互相钉住。
});
