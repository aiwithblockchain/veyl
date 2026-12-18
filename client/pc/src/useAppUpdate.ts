import { useEffect, useRef, useState } from "react";

import { toCommandError } from "./api";
import {
  appUpdateApi,
  applyAppUpdateEvent,
  EMPTY_UPDATE_SNAPSHOT,
  subscribeAppUpdate,
  type AppUpdateSnapshot,
} from "./update";

/** 安装等操作的失败文案；UPDATE_NOT_READY 是契约里的守卫错误码，翻成人话。 */
async function updateFailureText(failure: unknown): Promise<string> {
  const error = await toCommandError(failure);
  if (error.message === "UPDATE_NOT_READY") {
    return "更新包还没准备好。重新检查一次再安装。";
  }
  return error.message || "未知错误。";
}

/**
 * 应用更新状态：设置页的版本行与内容区顶部的更新条共用同一套订阅与动作。
 *
 * 两处各自调用本 hook 即可——事件是广播的，状态来自同一后端快照，不会漂移；
 * 下载期间两边都会挂 1 秒轮询，但在飞请求有 `check_blocked` 守卫，重复检查
 * 只会读回当前快照。
 */
export function useAppUpdate() {
  /** 自动更新快照；还没读到时为 null，界面按 idle 处理。 */
  const [update, setUpdate] = useState<AppUpdateSnapshot | null>(null);
  /** 一次性错误（安装失败等）；快照里的 error 只属于「检查 / 下载」失败。 */
  const [updateError, setUpdateError] = useState<string | null>(null);
  /** 已收到的事件计数：快照响应返回时比对，期间有新事件就丢弃这份旧快照。 */
  const updateEventSeq = useRef(0);
  const updateStatus = update?.status ?? "idle";

  /** 读一次后端快照；请求期间收到过新事件则丢弃这份旧快照并返回 null。 */
  const syncFromStatus = async (): Promise<AppUpdateSnapshot | null> => {
    const seq = updateEventSeq.current;
    let snapshot: AppUpdateSnapshot;
    try {
      snapshot = await appUpdateApi.status();
    } catch {
      return null;
    }
    return updateEventSeq.current === seq ? snapshot : null;
  };

  useEffect(() => {
    let disposed = false;
    const unsubscribe = subscribeAppUpdate((event) => {
      updateEventSeq.current += 1;
      if (event.type === "ready" || event.type === "restart_required") {
        setUpdateError(null);
      }
      setUpdate((current) => applyAppUpdateEvent(current, event));
    });
    const seq = updateEventSeq.current;
    appUpdateApi
      .status()
      .then((snapshot) => {
        // 只在还没有任何状态（事件或用户操作）时落初始快照，免得旧快照盖掉新事件。
        if (disposed || updateEventSeq.current !== seq) return;
        setUpdate((current) => current ?? snapshot);
      })
      .catch(() => {
        // 读不到更新状态不打扰界面：版本行退回「只显示版本 + 检查更新」。
      });
    return () => {
      disposed = true;
      unsubscribe();
    };
  }, []);

  // 后端自动检查失败、无更新时不发事件：停在 checking / downloading 时
  // 挂 1 秒轮询，用快照把界面带回真实状态；自动下载失败会发失败事件，
  // 界面直接进 error 并给出「重新检查」。状态一旦离开这两个态，effect
  // 清理自动停表（事件把状态推进后同样会停）。
  useEffect(() => {
    if (updateStatus !== "checking" && updateStatus !== "downloading") return;
    const timer = window.setInterval(() => {
      void syncFromStatus().then((snapshot) => {
        if (snapshot) setUpdate(snapshot);
      });
    }, 1000);
    return () => window.clearInterval(timer);
    // syncFromStatus 只读写 ref 与命令封装，随 updateStatus 每轮重建没有额外状态。
  }, [updateStatus]);

  const checkForUpdate = async () => {
    setUpdateError(null);
    setUpdate((current) => ({
      ...(current ?? EMPTY_UPDATE_SNAPSHOT),
      status: "checking",
      error: null,
    }));
    const seq = updateEventSeq.current;
    try {
      const snapshot = await appUpdateApi.check(true);
      // 检查命令返回前可能已有进度 / 失败事件落地：那时以事件为准，丢弃旧快照。
      if (updateEventSeq.current === seq) setUpdate(snapshot);
    } catch (failure) {
      const message = await updateFailureText(failure);
      if (updateEventSeq.current === seq) {
        setUpdate((current) => ({
          ...(current ?? EMPTY_UPDATE_SNAPSHOT),
          status: "error",
          error: message,
        }));
      }
    }
  };

  const installUpdate = async () => {
    if (!update || update.status !== "ready") return;
    setUpdateError(null);
    setUpdate({ ...update, status: "installing" });
    try {
      await appUpdateApi.install();
      // 能走到这里只有 macOS：包已装好但进程仍是旧版本，后端转 restart_required；
      // restart-required 事件可能先到，序号守卫保证不拿旧快照盖掉它。
      // Windows 上安装器接管进程退出，根本走不到这一行。
      const snapshot = await syncFromStatus();
      if (snapshot) setUpdate(snapshot);
    } catch (failure) {
      // 安装器没起来：后端把状态退回 ready，错误单独说，按钮留着可直接重试。
      setUpdateError(await updateFailureText(failure));
      const seq = updateEventSeq.current;
      try {
        const snapshot = await appUpdateApi.status();
        if (updateEventSeq.current === seq) setUpdate(snapshot);
      } catch {
        // 快照也读不到：仅当没有事件改写状态时，把「安装中」退回 ready 让用户重试。
        setUpdate((current) =>
          current && current.status === "installing"
            ? { ...current, status: "ready" }
            : current,
        );
      }
    }
  };

  return { update, updateStatus, updateError, checkForUpdate, installUpdate };
}
