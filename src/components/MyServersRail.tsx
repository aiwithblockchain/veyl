import { useEffect, useRef, useState } from "react";
import type { MyServer, MyServerCatalog } from "../agent/bridge";
import { formatDailyPrice, isProvisioning, serverRailState, serverTone } from "../myservers/labels";
import { isTombstone } from "../myservers/tombstones";
import { useFocusTrap } from "../ui/focus";
import { isComposingEvent } from "../ui/ime";
import { IconChevronRight, IconClose, IconPhone, IconPlus } from "./icons";
import { useT } from "../i18n";
interface Props {
  servers: MyServer[];
  selectedId: string | null;
  loading: boolean;
  /** 目录用于把地区 slug 显示成名字。 */
  catalog?: MyServerCatalog | null;
  /** 列表读取失败说明；只在左栏就地显示。 */
  error?: string | null;
  /** 重试成功后的播报文本（视觉隐藏）。 */
  retryNotice?: string | null;
  /** 身份不可用：行与「新建」都不可点。 */
  disabled?: boolean;
  compact?: boolean;
  /** 试用计时中的倒计时旁注；null/不给则不显示。 */
  trialHint?: string | null;
  /** 登录态：未登录只留标题与一行提示，不渲染服务器行与「在其它设备上使用」。 */
  signedIn?: boolean;
  /** 账户读失败（DNS / 网络 / 5xx）：左栏给「连不上」，不要写成登录提示。 */
  accountError?: boolean;
  /** 目录探针失败：未登录时同样按「控制面不可达」显示。 */
  catalogError?: boolean;
  /** 已登录且服务器列表可读时，底部多一行「在其它设备上使用」；无就绪服务器也显示（页内给出空态）。 */
  showMobile?: boolean;
  /** 导出页正开着：这一行显示选中态。 */
  mobileSelected?: boolean;
  onMobile?: (trigger: HTMLElement) => void;
  /** 标题行的同步按钮；不给就不渲染。 */
  onSync?: () => void;
  syncBusy?: boolean;
  onSelect: (serverId: string) => void;
  onNew: () => void;
}

/** 左栏计时：m:ss；满一小时才带小时，避免列表行里出现三位数。 */
function formatElapsed(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const pad = (value: number) => String(value).padStart(2, "0");
  return hours > 0
    ? `${hours}:${pad(minutes)}:${pad(seconds)}`
    : `${minutes}:${pad(seconds)}`;
}

function ServerRow({
  server,
  selected,
  disabled,
  regionLabel,
  now,
  onSelect,
}: {
  server: MyServer;
  selected: boolean;
  disabled: boolean;
  regionLabel: string;
  now: number;
  onSelect: (serverId: string) => void;
}) {
  const t = useT();
  const provisioning = isProvisioning(server.state);
  const created = provisioning ? Date.parse(server.created_at) : NaN;
  const elapsed =
    provisioning && Number.isFinite(created) ? formatElapsed(now - created) : null;
  // 失败机器的计费字段可能是 0：副行不写日价，避免读成「免费 / 计费坏了」。
  // 停机删除的墓碑也不再报价：机器已经没了，价格只会误导。
  // 云服务商侧已删除（provider_gone）同样不再报价：已经不扣费了。
  // 进行中的行只报状态与计时，不报日价，也不再说「开通中」。
  const billingPart =
    server.state === "error" ||
    isTombstone(server) ||
    server.provider_gone === true ||
    provisioning
      ? null
      : (
          <>
            <span className="num">
              {formatDailyPrice(server.daily_price_cents)}
            </span>
            {t("rail.perDay")}
          </>
        );
  return (
    <button
      type="button"
      className={`rail-server ${selected ? "is-active" : ""}`}
      aria-current={selected ? "true" : undefined}
      aria-disabled={disabled || undefined}
      disabled={disabled}
      onClick={() => onSelect(server.server_id)}
    >
      <span className="rail-server__line1">
        <span className="rail-server__name" title={server.name}>
          {server.name}
        </span>
        <span
          className={`led is-${serverTone(server)}`}
          aria-hidden
        />
      </span>
      <span className="rail-server__meta">
        {serverRailState(server)}
        {elapsed ? (
          <>
            {" "}
            <span className="num" aria-hidden="true">
              {elapsed}
            </span>
          </>
        ) : null}
        {" · "}
        {regionLabel}
        {billingPart ? <> · {billingPart}</> : null}
      </span>
    </button>
  );
}

