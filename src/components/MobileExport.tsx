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
  windows: "Windows",
  macos: "macOS",
  linux: "Linux",
  ios: "iPhone",
  android: "Android",
};

const DESKTOP_PLATFORMS: readonly MobilePlatform[] = [
  "windows",
  "macos",
  "linux",
];

function isDesktopPlatform(platform: MobilePlatform): boolean {
  return DESKTOP_PLATFORMS.includes(platform);
}

const SINGBOX_DESKTOP_URL =
  "https://github.com/SagerNet/sing-box/releases/latest";

/** 触发按钮与浮层卡片之间有 8px 空隙：移出后留一点时间给鼠标移进卡片。 */
const DOWNLOAD_HOVER_CLOSE_MS = 150;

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

/** 面板形态：手机扫码、纯桌面粘贴、电脑 + 手机混合。 */
type PanelForm = "phone" | "desktop" | "mixed";

interface AppDef extends ImportTarget {
  id: MobileClientId;
  meta: MessageKey;
  form: PanelForm;
}

/** 顺序即界面顺序：自家客户端在前并标推荐，新桌面行紧跟其后，兜底行固定在最后。 */
const APPS: AppDef[] = [
  {
    id: "clashmi",
    name: "Clash Mi",
    meta: "mobile.meta.desktopMobile",
    format: "clash",
    form: "mixed",
  },
  {
    id: "clashverge",
    name: "Clash Verge Rev",
    meta: "mobile.meta.desktop",
    format: "clash",
    form: "desktop",
  },
  {
    id: "flclash",
    name: "FlClash",
    meta: "mobile.meta.desktopMobile",
    format: "clash",
    form: "mixed",
  },
  {
    id: "hiddify",
    name: "Hiddify",
    meta: "mobile.meta.desktopMobile",
    format: "singbox",
    form: "mixed",
  },
  {
    id: "singbox",
    name: "sing-box",
    meta: "mobile.meta.singbox",
    format: "singbox",
    form: "phone",
  },
  {
    id: "shadowrocket",
    name: "Shadowrocket",
    meta: "mobile.meta.ios",
    format: "shadowrocket",
    form: "phone",
  },
  {
    id: "cmfa",
    name: "Clash Meta for Android",
    meta: "mobile.meta.androidOnly",
    format: "clash",
    form: "phone",
  },
];

const ROW_IDS: RowId[] = [VEYLCLI_ID, ...APPS.map((app) => app.id), OTHER_ID];

const OTHER_NAME: MessageKey = "mobile.otherName";

/**
 * 下载码取不到时的兜底链接：与 Host 的固定映射逐条一致。
 * 二维码要命令生成，链接不需要——命令失败也至少能点开下载页。
 */
const HIDDIFY_DESKTOP_BASE =
  "https://github.com/hiddify/hiddify-app/releases/latest/download";

const FALLBACK_PLATFORMS: Record<
  MobileClientId,
  Array<{ platform: MobilePlatform; url: string }>
> = {
  clashmi: [
    {
      platform: "windows",
      url: "https://github.com/KaringX/clashmi/releases/latest",
    },
    {
      platform: "macos",
      url: "https://github.com/KaringX/clashmi/releases/latest",
    },
    {
      platform: "linux",
      url: "https://github.com/KaringX/clashmi/releases/latest",
    },
    {
      platform: "ios",
      url: "https://apps.apple.com/us/app/clash-mi/id6744321968",
    },
    {
      platform: "android",
      url: "https://github.com/KaringX/clashmi/releases/latest",
    },
  ],
  clashverge: [
    {
      platform: "windows",
      url: "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
    },
    {
      platform: "macos",
      url: "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
    },
    {
      platform: "linux",
      url: "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
    },
  ],
  flclash: [
    {
      platform: "windows",
      url: "https://github.com/concord-net/FlClash/releases/latest",
    },
    {
      platform: "macos",
      url: "https://github.com/concord-net/FlClash/releases/latest",
    },
    {
      platform: "linux",
      url: "https://github.com/concord-net/FlClash/releases/latest",
    },
    {
      platform: "android",
      url: "https://github.com/concord-net/FlClash/releases/latest",
    },
  ],
  hiddify: [
    {
      platform: "windows",
      url: `${HIDDIFY_DESKTOP_BASE}/Hiddify-Windows-Setup-x64.exe`,
    },
    {
      platform: "macos",
      url: `${HIDDIFY_DESKTOP_BASE}/Hiddify-MacOS.dmg`,
    },
    {
      platform: "linux",
      url: `${HIDDIFY_DESKTOP_BASE}/Hiddify-Linux-x64.AppImage`,
    },
    {
      platform: "ios",
      url: "https://apps.apple.com/us/app/hiddify-proxy-vpn/id6596777532",
    },
    {
      platform: "android",
      url: `${HIDDIFY_DESKTOP_BASE}/Hiddify-Android-universal.apk`,
    },
  ],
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
};

