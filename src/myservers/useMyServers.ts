import { useCallback, useEffect, useRef, useState } from "react";
import type {
  AgentBridge,
  MyServer,
  MyServerAccount,
  MyServerCatalog,
  MyServerLoginTicket,
  MyServerState,
  MyServerTopup,
  MyServerWallet,
} from "../agent/bridge";
import { toBridgeError } from "../agent/errors";
import { errorText } from "../i18n/errorText";
import { AGENT_EVENTS } from "../agent/protocol";
import { uiLog } from "../log/uiLog";
import { isProvisioning } from "./labels";
import { t } from "../i18n";

export type ServersView = "detail" | "wizard";

/**
 * 登录态（login-and-payment.md §11.1）：邮箱账户、服务端认为已登录、且本地会话未过期。
 * 设备身份与无令牌一律算未登录——设备只是控制面的匿名凭据，不是用户账号。
 */
export function isSignedIn(account: MyServerAccount | null): boolean {
  if (!account || !account.logged_in) return false;
  if (account.account_kind !== "email") return false;
  const expiresAt = account.session_expires_at;
  if (typeof expiresAt === "string" && expiresAt !== "") {
    const at = Date.parse(expiresAt);
    if (Number.isFinite(at) && at <= Date.now()) return false;
  }
  return true;
}

interface Options {
  /** 停在「我的服务器」destination 时才听 Esc。 */
  active: boolean;
  /** 再点一次「我的服务器」图标时递增：回到列表根（默认第一台）。 */
  rootSignal: number;
}

/** 设备身份丢了：不是网络问题，重试同一个请求不会变好，只能重新注册。 */
/** 详情请求失败后的后台重试节奏：1s → 2s → 4s → 8s，之后封顶 8s。 */
const DETAIL_RETRY_DELAYS = [1000, 2000, 4000, 8000];
/** 没有任何可读数据时，连续失败累计这么久才给错误；首次失败不报。 */
const DETAIL_ERROR_AFTER_MS = 10_000;
/** 打开任一面时，距上次成功刷新不足这么久就直接用缓存。 */
export const WALLET_REFRESH_GATE_MS = 30_000;
/** 反复开合账号菜单时的短下限：上一次 open_menu 刷新不足这么久就跳过。 */
export const WALLET_OPEN_MENU_MIN_MS = 5_000;
/** 开通要 1–3 分钟：5 秒一拍仍够灵敏，也不会整段看到同一个阶段。 */
const PROVISIONING_POLL_MS = 5000;

/**
 * 谁触发了这次余额刷新。设计文档点名的来源之外，顺带刷新余额的用户动作
 * （登录、下单/重建/销毁之后、打开充值弹层、进入我的服务器）单独命名，不冒充 manual。
 */
export type WalletTrigger =
  | "open_menu"
  | "open_settings"
  | "open_servers"
  | "visible"
  | "focus"
  | "retry"
  | "manual"
  | "login"
  | "order"
  | "topup";

/** 余额刷新结果：skipped 表示没有发请求（在途/门禁/未登录等），failed 才是真的失败。 */
export type WalletRefreshResult =
  | { ok: true; wallet: MyServerWallet }
  | { ok: false; reason: "skipped" | "failed" };

/** 进程内单调递增：并发/交错时按 seq 把触发行与结果行配成对。 */
let walletRefreshSeq = 0;

/** 日志字段只收短枚举：后端给的原文再短也不直接拼进日志。 */
const LOG_TOKEN = /^[a-z0-9_.-]{1,32}$/;

function walletFailReason(error: unknown): string {
  const { code, details } = toBridgeError(error);
  const raw = typeof details?.reason === "string" ? details.reason : code;
  const token = raw.toLowerCase();
  return LOG_TOKEN.test(token) ? token : "unknown";
}

/** 登录门禁：列表 / 下单都要求已登录时返回这个原因。 */
const AUTH_REASONS = new Set(["auth_required", "token_invalid"]);

function errorReason(error: unknown): string {
  const reason = toBridgeError(error).details?.reason;
  return typeof reason === "string" ? reason : "";
}

/** 身份不可用时 Host 用 auth_required 回落；keychain 丢失时可能带更具体的原因。 */
const IDENTITY_REASONS = new Set([
  "auth_required",
  "device_identity_lost",
  "device_missing",
  "device_mismatch",
]);

function identityLost(error: unknown): boolean {
  const reason = toBridgeError(error).details?.reason;
  return typeof reason === "string" && IDENTITY_REASONS.has(reason);
}

/** 事件不可用时的兜底节奏（§19.9.2）：2s → 5s → 10s。 */
const FALLBACK_DELAYS = [2000, 5000];

type RegisterCapable = AgentBridge & {
  myServerRegisterDevice?: () => Promise<unknown>;
};

interface ServerIdentity {
  has_identity: boolean;
  account_id: string | null;
}

/** Host 尚未接身份命令时，可选能力缺失，按「有身份」兜底。 */
type IdentityCapable = AgentBridge & {
  myServerIdentity?: () => Promise<ServerIdentity>;
};

/** 登录 / 钱包命令在旧 Host 上可能不存在；缺了就退回身份流程。 */
type AccountCapable = AgentBridge & {
  myServerAccount?: () => Promise<MyServerAccount>;
  myServerLoginStart?: (email: string) => Promise<MyServerLoginTicket>;
  myServerLoginVerify?: (
    email: string,
    code: string,
  ) => Promise<MyServerAccount>;
  myServerLogout?: () => Promise<MyServerAccount>;
  myServersForgetOwned?: () => Promise<{ ok: boolean }>;
  myServerWallet?: () => Promise<MyServerWallet>;
  myServerTopup?: (denominationCents: number, referralCode?: string) => Promise<MyServerTopup>;
};

export interface LogoutResult {
  ok: boolean;
  message?: string;
}

