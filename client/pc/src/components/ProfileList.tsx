import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
} from "react";

import type { Profile, SyncState } from "../api";

function IconPlus() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M8 3.5v9M3.5 8h9"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
      />
    </svg>
  );
}

function IconRefresh() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M12.7 6.4A5 5 0 1 0 13 8"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
      />
      <path
        d="M13 3v3.5H9.5"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function IconMore() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
      <circle cx="3.5" cy="8" r="1.2" />
      <circle cx="8" cy="8" r="1.2" />
      <circle cx="12.5" cy="8" r="1.2" />
    </svg>
  );
}

const SYNC_LABEL: Record<SyncState, string> = {
  ok: "已同步",
  failed: "上次同步失败",
  unauthorized: "链接已失效",
  never: "配置文件不参与同步",
};

export function syncLabel(state: SyncState): string {
  return SYNC_LABEL[state];
}

/** 同步时间：`YYYY-MM-DD HH:MM`，与左栏行宽匹配。 */
function formatSyncTime(millis: number): string {
  const date = new Date(millis);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(
    date.getHours(),
  )}:${pad(date.getMinutes())}`;
}

/**
 * 行内的时间读数。
 *
 * 失败时 `last_synced_at` 停在上一次成功的那一刻没动过，只写一个时间会被读成失败时刻。
 */
function syncTime(profile: Profile): string {
  if (!profile.last_synced_at) return "";
  const stamp = formatSyncTime(profile.last_synced_at);
  const stale =
    profile.sync_state === "failed" || profile.sync_state === "unauthorized";
  return ` · ${stale ? "上次成功 " : ""}${stamp}`;
}

/** 创建时间：`MM-DD HH:MM`（不带年，留给同名配置区分）。 */
function formatCreatedAt(millis: number): string {
  const date = new Date(millis);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(
    date.getMinutes(),
  )}`;
}

/** 重名的配置名。这些行要多带一个创建时间，否则同名两行看起来一模一样。 */
export function duplicatedNames(profiles: Profile[]): Set<string> {
  const counts = new Map<string, number>();
  for (const profile of profiles) {
    counts.set(profile.name, (counts.get(profile.name) ?? 0) + 1);
  }
  return new Set(
    [...counts].filter(([, count]) => count > 1).map(([name]) => name),
  );
}

/** 浮层：贴行的间距，以及离窗口边缘至少留出的距离。 */
const LAYER_GAP = 4;
const LAYER_EDGE = 8;

type LayerSpot = { top: number; left: number; width: number };

type Props = {
  profiles: Profile[];
  activeId: string | null;
  onSelect: (id: string) => void;
  onImport: (event: ReactMouseEvent<HTMLButtonElement>) => void;
  onRefresh: (id: string) => Promise<void>;
  onRename: (id: string, name: string) => void;
  onEdit: (id: string) => void;
  onDelete: (id: string) => void;
  settingsActive: boolean;
  onOpenSettings: () => void;
};

