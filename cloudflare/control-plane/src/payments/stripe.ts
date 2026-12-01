// Stripe Checkout：建收银台会话 + webhook 验签。
// 金额由控制面白名单决定，用 price_data 动态传，不在 Stripe 后台预建 Product / Price。

import type { PaymentConfigEnv } from "../lib/config";
import { toHex } from "../lib/crypto";
import { siteBase } from "../issues";

export interface StripeEnv extends PaymentConfigEnv {
  STRIPE_SECRET_KEY?: string;
  STRIPE_WEBHOOK_SECRET?: string;
  /** 双账户并存（stripe-account-switch.md §3）：个人 / 公司各一套。 */
  STRIPE_SECRET_KEY_PERSONAL?: string;
  STRIPE_WEBHOOK_SECRET_PERSONAL?: string;
  STRIPE_SECRET_KEY_COMPANY?: string;
  STRIPE_WEBHOOK_SECRET_COMPANY?: string;
  /** `personal` | `company`：只决定新建会话用哪套；未设置回落旧变量，其它值 fail closed。 */
  STRIPE_ACTIVE_ACCOUNT?: string;
  /** 站点 origin；收银台 logo 跟随它，dev 不引用生产图。 */
  PUBLIC_SITE_URL?: string;
}

const STRIPE_API = "https://api.stripe.com/v1/checkout/sessions";
/** 固定 API 版本；升级时单独改、单独测，不跟随账户默认版本漂移。 */
const STRIPE_VERSION = "2026-11-18.endive";
const PRODUCT_NAME = "Veyl Service Credits";
const PRODUCT_DESCRIPTION =
  "Prepaid credits for Veyl cloud servers. Use within Veyl only; non-refundable.";

export type CheckoutResult =
  | { ok: true; sessionId: string; checkoutUrl: string }
  | { ok: false; reason: "not_configured" | "upstream"; status?: number; detail?: string };

function withQuery(url: string, param: string): string {
  const separator = url.includes("?") ? "&" : "?";
  return `${url}${separator}${param}`;
}

function withSessionId(url: string): string {
  return withQuery(url, "session_id={CHECKOUT_SESSION_ID}");
}

export type StripeAccount = "personal" | "company";

interface StripeSecrets {
  secretKey: string;
  webhookSecret: string;
}

export type StripeConfigProblem =
  | "missing_key"
  | "key_mismatch"
  | "missing_webhook_secret"
  | "unknown_account";

type ResolvedCheckoutSecrets =
  | { ok: true; secrets: StripeSecrets }
  | { ok: false; problem: StripeConfigProblem };

function accountSecrets(env: StripeEnv, account: StripeAccount): StripeSecrets {
  return account === "personal"
    ? {
        secretKey: env.STRIPE_SECRET_KEY_PERSONAL ?? "",
        webhookSecret: env.STRIPE_WEBHOOK_SECRET_PERSONAL ?? "",
      }
    : {
        secretKey: env.STRIPE_SECRET_KEY_COMPANY ?? "",
        webhookSecret: env.STRIPE_WEBHOOK_SECRET_COMPANY ?? "",
      };
}

function keyModeMatches(env: StripeEnv, key: string): boolean {
  const expected = env.ENVIRONMENT === "production" ? "sk_live_" : "sk_test_";
  return key.startsWith(expected);
}

/**
 * 新建会话用哪套密钥（stripe-account-switch.md §3）：
 * 只有「变量不存在」才算未设置并回落旧变量；一旦出现，trim 后必须是
 * 小写 `personal` / `company`，空串、纯空白、大小写不符都 fail closed。
 * 该账户的 secret key 与 webhook secret 必须成对存在，缺一个都不建会话。
 */
