import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import type {
  AgentBridge,
  MobileClientId,
  MobileClientsQrData,
  MobileExportData,
  MobilePlatform,
} from "../agent/bridge";
import { copyText } from "../ui/clipboard";
import { IconRefresh } from "./icons";
import { useT, useLanguage } from "../i18n";
import type { MessageKey } from "../i18n";

/** 内部格式：只用于取数据，不出现在任何界面文本里。 */
type FormatId = "singbox" | "clash" | "ss" | "shadowrocket";

const PLATFORM_LABELS: Record<MobilePlatform, string> = {
  ios: "iPhone",
  android: "Android",
};

const VEYLCLI_ID = "veylcli" as const;
const OTHER_ID = "other" as const;
/** veyl-cli 是我们自己的客户端：既是推荐项，也是进入页面时的默认面板。 */
const DEFAULT_ID: RowId = VEYLCLI_ID;

type RowId = MobileClientId | typeof VEYLCLI_ID | typeof OTHER_ID;

interface FormatEntry {
  url: string;
  qr_data_url: string;
}

type Phase =
  | { kind: "loading" }
  | { kind: "error" }
  | { kind: "login_required" }
  | { kind: "no_ready_server" }
  | {
      kind: "ok";
      site_url: string;
      formats: Partial<Record<FormatId, FormatEntry>>;
    };

/** 页头「问 AI」带上的当前页状态；只有异常态会附一行事实。 */
export type ExportAskState = Phase["kind"];

function phaseFrom(result: MobileExportData): Phase {
  if (result.state === "login_required") return { kind: "login_required" };
  if (result.state === "no_ready_server") return { kind: "no_ready_server" };
  const formats: Partial<Record<FormatId, FormatEntry>> = {};
  for (const item of result.formats) {
    formats[item.format] = {
      url: item.url,
      qr_data_url: item.qr_data_url,
    };
  }
  return { kind: "ok", site_url: result.site_url, formats };
}

interface ImportTarget {
  name: string;
  /** 该目标内部吃哪一份数据；用户看不到这层映射。 */
  format: FormatId;
}

interface AppDef extends ImportTarget {
  id: MobileClientId;
  meta: MessageKey;
}

/** 顺序即界面顺序：自家客户端在前并标推荐，其余按「最可能被用」排，不按平台分组。 */
const APPS: AppDef[] = [
  {
    id: "singbox",
    name: "sing-box",
    meta: "mobile.meta.singbox",
    format: "singbox",
  },
  {
    id: "shadowrocket",
    name: "Shadowrocket",
    meta: "mobile.meta.ios",
    format: "shadowrocket",
  },
  {
    id: "cmfa",
    name: "Clash Meta for Android",
    meta: "mobile.meta.androidOnly",
    format: "clash",
  },
  {
    id: "hiddify",
    name: "Hiddify",
    meta: "mobile.meta.both",
    format: "singbox",
  },
];

const ROW_IDS: RowId[] = [VEYLCLI_ID, ...APPS.map((app) => app.id), OTHER_ID];

const OTHER_NAME: MessageKey = "mobile.otherName";

/**
 * 下载码取不到时的兜底链接：与 Host 的固定映射逐条一致。
 * 二维码要命令生成，链接不需要——命令失败也至少能点开下载页。
 */
const FALLBACK_PLATFORMS: Record<
  MobileClientId,
  Array<{ platform: MobilePlatform; url: string }>
> = {
  singbox: [
    {
      platform: "ios",
      url: "https://apps.apple.com/app/sing-box-mt/id6785326793",
    },
    {
      platform: "android",
      url: "https://github.com/SagerNet/sing-box/releases/latest",
    },
  ],
  shadowrocket: [
    {
      platform: "ios",
      url: "https://apps.apple.com/us/app/shadowrocket/id932747118",
    },
  ],
  cmfa: [
    {
      platform: "android",
      url: "https://github.com/MetaCubeX/ClashMetaForAndroid/releases/latest",
    },
  ],
  hiddify: [
    {
      platform: "ios",
      url: "https://apps.apple.com/us/app/hiddify-proxy-vpn/id6596777532",
    },
    {
      platform: "android",
      url: "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Android-universal.apk",
    },
  ],
};

