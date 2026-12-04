/**
 * App 自动升级的前端契约：与 Rust 端 `app_update_*` 命令、`app-update-*` 事件一一对应。
 * 形状已冻结，见 docs/design/platform-runtime/design.md「App 自动升级」。
 */
export type AppUpdateStatus =
  | "idle"
  | "checking"
  | "downloading"
  | "ready"
  | "installing"
  | "error";

export interface AppUpdateSnapshot {
  status: AppUpdateStatus;
  currentVersion: string;
  /** 新版本号；没有新版本时为 null。 */
  version: string | null;
  notes: string | null;
  /** 安装包字节数。 */
  size: number | null;
  /** 0–100，仅 downloading 有意义。 */
  percent: number | null;
  /** 仅手动检查时非空。 */
  error: string | null;
}

export type AppUpdateEvent =
  | {
      type: "progress";
      /** null = 响应没有 Content-Length，UI 用不确定进度。 */
      percent: number | null;
      downloaded: number;
      total: number;
    }
  | { type: "ready"; version: string; notes: string | null; size: number }
  | { type: "failed"; code: string; message: string; manual: boolean };

/** App 顶部持有的控制器；连接页提示条、设置页版本行与活动栏圆点共用这一份。 */
export interface AppUpdateController {
  snapshot: AppUpdateSnapshot;
  /** 启动时读快照的第一次结果已回来（成功或失败）：未回来前不渲染主界面，避免安装中被误判为崩溃。 */
  loaded: boolean;
  /** 用户点过「稍后」：只收起提示条，圆点与设置行仍显示已就绪。 */
  dismissed: boolean;
  check(manual: boolean): void;
  install(): void;
  dismiss(): void;
}

export const EMPTY_UPDATE_SNAPSHOT: AppUpdateSnapshot = {
  status: "idle",
  currentVersion: "",
  version: null,
  notes: null,
  size: null,
  percent: null,
  error: null,
};
