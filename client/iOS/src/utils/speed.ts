import { zh } from "../i18n/zh";
import type { SpeedEntry } from "../types";

/** 延迟位文案：未测 / 测速中 / 123 ms / 不可用 / 超时 / 测速失败。 */
export function speedLabel(entry: SpeedEntry | null | undefined): string {
  if (!entry || entry.state === "untested") return zh.speed.untested;
  switch (entry.state) {
    case "testing":
      return zh.speed.testing;
    case "ok":
      return entry.delayMs !== null
        ? `${entry.delayMs} ms`
        : zh.speed.failed;
    case "unavailable":
      return zh.speed.unavailable;
    case "timeout":
      return zh.speed.timeout;
    case "failed":
      return zh.speed.failed;
  }
}

export function speedTone(entry: SpeedEntry | null | undefined): string {
  if (!entry) return "";
  switch (entry.state) {
    case "ok":
      return " is-ok";
    case "unavailable":
      return " is-unavailable";
    case "timeout":
      return " is-timeout";
    case "failed":
      return " is-failed";
    default:
      return "";
  }
}
