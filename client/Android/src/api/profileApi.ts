import { invoke } from "@tauri-apps/api/core";

import { zh } from "../i18n/zh";
import { isCommandError, type CommandError, type Profile } from "../types";

/** Rust 的 reason / hint 是可选的；界面统一成四段都有，没给的填空串。 */
export function toCommandError(value: unknown): CommandError {
  if (isCommandError(value)) {
    return {
      code: value.code,
      message: value.message,
      reason: value.reason ?? "",
      hint: value.hint ?? "",
    };
  }
  // 未知 rejection 不回显原值，避免把内部信息或链接带进界面。
  return { ...zh.errors.unknown };
}

/** 提交前的形状预检；真实校验以后端返回为准。 */
export function checkLinkShape(raw: string): void {
  let url: URL;
  try {
    url = new URL(raw.trim());
  } catch {
    throw zh.importSheet.errors.invalidLink;
  }
  if (url.protocol !== "https:" || url.username !== "veyl") {
    throw zh.importSheet.errors.invalidLink;
  }
}

export const profileApi = {
  list: () => invoke<Profile[]>("profiles_list"),
  active: () => invoke<string | null>("profiles_active"),
  importUrl: (url: string) => invoke<Profile>("profile_import_url", { url }),
  select: (id: string) => invoke<void>("profile_select", { id }),
  remove: (id: string) => invoke<void>("profile_remove", { id }),
  rename: (id: string, name: string) =>
    invoke<Profile>("profile_rename", { id, name }),
  refresh: (id: string) => invoke<Profile>("profile_refresh", { id }),
};
