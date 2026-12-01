import type { ConfigConnectMode, ConfigRouteMode } from "../agent/protocol";
import type { ExportAskState } from "../components/MobileExport";
import { t } from "../i18n";

/** 连接页两个 chip 的「问 AI」：把当前值和固定问题一起交给 AI。 */
export function modeScopePrompt(
  mode: ConfigConnectMode,
  scope: ConfigRouteMode | null,
): string {
  const modeLabel = t(mode === "tun" ? "stage.mode.tun" : "stage.mode.proxy");
  const scopeLabel = t(scope === "proxy_all" ? "stage.scope.global" : "stage.scope.smart");
  return t("advanced.modeScope", { mode: modeLabel, scope: scopeLabel });
}

/**
 * 「在其它设备上使用」弹层的「问 AI」：逐字固定（v4），只讲设备，不讲格式。
 * 改动等同于改产品文案，需走设计与 PM。
 *
 * 异常态额外附一行事实：ok / loading 没有信息量，不附。
 */
export function mobileExportPrompt(state?: ExportAskState): string {
  const base = t("advanced.mobileExport");
  if (!state || state === "ok" || state === "loading") return base;
  const factKey =
    state === "error"
      ? "advanced.mobileExport.state.error"
      : state === "login_required"
        ? "advanced.mobileExport.state.loginRequired"
        : "advanced.mobileExport.state.noReadyServer";
  return `${base}\n\n${t(factKey)}`;
}