function resolveCheckoutSecrets(env: StripeEnv): ResolvedCheckoutSecrets {
  const configured = env.STRIPE_ACTIVE_ACCOUNT;
  let secrets: StripeSecrets;
  if (configured === undefined) {
    secrets = {
      secretKey: env.STRIPE_SECRET_KEY ?? "",
      webhookSecret: env.STRIPE_WEBHOOK_SECRET ?? "",
    };
  } else {
    const active = configured.trim();
    if (active !== "personal" && active !== "company") {
      // 值本身不是密钥，但拼错时也只记一条错，不回显配置内容。
      console.error("[stripe] active_account_unknown");
      return { ok: false, problem: "unknown_account" };
    }
    secrets = accountSecrets(env, active);
  }

  if (!secrets.secretKey) return { ok: false, problem: "missing_key" };
  if (!keyModeMatches(env, secrets.secretKey)) {
    const expected = env.ENVIRONMENT === "production" ? "sk_live_" : "sk_test_";
    console.error(
      `[stripe] key_mode_mismatch environment=${env.ENVIRONMENT ?? "unknown"} expected=${expected}`,
    );
    return { ok: false, problem: "key_mismatch" };
  }
  if (!secrets.webhookSecret) {
    // 没有 webhook secret 就不能验签：用户会被扣款却永远不入账，必须提前拒绝。
    console.error("[stripe] webhook_secret_missing");
    return { ok: false, problem: "missing_webhook_secret" };
  }
  return { ok: true, secrets };
}

/** Checkout 需要 secret key 与 webhook secret 同时存在；缺任一都 fail closed。 */
export function stripeCheckoutProblem(env: StripeEnv): StripeConfigProblem | null {
  const resolved = resolveCheckoutSecrets(env);
  return resolved.ok ? null : resolved.problem;
}

/**
 * webhook 验签用的全部密钥：个人、公司、旧变量都收集，trim 后去空去重。
 * 纯空白值视同未配置；不记录「哪把验过」（stripe-account-switch.md §3）。
 */
export function stripeWebhookSecrets(env: StripeEnv): string[] {
  const secrets: string[] = [];
  for (const raw of [
    env.STRIPE_WEBHOOK_SECRET_PERSONAL,
    env.STRIPE_WEBHOOK_SECRET_COMPANY,
    env.STRIPE_WEBHOOK_SECRET,
  ]) {
    const secret = raw?.trim();
    if (secret && !secrets.includes(secret)) secrets.push(secret);
  }
  return secrets;
}

/**
 * 回跳页只读查询可用的 secret key，按「新建会话最可能用的 key 排第一」：
 * ACTIVE 可解析 → 激活账户、另一账户、旧变量；未设置（或写错）→ 旧变量、personal、company。
 * 去空去重并过滤掉与环境模式不符的 key。查询不依赖 webhook secret 是否成对。
 */
function stripeRetrievalKeys(env: StripeEnv): string[] {
  const configured = env.STRIPE_ACTIVE_ACCOUNT;
  const active = configured === undefined ? "" : configured.trim();
  const legacy = env.STRIPE_SECRET_KEY ?? "";
  const ordered =
    active === "personal" || active === "company"
      ? [
          accountSecrets(env, active).secretKey,
          accountSecrets(env, active === "personal" ? "company" : "personal").secretKey,
          legacy,
        ]
      : [legacy, accountSecrets(env, "personal").secretKey, accountSecrets(env, "company").secretKey];

  const keys: string[] = [];
  for (const key of ordered) {
    if (key && keyModeMatches(env, key) && !keys.includes(key)) keys.push(key);
  }
  return keys;
}

async function stripeErrorCode(response: Response): Promise<string> {
  try {
    const body = (await response.json()) as { error?: { code?: unknown; type?: unknown } };
    const code = body?.error?.code ?? body?.error?.type;
    return typeof code === "string" && code ? code : `status_${response.status}`;
  } catch {
    return `status_${response.status}`;
  }
}