export type MobileNoReadyReason = "none" | "provisioning" | "unavailable";

interface Props {
  bridge: AgentBridge;
  /** 页头返回：回到打开导出页之前的中间视图。 */
  onBack: () => void;
  /** 未登录态的就地登录。 */
  onLogin: () => void;
  /** 无可用服务器时切回服务器列表。 */
  onGoServers: () => void;
  /** 没有就绪服务器时的原因，缺省按 unavailable。 */
  noReadyReason?: MobileNoReadyReason;
  /** 空态里的「新建节点」：不传时退到 onGoServers。 */
  onNewNode?: () => void;
  /** 页头「不会操作？问 AI」：在右栏发送固定提示词。 */
  onAskAi: (state: ExportAskState) => void;
}

type CopyState = "idle" | "ok" | "fail";

/**
 * 「我的服务器」中间区的导出页：左列选客户端，右列以导入为主、下载为辅。
 * 容器是页面，不再有弹层、遮罩与焦点陷阱；返回由 onBack 交给宿主。
 */
export function MobileExport({
  bridge,
  onBack,
  onLogin,
  onGoServers,
  noReadyReason = "unavailable",
  onNewNode,
  onAskAi,
}: Props) {
  const tr = useT();
  const language = useLanguage();
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const [openId, setOpenId] = useState<RowId>(DEFAULT_ID);
  const [copyState, setCopyState] = useState<CopyState>("idle");
  const [exportState, setExportState] = useState<
    "idle" | "saving" | "saved" | "failed"
  >("idle");
  const [confirming, setConfirming] = useState(false);
  const [rotating, setRotating] = useState(false);
  const [rotated, setRotated] = useState(false);
  const [rotateError, setRotateError] = useState<string | null>(null);
  /** 下载卡：悬停开着是临时的，点击开着是钉住的（触屏与键盘只有点击这一条路）。 */
  const [downloadHover, setDownloadHover] = useState(false);
  const [downloadPinned, setDownloadPinned] = useState(false);
  const downloadOpen = downloadHover || downloadPinned;
  const [clientQr, setClientQr] = useState<
    Partial<Record<MobileClientId, MobileClientsQrData>>
  >({});
  const clientQrRef = useRef(clientQr);
  const loadingClientsRef = useRef<Set<MobileClientId>>(new Set());
  const downloadRef = useRef<HTMLDivElement>(null);
  const titleRef = useRef<HTMLHeadingElement>(null);
  const pageRef = useRef<HTMLElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const rotateLinkRef = useRef<HTMLButtonElement>(null);
  const wasConfirmingRef = useRef(false);
  const copyTimerRef = useRef<number | null>(null);
  const aliveRef = useRef(true);
  /** 导出是一次会打开系统对话框的异步动作：切行 / 重新生成 / 重新加载都要让它作废。 */
  const saveRunRef = useRef(0);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  useEffect(() => {
    clientQrRef.current = clientQr;
  }, [clientQr]);

  // 进入页面把焦点放到标题：左栏那一行还在，读屏用户需要知道中间换了一页。
  useLayoutEffect(() => {
    titleRef.current?.focus();
  }, []);

  const load = useCallback(async () => {
    saveRunRef.current += 1;
    setPhase({ kind: "loading" });
    setConfirming(false);
    setRotated(false);
    setRotateError(null);
    setCopyState("idle");
    setExportState("idle");
    const get = bridge.mobileExportGet;
    if (!get) {
      setPhase({ kind: "error" });
      return;
    }
    try {
      const result = await get.call(bridge);
      if (aliveRef.current) setPhase(phaseFrom(result));
    } catch {
      if (aliveRef.current) setPhase({ kind: "error" });
    }
  }, [bridge]);

  useEffect(() => {
    void load();
  }, [load]);

  useLayoutEffect(() => {
    if (confirming) {
      wasConfirmingRef.current = true;
      cancelRef.current?.focus();
      return;
    }
    // 取消确认后回到「重新生成」；成功重新生成时这个按钮已不在，不强行聚焦。
    if (wasConfirmingRef.current) {
      wasConfirmingRef.current = false;
      rotateLinkRef.current?.focus();
    }
  }, [confirming]);

  // 下载卡钉住时，点触发项与卡片之外就收起来；悬停那条路由 onMouseLeave 管。
  useEffect(() => {
    if (!downloadPinned) return;
    const onPointerDown = (event: PointerEvent) => {
      if (downloadRef.current?.contains(event.target as Node)) return;
      setDownloadPinned(false);
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    return () =>
      document.removeEventListener("pointerdown", onPointerDown, true);
  }, [downloadPinned]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // 焦点不在页面上（右栏输入框，或设置 / 账户 / 诊断 / 授权等弹层）时不处理，
      // 否则一次 Esc 会同时关掉那一层和本页。焦点落在 body（点过页面空白处）且
      // 没有弹层时才照常退回上一页。
      const active = document.activeElement;
      const inPage = Boolean(active && pageRef.current?.contains(active));
      const onBody =
        !active || active === document.body || active === document.documentElement;
      const modalOpen =
        document.querySelector(
          '[role="dialog"], [role="alertdialog"], [aria-modal="true"]',
        ) !== null;
      if (!inPage && !(onBody && !modalOpen)) return;
      // 就地确认在详情列里：Esc 只取消确认，不离开页面。
      if (confirming) {
        setConfirming(false);
        return;
      }
      // 下载卡同理：Esc 只收卡片。
      if (downloadOpen) {
        setDownloadHover(false);
        setDownloadPinned(false);
        return;
      }
      onBack();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [confirming, downloadOpen, onBack]);

  const loadClientQr = useCallback(
    (id: MobileClientId) => {
      if (clientQrRef.current[id] || loadingClientsRef.current.has(id)) return;
      const source = bridge.mobileClientsQr;
      if (!source) return;
      loadingClientsRef.current.add(id);
      source
        .call(bridge, id)
        .then((data) => {
          if (!aliveRef.current) return;
          setClientQr((current) =>
            current[id] ? current : { ...current, [id]: data },
          );
        })
        .catch(() => {
          // 拿不到下载码就只留「打开下载页」，链接仍是等价入口。
        })
        .finally(() => {
          loadingClientsRef.current.delete(id);
        });
    },
    [bridge],
  );

  useEffect(() => {
    if (openId !== OTHER_ID && openId !== VEYLCLI_ID) {
      loadClientQr(openId);
    }
  }, [openId, loadClientQr]);

  const selectRow = (id: RowId) => {
    if (openId === id) return;
    setCopyState("idle");
    setExportState("idle");
    setRotated(false);
    setRotateError(null);
    setConfirming(false);
    // 换了一行，上一行的下载卡不该留着。
    setDownloadHover(false);
    setDownloadPinned(false);
    // 在途的导出结果不再属于当前界面。
    saveRunRef.current += 1;
    setOpenId(id);
  };

  const onListKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const current = ROW_IDS.indexOf(openId);
    let next = current;
    if (event.key === "ArrowDown") next = (current + 1) % ROW_IDS.length;
    else if (event.key === "ArrowUp")
      next = (current - 1 + ROW_IDS.length) % ROW_IDS.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = ROW_IDS.length - 1;
    else return;
    event.preventDefault();
    const id = ROW_IDS[next];
    selectRow(id);
    document.getElementById(`mobile-app-${id}`)?.focus();
  };

  const copy = async (url: string) => {
    const ok = await copyText(url);
    setCopyState(ok ? "ok" : "fail");
    if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    copyTimerRef.current = window.setTimeout(
      () => setCopyState("idle"),
      ok ? 1500 : 2000,
    );
  };

  const saveProfileFile = async () => {
    const pick = bridge.pickProfileSavePath;
    const save = bridge.mobileExportSaveFile;
    if (!pick || !save || exportState === "saving") return;
    const run = saveRunRef.current + 1;
    saveRunRef.current = run;
    // 系统保存对话框可能停留很久：从打开它开始就锁住按钮，避免叠出第二个。
    setExportState("saving");
    let path: string | null = null;
    try {
      path = await pick.call(bridge);
    } catch {
      if (aliveRef.current && saveRunRef.current === run) {
        setExportState("failed");
      }
      return;
    }
    if (!aliveRef.current || saveRunRef.current !== run) return;
    if (!path) {
      setExportState("idle");
      return;
    }
    try {
      const result = await save.call(bridge, path);
      if (!aliveRef.current || saveRunRef.current !== run) return;
      // 账户状态在导出期间变了：回到与手机端相同的登录 / 无节点态，不伪装成写盘失败。
      if (result.state === "login_required" || result.state === "no_ready_server") {
        setExportState("idle");
        setPhase(
          result.state === "login_required"
            ? { kind: "login_required" }
            : { kind: "no_ready_server" },
        );
        return;
      }
      setExportState("saved");
    } catch {
      if (aliveRef.current && saveRunRef.current === run) {
        setExportState("failed");
      }
    }
  };

  const rotate = async () => {
    const source = bridge.mobileExportRotate;
    if (!source || rotating) return;
    saveRunRef.current += 1;
    const previous = phase.kind === "ok" ? phase : null;
    setRotating(true);
    setRotateError(null);
    setRotated(false);
    setExportState("idle");
    setPhase({ kind: "loading" });
    try {
      const result = await source.call(bridge);
      if (!aliveRef.current) return;
      setConfirming(false);
      setPhase(phaseFrom(result));
      setRotated(result.state === "ok");
    } catch {
      if (!aliveRef.current) return;
      setConfirming(false);
      if (previous) {
        // 旧二维码还能用：保留它，只在操作区下方说明这次没成功。
        setPhase(previous);
        setRotateError(tr("mobile.regenerateFailed"));
      } else {
        setPhase({ kind: "error" });
      }
    } finally {
      if (aliveRef.current) setRotating(false);
    }
  };

  const startRotate = () => {
    saveRunRef.current += 1;
    setCopyState("idle");
    setExportState("idle");
    setRotated(false);
    setRotateError(null);
    setConfirming(true);
  };

  const externalLink = (url: string, label: string) => (
    <a
      className="mobile-export__link"
      href={url}
      onClick={(event) => {
        event.preventDefault();
        void bridge.openExternal(url);
      }}
    >
      {label}
      <span className="mobile-export__arrow" aria-hidden>
        ↗
      </span>
    </a>
  );

  const stepTitle = (app: ImportTarget) => (
    <h3 className="mobile-export__step-title">
      {tr("mobile.scanWith", { app: app.name })}
    </h3>
  );

  const importStep = (
    app: ImportTarget,
    opts: {
      withQr?: boolean;
      /** 传 null 表示这一步不要标题（说明句仍由 note 承担）。 */
      title?: ReactNode | null;
      note?: string;
      securityNote?: string;
      extraActions?: ReactNode;
      afterActions?: ReactNode;
    } = {},
  ) => {
    const withQr = opts.withQr !== false;
    const title = opts.title === undefined ? stepTitle(app) : opts.title;
    // 没有可用付费服务器：所有 App 行走同一套空态，不出现码位也不显示 app 专属标题。
    if (phase.kind === "no_ready_server") {
      const newTitle =
        noReadyReason === "provisioning"
          ? tr("mobile.noReady.provisioningTitle")
          : tr("mobile.noReady.title");
      const body =
        noReadyReason === "none"
          ? tr("mobile.noReady.noneBody")
          : noReadyReason === "provisioning"
            ? tr("mobile.noReady.provisioningBody")
            : tr("mobile.noReady.unavailableBody");
      const newNode = onNewNode ?? onGoServers;
      return (
        <section className="mobile-export__empty">
          <h3 className="mobile-export__empty-title">{newTitle}</h3>
          <p className="mobile-export__empty-text">{body}</p>
          <div className="mobile-export__empty-actions">
            {noReadyReason === "none" ? (
              <button
                type="button"
                className="btn btn--primary"
                onClick={newNode}
              >
                {tr("mobile.noReady.newNode")}
              </button>
            ) : noReadyReason === "provisioning" ? (
              <button
                type="button"
                className="btn btn--ghost"
                onClick={onGoServers}
              >
                {tr("mobile.noReady.viewServers")}
              </button>
            ) : (
              <button
                type="button"
                className="btn btn--ghost"
                onClick={newNode}
              >
                {tr("mobile.noReady.newNode")}
              </button>
            )}
          </div>
        </section>
      );
    }

    const entry = phase.kind === "ok" ? phase.formats[app.format] : undefined;
    let qr: ReactNode = null;
    let side: ReactNode = null;

    if (phase.kind === "loading") {
      qr = <div className="mobile-export__qr-skeleton" />;
      side = (
        <p className="mobile-export__side-title" role="status">
          {tr("mobile.loadingNode")}
        </p>
      );
    } else if (phase.kind === "login_required") {
      side = (
        <>
          <p className="mobile-export__side-title">{tr("mobile.loginFirst")}</p>
          <p className="mobile-export__side-note">{tr("mobile.loginNote")}</p>
          <div className="mobile-export__actions">
            <button type="button" className="btn btn--ghost" onClick={onLogin}>
              {tr("mobile.login")}
            </button>
          </div>
        </>
      );
    } else if (phase.kind === "error" || !entry) {
      side = (
        <>
          <p className="mobile-export__side-title">{tr("mobile.genFailed")}</p>
          <div className="mobile-export__actions">
            <button
              type="button"
              className="btn btn--ghost"
              onClick={() => void load()}
            >
              {tr("mobile.retry")}
            </button>
          </div>
        </>
      );
    } else {
      qr = (
        <img
          className="mobile-export__qr-img"
          src={entry.qr_data_url}
          width={200}
          height={200}
          alt={tr("mobile.qrAlt")}
        />
      );
      side = (
        <>
          {opts.note ? (
            <p className="mobile-export__step-note">{opts.note}</p>
          ) : null}
          <div className="mobile-export__actions">
            <div className="mobile-export__action-main">
              <button
                type="button"
                className="btn btn--primary"
                onClick={() => void copy(entry.url)}
              >
                <span role="status">
                  {copyState === "ok"
                    ? tr("chat.copy.copied")
                    : copyState === "fail"
                      ? tr("chat.copy.failed")
                      : tr("topup.copyLink")}
                </span>
              </button>
            </div>
            <div className="mobile-export__action-beside">
              {opts.extraActions}
              {confirming ? null : (
                <button
                  ref={rotateLinkRef}
                  type="button"
                  className="btn btn--link mobile-export__rotate"
                  aria-label={tr("mobile.regenerate")}
                  title={tr("mobile.regenerate")}
                  onClick={startRotate}
                >
                  <IconRefresh size={16} />
                </button>
              )}
            </div>
          </div>
          {confirming ? (
            <div className="mobile-export__confirm">
              <p className="mobile-export__confirm-text">
                {tr("mobile.regenerateConfirm")}
              </p>
              <div className="mobile-export__confirm-actions">
                <button
                  ref={cancelRef}
                  type="button"
                  className="btn btn--ghost"
                  disabled={rotating}
                  onClick={() => setConfirming(false)}
                >
                  {tr("common.cancel")}
                </button>
                <button
                  type="button"
                  className="btn btn--danger-ghost"
                  disabled={rotating}
                  onClick={() => void rotate()}
                >
                  {tr("mobile.regenerate")}
                </button>
              </div>
            </div>
          ) : null}
          {rotated ? (
            <p className="mobile-export__status" role="status">
              {tr("mobile.regenerated")}
            </p>
          ) : null}
          {rotateError ? (
            <p className="mobile-export__error" role="alert">
              {rotateError}
            </p>
          ) : null}
          {opts.afterActions}
          {/* 风险提示紧贴动作行：链接本身是密码，veyl-cli 还有落盘文件。 */}
          <div className="mobile-export__security">
            <p>{tr("mobile.linkIsSecret")}</p>
            {opts.securityNote ? <p>{opts.securityNote}</p> : null}
          </div>
        </>
      );
    }

    // 没有码（未登录 / 失败）就不留码位：说明整行铺开，不白占 200px。
    const hasQr = withQr && qr !== null;
    return (
      <section className="mobile-export__step">
        <div
          className={`mobile-export__import${hasQr ? "" : " mobile-export__import--link"}`}
        >
          {hasQr ? (
            <div
              className="mobile-export__qr"
              aria-busy={phase.kind === "loading" ? true : undefined}
            >
              {qr}
            </div>
          ) : null}
          <div className="mobile-export__side">
            {title}
            <div className="mobile-export__side-body">{side}</div>
          </div>
        </div>
      </section>
    );
  };

  /**
   * 下载入口：标题行右侧的一个按钮，悬停或点击才弹出平台码卡片。
   * 下载是辅助动作，常驻版面上会跟导入抢位置；码仍每平台一张
   * （iPhone 与 Android 的安装入口本来就不同，一个码写死一边就是死路）。
   * 卡片必须是触发项的兄弟：鼠标移进卡片时不能算离开，否则点不到里面的下载链接。
   */
  const downloadEntry = (app: AppDef) => {
    // 码没有就跟兜底链接：链接在、码不在，也照样能装上。
    const platforms =
      clientQr[app.id]?.platforms ??
      FALLBACK_PLATFORMS[app.id].map((entry) => ({
        ...entry,
        qr_data_url: null,
      }));
    return (
      <div
        ref={downloadRef}
        className="mobile-export__download"
        onMouseEnter={() => setDownloadHover(true)}
        onMouseLeave={() => setDownloadHover(false)}
      >
        <button
          type="button"
          className={`mobile-export__download-trigger${downloadOpen ? " is-open" : ""}`}
          aria-expanded={downloadOpen}
          aria-controls="mobile-export-download-card"
          onClick={() => setDownloadPinned((pinned) => !pinned)}
        >
          {tr("mobile.downloadFirst")}
        </button>
        {downloadOpen ? (
          <div
            id="mobile-export-download-card"
            className="mobile-export__download-card"
          >
            <div className="mobile-export__platforms">
              {platforms.map((entry) => (
                <div className="mobile-export__platform" key={entry.platform}>
                  {entry.qr_data_url ? (
                    <div className="mobile-export__download-qr">
                      <img
                        className="mobile-export__download-qr-img"
                        src={entry.qr_data_url}
                        width={120}
                        height={120}
                        alt=""
                        aria-hidden="true"
                      />
                    </div>
                  ) : null}
                  {externalLink(entry.url, PLATFORM_LABELS[entry.platform])}
                </div>
              ))}
            </div>
          </div>
        ) : null}
      </div>
    );
  };

  // veyl-cli：与手机端共用同一条链接，只是把二维码换成复制按钮，不需要下载步骤。
  const canExportProfile = Boolean(
    bridge.pickProfileSavePath && bridge.mobileExportSaveFile,
  );
  // 官方下载只在官网站点上维护：站点 origin 由 Host 按控制面环境给出，与 profile 的 API 主机无关。
  // 空串（旧二进制 + 前端热更新）或非 https 时不渲染下载链接。
  const siteOrigin =
    phase.kind === "ok" && phase.site_url.startsWith("https://")
      ? phase.site_url
      : null;
  const veylCliDownloadUrl = siteOrigin
    ? `${siteOrigin}/${language === "en" ? "en/" : ""}#download`
    : null;
  const veylCliPanel = importStep(
    { name: "veyl-cli", format: "singbox" },
    {
      withQr: false,
      title: null,
      note: tr("mobile.veylcli.hint"),
      securityNote: canExportProfile ? tr("mobile.veylcli.fileNote") : undefined,
      extraActions: canExportProfile ? (
        <button
          type="button"
          className="btn btn--ghost"
          disabled={exportState === "saving"}
          onClick={() => void saveProfileFile()}
        >
          {exportState === "saving"
            ? tr("mobile.veylcli.exporting")
            : tr("mobile.veylcli.exportFile")}
        </button>
      ) : null,
      afterActions: canExportProfile ? (
        <>
          {exportState === "saved" ? (
            <p className="mobile-export__status" role="status">
              {tr("mobile.veylcli.exported")}
            </p>
          ) : null}
          {exportState === "failed" ? (
            <p className="mobile-export__error" role="alert">
              {tr("mobile.veylcli.exportFailed")}
            </p>
          ) : null}
        </>
      ) : null,
    },
  );

  /**
   * 兜底行：不知道对方装的是哪个 App，就给推荐路径那一份链接（与 sing-box、veyl-cli 同源）。
   * 认不了这一份的客户端回上面挑一个 —— 客户端要哪种由它自己决定，这里没法猜。
   */
  const otherPanel = importStep(
    { name: tr(OTHER_NAME), format: "singbox" },
    {
      withQr: false,
      title: (
        <h3 className="mobile-export__step-title">{tr("mobile.otherStep")}</h3>
      ),
      note: tr("mobile.otherNote"),
    },
  );

  const renderRow = (
    id: RowId,
    name: string,
    meta: string | null,
    recommended = false,
  ) => {
    const selected = openId === id;
    return (
      <button
        key={id}
        id={`mobile-app-${id}`}
        type="button"
        role="tab"
        aria-selected={selected}
        aria-controls="mobile-export-panel"
        tabIndex={selected ? 0 : -1}
        className={`mobile-export__app-row ${selected ? "is-active" : ""}`.trim()}
        onClick={() => selectRow(id)}
      >
        <span className="mobile-export__app-text">
          <span className="mobile-export__app-name-row">
            <span className="mobile-export__app-name">{name}</span>
            {recommended ? (
              <span className="mobile-export__badge">{tr("mobile.recommended")}</span>
            ) : null}
          </span>
          {meta ? <span className="mobile-export__app-meta">{meta}</span> : null}
        </span>
      </button>
    );
  };

  /** 标题行：App 名在左；有下载入口的行在右（其余行留空）。 */
  const appHead = (name: string, trailing?: ReactNode) => (
    <div className="mobile-export__app-head">
      <h2 className="mobile-export__app-title">{name}</h2>
      {trailing}
    </div>
  );

  const app = APPS.find((item) => item.id === openId);
  let panel: ReactNode = null;
  if (openId === OTHER_ID) {
    panel = (
      <>
        {appHead(tr(OTHER_NAME))}
        {otherPanel}
      </>
    );
  } else if (openId === VEYLCLI_ID) {
    panel = (
      <>
        {appHead(
          "veyl-cli",
          veylCliDownloadUrl
            ? externalLink(veylCliDownloadUrl, tr("mobile.veylcli.download"))
            : null,
        )}
        {veylCliPanel}
      </>
    );
  } else if (app) {
    panel = (
      <>
        {appHead(app.name, downloadEntry(app))}
        {importStep(app)}
      </>
    );
  }

  return (
    <main
      ref={pageRef}
      className="mobile-export"
      aria-labelledby="mobile-export-title"
    >
      <div className="mobile-export__inner">
        {/* 返回 / 问 AI 是页面导航，留在内容卡片外；内边距与卡片一致才和标题同一条左边界。 */}
        <div className="mobile-export__topbar">
          <button type="button" className="mobile-export__back" onClick={onBack}>
            <span aria-hidden>‹</span>
            {tr("mobile.backRoot")}
          </button>
          <button
            type="button"
            className="btn btn--link mobile-export__ask-ai"
            onClick={() => onAskAi(phase.kind)}
          >
            {tr("mobile.askAi")}
          </button>
        </div>

        <div className="mobile-export__surface">
          <h1
            id="mobile-export-title"
            ref={titleRef}
            tabIndex={-1}
            className="mobile-export__title"
          >
            {tr("mobile.title")}
          </h1>
          <p className="mobile-export__intro">{tr("mobile.intro")}</p>

          <div className="mobile-export__layout">
            <div
              role="tablist"
              aria-orientation="vertical"
              aria-label={tr("mobile.appsAria")}
              className="mobile-export__apps"
              onKeyDown={onListKeyDown}
            >
              {renderRow(VEYLCLI_ID, "veyl-cli", tr("mobile.veylcli.meta"), true)}
              {APPS.map((item) =>
                renderRow(item.id, item.name, tr(item.meta)),
              )}
              {renderRow(OTHER_ID, tr(OTHER_NAME), null)}
            </div>
            <section
              id="mobile-export-panel"
              role="tabpanel"
              aria-labelledby={`mobile-app-${openId}`}
              className="mobile-export__panel"
            >
              {panel}
            </section>
          </div>

          <p className="mobile-export__attribution">{tr("mobile.attribution")}</p>
        </div>
      </div>
    </main>
  );
}
