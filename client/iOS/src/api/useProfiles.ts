import { useCallback, useEffect, useState } from "react";

import { checkLinkShape, profileApi, toCommandError } from "./profileApi";
import type { CommandError, ImportResult, Profile } from "../types";

function newestFirst(list: Profile[]): Profile[] {
  return [...list].sort((a, b) => b.created_at - a.created_at);
}

/**
 * 配置管理状态。命令成功后一律重新拉 profiles_list / profiles_active，
 * 不根据返回值或本地动作猜状态。
 */
export function useProfiles() {
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [refreshingId, setRefreshingId] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<CommandError | null>(null);
  const [actionError, setActionError] = useState<CommandError | null>(null);

  const reload = useCallback(async (): Promise<void> => {
    // 包一层 Promise：即使 invoke 同步抛错，也走 rejected 分支而不是丢掉另一份数据。
    const listPromise = Promise.resolve().then(() => profileApi.list());
    const activePromise = Promise.resolve().then(() => profileApi.active());
    const [listResult, activeResult] = await Promise.allSettled([
      listPromise,
      activePromise,
    ]);

    // 两份数据各用好的一份：列表成功就更新列表，active 成功就更新 active。
    if (listResult.status === "fulfilled") {
      const sorted = newestFirst(listResult.value);
      setProfiles(sorted);
      setActiveId((current) => {
        if (activeResult.status === "fulfilled") {
          const active = activeResult.value;
          // active 必须真的在这份列表里，避免「有 active 但列表空」。
          if (active && sorted.some((profile) => profile.id === active)) {
            return active;
          }
          return sorted[0]?.id ?? null;
        }
        return current && sorted.some((profile) => profile.id === current)
          ? current
          : (sorted[0]?.id ?? null);
      });
    }
    // 列表失败时保留现有列表与 active，不用一个没有成员校验的 active 去覆盖。

    if (listResult.status === "rejected") {
      setLoadError(toCommandError(listResult.reason));
    } else if (activeResult.status === "rejected") {
      setLoadError(toCommandError(activeResult.reason));
    } else {
      setLoadError(null);
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  const run = useCallback(
    async (action: () => Promise<void>): Promise<boolean> => {
      setBusy(true);
      setActionError(null);
      try {
        await action();
        return true;
      } catch (failure) {
        setActionError(toCommandError(failure));
        return false;
      } finally {
        setBusy(false);
      }
    },
    [],
  );

  const selectProfile = useCallback(
    (id: string) =>
      run(async () => {
        try {
          await profileApi.select(id);
        } finally {
          // 失败也要重拉，避免界面停在已经不存在 / 已被改动的行上。
          await reload();
        }
      }),
    [run, reload],
  );

  const removeProfile = useCallback(
    (id: string) =>
      run(async () => {
        try {
          await profileApi.remove(id);
        } finally {
          await reload();
        }
      }),
    [run, reload],
  );

  const renameProfile = useCallback(
    (id: string, name: string) =>
      run(async () => {
        try {
          await profileApi.rename(id, name);
        } finally {
          await reload();
        }
      }),
    [run, reload],
  );

  const refreshProfile = useCallback(
    (id: string) =>
      run(async () => {
        setRefreshingId(id);
        try {
          await profileApi.refresh(id);
        } finally {
          // 401/403/429 也会写入 sync_state；失败同样要重拉列表。
          await reload();
          setRefreshingId(null);
        }
      }),
    [run, reload],
  );

  /** 自动刷新：失败只落 sync_state，不弹动作错误条。 */
  const autoRefresh = useCallback(
    async (id: string): Promise<void> => {
      try {
        await profileApi.refresh(id);
      } catch {
        // 失败原因已经写入列表的 sync_error。
      } finally {
        await reload();
      }
    },
    [reload],
  );

  const importUrl = useCallback(
    async (raw: string): Promise<ImportResult> => {
      setActionError(null);
      checkLinkShape(raw);
      const profile = await profileApi.importUrl(raw.trim());

      // 导入已经落库；选中失败只是附带问题，不能当成导入失败。
      let selectError: CommandError | null = null;
      try {
        await profileApi.select(profile.id);
      } catch (failure) {
        selectError = toCommandError(failure);
      }

      await reload();
      return { profile, selectError };
    },
    [reload],
  );

  const clearActionError = useCallback(() => setActionError(null), []);
  const reportError = useCallback(
    (error: CommandError) => setActionError(error),
    [],
  );

  return {
    profiles,
    activeId,
    loading,
    busy,
    refreshingId,
    loadError,
    actionError,
    reload,
    selectProfile,
    removeProfile,
    renameProfile,
    refreshProfile,
    autoRefresh,
    importUrl,
    clearActionError,
    reportError,
  };
}