export async function createCheckoutSession(
  env: StripeEnv,
  input: {
    cents: number;
    email: string;
    returnUrl: string;
    metadata?: Record<string, string>;
  },
): Promise<CheckoutResult> {
  if (!Number.isInteger(input.cents) || input.cents <= 0) {
    return { ok: false, reason: "not_configured" };
  }
  const resolved = resolveCheckoutSecrets(env);
  if (!resolved.ok) return { ok: false, reason: "not_configured" };
  if (!input.returnUrl.startsWith("https://")) {
    return { ok: false, reason: "upstream", detail: "invalid_return_url" };
  }
  const topupId = input.metadata?.topup_id ?? "";
  if (!topupId) return { ok: false, reason: "upstream", detail: "missing_topup_id" };

  const form = new URLSearchParams();
  form.set("mode", "payment");
  form.set("locale", "en");
  // 收银台品牌化：沿用 APP 的 canvas / ink / Inter / rounded；logo 由 Pages 直出。
  form.set("branding_settings[display_name]", "Veyl");
  form.set("branding_settings[background_color]", "#FAFAF8");
  form.set("branding_settings[button_color]", "#14161C");
  form.set("branding_settings[font_family]", "inter");
  form.set("branding_settings[border_style]", "rounded");
  form.set("branding_settings[logo][type]", "url");
  // logo 跟随站点 origin：prod 用生产站，dev 用 dev Pages，避免引用未部署的图。
  form.set("branding_settings[logo][url]", `${siteBase(env)}/logo.png`);
  form.set("success_url", withSessionId(input.returnUrl));
  form.set("cancel_url", withQuery(input.returnUrl, "canceled=1"));
  form.set("customer_email", input.email);
  form.set("client_reference_id", topupId);
  form.set("metadata[topup_id]", topupId);
  if (input.metadata?.account_id) form.set("metadata[account_id]", input.metadata.account_id);
  form.set("line_items[0][quantity]", "1");
  form.set("line_items[0][price_data][currency]", "usd");
  form.set("line_items[0][price_data][unit_amount]", String(input.cents));
  form.set("line_items[0][price_data][product_data][name]", PRODUCT_NAME);
  form.set("line_items[0][price_data][product_data][description]", PRODUCT_DESCRIPTION);
  form.set("consent_collection[terms_of_service]", "required");
  // 收银台文案：提交按钮旁说明到账口径，提交后再次提示回应用查看。
  form.set(
    "custom_text[submit][message]",
    "Credits are added to your Veyl account after payment.",
  );
  form.set(
    "custom_text[after_submit][message]",
    "Return to the Veyl app to see your credits. Cards post instantly; WeChat Pay and Alipay may take a few minutes.",
  );
  // 微信支付走 Checkout 时必须显式声明客户端类型；缺这个字段会失败（stripe-migration.md §3.1）。
  form.set("payment_method_options[wechat_pay][client]", "web");

  let response: Response;
  try {
    response = await fetch(STRIPE_API, {
      method: "POST",
      headers: {
        authorization: `Bearer ${resolved.secrets.secretKey}`,
        "content-type": "application/x-www-form-urlencoded",
        "stripe-version": STRIPE_VERSION,
        // 同一次充值重试只应该建出一个 Checkout Session。
        "idempotency-key": topupId,
      },
      body: form.toString(),
      signal: AbortSignal.timeout(10_000),
    });
  } catch (error) {
    const detail = error instanceof Error ? `${error.name}: ${error.message}` : String(error);
    console.warn(`[stripe] checkout_request_failed ${detail}`);
    return { ok: false, reason: "upstream", detail };
  }

  if (!response.ok) {
    const code = await stripeErrorCode(response);
    // 只记状态与 Stripe 的稳定错误码；响应体可能回显邮箱等请求参数，不落日志。
    console.warn(`[stripe] checkout_failed status=${response.status} code=${code}`);
    return { ok: false, reason: "upstream", status: response.status, detail: code };
  }

  const body = (await response.json().catch(() => null)) as { id?: unknown; url?: unknown } | null;
  const sessionId = typeof body?.id === "string" ? body.id : "";
  const checkoutUrl = typeof body?.url === "string" ? body.url : "";
  if (!sessionId || !checkoutUrl.startsWith("https://")) {
    const keys = body && typeof body === "object" ? Object.keys(body).join(",") : "non_object";
    console.warn(`[stripe] checkout_unexpected_body keys=${keys}`);
    return { ok: false, reason: "upstream", detail: `unexpected_body:${keys}` };
  }
  return { ok: true, sessionId, checkoutUrl };
}

export type CheckoutSessionLookup =
  | { ok: true; status: string; paymentStatus: string }
  | { ok: false; reason: "not_configured" | "upstream" };

/**
 * 回跳页只读查询：确认 session 的真实状态，避免仅凭 session_id 宣称支付完成。
 * 不写库；入账仍以 webhook 为唯一来源。
 * 切换账户后 24 小时内的旧会话只在旧 key 下查得到，所以两把 key 依次试，第一把成功的为准。
 */
