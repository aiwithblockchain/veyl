/**
 * 界面错误文案：按 `code` + `details.reason` 查表（commands.md §1.6）；
 * 个别条目可读 `details.wire_code` / `details.detail` 这类结构化字段区分文案。
 *
 * 2.55.0 起界面可见错误的 `message` 恒为空串，诊断文本只进 Host 日志。
 * 这里刻意不读 `message` / `hasMessage`：真读了，英文界面就会漏出中文诊断。
 *
 * 查表顺序：`code + reason` → 该 `code` 的通用句 → 调用点传入的 `fallback`。
 * 未知 reason 落到 code 通用句；未知 code 落 fallback；未单列的 `RUNTIME_*` 落运行时通用句。
 */
import { toBridgeError } from "../agent/errors";
import { formatUsdCents } from "../myservers/labels";
import { t } from "./index";
import type { MessageKey } from "./zh";

type Details = Record<string, unknown> | null;
type Vars = Record<string, string | number>;

interface Hit {
  key: MessageKey;
  vars?: Vars;
}

/** 静态条目直接用 key；要用 `details` 里的参数时用函数，缺参数返回 null 继续往下查。 */
type ReasonEntry = MessageKey | ((details: Details) => Hit | null);

function readNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/**
 * macOS 管理员授权框：取消 / 超时是用户没完成授权，不是账户权限不足。
 * 后端只在 `proxy_apply_failed` / `proxy_restore_failed` 上带这个字段；
 * 没有 `admin`（旧 Host、Windows）时仍用各自的原文案。
 * 两侧文案分开：restore 分支覆盖断开、重建前停连、TUN 连接前撤残留三种场景，
 * 有的场景没有连接可断，授权文案只说「网络设置没有恢复」；无 admin 时仍用原文案。
 */
function proxyAdminFailure(
  details: Details,
  texts: {
    cancelled: MessageKey;
    timeout: MessageKey;
    fallback: MessageKey;
  },
): Hit {
  const admin = details?.admin;
  if (admin === "cancelled") return { key: texts.cancelled };
  if (admin === "timeout") return { key: texts.timeout };
  return { key: texts.fallback };
}

/** 码级通用句。只登记「调用点的兜底会误导」的码，其余交给调用点。 */
export const ERROR_CODE_TEXT: Record<string, MessageKey> = {
  UNAUTHENTICATED: "error.code.unauthenticated",
  PERMISSION_DENIED: "error.code.permissionDenied",
  RATE_LIMITED: "error.code.rateLimited",
  TIMEOUT: "error.code.timeout",
  NETWORK: "error.code.network",
  UPSTREAM_ERROR: "error.code.upstream",
  UNSUPPORTED: "error.code.unsupported",
  CANCELLED: "error.code.cancelled",
  AI_NOT_CONFIGURED: "error.code.aiNotConfigured",
  INVALID_KEY: "error.reason.providerKeyInvalid",
  RUNTIME_NOT_INSTALLED: "error.code.runtimeNotInstalled",
  RUNTIME_CONFIG_INVALID: "error.code.runtimeConfigInvalid",
  RUNTIME_PORT_UNAVAILABLE: "error.code.runtimePortUnavailable",
  RUNTIME_START_TIMEOUT: "error.code.runtimeStartTimeout",
  RUNTIME_BUSY: "error.code.runtimeBusy",
  RUNTIME_CRASH_LOOP: "error.code.runtimeCrashLoop",
  RUNTIME_EXITED: "error.code.runtimeExited",
  RUNTIME_HEALTH_FAILED: "error.code.runtimeHealthFailed",
  // TUN 启动失败、没有 takeover_incomplete 细节（helper 起不来等）：只说没起来，
  // 不承诺已回滚；接管阶段的回滚是否确认见 reason 表里的 tun_start_failed。
  tun_start_failed: "error.code.tunStartFailed",
};