export function ProfileList({
  profiles,
  activeId,
  onSelect,
  onImport,
  onRefresh,
  onRename,
  onEdit,
  onDelete,
  settingsActive,
  onOpenSettings,
}: Props) {
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  // Esc 会先改状态、再让输入框失焦；失焦不能把按 Esc 前的内容当成新名字。
  const skipSave = useRef(false);
  const [confirmingId, setConfirmingId] = useState<string | null>(null);
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const [layerAt, setLayerAt] = useState<LayerSpot | null>(null);
  const [refreshingId, setRefreshingId] = useState<string | null>(null);
  const menuWrapRef = useRef<HTMLDivElement>(null);
  const layerRef = useRef<HTMLDivElement>(null);
  const duplicated = duplicatedNames(profiles);
  // 「更多」菜单与删除确认都是浮层，且不会同时开，共用一套坐标。
  const layerOpen = menuFor !== null || confirmingId !== null;

  // 浮层不占行的位置，也不被列表的滚动裁掉。按窗口坐标贴到行下方，
  // 下面放不下就翻到行的上方。
  const placeLayer = useCallback(() => {
    const row = menuWrapRef.current?.querySelector<HTMLElement>(".profile-row");
    const layer = layerRef.current;
    if (!row || !layer) return;
    const rect = row.getBoundingClientRect();
    const height = layer.offsetHeight;
    const below = rect.bottom + LAYER_GAP;
    setLayerAt({
      top:
        below + height > window.innerHeight - LAYER_EDGE
          ? Math.max(LAYER_EDGE, rect.top - LAYER_GAP - height)
          : below,
      left: rect.left,
      width: rect.width,
    });
  }, []);

  useLayoutEffect(() => {
    if (!layerOpen) {
      setLayerAt(null);
      return;
    }
    placeLayer();
  }, [layerOpen, menuFor, confirmingId, placeLayer]);

  const refreshProfile = async (profile: Profile) => {
    if (refreshingId) return;
    setRefreshingId(profile.id);
    try {
      await onRefresh(profile.id);
    } finally {
      setRefreshingId(null);
    }
  };

  // 点浮层外或按 Esc 收起「更多」菜单与删除确认。
  useEffect(() => {
    if (!menuFor && !confirmingId) return;
    const onPointerDown = (event: MouseEvent) => {
      if (!menuWrapRef.current?.contains(event.target as Node)) {
        setMenuFor(null);
        setConfirmingId(null);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setMenuFor(null);
        setConfirmingId(null);
      }
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [menuFor, confirmingId]);

  // 浮层按窗口坐标定位，列表一滚或窗口一变大小就会脱离那一行，索性都收起。
  useEffect(() => {
    if (!layerOpen) return;
    const onViewportChange = () => {
      setMenuFor(null);
      setConfirmingId(null);
    };
    window.addEventListener("scroll", onViewportChange, true);
    window.addEventListener("resize", onViewportChange);
    return () => {
      window.removeEventListener("scroll", onViewportChange, true);
      window.removeEventListener("resize", onViewportChange);
    };
  }, [layerOpen]);

  const startEditing = (profile: Profile) => {
    skipSave.current = false;
    setDraft(profile.name);
    setEditingId(profile.id);
  };

  const cancelEditing = () => {
    skipSave.current = true;
    setEditingId(null);
    setDraft("");
  };

  const saveName = (profile: Profile) => {
    if (skipSave.current) {
      skipSave.current = false;
      return;
    }
    const name = draft.trim();
    setEditingId(null);
    if (name === "" || name === profile.name) return;
    onRename(profile.id, name);
  };

  const layerStyle = layerAt
    ? { top: layerAt.top, left: layerAt.left, width: layerAt.width }
    : undefined;

  return (
    <aside className="rail" id="config-rail">
      <div className="rail__head">
        <span className="rail__title">配置</span>
        <button
          type="button"
          className="btn btn--icon"
          onClick={onImport}
          aria-label="导入订阅"
          title="导入订阅"
        >
          <IconPlus />
        </button>
      </div>

      {profiles.length === 0 ? (
        <p className="rail__empty">还没有配置</p>
      ) : (
        <div className="rail__list">
          {profiles.map((profile) => (
            <div
              key={profile.id}
              ref={
                menuFor === profile.id || confirmingId === profile.id
                  ? menuWrapRef
                  : undefined
              }
            >
              <div
                className="profile-row"
                role="button"
                tabIndex={0}
                aria-label={profile.name}
                aria-current={profile.id === activeId}
                onClick={() => {
                  setMenuFor(null);
                  onSelect(profile.id);
                }}
                onKeyDown={(event) => {
                  if (event.target !== event.currentTarget) return;
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault();
                    onSelect(profile.id);
                  }
                }}
              >
                <span className="profile-row__top">
                  {editingId === profile.id ? (
                    <input
                      className="profile-row__input"
                      aria-label="配置名称"
                      autoFocus
                      value={draft}
                      onClick={(event) => event.stopPropagation()}
                      onChange={(event) => setDraft(event.target.value)}
                      onBlur={() => saveName(profile)}
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          event.preventDefault();
                          saveName(profile);
                        } else if (event.key === "Escape") {
                          event.preventDefault();
                          cancelEditing();
                        }
                      }}
                    />
                  ) : (
                    <span
                      className="profile-row__name"
                      onDoubleClick={() => startEditing(profile)}
                    >
                      {profile.name}
                    </span>
                  )}

                  {editingId === profile.id ? null : (
                    <span
                      className="profile-row__actions"
                      onClick={(event) => event.stopPropagation()}
                    >
                      {profile.source.kind === "subscription" ? (
                        <button
                          type="button"
                          className={`btn btn--icon profile-row__refresh${
                            refreshingId === profile.id ? " is-spinning" : ""
                          }`}
                          aria-label={`刷新 ${profile.name}`}
                          aria-busy={refreshingId === profile.id}
                          title="刷新"
                          // 只看本栏这次刷新：连接 / 断开是详情页的动作，
                          // 不该把它按住（两份配置本来也可以各刷各的）。
                          disabled={refreshingId !== null}
                          onClick={() => void refreshProfile(profile)}
                        >
                          <IconRefresh />
                        </button>
                      ) : null}
                      <button
                        type="button"
                        className="btn btn--icon"
                        aria-label={`更多操作 ${profile.name}`}
                        title="更多操作"
                        aria-haspopup="menu"
                        aria-expanded={menuFor === profile.id}
                        onClick={() => {
                          // 两个浮层共用一个位置，不会同时开。
                          setConfirmingId(null);
                          setMenuFor(
                            menuFor === profile.id ? null : profile.id,
                          );
                        }}
                      >
                        <IconMore />
                      </button>
                    </span>
                  )}
                </span>

                <span className="profile-row__meta">
                  {/* 同名配置靠创建时间区分：补在最前面，免得被行宽截掉。 */}
                  {duplicated.has(profile.name)
                    ? `建于 ${formatCreatedAt(profile.created_at)} · `
                    : ""}
                  {syncLabel(profile.sync_state)}
                  {syncTime(profile)}
                </span>
              </div>

              {menuFor === profile.id ? (
                <div
                  ref={layerRef}
                  className="profile-row__menu"
                  role="menu"
                  aria-label={`${profile.name} 的操作`}
                  style={layerStyle}
                  onClick={(event) => event.stopPropagation()}
                >
                  <button
                    type="button"
                    role="menuitem"
                    className="profile-row__menu-item"
                    onClick={() => {
                      setMenuFor(null);
                      startEditing(profile);
                    }}
                  >
                    重命名
                  </button>
                  {/* 只有订阅来源有链接可换：本地文件要换内容就是重新导入一份。 */}
                  {profile.source.kind === "subscription" ? (
                    <button
                      type="button"
                      role="menuitem"
                      className="profile-row__menu-item"
                      onClick={() => {
                        setMenuFor(null);
                        onEdit(profile.id);
                      }}
                    >
                      编辑信息
                    </button>
                  ) : null}
                  <button
                    type="button"
                    role="menuitem"
                    className="profile-row__menu-item is-danger"
                    onClick={() => {
                      setMenuFor(null);
                      setConfirmingId(profile.id);
                    }}
                  >
                    删除
                  </button>
                </div>
              ) : null}

              {confirmingId === profile.id ? (
                <div
                  ref={layerRef}
                  className="profile-row__confirm"
                  role="group"
                  aria-label={`确认删除 ${profile.name}`}
                  style={layerStyle}
                >
                  <span className="profile-row__confirm-text">
                    删除后本机副本与已保存的链接都会消失。
                  </span>
                  <button
                    type="button"
                    className="btn btn--danger-ghost"
                    onClick={() => {
                      setConfirmingId(null);
                      onDelete(profile.id);
                    }}
                  >
                    确认删除
                  </button>
                  <button
                    type="button"
                    className="btn btn--ghost"
                    onClick={() => setConfirmingId(null)}
                  >
                    取消
                  </button>
                </div>
              ) : null}
            </div>
          ))}
        </div>
      )}

      <button
        type="button"
        className="rail__settings"
        aria-current={settingsActive}
        onClick={onOpenSettings}
      >
        设置
      </button>
    </aside>
  );
}
