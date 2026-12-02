// 防复发守卫（referral-rewards.md 第三版 §6 / §9.11）：奖励分值是两张券的一半真源。
// 210 分 = $2.10（最低档 7 天），30 分 = $0.30（最低档 1 天），写错会直接亏钱。
import { readFileSync } from "node:fs";

import { describe, expect, it } from "vitest";

import { readReferralConfig } from "../src/referral";

const WRANGLER = readFileSync(new URL("../wrangler.jsonc", import.meta.url), "utf8");
const ZH = readFileSync(new URL("../../../src/i18n/zh.ts", import.meta.url), "utf8");
const EN = readFileSync(new URL("../../../src/i18n/en.ts", import.meta.url), "utf8");

function wranglerCents(name: string): string[] {
  const pattern = new RegExp(`"${name}"\\s*:\\s*"(\\d+)"`, "g");
  return [...WRANGLER.matchAll(pattern)].map((match) => match[1]);
}

/** 取某个 key 后面紧跟的那段文案里的美元金额（en.ts 有折行，取窗口而不是整行）。 */
function amountsAfter(source: string, key: string): string[] {
  const at = source.indexOf(`"${key}"`);
  expect(at, key).toBeGreaterThanOrEqual(0);
  return [...source.slice(at, at + 240).matchAll(/\$(\d+\.\d{2})/g)].map((match) => match[1]);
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

  it("文案金额与配置分值互相钉住，方向也钉住（$0.30 ↔ 30 分，$2.10 ↔ 210 分）", () => {
    const [refereeCents] = wranglerCents("REFERRAL_REFEREE_REWARD_CENTS");
    const [referrerCents] = wranglerCents("REFERRAL_REFERRER_REWARD_CENTS");

    for (const [lang, source] of [
      ["zh", ZH],
      ["en", EN],
    ] as const) {
      // 邀请码对话框：自己先得 $0.30，好友后得 $2.10。
      const codeHint = amountsAfter(source, "referral.dialog.hint");
      expect(codeHint, lang).toEqual(["0.30", "2.10"]);
      // 自己的推荐码卡片：好友先用码，自己得 $2.10，好友得 $0.30——方向反过来。
      const ownHint = amountsAfter(source, "referral.own.hint");
      expect(ownHint, lang).toEqual(["2.10", "0.30"]);

      expect(Number(codeHint[0]) * 100, lang).toBe(Number(refereeCents));
      expect(Number(codeHint[1]) * 100, lang).toBe(Number(referrerCents));
      expect(Number(ownHint[0]) * 100, lang).toBe(Number(referrerCents));
      expect(Number(ownHint[1]) * 100, lang).toBe(Number(refereeCents));
    }
  });
});