type CopyTargetKey = "singbox" | "clash";

interface CopyTargetDef {
  key: CopyTargetKey;
  format: FormatId;
  idle: MessageKey;
  variant: "primary" | "ghost";
}

interface MergedPlatform {
  platform: MobilePlatform;
  url: string;
  qr_data_url: string | null;
}

/** 按该行的固定平台顺序做骨架：Host 返回的同一平台覆盖链接/码，缺失平台用兜底补齐。 */
function mergePlatforms(
  client: MobileClientId,
  data: MobileClientsQrData | undefined,
): MergedPlatform[] {
  const byPlatform = new Map(
    (data?.platforms ?? []).map((entry) => [entry.platform, entry]),
  );
  return FALLBACK_PLATFORMS[client].map((fallback) => {
    const host = byPlatform.get(fallback.platform);
    return {
      platform: fallback.platform,
      url: host?.url || fallback.url,
      // 桌面平台不生成二维码：即使上游误回码也不渲染。
      qr_data_url: isDesktopPlatform(fallback.platform)
        ? null
        : (host?.qr_data_url ?? null),
    };
  });
}

export type MobileNoReadyReason = "none" | "provisioning" | "unavailable";

interface Props {
  bridge: AgentBridge;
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
 * 容器是页面，不再有弹层、遮罩与焦点陷阱；Esc 只收就地确认与下载卡。
 */
export function MobileExport({
  bridge,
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
  const [keyedCopy, setKeyedCopy] = useState<
    Partial<Record<CopyTargetKey, CopyState>>
  >({});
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
  const downloadTriggerRef = useRef<HTMLButtonElement>(null);
  const downloadHoverTimerRef = useRef<number | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const titleRef = useRef<HTMLHeadingElement>(null);
  const pageRef = useRef<HTMLElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const rotateLinkRef = useRef<HTMLButtonElement>(null);
  const wasConfirmingRef = useRef(false);
  const copyTimerRef = useRef<number | null>(null);
  /** 切行 / 重新生成 / 重新加载会作废在途的单复制结果。 */
  const copyRunRef = useRef(0);
  const keyedTimersRef = useRef<
    Partial<Record<CopyTargetKey, number | null>>
  >({});
  /** 切行 / 重新生成 / 重新加载会作废在途的兜底复制结果。 */
  const keyedRunRef = useRef(0);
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

  const clearKeyedCopies = useCallback(() => {
    keyedRunRef.current += 1;
    for (const key of ["singbox", "clash"] as const) {
      const timer = keyedTimersRef.current[key];
      if (timer !== null && timer !== undefined) {
        window.clearTimeout(timer);
      }
      keyedTimersRef.current[key] = null;
    }
    setKeyedCopy({});
  }, []);

  const clearCopyTimer = useCallback(() => {
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = null;
    }
  }, []);

  const clearDownloadHoverTimer = useCallback(() => {
    if (downloadHoverTimerRef.current !== null) {
      window.clearTimeout(downloadHoverTimerRef.current);
      downloadHoverTimerRef.current = null;
    }
  }, []);

  const openDownloadHover = () => {
    clearDownloadHoverTimer();
    setDownloadHover(true);
  };

  const scheduleDownloadHoverClose = () => {
    clearDownloadHoverTimer();
    downloadHoverTimerRef.current = window.setTimeout(() => {
      downloadHoverTimerRef.current = null;
      if (!aliveRef.current) return;
      setDownloadHover(false);
    }, DOWNLOAD_HOVER_CLOSE_MS);
  };

  const load = useCallback(async () => {
    saveRunRef.current += 1;
    copyRunRef.current += 1;
    clearCopyTimer();
    setPhase({ kind: "loading" });
    setConfirming(false);
    setRotated(false);
    setRotateError(null);
    setCopyState("idle");
    clearKeyedCopies();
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
  }, [bridge, clearKeyedCopies, clearCopyTimer]);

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
      const active = document.activeElement;
      const returnFocus = Boolean(
        active && downloadRef.current?.contains(active),
      );
      clearDownloadHoverTimer();
      setDownloadHover(false);
      setDownloadPinned(false);
      if (returnFocus) downloadTriggerRef.current?.focus();
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    return () =>
      document.removeEventListener("pointerdown", onPointerDown, true);
  }, [clearDownloadHoverTimer, downloadPinned]);

  useEffect(() => {
    return () => {
      clearDownloadHoverTimer();
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      for (const key of ["singbox", "clash"] as const) {
        const timer = keyedTimersRef.current[key];
        if (timer !== null && timer !== undefined) {
          window.clearTimeout(timer);
        }
        keyedTimersRef.current[key] = null;
      }
    };
  }, [clearDownloadHoverTimer]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // 焦点在页面外（右栏输入框，或设置 / 账户 / 诊断 / 授权等弹层）时不处理，
      // 避免一次 Esc 同时关掉那一层和页面里的就地确认 / 下载卡；
      // 焦点落在 body（点过页面空白处）且没有弹层时仍按页面处理。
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
      // 下载卡同理：Esc 只收卡片，焦点还给触发按钮。
      if (downloadOpen) {
        clearDownloadHoverTimer();
        setDownloadHover(false);
        setDownloadPinned(false);
        downloadTriggerRef.current?.focus();
        return;
      }
      // 无浮层时 Esc 不退出：导出页没有返回语义，离开走左栏入口 / 服务器行。
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [clearDownloadHoverTimer, confirming, downloadOpen]);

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
    copyRunRef.current += 1;
    clearCopyTimer();
    setCopyState("idle");
    clearKeyedCopies();
    setExportState("idle");
    setRotated(false);
    setRotateError(null);
    setConfirming(false);
    // 换了一行，上一行的下载卡不该留着。
    clearDownloadHoverTimer();
    setDownloadHover(false);
    setDownloadPinned(false);
    // 在途的导出结果不再属于当前界面。
    saveRunRef.current += 1;
    setOpenId(id);
  };

  // 窄版列表限高内部滚动：切行时把选中行滚进视野，宽版不触发页面滚动。
  useLayoutEffect(() => {
    const list = listRef.current;
    const selected = document.getElementById(`mobile-app-${openId}`);
    if (!list || !selected) return;
    if (list.scrollHeight > list.clientHeight + 1) {
      selected.scrollIntoView?.({ block: "nearest" });
    }
  }, [openId]);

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
    const run = copyRunRef.current;
    const ok = await copyText(url);
    if (!aliveRef.current || run !== copyRunRef.current) return;
    setCopyState(ok ? "ok" : "fail");
    clearCopyTimer();
    copyTimerRef.current = window.setTimeout(
      () => {
        copyTimerRef.current = null;
        if (!aliveRef.current) return;
        setCopyState("idle");
      },
      ok ? 1500 : 2000,
    );
  };

  /** 兜底行两个复制按钮各记各的状态与定时器，只清自己那一项。 */
  const copyKeyed = async (key: CopyTargetKey, url: string) => {
    const run = keyedRunRef.current;
    const ok = await copyText(url);
    if (!aliveRef.current || run !== keyedRunRef.current) return;
    setKeyedCopy((current) => ({ ...current, [key]: ok ? "ok" : "fail" }));
    const existing = keyedTimersRef.current[key];
    if (existing !== null && existing !== undefined) {
      window.clearTimeout(existing);
    }
    const timer = window.setTimeout(
      () => {
        keyedTimersRef.current[key] = null;
        if (!aliveRef.current) return;
        setKeyedCopy((current) => {
          if (!(key in current)) return current;
          const next = { ...current };
          delete next[key];
          return next;
        });
      },
      ok ? 1500 : 2000,
    );
    keyedTimersRef.current[key] = timer;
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
    copyRunRef.current += 1;
    clearCopyTimer();
    setCopyState("idle");
    const previous = phase.kind === "ok" ? phase : null;
    setRotating(true);
    setRotateError(null);
    setRotated(false);
    setExportState("idle");
    clearKeyedCopies();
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
    copyRunRef.current += 1;
    clearCopyTimer();
    setCopyState("idle");
    clearKeyedCopies();
    setExportState("idle");
    setRotated(false);
    setRotateError(null);
    setConfirming(true);
  };

  const externalLink = (
    url: string,
    label: string,
    extraClass?: string,
    key?: string,
  ) => (
    <a
      key={key}
      className={`mobile-export__link${extraClass ? ` ${extraClass}` : ""}`}
      href={url}
      rel="noreferrer"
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
      /** 说明区下方、安全说明之前的补充说明（sing-box 桌面实验性入口）。 */
      extraNote?: ReactNode;
      /** 兜底行：多个复制目标各自反馈；给了它就不再用单复制按钮。 */
      copyTargets?: CopyTargetDef[];
      /** 纯桌面形态：读取中 / 未登录 / 失败时只留状态文案，不显示操作标题。 */
      titleWhenReadyOnly?: boolean;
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

    const okFormats = phase.kind === "ok" ? phase.formats : null;
    const entry = okFormats ? okFormats[app.format] : undefined;
    const targetEntries =
      okFormats && opts.copyTargets
        ? opts.copyTargets.flatMap((target) => {
            const formatEntry = okFormats[target.format];
            return formatEntry ? [{ ...target, entry: formatEntry }] : [];
          })
        : null;
    const targetsReady =
      !opts.copyTargets ||
      (targetEntries?.length ?? 0) === opts.copyTargets.length;
    let qr: ReactNode = null;
    let side: ReactNode = null;

    if (phase.kind === "loading") {
      if (withQr) qr = <div className="mobile-export__qr-skeleton" />;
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
    } else if (phase.kind === "error" || !entry || !targetsReady) {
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
      qr = withQr ? (
        <img
          className="mobile-export__qr-img"
          src={entry.qr_data_url}
          width={200}
          height={200}
          alt={tr("mobile.qrAlt")}
        />
      ) : null;
      side = (
        <>
          {opts.note ? (
            <p className="mobile-export__step-note">{opts.note}</p>
          ) : null}
          <div className="mobile-export__actions">
            <div
              className={`mobile-export__action-main${
                targetEntries && targetEntries.length > 1
                  ? " mobile-export__action-main--stack"
                  : ""
              }`}
            >
              {targetEntries ? (
                targetEntries.map((target) => {
                  const state = keyedCopy[target.key];
                  return (
                    <button
                      key={target.key}
                      type="button"
                      className={`btn btn--${target.variant}`}
                      onClick={() =>
                        void copyKeyed(target.key, target.entry.url)
                      }
                    >
                      <span role="status">
                        {state === "ok"
                          ? tr("chat.copy.copied")
                          : state === "fail"
                            ? tr("chat.copy.failed")
                            : tr(target.idle)}
                      </span>
                    </button>
                  );
                })
              ) : (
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
              )}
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
          {opts.extraNote}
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
    const showTitle =
      !opts.titleWhenReadyOnly ||
      (phase.kind === "ok" && Boolean(entry) && targetsReady);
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
            {showTitle ? title : null}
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
    // 按 platform 逐项合并兜底：Host 缺桌面或手机平台时仍能补齐，桌面平台绝不出码。
    const platforms = mergePlatforms(app.id, clientQr[app.id]);
    const desktop = platforms.filter((entry) =>
      isDesktopPlatform(entry.platform),
    );
    const phone = platforms.filter(
      (entry) => !isDesktopPlatform(entry.platform),
    );
    const hasDesktop = desktop.length > 0;
    const hasPhone = phone.length > 0;
    const cardModifier =
      hasDesktop && hasPhone
        ? " mobile-export__download-card--mixed"
        : hasDesktop
          ? " mobile-export__download-card--desktop"
          : " mobile-export__download-card--phone";
    const desktopLinks = (
      <div className="mobile-export__desktop-links">
        {desktop.map((entry) =>
          externalLink(
            entry.url,
            PLATFORM_LABELS[entry.platform],
            "mobile-export__desktop-link",
            entry.platform,
          ),
        )}
      </div>
    );
    const phoneGrid = (
      <div className="mobile-export__platforms">
        {phone.map((entry) => (
          <div className="mobile-export__platform" key={entry.platform}>
            {!isDesktopPlatform(entry.platform) && entry.qr_data_url ? (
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
    );
    return (
      <div
        ref={downloadRef}
        className="mobile-export__download"
        onMouseEnter={openDownloadHover}
        onMouseLeave={scheduleDownloadHoverClose}
      >
        <button
          ref={downloadTriggerRef}
          type="button"
          className={`mobile-export__download-trigger${downloadOpen ? " is-open" : ""}`}
          aria-expanded={downloadOpen}
          aria-controls={
            downloadOpen ? "mobile-export-download-card" : undefined
          }
          onClick={() => setDownloadPinned((pinned) => !pinned)}
        >
          {tr("mobile.downloadFirst")}
        </button>
        {downloadOpen ? (
          <div
            id="mobile-export-download-card"
            className={`mobile-export__download-card${cardModifier}`}
          >
            {hasDesktop && hasPhone ? (
              <>
                <div className="mobile-export__download-group mobile-export__download-group--computer">
                  <p className="mobile-export__download-group-title">
                    {tr("mobile.download.computer")}
                  </p>
                  {desktopLinks}
                </div>
                <div
                  className="mobile-export__download-divider"
                  aria-hidden="true"
                />
                <div className="mobile-export__download-group mobile-export__download-group--phone">
                  <p className="mobile-export__download-group-title">
                    {tr("mobile.download.phone")}
                  </p>
                  {phoneGrid}
                </div>
              </>
            ) : hasDesktop ? (
              desktopLinks
            ) : (
              phoneGrid
            )}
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
   * 兜底行：不知道对方装的是哪个 App，就同时给 sing-box 与 Clash / Mihomo 两条链接，
   * 各自独立的复制反馈；重新生成只有一个，旋转后两条链接一起失效。
   */
  const otherPanel = importStep(
    { name: tr(OTHER_NAME), format: "singbox" },
    {
      withQr: false,
      title: (
        <h3 className="mobile-export__step-title">{tr("mobile.otherStep")}</h3>
      ),
      note: tr("mobile.otherNote"),
      copyTargets: [
        {
          key: "singbox",
          format: "singbox",
          idle: "mobile.other.singboxCopy",
          variant: "primary",
        },
        {
          key: "clash",
          format: "clash",
          idle: "mobile.other.clashCopy",
          variant: "ghost",
        },
      ],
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
    let formOpts: {
      withQr?: boolean;
      title?: ReactNode | null;
      note?: string;
      titleWhenReadyOnly?: boolean;
    } = {};
    if (app.form === "desktop") {
      formOpts = {
        withQr: false,
        titleWhenReadyOnly: true,
        title: (
          <h3 className="mobile-export__step-title">
            {tr("mobile.pasteWith", { app: app.name })}
          </h3>
        ),
        note: tr("mobile.desktopHint", { app: app.name }),
      };
    } else if (app.form === "mixed") {
      formOpts = {
        title: (
          <h3 className="mobile-export__step-title">
            {tr("mobile.importWith", { app: app.name })}
          </h3>
        ),
        note: tr("mobile.bothHint", { app: app.name }),
      };
    }
    const singboxDesktopNote =
      app.id === "singbox" && phase.kind === "ok" && phase.formats.singbox ? (
        <p className="mobile-export__step-note mobile-export__desktop-note">
          {tr("mobile.singbox.desktopNote")}{" "}
          {externalLink(
            SINGBOX_DESKTOP_URL,
            tr("mobile.singbox.desktopLink"),
          )}
        </p>
      ) : undefined;
    panel = (
      <>
        {appHead(app.name, downloadEntry(app))}
        {importStep(app, {
          ...formOpts,
          extraNote: singboxDesktopNote,
        })}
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
        {/* 顶栏只留问 AI：导出页与「我的服务器」无级联关系，不放返回按钮；内边距与卡片一致才和标题同一条边界。 */}
        <div className="mobile-export__topbar">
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
              ref={listRef}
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
