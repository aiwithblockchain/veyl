import { zh } from "../i18n/zh";
import type { TrafficScope } from "../types";

export function QuickSettings({ scope }: { scope: TrafficScope }) {
  return (
    <section className="quick">
      <div className="quick__head">
        <span className="quick__title">{zh.home.quickTitle}</span>
        <span className="quick__pending">{zh.home.quickPending}</span>
      </div>
      <div className="quick__card">
        <div className="quick__row">
          <span className="quick__label">{zh.home.modeLabel}</span>
          <span className="quick__value">{zh.home.modeTun}</span>
        </div>
        <div className="quick__row">
          <span className="quick__label">{zh.home.scopeLabel}</span>
          <span className="quick__value">
            {scope === "global" ? zh.home.scopeGlobal : zh.home.scopeSmart}
          </span>
        </div>
      </div>
    </section>
  );
}