export async function retrieveCheckoutSession(
  env: StripeEnv,
  sessionId: string,
): Promise<CheckoutSessionLookup> {
  const keys = stripeRetrievalKeys(env);
  if (keys.length === 0) return { ok: false, reason: "not_configured" };
  // 只接受 Checkout Session id 形状，避免把任意字符串拼进 Stripe 路径。
  if (!/^cs_[A-Za-z0-9_]{1,200}$/.test(sessionId)) return { ok: false, reason: "upstream" };

  for (const key of keys) {
    let response: Response;
    try {
      response = await fetch(`${STRIPE_API}/${sessionId}`, {
        method: "GET",
        headers: {
          authorization: `Bearer ${key}`,
          "stripe-version": STRIPE_VERSION,
        },
        signal: AbortSignal.timeout(5_000),
      });
    } catch {
      console.warn("[stripe] session_retrieve_failed network");
      continue;
    }
    if (!response.ok) {
      // 跨账户回跳很常见：切换后 24 小时内，旧会话只能用旧 key 查到。
      // 404 属于预期内的「这把 key 查不到」，降到 debug，别刷 warn。
      if (response.status === 404) {
        console.debug("[stripe] session_retrieve_miss status=404");
      } else {
        console.warn(`[stripe] session_retrieve_failed status=${response.status}`);
      }
      continue;
    }

    const body = (await response.json().catch(() => null)) as
      | { status?: unknown; payment_status?: unknown }
      | null;
    const status = typeof body?.status === "string" ? body.status : "";
    const paymentStatus = typeof body?.payment_status === "string" ? body.payment_status : "";
    if (!status || !paymentStatus) continue;
    return { ok: true, status, paymentStatus };
  }
  return { ok: false, reason: "upstream" };
}

export interface StripeEventPayload {
  id?: unknown;
  type?: unknown;
  /** 事件属于 test 还是 live；必须与控制面的 ENVIRONMENT 一致。 */
  livemode?: unknown;
  data?: { object?: Record<string, unknown> };
}

export type StripeSignatureFailure =
  | "missing_header"
  | "stale_timestamp"
  | "no_v1"
  | "mismatch";

export type StripeSignatureResult =
  | { ok: true; payload: StripeEventPayload }
  | { ok: false; reason: StripeSignatureFailure };

const TIMESTAMP_TOLERANCE_SECONDS = 300;

/**
 * Stripe 验签：`Stripe-Signature: t=…,v1=…`，HMAC-SHA256 hex over `${t}.${rawBody}`。
 * 只认 `v1`；`v0`、`secret`、`destination`、`payload` 一律忽略。多个 `v1` 任一匹配即通过。
 * `whsec_…` 原样作为字符串密钥（与 Dodo 的 base64 解码不同）。
 */
export async function verifyStripeSignature(
  rawBody: string,
  header: string | null,
  secret: string,
  nowMs = Date.now(),
): Promise<StripeSignatureResult> {
  if (!header) return { ok: false, reason: "missing_header" };
  if (!secret) return { ok: false, reason: "mismatch" };

  let timestamp = "";
  const signatures: string[] = [];
  for (const part of header.split(",")) {
    const index = part.indexOf("=");
    if (index < 0) continue;
    const key = part.slice(0, index).trim();
    const value = part.slice(index + 1).trim();
    if (key === "t") timestamp = value;
    else if (key === "v1") signatures.push(value);
  }
  if (signatures.length === 0) return { ok: false, reason: "no_v1" };
  if (!timestamp) return { ok: false, reason: "stale_timestamp" };

  const sentAt = Number(timestamp);
  if (!Number.isFinite(sentAt)) return { ok: false, reason: "stale_timestamp" };
  if (Math.abs(nowMs / 1000 - sentAt) > TIMESTAMP_TOLERANCE_SECONDS) {
    return { ok: false, reason: "stale_timestamp" };
  }

  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const mac = await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(`${timestamp}.${rawBody}`));
  const expected = toHex(new Uint8Array(mac));

  if (!signatures.some((signature) => constantTimeEqual(signature, expected))) {
    return { ok: false, reason: "mismatch" };
  }

  try {
    return { ok: true, payload: JSON.parse(rawBody) as StripeEventPayload };
  } catch {
    return { ok: false, reason: "mismatch" };
  }
}

function constantTimeEqual(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i += 1) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
}