/** 「我的服务器」destination：左栏列表 + 中间选中那台。 */
export function useMyServers(bridge: AgentBridge, { active, rootSignal }: Options) {
  const [servers, setServers] = useState<MyServer[]>([]);
  const [catalog, setCatalog] = useState<MyServerCatalog | null>(null);
  /** 目录请求失败：首屏也拿不到，用它区分「控制面不可达」与「未登录」。 */
  const [catalogError, setCatalogError] = useState(false);
  const [loading, setLoading] = useState(true);
  /**
   * 当前账号的服务器列表还没读回来：这时「有没有自有服务器」是未知，不是「没有」。
   * 与 `loading` 的差别只在重置时机：`loading` 标志的是首屏解析，登录（含换账号）后
   * 重拉列表时它已经是 false，界面就会把未知当成空；这个标记每换一次账号重新置位。
   */
  const [serverListPending, setServerListPending] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [identityLostState, setIdentityLostState] = useState(false);
  /** 设备 / 账户被停用：永久状态，重试同一个请求不会变好，界面要给明确出路。 */
  const [blockedState, setBlockedState] = useState<
    "device_revoked" | "account_blocked" | null
  >(null);
  /** 还没有设备身份：列表区只给登录提示，不请求 /v1/servers。 */
  const [identityMissing, setIdentityMissing] = useState(false);
  const [identityPresent, setIdentityPresent] = useState(false);
  const [retrying, setRetrying] = useState(false);
  const [retryNotice, setRetryNotice] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  /** 显式选中的新机器：列表刷新前不允许默认选择 effect 覆盖它。 */
  const pinnedSelectionRef = useRef<string | null>(null);
  /** 已下单但还认不出是哪台：不自动选，等列表出现新行再认。 */
  const [pendingServer, setPendingServer] = useState(false);
  /** 下单前的服务器 id 集合：刷新时用它认出哪一行是新机器。 */
  const pendingBaselineRef = useRef<Set<string> | null>(null);
  /** 自己触发的登出：随后到来的 account-cleared 事件不要重复处理。 */
  const selfLogoutAtRef = useRef(0);
  /** 用户已删掉的停机删除墓碑：后端还在返回时也不再显示。 */
  const forgottenRef = useRef<Set<string>>(new Set());
  /** 最近一次拉到的列表：轮询按它决定节奏，不等下一次渲染。 */
  const fetchedServersRef = useRef<MyServer[]>([]);
  /** 上一次 refresh 是否成功：失败时列表是旧的，不能拿它当「还在开通中」压高频。 */
  const refreshOkRef = useRef(false);
  const [detail, setDetail] = useState<MyServer | null>(null);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [detailRetrying, setDetailRetrying] = useState(false);
  const [revision, setRevision] = useState(0);
  /** 中间默认是创建页；点左栏某台才切到详情。 */
  const [view, setView] = useState<ServersView>("wizard");
  /** 已收到过 my-server-changed：事件在，就关掉兜底轮询。 */
  const [eventsLive, setEventsLive] = useState(false);
  const [account, setAccount] = useState<MyServerAccount | null>(null);
  const [accountLoaded, setAccountLoaded] = useState(false);
  /** 账户命令失败：界面显示「账户暂时读不到」，不冒充未登录。 */
  const [accountError, setAccountError] = useState(false);
  const [wallet, setWallet] = useState<MyServerWallet | null>(null);
  /** 请求在途；`walletLoading` 只表示「从未取到值 + 在途」，已有旧值时界面继续显示旧值。 */
  const [walletInFlight, setWalletInFlight] = useState(false);
  const [walletError, setWalletError] = useState<string | null>(null);
  /** 上次刷新是否失败：已有旧值时界面据此写「显示的是上次的余额」。 */
  const [walletFailed, setWalletFailed] = useState(false);
  const walletSuccessAtRef = useRef(0);
  const walletInFlightRef = useRef(false);
  /** 上一次 open_menu 刷新的时刻：开合菜单的短下限，0 = 本轮账户还没开过。 */
  const walletOpenMenuAtRef = useRef(0);
  /** 在途请求的令牌：只有仍持有令牌的请求才能清掉在途标记。 */
  const walletTokenRef = useRef(0);
  /** 账户代次：登出 / 换账号时 +1；晚到的旧账户响应据此丢弃。 */
  const walletEpochRef = useRef(0);
  /** 已经为这次隐藏记过日志：有些平台会连发多次 hidden 事件。 */
  const hiddenLoggedRef = useRef(false);
  /** 回调里判断「有没有旧值」不依赖闭包里的 wallet。 */
  const walletRef = useRef<MyServerWallet | null>(null);
  walletRef.current = wallet;
  const [loginOpen, setLoginOpen] = useState(false);

  const loggedIn = isSignedIn(account);
  /** 回调里判断登录态用 ref：把 loggedIn 放进依赖会让 refreshWallet 换身份、连带重跑列表加载。 */
  const loggedInRef = useRef(loggedIn);
  loggedInRef.current = loggedIn;
  /** 账户命令回过一次之后，未登录就不能再发列表请求。 */
  const accountLoadedRef = useRef(accountLoaded);
  accountLoadedRef.current = accountLoaded;
  /** 回调里判断「账户读不到」不依赖闭包里的 accountError：它决定这次算不算「登录态未知」。 */
  const accountErrorRef = useRef(accountError);
  accountErrorRef.current = accountError;
  /** 账户重读后比较用：回调里拿不到最新的 account state。 */
  const accountIdRef = useRef<string | null>(null);
  accountIdRef.current = account?.account_id ?? null;
  /** 进入服务器页的静默重读：并发进入只发一轮。 */
  const recheckInFlightRef = useRef(false);
  /** 一次未登录状态只清一次托管节点；重新登录后重置。 */
  const forgetOwnedSentRef = useRef(false);
  /** 目录请求序号：只采信最新一次的结果，迟到的响应不能翻转已到手的目录。 */
  const catalogSeqRef = useRef(0);

  /** 账户读取失败标记：同步进 ref，回调里判断「登录态是否未知」等不到下一次渲染。 */
  const markAccountError = useCallback((value: boolean) => {
    accountErrorRef.current = value;
    setAccountError(value);
  }, []);

  /** 账户变了：余额、门禁时间、在途标记都属于上一个账户，整份清掉。 */
  const resetWallet = useCallback(() => {
    walletEpochRef.current += 1;
    walletSuccessAtRef.current = 0;
    walletInFlightRef.current = false;
    walletOpenMenuAtRef.current = 0;
    walletRef.current = null;
    setWallet(null);
    setWalletError(null);
    setWalletFailed(false);
    setWalletInFlight(false);
  }, []);

  /** 本地登录态结束时清账号级托管节点：fire-and-forget，失败不弹错、不阻塞界面。 */
  const forgetOwnedOnce = useCallback(() => {
    if (forgetOwnedSentRef.current) return;
    forgetOwnedSentRef.current = true;
    const forget = (bridge as AccountCapable).myServersForgetOwned;
    if (!forget) return;
    void forget.call(bridge).catch(() => {});
  }, [bridge]);

  const markLoggedOut = useCallback(() => {
    loggedInRef.current = false;
    resetWallet();
    setAccount((current) =>
      current
        ? { ...current, logged_in: false, email: null, account_kind: "device" }
        : null,
    );
    setIdentityMissing(true);
    setIdentityPresent(false);
    setBlockedState(null);
    setServers([]);
    setSelectedId(null);
    setDetail(null);
    setError(null);
    // 登出是新的起点：上一次断网留下的错误标记不能带到登录引导上。
    markAccountError(false);
    setCatalogError(false);
    setLoading(false);
    setServerListPending(false);
    forgetOwnedOnce();
  }, [resetWallet, forgetOwnedOnce, markAccountError]);

  // 初始加载就是未登录、或账户被切走：也清一次上一会话的残留。
  // 重新登录后重置标记，下一次未登录再清。
  useEffect(() => {
    if (!accountLoaded || account === null) return;
    if (isSignedIn(account)) {
      forgetOwnedSentRef.current = false;
      return;
    }
    forgetOwnedOnce();
  }, [accountLoaded, account, forgetOwnedOnce]);

  const refreshWallet = useCallback(
    async (options: { force?: boolean; trigger?: WalletTrigger } = {}): Promise<WalletRefreshResult> => {
      const trigger = options.trigger ?? "manual";
      const seq = (walletRefreshSeq += 1);
      // 一次刷新只落「触发」和「结果」两行，中间态不打；两行同 seq。
      uiLog("debug", `refresh seq=${seq} trigger=${trigger}`);
      const source = (bridge as AccountCapable).myServerWallet;
      if (!source) {
        uiLog("debug", `refresh seq=${seq} skipped reason=unsupported`);
        return { ok: false, reason: "skipped" };
      }
      // 未登录不发：组件可能在登出后的下一拍才卸载。
      if (!loggedInRef.current) {
        uiLog("debug", `refresh seq=${seq} skipped reason=logged_out`);
        return { ok: false, reason: "skipped" };
      }
      // 并发请求没有意义；30 秒内刚成功过就直接用缓存（手动刷新传 force）。
      if (walletInFlightRef.current) {
        uiLog("debug", `refresh seq=${seq} skipped reason=inflight`);
        return { ok: false, reason: "skipped" };
      }
      // 打开即刷新要保住，但反复开合不能每次都打一遍：5 秒内重复打开直接用缓存。
      // `force` 是显式动作，不受这个短下限约束。
      if (trigger === "open_menu" && options.force !== true) {
        const sinceOpen = Date.now() - walletOpenMenuAtRef.current;
        if (
          walletOpenMenuAtRef.current !== 0 &&
          sinceOpen < WALLET_OPEN_MENU_MIN_MS
        ) {
          uiLog(
            "debug",
            `refresh seq=${seq} skipped reason=open_menu_floor elapsed_ms=${sinceOpen}`,
          );
          return { ok: false, reason: "skipped" };
        }
        walletOpenMenuAtRef.current = Date.now();
      }
      // 显式动作不受门禁限制：手动刷新、失败重试和打开账号菜单都要立刻发。
      const forced =
        options.force === true || trigger === "retry" || trigger === "open_menu";
      const sinceSuccess = Date.now() - walletSuccessAtRef.current;
      // 手上没有值时门禁毫无意义：拦下来只会把界面钉在「读取中」。
      if (
        !forced &&
        walletRef.current !== null &&
        sinceSuccess < WALLET_REFRESH_GATE_MS
      ) {
        uiLog(
          "debug",
          `refresh seq=${seq} skipped reason=gate elapsed_ms=${sinceSuccess}`,
        );
        return { ok: false, reason: "skipped" };
      }
      const startedAt = Date.now();
      const epoch = walletEpochRef.current;
      const token = (walletTokenRef.current += 1);
      walletInFlightRef.current = true;
      // 刷新期间保留旧值：不清空 wallet；读取中只属于「从来没有值」的情况。
      setWalletInFlight(true);
      setWalletError(null);
      try {
        const next = await source.call(bridge);
        if (epoch !== walletEpochRef.current) {
          // 等响应期间登出或换了账户：这是上一个账户的值，丢弃。
          uiLog("debug", `refresh seq=${seq} discarded reason=account_changed`);
          return { ok: false, reason: "skipped" };
        }
        setWallet(next);
        walletRef.current = next;
        walletSuccessAtRef.current = Date.now();
        setWalletFailed(false);
        uiLog(
          "debug",
          `refresh seq=${seq} done outcome=ok balance_cents=${next.balance_cents} elapsed_ms=${Date.now() - startedAt}`,
        );
        return { ok: true, wallet: next };
      } catch (error) {
        if (epoch !== walletEpochRef.current) {
          uiLog("debug", `refresh seq=${seq} discarded reason=account_changed`);
          return { ok: false, reason: "skipped" };
        }
        setWalletFailed(true);
        // 失败只记错误码/短原因，不记错误原文。
        uiLog(
          "warn",
          `refresh seq=${seq} done outcome=failed elapsed_ms=${Date.now() - startedAt} reason=${walletFailReason(error)}`,
        );
        const reason = errorReason(error);
        if (AUTH_REASONS.has(reason)) {
          // 登录过期：切回未登录，别让旧邮箱和余额继续显示。
          markLoggedOut();
        } else if (
          reason === "device_revoked" ||
          reason === "account_blocked"
        ) {
          setBlockedState(reason);
          setWalletError(null);
        } else if (walletRef.current === null) {
          // 从未取到值：只能明说读不到。
          setWalletError(t("account.walletError"));
        }
        // 已有旧值：保留数字，由 walletStale 写「显示的是上次的余额」。
        return { ok: false, reason: "failed" };
      } finally {
        // 只有仍持有令牌的请求才能清标记：别把后来那次请求的在途状态抹掉。
        if (walletTokenRef.current === token) {
          walletInFlightRef.current = false;
          setWalletInFlight(false);
        }
      }
    },
    [bridge, markLoggedOut],
  );

  /**
   * 拿到的服务器列表落到界面：墓碑过滤、待选基线、选中对齐与 revision。
   * 列表来自 my_server_list，或 my_server_sync 返回的 servers。
   */
  const applyServers = useCallback((input: MyServer[]) => {
    // 停机删除后本地节点已删、墓碑行不该再出现：等后端不再返回之前先自己滤掉。
    const list =
      forgottenRef.current.size === 0
        ? input
        : input.filter(
            (server) => !forgottenRef.current.has(server.server_id),
          );
    fetchedServersRef.current = list;
    setServers(list);
    // 认出新机器就解除「已下单」占位并选中它；还没出现就继续等，别乱选一台旧的。
    const baseline = pendingBaselineRef.current;
    if (baseline) {
      const appeared = list.find(
        (server) => !baseline.has(server.server_id),
      );
      if (appeared) {
        pendingBaselineRef.current = null;
        setPendingServer(false);
        pinnedSelectionRef.current = appeared.server_id;
        setSelectedId(appeared.server_id);
      }
    }
    setError(null);
    setRevision((value) => value + 1);
  }, []);

  const refresh = useCallback(async (): Promise<boolean> => {
    // 账户还没读出来、或已读到且未登录：都不发账户命令（首屏进入服务器页也会调 refresh）。
    // 登录后的首次加载由账户 effect 自己调 refresh，不依赖这里放行。
    if (!accountLoadedRef.current || !loggedInRef.current) {
      setLoading(false);
      // 只有确实读到过「未登录」才算「一台也没有」。账户还没读回、或这次读失败时
      // 登录态是未知，列表压根没发请求，「有没有自有服务器」同样是未知——清掉这个标记
      // 就等于把未知当成没有，界面会拿它反着引导（试用到期卡、去建一台）。
      if (accountLoadedRef.current && !accountErrorRef.current) {
        setServerListPending(false);
      }
      return false;
    }
    try {
      const result = await bridge.myServerList();
      refreshOkRef.current = true;
      applyServers(result.servers);
      setIdentityLostState(false);
      setBlockedState(null);
      setIdentityPresent(true);
      return true;
    } catch (err) {
      refreshOkRef.current = false;
      const reason = errorReason(err);
      if (AUTH_REASONS.has(reason)) {
        markLoggedOut();
      } else if (reason === "device_revoked" || reason === "account_blocked") {
        // 永久状态：不当成网络故障，也不显示「稍后再试」。
        setBlockedState(reason);
        setIdentityLostState(false);
        setIdentityPresent(false);
        setError(null);
      } else if (identityLost(err)) {
        setIdentityLostState(true);
        setIdentityPresent(false);
        setError(null);
      } else {
        setError(t("myservers.error.list"));
      }
      return false;
    } finally {
      setLoading(false);
      setServerListPending(false);
    }
  }, [bridge, markLoggedOut, applyServers]);

  /** 目录请求同时充当控制面可达性探针：首屏与每次重试都重拉。 */
  const readCatalog = useCallback(async (): Promise<boolean> => {
    const seq = (catalogSeqRef.current += 1);
    try {
      const value = await bridge.myServerCatalog();
      // 更晚的请求已经发出：这份结果无论成败都过期了。
      if (seq !== catalogSeqRef.current) return false;
      setCatalog(value);
      setCatalogError(false);
      return true;
    } catch (err) {
      if (seq !== catalogSeqRef.current) return false;
      // 只有传输层失败才算「控制面不可达」；5xx / 429 说明控制面可达，
      // 未登录就该走登录引导，别把服务端错误显示成「检查网络」。
      const problem = toBridgeError(err);
      const reason =
        typeof problem.details?.reason === "string" ? problem.details.reason : "";
      const unreachable =
        problem.code === "TIMEOUT" ||
        (problem.code === "UPSTREAM_ERROR" && reason === "network");
      setCatalogError(unreachable);
      if (!unreachable) {
        uiLog(
          "warn",
          `catalog failed code=${problem.code} reason=${reason || "none"}`,
        );
      }
      return false;
    }
  }, [bridge]);

  /** 账户读取失败后重试：只重读身份，不重登。 */
  const refreshAccount = useCallback(async () => {
    const source = (bridge as AccountCapable).myServerAccount;
    if (!source) return;
    setAccountLoaded(false);
    markAccountError(false);
    void readCatalog();
    try {
      const info = await source.call(bridge);
      const signedIn = isSignedIn(info);
      // 重读也可能换到另一个账户：同 id 不清缓存，id 变了走同一套重置。
      if (signedIn && info.account_id !== accountIdRef.current) {
        resetWallet();
      }
      // 同一拍里就要刷新：登录态先进 ref，不等下一次 render。
      loggedInRef.current = signedIn;
      setAccount(info);
      accountLoadedRef.current = true;
      setAccountLoaded(true);
      if (signedIn) {
        setIdentityMissing(false);
        setIdentityPresent(true);
        // 这个账号的列表还没读回过：先按「未知」挡住引导，下面这次 refresh 读到就放开。
        setServerListPending(true);
        void refresh();
        void refreshWallet({ trigger: "login" });
      } else {
        // 设备身份 / 会话过期：页面上不再保留上一个账户的服务器数据。
        resetWallet();
        setIdentityMissing(true);
        setIdentityPresent(false);
        setServers([]);
        setSelectedId(null);
        setDetail(null);
        setError(null);
        setLoading(false);
        setServerListPending(false);
      }
    } catch {
      accountLoadedRef.current = true;
      setAccountLoaded(true);
      markAccountError(true);
    }
  }, [bridge, readCatalog, refresh, refreshWallet, resetWallet, markAccountError]);

  /** 进入服务器页的静默重读：不落骨架，只更新登录态与可达性。 */
  const recheckAccount = useCallback(async () => {
    if (recheckInFlightRef.current) return;
    recheckInFlightRef.current = true;
    void readCatalog();
    const source = (bridge as AccountCapable).myServerAccount;
    if (!source) {
      recheckInFlightRef.current = false;
      return;
    }
    try {
      const info = await source.call(bridge);
      const signedIn = isSignedIn(info);
      const switched = info.account_id !== accountIdRef.current;
      if (signedIn && switched) resetWallet();
      loggedInRef.current = signedIn;
      accountLoadedRef.current = true;
      setAccountLoaded(true);
      setAccount(info);
      markAccountError(false);
      if (signedIn) {
        setIdentityMissing(false);
        setIdentityPresent(true);
        if (switched) {
          setServerListPending(true);
          void refresh();
          void refreshWallet({ trigger: "login" });
        }
      } else {
        resetWallet();
        setIdentityMissing(true);
        setIdentityPresent(false);
        setServers([]);
        setSelectedId(null);
        setDetail(null);
        setError(null);
        setLoading(false);
        setServerListPending(false);
      }
    } catch {
      accountLoadedRef.current = true;
      setAccountLoaded(true);
      markAccountError(true);
    } finally {
      recheckInFlightRef.current = false;
    }
  }, [bridge, readCatalog, refresh, refreshWallet, resetWallet, markAccountError]);

  /** 列表失败后的手动重试；成功就地恢复列表，不跳页。 */
  const retry = useCallback(async () => {
    setRetrying(true);
    setRetryNotice(null);
    void readCatalog();
    const ok = await refresh();
    setRetrying(false);
    if (ok) setRetryNotice(t("myservers.notice.relisted"));
  }, [readCatalog, refresh]);

  // 打开页面先读公开目录与本地登录态；已登录才拉服务器列表。
  useEffect(() => {
    let alive = true;
    void readCatalog();

    const fallbackToIdentity = () => {
      const source = (bridge as IdentityCapable).myServerIdentity;
      if (!source) {
        // Host 还没接身份命令：保持现有行为，直接拉列表。
        setIdentityPresent(true);
        void refresh();
        return;
      }
      void source
        .call(bridge)
        .then((info) => {
          if (!alive) return;
          if (info.has_identity) {
            setIdentityPresent(true);
            void refresh();
          } else {
            setIdentityMissing(true);
            setIdentityPresent(false);
            setLoading(false);
            setServerListPending(false);
          }
        })
        .catch(() => {
          if (!alive) return;
          setIdentityMissing(true);
          setIdentityPresent(false);
          setLoading(false);
          // 身份读不到同样不确定有没有服务器：这里刻意不清 serverListPending，
          // 否则界面会拿「没有」去反着引导（试用到期卡、去建一台）。
        });
    };

    const accountSource = (bridge as AccountCapable).myServerAccount;
    if (!accountSource) {
      fallbackToIdentity();
      return () => {
        alive = false;
      };
    }
    void accountSource
      .call(bridge)
      .then((info) => {
        if (!alive) return;
        const signedIn = isSignedIn(info);
        // 同一拍里就要刷新：登录态先进 ref，不等下一次 render。
        loggedInRef.current = signedIn;
        setAccount(info);
        accountLoadedRef.current = true;
        setAccountLoaded(true);
        if (signedIn) {
          setIdentityMissing(false);
          setIdentityPresent(true);
          // 启动前可能有别的 refresh 抢在账号读回之前早退，把这个标记清掉了：这里重新置位。
          setServerListPending(true);
          void refresh();
          void refreshWallet({ trigger: "login" });
        } else {
          setIdentityMissing(true);
          setIdentityPresent(false);
          setLoading(false);
          setServerListPending(false);
        }
      })
      .catch(() => {
        if (!alive) return;
        accountLoadedRef.current = true;
        setAccountLoaded(true);
        markAccountError(true);
        fallbackToIdentity();
      });

    return () => {
      alive = false;
    };
  }, [bridge, readCatalog, refresh, refreshWallet]);

  // 建机状态变化走事件；事件不可用时才用慢速兜底。
  useEffect(() => {
    return bridge.subscribe((event) => {
      if (event.name === AGENT_EVENTS.myServerChanged) {
        const { server_id, state, node_id, failure } = event.payload;
        setEventsLive(true);
        setServers((current) =>
          current.map((server) =>
            server.server_id === server_id
              ? {
                  ...server,
                  state: state as MyServerState,
                  node_id: node_id ?? server.node_id,
                  failure: (failure ?? null) as unknown as MyServer["failure"],
                }
              : server,
          ),
        );
        setRevision((value) => value + 1);
        void refresh();
      } else if (event.name === AGENT_EVENTS.myServerRenamed) {
        // 改名走两条路：本次调用的返回值，和这条事件；按 server_id 写同一份 state。
        setServers((current) =>
          current.map((server) =>
            server.server_id === event.payload.server_id
              ? { ...server, name: event.payload.name }
              : server,
          ),
        );
        setDetail((current) =>
          current && current.server_id === event.payload.server_id
            ? { ...current, name: event.payload.name }
            : current,
        );
      } else if (event.name === AGENT_EVENTS.myServerOrderChanged) {
        void refresh();
      } else if (event.name === AGENT_EVENTS.myServerAccountCleared) {
        // Host 在登出被 403 拒绝后已清本地令牌；自己刚登出的话不再重复处理。
        if (Date.now() - selfLogoutAtRef.current < 10_000) {
          selfLogoutAtRef.current = 0;
          return;
        }
        markLoggedOut();
      }
    });
  }, [bridge, refresh, markLoggedOut]);

  // 开通中与销毁中都要轮询：销毁完成后控制面列表会把 destroyed 过滤掉，
  // 只有再拉一次列表，左栏那一行才会自己消失。`isProvisioning` 的语义被进度块共用，不改它。
  const hasProvisioning = servers.some((server) => isProvisioning(server.state));
  const shouldPollList =
    hasProvisioning || servers.some((server) => server.state === "destroying");
  // 列表刷新本来就会顺带重取详情（refresh 撞 revision）；开通中固定 5 秒一拍，
  // 一个周期仍是「列表 + 详情」两个请求，离开开通态回到兜底节奏。
  const triesRef = useRef(0);
  useEffect(() => {
    // 事件只是加速；只要还有机器在开通中或销毁中就必须轮询——事件可能漏。
    if (!shouldPollList) {
      triesRef.current = 0;
      return;
    }
    let cancelled = false;
    let timer = 0;
    const schedule = () => {
      const fallback =
        FALLBACK_DELAYS[Math.min(triesRef.current, FALLBACK_DELAYS.length - 1)];
      // 用刚拉到的列表判断：这一拍已经是就绪态就直接回落，不等下一次渲染。
      // 上一次拉取失败时列表是旧的，按兜底节奏退避；成功一次后自然回到 5 秒。
      const provisioning =
        refreshOkRef.current &&
        fetchedServersRef.current.some((server) =>
          isProvisioning(server.state),
        );
      // 销毁中同样是过渡态，跟着开通态一起按 5 秒；只有失败才走兜底退避。
      const destroying =
        refreshOkRef.current &&
        fetchedServersRef.current.some(
          (server) => server.state === "destroying",
        );
      const delay = provisioning || destroying ? PROVISIONING_POLL_MS : fallback;
      timer = window.setTimeout(async () => {
        await refresh();
        if (cancelled) return;
        triesRef.current += 1;
        schedule();
      }, delay);
    };
    schedule();
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [shouldPollList, refresh, eventsLive]);

  const selectedFromList =
    servers.find((server) => server.server_id === selectedId) ?? null;
  // 重建后新机器还没进列表时也要能选中：详情以 selectedId 为准。
  const selectedKey = selectedId;
  /** 已选中但还不在列表里（刚下单的新机器）：中间区要显示「正在创建」，不能落空态。 */
  const awaitingSelected =
    selectedId !== null &&
    !servers.some((server) => server.server_id === selectedId);

  // 详情以 my_server_get 为准；列表快照只作首帧占位。
  // 切换节点会改网络路径，在飞的详情请求失败一次是正常的：有数据就保持数据后台重试，
  // 只有在完全没有数据且连续失败约 10 秒后才落到错误态。
  const lastDetailKeyRef = useRef<string | null>(null);
  const detailRetryRef = useRef<{
    key: string;
    attempt: number;
    firstFailedAt: number;
  } | null>(null);
  useEffect(() => {
    if (lastDetailKeyRef.current !== selectedKey) {
      lastDetailKeyRef.current = selectedKey;
      setDetailError(null);
      // 上一台的「正在重试」不能带到这一台：新机器的请求落地前按钮就该可点。
      setDetailRetrying(false);
      detailRetryRef.current = null;
    }
    if (!selectedKey) {
      setDetail(null);
      setDetailError(null);
      setDetailRetrying(false);
      detailRetryRef.current = null;
      return;
    }
    if (!active) return;
    let alive = true;
    let timer = 0;
    const record = detailRetryRef.current?.key === selectedKey
      ? detailRetryRef.current
      : { key: selectedKey, attempt: 0, firstFailedAt: 0 };
    detailRetryRef.current = record;

    const run = (): void => {
      bridge
        .myServerGet(selectedKey)
        .then((server) => {
          if (!alive) return;
          setDetail(server);
          setDetailError(null);
          setDetailRetrying(false);
          detailRetryRef.current = { key: selectedKey, attempt: 0, firstFailedAt: 0 };
        })
        .catch(() => {
          if (!alive) return;
          setDetailRetrying(false);
          const now = Date.now();
          if (!record.firstFailedAt) record.firstFailedAt = now;
          const elapsed = now - record.firstFailedAt;
          const hasData = selectedNowRef.current !== null;
          const gaveUp = !hasData && elapsed >= DETAIL_ERROR_AFTER_MS;
          if (hasData) {
            // 详情或列表快照还能读：保持现有数据，不打扰用户，后台退避重试。
            setDetailError(null);
          } else if (gaveUp) {
            // 错误态也继续重试（8s 封顶）：网络恢复后自动清错，手动重试只是兜底。
            setDetailError(t("myservers.error.detail"));
          }
          record.attempt += 1;
          const backoff =
            DETAIL_RETRY_DELAYS[
              Math.min(record.attempt - 1, DETAIL_RETRY_DELAYS.length - 1)
            ];
          // 没有可读数据时把下一次尝试对齐到 10 秒整点，别让退避拖后报错时间。
          const delay =
            hasData || gaveUp
              ? backoff
              : Math.min(backoff, DETAIL_ERROR_AFTER_MS - elapsed);
          timer = window.setTimeout(run, delay);
        });
    };
    run();
    return () => {
      alive = false;
      if (timer) window.clearTimeout(timer);
    };
  }, [active, bridge, selectedKey, revision]);

  const selected =
    detail && detail.server_id === selectedKey ? detail : selectedFromList;
  /** 失败时「还有没有可读数据」取最新渲染值；避免把详情状态放进请求依赖。 */
  const selectedNowRef = useRef<MyServer | null>(selected);
  useEffect(() => {
    selectedNowRef.current = selected;
  }, [selected]);

  const retryDetail = () => {
    setDetailRetrying(true);
    setRevision((value) => value + 1);
  };

  /** 改名成功：用返回的完整对象同时更新列表与详情，不二次拉取。 */
  const renamed = (server: MyServer) => {
    setServers((current) =>
      current.map((item) => (item.server_id === server.server_id ? server : item)),
    );
    setDetail((current) =>
      current && current.server_id === server.server_id ? server : current,
    );
  };

  const select = (serverId: string) => {
    setPendingServer(false);
    setSelectedId(serverId);
    setView("detail");
  };

  const resetToRoot = () => {
    pendingBaselineRef.current = null;
    setPendingServer(false);
    setSelectedId(null);
    setView("wizard");
  };

  const openWizard = () => {
    setView("wizard");
  };

  const reRegister = async (): Promise<boolean> => {
    const register = (bridge as RegisterCapable).myServerRegisterDevice;
    try {
      if (register) await register.call(bridge);
      setIdentityLostState(false);
      setBlockedState(null);
      const ok = await refresh();
      if (ok) setIdentityMissing(false);
      // 设备换了：账户态也要重读，别继续显示被停用账户的邮箱。
      void refreshAccount();
      return ok;
    } catch {
      setError(t("myservers.error.register"));
      return false;
    }
  };

  /** 点「创建服务器」时确认登录与身份；未登录先弹登录框，原选择不动。 */
  const ensureIdentity = useCallback(async (): Promise<boolean> => {
    if (!isSignedIn(account)) {
      setLoginOpen(true);
      return false;
    }
    const source = (bridge as IdentityCapable).myServerIdentity;
    if (!source) {
      setIdentityPresent(true);
      return true;
    }
    let has = false;
    try {
      has = (await source.call(bridge)).has_identity;
    } catch {
      has = false;
    }
    if (has) {
      setIdentityPresent(true);
      return true;
    }
    // 保持创建表单在场；身份状态等下单成功后再放开（ordered）。
    return refresh();
  }, [account, bridge, refresh]);

  /** 左栏底部的登录状态按钮：按身份状态做一次身份动作。 */
  const identityAction = async (): Promise<boolean> => {
    if (identityLostState || blockedState) {
      return reRegister();
    }
    const ok = await ensureIdentity();
    if (ok) setIdentityMissing(false);
    return ok;
  };

  const loginStart = async (email: string): Promise<MyServerLoginTicket> => {
    const source = (bridge as AccountCapable).myServerLoginStart;
    if (!source) {
      throw { code: "UNSUPPORTED", message: t("myservers.error.loginUnsupported"), retryable: false };
    }
    return source.call(bridge, email);
  };

  const loginVerify = async (
    email: string,
    code: string,
  ): Promise<MyServerAccount> => {
    const source = (bridge as AccountCapable).myServerLoginVerify;
    if (!source) {
      throw { code: "UNSUPPORTED", message: t("myservers.error.loginUnsupported"), retryable: false };
    }
    const next = await source.call(bridge, email, code);
    const signedIn = isSignedIn(next);
    // 换了账户：上一个账户的余额与门禁时间都不能留；同一账户重登沿用缓存。
    if (signedIn && next.account_id !== account?.account_id) resetWallet();
    loggedInRef.current = signedIn;
    setAccount(next);
    accountLoadedRef.current = true;
    setAccountLoaded(true);
    // 登录已经成功：断网时留下的错误标记到此为止。
    markAccountError(false);
    setCatalogError(false);
    setIdentityLostState(false);
    setIdentityMissing(!signedIn);
    setIdentityPresent(signedIn);
    setLoginOpen(false);
    if (signedIn) {
      // 刚登录：这个账号的列表还没读回过，先按「未知」挡住引导。
      setServerListPending(true);
      void refresh();
      void refreshWallet({ trigger: "login" });
    }
    return next;
  };

  const logout = async (): Promise<LogoutResult> => {
    const source = (bridge as AccountCapable).myServerLogout;
    if (!source) return { ok: false, message: t("myservers.error.loginUnsupported") };
    // Host 可能先发 account-cleared 再返回；事件与这次调用是同一件事。
    selfLogoutAtRef.current = Date.now();
    try {
      const next = await source.call(bridge);
      setAccount(next);
      accountLoadedRef.current = true;
      setAccountLoaded(true);
      setIdentityLostState(false);
      markLoggedOut();
      setView("wizard");
      return { ok: true };
    } catch (error) {
      selfLogoutAtRef.current = 0;
      const problem = toBridgeError(error);
      const reason = errorReason(error);
      const offline =
        AUTH_REASONS.has(reason) ||
        problem.code === "TIMEOUT" ||
        problem.code === "NETWORK";
      const message = offline
        ? t("myservers.error.logoutOffline")
        : errorText(error, t("myservers.error.logoutFailed"));
      return { ok: false, message };
    }
  };

  const topup = async (denominationCents: number, referralCode?: string): Promise<MyServerTopup> => {
    const source = (bridge as AccountCapable).myServerTopup;
    if (!source) {
      throw { code: "UNSUPPORTED", message: t("myservers.error.topupUnsupported"), retryable: false };
    }
    const result = await source.call(bridge, denominationCents, referralCode);
    // 服务端一定返回 checkout_url，Host 已用系统浏览器打开。
    return result;
  };

  const openLogin = () => setLoginOpen(true);
  const closeLogin = () => setLoginOpen(false);

  const ordered = (serverId: string | null) => {
    pinnedSelectionRef.current = serverId;
    pendingBaselineRef.current =
      serverId === null ? new Set(servers.map((server) => server.server_id)) : null;
    setPendingServer(serverId === null);
    setView(serverId ? "detail" : "wizard");
    setSelectedId(serverId);
    setIdentityMissing(false);
    setIdentityPresent(true);
    void refresh();
    void refreshWallet({ trigger: "order" });
  };

  /** 销毁一台服务器之后：没有选中，让默认选择落到剩下的第一台。 */
  const clearSelection = () => {
    pinnedSelectionRef.current = null;
    pendingBaselineRef.current = null;
    setPendingServer(false);
    setSelectedId(null);
    setView("wizard");
    void refresh();
    void refreshWallet({ trigger: "order" });
  };

  /**
   * 停机删除的墓碑：删掉本地节点，这一行立刻收起，不等列表刷新。
   * 节点删掉后 Host 会发 node-list-changed，连接页那边自己重拉配置。
   */
  const forgetServer = useCallback(
    async (serverId: string, nodeId: string) => {
      await bridge.nodeForget({ nodeId });
      forgottenRef.current.add(serverId);
      setServers((current) =>
        current.filter((server) => server.server_id !== serverId),
      );
      setSelectedId((current) => (current === serverId ? null : current));
      setDetail((current) => (current?.server_id === serverId ? null : current));
      void refresh();
    },
    [bridge, refresh],
  );

  /** 重建成功：立刻选中新机器，详情先按旧数据 + 新状态占位，随后由列表/详情刷新收敛。 */
  const rebuilt = (serverId: string, state: MyServerState) => {
    pinnedSelectionRef.current = serverId;
    setPendingServer(false);
    setView("detail");
    setSelectedId(serverId);
    setDetail((current) =>
      current
        ? {
            ...current,
            server_id: serverId,
            state,
            node_id: null,
            local_node_id: null,
            failure: null,
          }
        : current,
    );
    setDetailError(null);
    setIdentityMissing(false);
    setIdentityPresent(true);
    void refresh();
    void refreshWallet({ trigger: "order" });
  };

  /** 进入了「我的服务器」：建机向导要用余额判断日价 × 7 门槛。聚焦补刷由下面的 effect 统一管。 */
  useEffect(() => {
    if (!active || !loggedIn) return;
    void refreshWallet({ trigger: "open_servers" });
  }, [active, loggedIn, refreshWallet]);

  // 不做定时轮询：余额只因充值和每小时第 17 分的 cron 扣费变化，自主变化每天最多一次，
  // 为它定时发请求不划算。只在窗口重新可见 / 重新聚焦时补刷一次，补刷同走 30 秒门禁。
  useEffect(() => {
    if (!loggedIn) return;
    const onFocus = () => void refreshWallet({ trigger: "focus" });
    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        hiddenLoggedRef.current = false;
        void refreshWallet({ trigger: "visible" });
      } else if (!hiddenLoggedRef.current) {
        // 只在可见→隐藏的这一刻记一条；隐藏期间没有定时器，不会重复刷屏。
        hiddenLoggedRef.current = true;
        uiLog("debug", "refresh skipped reason=hidden");
      }
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [loggedIn, refreshWallet]);

  /**
   * 自动选中只跟列表快照走：`selectedId` 自己变成 null（例如刚销毁完清选中）
   * 时不能拿**旧列表**回填，否则会选中一台刷新后已经不存在的机器。
   */
  const selectedIdRef = useRef(selectedId);
  useEffect(() => {
    selectedIdRef.current = selectedId;
  }, [selectedId]);

  // 列表刷新后按刷新过的快照决定选中：选中的那台还在就保持；已经不在了就清掉，
  // 让中间区回到空态；没有选中时默认选第一台。
  // 下单/重建显式选中的新机器在列表刷新前要保住，不能被默认选择盖掉。
  useEffect(() => {
    if (!active) return;
    // 已下单但还认不出是哪台：别把用户扔进任意一台别人的机器。
    if (pendingServer) return;
    const current = selectedIdRef.current;
    const pinned = pinnedSelectionRef.current;
    const inList = (id: string) =>
      servers.some((server) => server.server_id === id);
    if (current !== null) {
      if (inList(current)) {
        pinnedSelectionRef.current = null;
        return;
      }
      // 刚下单/重建的新机器还没进列表：先等它，别当成消失了。
      if (pinned === current) return;
      // 列表已刷新且没有它：清掉选中，回空态，不落到别的机器上。
      pinnedSelectionRef.current = null;
      setSelectedId(null);
      return;
    }
    if (pinned) {
      if (!inList(pinned)) return;
      pinnedSelectionRef.current = null;
      setSelectedId(pinned);
      return;
    }
    if (servers.length === 0) return;
    setSelectedId(servers[0].server_id);
  }, [active, servers, pendingServer]);

  const lastRootSignalRef = useRef(rootSignal);
  useEffect(() => {
    if (rootSignal === lastRootSignalRef.current) return;
    lastRootSignalRef.current = rootSignal;
    setSelectedId(null);
    setView("wizard");
  }, [rootSignal]);

  // 进入服务器页（false→true）静默重读账户与目录：启动后网络才断的情况靠它翻成错误态。
  const wasActiveRef = useRef(active);
  useEffect(() => {
    if (!active) {
      wasActiveRef.current = false;
      return;
    }
    if (wasActiveRef.current) return;
    wasActiveRef.current = true;
    void recheckAccount();
  }, [active, recheckAccount]);

  const identityProblem: "lost" | "device_revoked" | "account_blocked" | null =
    blockedState ?? (identityLostState ? "lost" : null);
  /** 显示的是旧值：刷新失败且手上还有上次的余额（从没取到值走 walletError）。 */
  const walletStale = wallet !== null && walletFailed;
  /** 「读取中」只属于从未取到值的场景；已有值刷新时继续显示旧值。 */
  const walletLoading = walletInFlight && wallet === null;
  /** 陈旧只在翻转时落一条日志，别每拍刷。 */
  const staleLoggedRef = useRef(false);
  useEffect(() => {
    if (staleLoggedRef.current === walletStale) return;
    staleLoggedRef.current = walletStale;
    const idle = walletSuccessAtRef.current
      ? Date.now() - walletSuccessAtRef.current
      : 0;
    uiLog(
      walletStale ? "warn" : "debug",
      `stale changed value=${walletStale} idle_ms=${idle}`,
    );
  }, [walletStale]);

  return {
    servers,
    catalog,
    catalogError,
    loading,
    serverListPending,
    error,
    refresh,
    applyServers,
    selected,
    selectedId: selected?.server_id ?? null,
    pendingServer,
    awaitingSelected,
    detailError,
    detailRetrying,
    retryDetail,
    identityLost: identityLostState,
    identityProblem,
    identityMissing,
    identityPresent,
    account,
    accountLoaded,
    accountError,
    refreshAccount,
    loggedIn,
    wallet,
    walletLoading,
    walletRefreshing: walletInFlight,
    walletError,
    walletStale,
    refreshWallet,
    loginOpen,
    openLogin,
    closeLogin,
    loginStart,
    loginVerify,
    topup,
    logout,
    retrying,
    retryNotice,
    retry,
    view,
    select,
    resetToRoot,
    clearSelection,
    forgetServer,
    renamed,
    openWizard,
    ensureIdentity,
    identityAction,
    reRegister,
    ordered,
    rebuilt,
  };
}