export function MyServersRail({
  servers,
  selectedId,
  loading,
  catalog = null,
  error = null,
  retryNotice = null,
  disabled = false,
  compact = false,
  trialHint = null,
  signedIn = true,
  accountError = false,
  catalogError = false,
  showMobile = false,
  mobileSelected = false,
  onMobile,
  onSync,
  syncBusy = false,
  onSelect,
  onNew,
}: Props) {
  const t = useT();
  const [drawerOpen, setDrawerOpen] = useState(false);
  const drawerTriggerRef = useRef<HTMLButtonElement>(null);
  const drawerRef = useRef<HTMLDivElement>(null);
  // 未登录时组件提前返回、抽屉 DOM 已卸载：trap 必须同步关闭，别留着失效节点的 Tab 监听。
  const drawerActive = signedIn && compact && drawerOpen;
  useFocusTrap(drawerActive, drawerRef);
  // 切回停靠左栏或登出后重置开关：恢复后再进窄屏也不自动弹回旧抽屉。
  useEffect(() => {
    if ((!compact || !signedIn) && drawerOpen) setDrawerOpen(false);
  }, [compact, signedIn, drawerOpen]);
  useEffect(() => {
    if (!drawerActive) return;
    // 捕获阶段吃掉 Esc：App 还有「关闭新建节点」等 window 监听，
    // 抽屉在最上层时一次 Esc 只关抽屉。
    const onKeyDown = (event: KeyboardEvent) => {
      if (isComposingEvent(event)) return;
      if (event.key !== "Escape") return;
      event.stopPropagation();
      setDrawerOpen(false);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [drawerActive]);
  // 整张列表只跑一个每秒时钟：进行中的行共用同一个 now，不为每行各开一个 timer。
  const counting = servers.some(
    (server) =>
      isProvisioning(server.state) && Number.isFinite(Date.parse(server.created_at)),
  );
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!counting) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [counting]);
  const regionName = (regionId: string) =>
    catalog?.regions.find((region) => region.id === regionId)?.name ?? regionId;

  /**
   * 建机入口：列表区顶部的主按钮，只在有服务器时出现；0 台时唯一主按钮是
   * 中间空态的那一枚，左栏不再重复。列表加载中 / 读取失败时也不出现；
   * 抽屉里沿用顶部的 ghost 新建按钮，不重复渲染。
   */
  const buildCta = () =>
    servers.length > 0 && !loading && !error ? (
      <button
        type="button"
        className="btn btn--primary rail-build"
        disabled={disabled}
        onClick={onNew}
      >
        <IconPlus size={16} />
        {t("rail.newNode")}
      </button>
    ) : null;

  // 未登录：不渲染服务器行、同步与「在其它设备上使用」；错误态只留标题与「连不上」，
  // 非错误态左栏只留守提示（建机入口在中间区）。
  if (!signedIn) {
    const unreachable = Boolean(error) || accountError || catalogError;
    return (
      <aside
        id="config-rail"
        className={`rail ${compact ? "rail--compact" : ""}`.trim()}
        aria-label={t("rail.listAria")}
      >
        <div className="rail__section">
          <span className="rail__label">{t("rail.myServers")}</span>
        </div>
        <p
          className="rail__empty-text myservers__rail-hint"
          role={unreachable ? "alert" : undefined}
        >
          {unreachable ? t("rail.error") : t("rail.loginHint")}
        </p>
      </aside>
    );
  }

  /** 滚动区内容：建机入口（抽屉除外）/ 错误 / 骨架 / 服务器行。 */
  // 已登录时只认列表自己的读取失败；控制面不可达的整页错误留给中间区，
  // 左栏有缓存行就保留，别和中间的错误页各说各话。
  const listUnreachable = Boolean(error);
  const content = (
    <>
      {compact ? null : buildCta()}
      {listUnreachable ? (
        <>
          <div className="rail__placeholders" aria-hidden>
            {[0, 1, 2].map((row) => (
              <div key={row} className="rail__placeholder">
                <span className="rail__placeholder-line" />
                <span className="rail__placeholder-line is-short" />
              </div>
            ))}
          </div>
          <p className="rail__empty-text myservers__rail-hint">
            {t("rail.error")}
          </p>
        </>
      ) : loading ? (
        <div className="rail__loading" role="status" aria-busy="true" aria-label={t("rail.loading")}>
          {[0, 1, 2].map((row) => (
            <div className="skeleton-row" key={row} aria-hidden>
              <span className="skeleton skeleton--name" />
              <span className="skeleton skeleton--meta" />
            </div>
          ))}
        </div>
      ) : servers.length === 0 ? null : (
        <ul className="rail-servers">
          {servers.map((server) => (
            <li key={server.server_id} className="rail-servers__item">
              <ServerRow
                server={server}
                selected={server.server_id === selectedId}
                disabled={disabled}
                regionLabel={regionName(server.region)}
                now={now}
                onSelect={(serverId) => {
                  onSelect(serverId);
                  setDrawerOpen(false);
                }}
              />
            </li>
          ))}
        </ul>
      )}
    </>
  );

  /** 试用旁注：常驻在列表下方，不跟着列表滚走；读列表失败时不夹带旁注。 */
  const trialNote =
    servers.length > 0 && !loading && !error && trialHint ? (
      <p className="myservers__trial-hint myservers__trial-hint--rail">
        {trialHint}
      </p>
    ) : null;

  /**
   * 底部「在其它设备上使用」：footer 贴左栏左右与底边，停靠左栏与抽屉共用同一条，
   * 只是点击后的收尾不同。抽成函数是为了不让两处各写一遍按钮与同一套门禁条件。
   */
  const mobileRow = (activate: (trigger: HTMLElement) => void) =>
    showMobile && onMobile && !loading && !error ? (
      <div className="rail__footer">
        <button
          type="button"
          className={`rail__action-row ${mobileSelected ? "is-active" : ""}`.trim()}
          aria-current={mobileSelected ? "page" : undefined}
          disabled={disabled}
          onClick={(event) => activate(event.currentTarget)}
        >
          <span className="rail__new-row__icon">
            <IconPhone size={14} />
          </span>
          <span className="rail__action-row__label">{t("rail.useOnPhone")}</span>
          <IconChevronRight size={14} className="rail__action-row__chevron" />
        </button>
      </div>
    ) : null;

  return (
    <aside
      id="config-rail"
      className={`rail ${compact ? "rail--compact" : ""} ${disabled ? "rail--locked" : ""}`.trim()}
      aria-label={t("rail.listAria")}
    >
      {compact ? (
        <button
          ref={drawerTriggerRef}
          type="button"
          className="rail__drawer-btn"
          aria-label={t(
            servers.length === 1 ? "rail.drawerAriaOne" : "rail.drawerAria",
            { count: servers.length },
          )}
          aria-expanded={drawerOpen}
          aria-controls="rail-drawer"
          onClick={() => {
            // Safari/WebKit 鼠标点按钮不一定会聚焦：先把焦点放到触发钮，
            // useFocusTrap 关闭时才能稳定归还到这里。
            drawerTriggerRef.current?.focus();
            setDrawerOpen(true);
          }}
        >
          <span className="rail__drawer-count">{servers.length}</span>
        </button>
      ) : (
        <>
          <div className="rail__section">
            <span className="rail__label">{t("rail.myServers")}</span>
            <span className="rail__count">{servers.length}</span>
            <div className="rail__actions">
              {onSync ? (
                <button
                  type="button"
                  className="icon-btn rail__sync"
                  aria-label={t("rail.sync")}
                  title={t("rail.sync")}
                  aria-busy={syncBusy || undefined}
                  disabled={disabled || syncBusy}
                  onClick={onSync}
                >
                  <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden>
                    <path
                      d="M13 8a5 5 0 1 1-1.46-3.54M13 3v3.2H9.8"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="1.4"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                  </svg>
                </button>
              ) : null}
            </div>
          </div>
          {/* 列表自己滚：.rail 是 overflow:hidden，不套这层超出的行会被裁掉。 */}
          <div className="rail__body">{content}</div>
          {trialNote}
          {mobileRow((trigger) => onMobile?.(trigger))}
        </>
      )}

      {retryNotice ? (
        <p className="sr-only" role="status" aria-live="polite">
          {retryNotice}
        </p>
      ) : null}

      {compact && drawerOpen ? (
        <div className="rail-drawer-backdrop" onMouseDown={() => setDrawerOpen(false)}>
          <div
            ref={drawerRef}
            id="rail-drawer"
            className="rail-drawer"
            role="dialog"
            aria-modal="true"
            aria-label={t("rail.listAria")}
            onMouseDown={(event) => event.stopPropagation()}
          >
            <div className="rail-drawer__head">
              <span className="rail__label">{t("rail.myServers")} {servers.length}</span>
              <div className="rail-drawer__actions">
                {onSync ? (
                  <button
                    type="button"
                    className="icon-btn rail__sync"
                    aria-label={t("rail.sync")}
                    title={t("rail.sync")}
                    aria-busy={syncBusy || undefined}
                    disabled={disabled || syncBusy}
                    onClick={onSync}
                  >
                    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden>
                      <path
                        d="M13 8a5 5 0 1 1-1.46-3.54M13 3v3.2H9.8"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="1.4"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      />
                    </svg>
                  </button>
                ) : null}
                <button
                  type="button"
                  className="icon-btn"
                  aria-label={t("rail.closeList")}
                  onClick={() => setDrawerOpen(false)}
                >
                  <IconClose size={14} />
                </button>
              </div>
            </div>
            {servers.length > 0 && !loading && !error ? (
              <button
                type="button"
                className="btn btn--ghost rail-drawer__new"
                disabled={disabled}
                onClick={() => {
                  setDrawerOpen(false);
                  onNew();
                }}
              >
                {t("rail.newNode")}
              </button>
            ) : null}
            {/* 抽屉的「新建节点」同样只在有服务器时出现：0 台时唯一入口在中间空态。 */}
            {/* 抽屉同样受限高滚动，长列表不会溢出视口。 */}
            <div className="rail__body">{content}</div>
            {trialNote}
            {mobileRow((trigger) => {
              // 抽屉是遮罩层：不关掉会盖住刚打开的导出页。
              setDrawerOpen(false);
              onMobile?.(trigger);
            })}
          </div>
        </div>
      ) : null}
    </aside>
  );
}
