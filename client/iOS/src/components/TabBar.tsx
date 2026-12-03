import { zh } from "../i18n/zh";
import { GearIcon, PowerIcon } from "./icons";

export type Tab = "home" | "settings";

type Props = {
  tab: Tab;
  onChange: (tab: Tab) => void;
};

export function TabBar({ tab, onChange }: Props) {
  return (
    <nav className="tabbar" aria-label="主导航">
      <button
        type="button"
        className={`tabbar__item${tab === "home" ? " is-active" : ""}`}
        aria-current={tab === "home" ? "page" : undefined}
        onClick={() => onChange("home")}
      >
        <span className="tabbar__icon">
          <PowerIcon />
        </span>
        <span>{zh.tabs.home}</span>
      </button>
      <button
        type="button"
        className={`tabbar__item${tab === "settings" ? " is-active" : ""}`}
        aria-current={tab === "settings" ? "page" : undefined}
        onClick={() => onChange("settings")}
      >
        <span className="tabbar__icon">
          <GearIcon />
        </span>
        <span>{zh.tabs.settings}</span>
      </button>
    </nav>
  );
}
