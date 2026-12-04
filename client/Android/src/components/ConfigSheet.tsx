import { useState } from "react";

import { ConfigList } from "./ConfigList";
import { zh } from "../i18n/zh";
import type { CommandError, Profile } from "../types";

type Props = {
  profiles: Profile[];
  activeId: string | null;
  busy: boolean;
  refreshingId: string | null;
  /** 导入对话框打开时，抽屉整体不可交互。 */
  disabled?: boolean;
  /** 连接正在建立 / 断开：此时删除要等 op lock，先禁用。 */
  liveBusy: boolean;
  loadError: CommandError | null;
  actionError: CommandError | null;
  /** 正在连接 / 已连接的配置；删除前要先断开。 */
  liveProfileId: string | null;
  onSelect: (id: string) => Promise<boolean>;
  onRemove: (id: string) => Promise<boolean>;
  onRename: (id: string, name: string) => Promise<boolean>;
  onRefresh: (id: string) => Promise<boolean>;
  onReload: () => void;
  onClearError: () => void;
  onImport: () => void;
  onClose: () => void;
  onDisconnect: () => Promise<boolean>;
};

export function ConfigSheet({
  profiles,
  activeId,
  busy,
  refreshingId,
  disabled = false,
  liveBusy,
  loadError,
  actionError,
  liveProfileId,
  onSelect,
  onRemove,
  onRename,
  onRefresh,
  onReload,
  onClearError,
  onImport,
  onClose,
  onDisconnect,
}: Props) {
  // 列表里的改名 / 删除对话框在上层时，抽屉内容对读屏与指针都不可达。
  const [overlayOpen, setOverlayOpen] = useState(false);

  return (
    <div
      className="modal"
      role="presentation"
      inert={disabled || overlayOpen}
    >
      <div
        className="modal__backdrop"
        aria-hidden="true"
        onClick={onClose}
      />
      <section
        className="sheet"
        role="dialog"
        aria-modal="true"
        aria-labelledby="config-sheet-title"
      >
        <header className="sheet__head">
          <h2 className="sheet__title" id="config-sheet-title">
            {zh.settings.configSection}
          </h2>
          <button
            type="button"
            className="icon-button"
            aria-label={zh.actions.close}
            onClick={onClose}
          >
            <CloseIcon />
          </button>
        </header>

        <div className="sheet__body">
          <ConfigList
            profiles={profiles}
            activeId={activeId}
            busy={busy}
            refreshingId={refreshingId}
            disabled={disabled}
            liveBusy={liveBusy}
            liveProfileId={liveProfileId}
            loadError={loadError}
            actionError={actionError}
            onSelect={onSelect}
            onRemove={onRemove}
            onRename={onRename}
            onRefresh={onRefresh}
            onReload={onReload}
            onClearError={onClearError}
            onDisconnect={onDisconnect}
            onOverlayChange={setOverlayOpen}
            onDisconnectFailed={onClose}
          />
        </div>

        <footer className="sheet__foot">
          <button
            type="button"
            className="btn btn--ghost btn--block"
            onClick={onImport}
          >
            {zh.android.importSubscription}
          </button>
        </footer>
      </section>
    </div>
  );
}

function CloseIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"
      />
    </svg>
  );
}
