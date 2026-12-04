import { describe, expect, it } from "vitest";
import { t } from "../i18n";
import { mobileExportPrompt } from "./advancedPrompts";

const STATE_FACTS = [
  "advanced.mobileExport.state.error",
  "advanced.mobileExport.state.loginRequired",
  "advanced.mobileExport.state.noReadyServer",
] as const;

describe("mobileExportPrompt", () => {
  it("error：追加错误事实", () => {
    expect(mobileExportPrompt("error")).toContain(
      t("advanced.mobileExport.state.error"),
    );
  });

  it("login_required：追加需要登录的事实", () => {
    expect(mobileExportPrompt("login_required")).toContain(
      t("advanced.mobileExport.state.loginRequired"),
    );
  });

  it("no_ready_server：追加没有可导出服务器的事实", () => {
    expect(mobileExportPrompt("no_ready_server")).toContain(
      t("advanced.mobileExport.state.noReadyServer"),
    );
  });

  it("ok / loading / 未传状态：不追加任何事实行", () => {
    for (const state of ["ok", "loading", undefined] as const) {
      const prompt = mobileExportPrompt(state);
      for (const key of STATE_FACTS) {
        expect(prompt).not.toContain(t(key));
      }
    }
  });

  it("推荐口径跟界面走：veyl-cli 是推荐项，不再优先推荐 sing-box", () => {
    const prompt = mobileExportPrompt("ok");
    expect(prompt).toContain("veyl-cli");
    expect(prompt).toContain(t("mobile.recommended"));
    expect(prompt).not.toMatch(/优先推荐 sing-box|recommend sing-box first/);
    // 导出页早已是中间页，固定问题里不再提「弹层」。
    expect(prompt).not.toContain("弹层");
    expect(prompt).not.toContain("panel");
  });
});