/** reason 词表见 commands.md §1.6；已有同类 key 的直接复用，避免两套说法。 */
export const ERROR_REASON_TEXT: Record<string, ReasonEntry> = {  // 登录 / 账号
  auth_required: "error.code.unauthenticated",
  token_invalid: "error.code.unauthenticated",
  email_invalid: "login.error.emailInvalid",
  email_cooldown: (details) => {
    const seconds = readNumber(details?.retry_after_seconds) ?? 60;
    return { key: "error.reason.emailCooldown", vars: { seconds } };
  },
  email_rate_limited: "login.error.rateLimited",
  rate_limited: "error.reason.rateLimited",
  code_invalid: "login.error.codeInvalid",
  code_expired: "login.error.codeExpired",
  too_many_attempts: "login.error.tooManyAttempts",
  account_conflict: "login.error.accountConflict",
  device_revoked: "login.error.deviceRevoked",
  account_blocked: "login.error.accountBlocked",
  account_frozen: "error.reason.accountFrozen",
  invalid_name: (details) => {
    const min = readNumber(details?.min_length);
    const max = readNumber(details?.max_length);
    if (min === null || max === null) return null;
    return { key: "error.reason.invalidName", vars: { min, max } };
  },

  // 服务器 / 订单
  insufficient_balance: (details) => {
    const shortfall = readNumber(details?.shortfall_cents);
    return shortfall === null
      ? { key: "error.reason.insufficientBalanceBare" }
      : {
          key: "error.reason.insufficientBalance",
          vars: { amount: formatUsdCents(shortfall) },
        };
  },
  settle_insufficient: "error.reason.settleInsufficient",
  confirm_required: "error.reason.confirmRequired",
  // 历史写法：config_set_mode / mobile_export_rotate 用 confirmation_required，文案同一句。
  confirmation_required: "error.reason.confirmRequired",
  idempotency_in_flight: "error.reason.idempotencyInFlight",
  conflict: "error.reason.conflict",
  server_gone: "error.reason.serverGone",
  sync_in_flight: "error.reason.syncInFlight",
  server_busy: "error.reason.serverBusy",
  server_provisioning: "error.reason.serverProvisioning",
  invalid_denomination: "topup.invalidDenomination",

  // 控制面网络
  provider_unavailable: "error.reason.providerUnavailable",
  unexpected_status: (details) => {
    const status = readNumber(details?.status);
    if (status === null) return null;
    return { key: "error.reason.unexpectedStatus", vars: { status } };
  },
  unexpected_code: "error.reason.unexpectedCode",
  invalid_response: "error.reason.invalidResponse",
  timeout: "error.code.timeout",

  // AI 会话
  request_in_flight: "error.reason.requestInFlight",
  active_request: "error.reason.activeRequest",
  session_gone: "error.reason.sessionGone",
  empty_text: "error.reason.emptyText",
  empty_title: "error.reason.emptyTitle",
  title_too_long: (details) => {
    const max = readNumber(details?.max_chars);
    if (max === null) return null;
    return { key: "error.reason.titleTooLong", vars: { max } };
  },
  invalid_payload: "error.reason.invalidPayload",
  invalid_config_id: "error.reason.invalidConfigId",
  url_not_allowed: "error.reason.urlNotAllowed",
  no_logs: "error.reason.noLogs",
  budget_exceeded: "error.reason.budgetExceeded",

  // AI 配置
  name_required: "error.reason.nameRequired",
  model_required: "error.reason.modelRequired",
  protocol_unsupported: "error.reason.protocolUnsupported",
  base_url_invalid: "error.reason.baseUrlInvalid",
  base_url_scheme: "error.reason.baseUrlScheme",
  base_url_credentials: "error.reason.baseUrlCredentials",
  base_url_http_local_only: "error.reason.baseUrlHttpLocalOnly",
  key_required: "error.reason.keyRequired",
  provider_key_invalid: "error.reason.providerKeyInvalid",
  ai_not_configured: "error.reason.aiNotConfigured",

  // 本地存储 / 本地动作
  store_unavailable: "error.reason.storeUnavailable",
  store_error: "error.reason.storeError",
  job_read_failed: "error.reason.jobReadFailed",
  keychain_failed: "error.reason.keychainFailed",
  open_browser_failed: "error.reason.openBrowserFailed",
  checkout_open_failed: "topup.checkoutUnavailable",
  internal: "error.code.internal",

  // 节点 / 设置
  not_owned: "error.reason.notOwned",
  dismiss_failed: "error.reason.dismissFailed",
  reset_in_flight: "error.reason.resetInFlight",
  invalid_port: "error.reason.invalidPort",
  invalid_language: "error.reason.invalidLanguage",
  invalid_interval: "error.reason.invalidInterval",
  invalid_action: "error.reason.invalidAction",

  // 后台助手（运行时启动）
  helper_missing: "error.reason.helperMissing",
  helper_file_invalid: "error.reason.helperFileInvalid",
  helper_busy: "error.reason.helperBusy",
  helper_lease_unavailable: "error.reason.helperLeaseUnavailable",
  dev_unbundled: "error.reason.devUnbundled",
  // 运行时目录被遗留进程锁住或无权限（RuntimeError::Io + PermissionDenied）。
  runtime_dir_locked: "error.reason.runtimeDirLocked",

  // 连接 / 接管（§1.6 补词）
  tun_denied: "error.reason.tunDenied",
  helper_admin_cancelled: "error.reason.helperAdminCancelled",
  // config_set_mode 在停连前按 readiness 拒止：能靠用户动作修好的才引导。
  helper_requires_reinstall: "error.reason.helperRequiresReinstall",
  helper_registration_failed: "error.reason.helperRegistrationFailed",
  helper_start_failed: "error.reason.helperStartFailed",
  proxy_restore_failed: (details) =>
    proxyAdminFailure(details, {
      cancelled: "error.reason.proxyRestoreAdminCancelled",
      timeout: "error.reason.proxyRestoreAdminTimeout",
      fallback: "error.reason.proxyRestoreFailed",
    }),
  proxy_apply_failed: (details) =>
    proxyAdminFailure(details, {
      cancelled: "error.reason.proxyAdminCancelled",
      timeout: "error.reason.proxyAdminTimeout",
      fallback: "error.reason.proxyApplyFailed",
    }),
  proxy_admin_required: "error.reason.proxyAdminRequired",
  proxy_helper_update_required: (details) =>
    details?.subreason === "tun_running"
      ? { key: "error.reason.proxyHelperUpdateTunRunning" }
      : { key: "error.reason.proxyHelperUpdateRequired" },
  proxy_helper_probe_failed: (details) =>
    details?.subreason === "tun_state_unknown"
      ? { key: "error.reason.proxyHelperTunStateUnknown" }
      : { key: "error.reason.proxyHelperProbeFailed" },
  rules_not_ready: "error.reason.rulesNotReady",
  node_credentials_missing: "error.reason.nodeCredentialsMissing",
  cancelled: "error.reason.superseded",
  config_launching: "error.reason.configLaunching",
  config_not_running: "error.reason.configNotRunning",
  config_unknown: "error.reason.configUnknown",
  no_config: "error.reason.noConfig",
  no_nodes: "error.reason.noNodes",
  connected: "error.reason.configInUse",
  switch_in_progress: "error.reason.switchInProgress",
  runtime_busy: "error.reason.runtimeBusy",
  // 当前节点的服务器域名解析不出来：连接还没开始，不要按「TUN 启动失败已回滚」讲。
  node_server_unresolved: "error.reason.nodeServerUnresolved",
  /**
   * TUN 接管校验失败：`details.detail` 里带着回滚是否确认的证据（`stopped` /
   * `residual_routes` / `dns_flushed`，与 connect_changed 的 restored 判据同源）。
   * 没确认清理干净时不能再说「已回滚」，要先让用户强制重置网络。
   * `wire_code=runtime_missing` 覆盖「不在应用程序文件夹 / 安装包验签失败 / 运行时缺失或不可用」，
   * 与 takeover_incomplete 互斥，先判它；没有 takeover 细节（helper 起不来等）用 code 级的中性句，不承诺回滚。
   */
  tun_start_failed: (details) => {
    const detail = details?.detail;
    const nested =
      typeof detail === "object" && detail !== null
        ? (detail as Record<string, unknown>)
        : null;
    if (
      details?.wire_code === "runtime_missing" ||
      nested?.wire_code === "runtime_missing"
    ) {
      return { key: "error.reason.tunRuntimeMissing" };
    }
    if (nested === null) {
      return { key: "error.code.tunStartFailed" };
    }
    if (nested.reason !== "takeover_incomplete") {
      return { key: "error.code.tunStartFailed" };
    }
    const cleaned =
      nested.stopped === true &&
      nested.residual_routes !== true &&
      nested.dns_flushed === true;
    return {
      key: cleaned
        ? "error.reason.tunTakeoverRolledBack"
        : "error.reason.tunTakeoverUncertain",
    };
  },

  // 配置 / 节点
  duplicate_name: "error.reason.duplicateName",
  invalid_cidr: "error.reason.invalidCidr",
  seed_unavailable: "error.reason.seedUnavailable",
  trial_expired: "settings.seed.expired",
  source_required: "vpn.error.sourceRequired",
  use_config_set_mode: "error.reason.useConfigSetMode",
  insecure_url: "error.reason.insecureUrl",
  fetch_failed: "error.reason.fetchFailed",
  not_node_text: "error.reason.notNodeText",
  not_subscription: "error.reason.notSubscription",
  unsupported_method: "error.reason.unsupportedMethod",
  invalid_argument: "error.reason.invalidArgument",
  node_not_in_config: "error.reason.nodeNotInConfig",

  // 凭据（本地节点）
  credential_expired: "error.reason.credentialExpired",
  credential_key_unknown: "error.reason.credentialInvalid",
  credential_key_missing: "error.reason.credentialInvalid",
  credential_key_invalid: "error.reason.credentialInvalid",
  credential_signature_invalid: "error.reason.credentialInvalid",
  credential_server_mismatch: "error.reason.credentialInvalid",

  // 移动端导出
  login_required: "error.reason.loginRequired",
  unknown_client: "error.reason.unknownClient",
  qr_encode_failed: "error.reason.qrEncodeFailed",
  insecure_profile_origin: "error.reason.insecureProfileOrigin",
  mobile_token_corrupt: "error.reason.mobileTokenCorrupt",
};

