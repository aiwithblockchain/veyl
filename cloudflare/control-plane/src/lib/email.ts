// 验证码邮件：Cloudflare Email Sending binding；Resend 只作确定性失败兜底。
// 只发信，不记日志：验证码、邮箱都不落盘。

const RESEND_ENDPOINT = "https://api.resend.com/emails";

export interface EmailMessage {
  from: { email: string; name: string };
  to: string;
  subject: string;
  html: string;
  text: string;
}

export interface EmailBinding {
  send(message: EmailMessage): Promise<{ messageId: string }>;
}

export interface EmailEnv {
  EMAIL?: EmailBinding;
  /** 发件地址：必须落在已开通 Email Sending 的域上。 */
  EMAIL_FROM?: string;
  /** cloudflare（默认）| resend（回滚用）。 */
  EMAIL_PROVIDER?: string;
  /** 兜底用的 Resend 凭据；未配置时不做兜底。 */
  RESEND_API_KEY?: string;
  RESEND_FROM_EMAIL?: string;
}

/** 只携带提供方与原因码：收件人、上游错误体都不进日志。 */
export class EmailSendError extends Error {
  constructor(
    readonly provider: "cloudflare" | "resend",
    readonly code: string,
  ) {
    super(`${provider}_${code}`);
    this.name = "EmailSendError";
  }
}

/** 这些是确定性的服务端失败，换 Resend 有意义；收件人被抑制等不在此列。 */
const FALLBACK_CODES = new Set([
  "E_DAILY_LIMIT_EXCEEDED",
  "E_RATE_LIMIT_EXCEEDED",
  "E_SENDER_DOMAIN_NOT_AVAILABLE",
  "E_SENDER_NOT_VERIFIED",
]);

function resendConfigured(env: EmailEnv): boolean {
  return Boolean(env.RESEND_API_KEY && env.RESEND_FROM_EMAIL);
}

function errorCode(error: unknown): string {
  if (error && typeof error === "object" && "code" in error) {
    const code = (error as { code?: unknown }).code;
    if (typeof code === "string" && code) return code;
  }
  return "send_failed";
}

/** 发信失败向上抛，由调用方决定「只记日志、仍对用户回 sent」。 */
export async function sendEmail(
  env: EmailEnv,
  to: string,
  subject: string,
  html: string,
  text: string,
): Promise<void> {
  const provider = env.EMAIL_PROVIDER?.trim().toLowerCase() === "resend" ? "resend" : "cloudflare";
  if (provider === "resend") {
    await sendViaResend(env, to, subject, html, text);
    return;
  }

  try {
    await sendViaCloudflare(env, to, subject, html, text);
  } catch (error) {
    const failure = error instanceof EmailSendError ? error : new EmailSendError("cloudflare", errorCode(error));
    if (FALLBACK_CODES.has(failure.code) && resendConfigured(env)) {
      await sendViaResend(env, to, subject, html, text);
      return;
    }
    throw failure;
  }
}

async function sendViaCloudflare(
  env: EmailEnv,
  to: string,
  subject: string,
  html: string,
  text: string,
): Promise<void> {
  if (!env.EMAIL || !env.EMAIL_FROM) {
    throw new EmailSendError("cloudflare", "not_configured");
  }
  try {
    await env.EMAIL.send({
      from: { email: env.EMAIL_FROM, name: "Veyl" },
      to,
      subject,
      html,
      text,
    });
  } catch (error) {
    throw new EmailSendError("cloudflare", errorCode(error));
  }
}

async function sendViaResend(
  env: EmailEnv,
  to: string,
  subject: string,
  html: string,
  text: string,
): Promise<void> {
  if (!resendConfigured(env)) {
    throw new EmailSendError("resend", "not_configured");
  }
  const response = await fetch(RESEND_ENDPOINT, {
    method: "POST",
    headers: {
      authorization: `Bearer ${env.RESEND_API_KEY}`,
      "content-type": "application/json",
    },
    body: JSON.stringify({
      from: env.RESEND_FROM_EMAIL,
      to,
      subject,
      html,
      text,
    }),
  });
  if (!response.ok) {
    // 只带状态码：上游错误体可能回显收件人。
    throw new EmailSendError("resend", `http_${response.status}`);
  }
}

export async function sendVerificationCodeEmail(
  env: EmailEnv,
  to: string,
  code: string,
): Promise<void> {
  await sendEmail(env, to, "Veyl 登录验证码", verificationHtml(code), verificationText(code));
}

function verificationText(code: string): string {
  return [
    "Veyl 登录验证码",
    "",
    `把这 6 位数字填回 Veyl 即可登录。5 分钟内有效：${code}`,
    "",
    "没有请求过验证码？忽略这封邮件即可，你的账户不会有任何变化。",
  ].join("\n");
}

function verificationHtml(code: string): string {
  return `<!DOCTYPE html>
<html><head><meta charset="utf-8"></head>
<body style="margin:0;padding:0;background:#FAFAF9;font-family:-apple-system,BlinkMacSystemFont,'PingFang SC','Segoe UI',sans-serif;">
  <table width="100%" cellpadding="0" cellspacing="0" style="padding:40px 0;">
    <tr><td align="center">
      <table width="480" cellpadding="0" cellspacing="0" style="background:#FFFFFF;border:1px solid rgba(0,0,0,.07);border-radius:12px;">
        <tr><td style="padding:28px 32px 8px;">
          <p style="margin:0;color:#1B1B1A;font-size:17px;font-weight:600;">Veyl</p>
        </td></tr>
        <tr><td style="padding:8px 32px 0;">
          <p style="margin:0 0 8px;color:#1B1B1A;font-size:15px;font-weight:500;">登录验证码</p>
          <p style="margin:0 0 24px;color:#5C5C58;font-size:14px;line-height:1.65;">把这 6 位数字填回 Veyl 即可登录。5 分钟内有效。</p>
          <div style="background:#F5F5F3;border-radius:8px;padding:20px;text-align:center;">
            <p class="num" style="margin:0;font-size:34px;font-weight:600;color:#1B1B1A;font-family:ui-monospace,SFMono-Regular,'SF Mono',Menlo,monospace;letter-spacing:8px;">${code}</p>
          </div>
        </td></tr>
        <tr><td style="padding:20px 32px 28px;">
          <p style="margin:0;color:#8B8B85;font-size:13px;line-height:1.65;">没有请求过验证码？忽略这封邮件即可，你的账户不会有任何变化。</p>
        </td></tr>
      </table>
    </td></tr>
  </table>
</body></html>`;
}