/** 控制面 worker 写进 `MyServer.failure.code` 的失败码。 */
export const ERROR_FAILURE_TEXT: Record<string, MessageKey> = {
  billing_unpaid: "error.failure.billingUnpaid",
  settle_insufficient: "error.reason.settleInsufficient",
  service_inactive: "error.failure.serviceInactive",
  install_failed: "error.failure.installFailed",
  verify_failed: "error.failure.verifyFailed",
};

/** 字典缺 key 时 `t()` 会回空串：退到下一层，不把空文案露给界面。 */
function textOf(key: MessageKey, vars?: Vars): string | null {
  const text = t(key, vars);
  return text.length > 0 ? text : null;
}

function reasonText(reason: string, details: Details): string | null {
  const entry = ERROR_REASON_TEXT[reason];
  if (entry === undefined) return null;
  if (typeof entry === "string") return textOf(entry);
  const hit = entry(details);
  return hit === null ? null : textOf(hit.key, hit.vars);
}

/** 命令错误（`AivpnError` 形状）的界面文案；`fallback` 由调用点给。 */
export function errorText(error: unknown, fallback: string): string {
  const problem = toBridgeError(error);
  const reason =
    typeof problem.details?.reason === "string" ? problem.details.reason : null;
  const byReason = reason === null ? null : reasonText(reason, problem.details);
  if (byReason !== null) return byReason;
  const codeKey = ERROR_CODE_TEXT[problem.code];
  if (codeKey !== undefined) return textOf(codeKey) ?? fallback;
  // 未单列的 RUNTIME_CLASH_* 一类：统一落到运行时通用句，不逐个登记。
  if (problem.code.startsWith("RUNTIME_")) {
    return textOf("error.code.runtimeGeneric") ?? fallback;
  }
  return fallback;
}

/**
 * `MyServer.failure` / 订单 failure 的文案：只读 `code`，不读 `message`。
 * 没给 failure 时用调用点兜底；给了但码不认识，用「创建没有完成」通用句。
 */
export function failureText(
  failure: { code: string } | null | undefined,
  fallback: string,
): string {
  if (!failure) return fallback;
  return textOf(ERROR_FAILURE_TEXT[failure.code] ?? "error.failure.generic") ?? fallback;
}
