// 服务器：enrollment 回传、列表、详情、销毁、凭据下发（§19.5 / §19.7 / §19.8）。
// 控制面是唯一事实源；客户端拿到的凭据必须能被内置公钥验签。

import { authenticate, bumpRateLimit, isResponse, type MaybeAuthEnv } from "./auth";
import {
  openSecret,
  publicJwk,
  randomBytes,
  randomId,
  sealSecret,
  sha256B64u,
  signAgentToken,
  signDetached,
} from "./lib/crypto";
import { cycleIdOf, dayStartOf, releasedBytes } from "./traffic_cycle";
import { accountTotals } from "./traffic_pool";
import { apiError, json } from "./lib/http";
import {
  AGENT_CONTROL_PORT,
  deleteDroplet,
  deleteFirewall,
  firewallName,
  getDroplet,
  listFirewalls,
  NODE_PORT_END,
  NODE_PORT_START,
} from "./providers/digitalocean";
import { recordLedgerEntry } from "./wallet";
import { usableBuild } from "./provision";
import { CertError, issueLeaf, loadRoot } from "./certs";

// 每个环境用自己的签名密钥：dev 与 prod 的公钥都内置在客户端，靠 key_id 区分。
const CREDENTIAL_TTL_MS = 5 * 60 * 1000;
/** 节点 MCP 一次性令牌的有效期（node-agent-mcp.md §6）：60 秒。 */
const AGENT_TOKEN_TTL_MS = 60 * 1000;

export interface ServersEnv extends MaybeAuthEnv {
  DO_API_TOKEN?: string;
  CREDENTIAL_SIGNING_JWK?: string;
  CREDENTIAL_ENC_KEY?: string;
  CREDENTIAL_KEY_ID?: string;
  /** 节点 MCP 令牌的独立签名密钥与 key_id（不与凭据签名共用）。 */
  AGENT_TOKEN_SIGNING_JWK?: string;
  AGENT_TOKEN_KEY_ID?: string;
  /** 运维票的 Ed25519 公钥（JWK）：enroll 时下发给 agent，缺省即运维票不可用。 */
  OPS_TOKEN_PUBLIC_JWK?: string;
  /** 期望状态下发给 agent 的 sing-box 版本与下载信息。 */
  SING_BOX_VERSION?: string;
  SING_BOX_SHA256?: string;
  SING_BOX_DOWNLOAD_URL?: string;
  /** 统一根证书与私钥（PEM，Cloudflare secret）：agent 的叶证书都由它签发。 */
  ROOT_CA_CERT_PEM?: string;
  ROOT_CA_KEY_PEM?: string;
}

interface ServerRow {
  id: string;
  account_id: string;
  order_id: string;
  provider: string;
  provider_id: string | null;
  name: string;
  region: string;
  plan: string;
  hourly_usd: number;
  monthly_usd: number;
  state: string;
  node_port: number;
  ip: string | null;
  /** 建机写入的 IPv6 地址（0021）；迁移前的存量行为 null。 */
  ipv6?: string | null;
  node_id: string | null;
  enrollment_hash: string | null;
  enrollment_used_at: number | null;
  enrollment_expires_at: number | null;
  firewall_id: string | null;
  singbox_version: string | null;
  /** agent 登记信息（0010 迁移）：长期令牌只存哈希。 */
  server_token_hash?: string | null;
  control_port?: number | null;
  cert_fingerprint?: string | null;
  /** agent 自签 CA 的 PEM：桌面端优先用它建立信任。 */
  ca_pem?: string | null;
  last_seen_at?: number | null;
  /** 最近一次 agent 上报的失败原文（截断 300 字）。 */
  last_error?: string | null;
  created_at: number;
  updated_at: number;
  destroyed_at: number | null;
  /** DO 侧确认已不存在（0017）：不再扣费、额度在失联时刻封顶；agent 再上报即清空。 */
  provider_gone_at?: number | null;
  /** 激活成功的那一刻；旧机器为 null（用时未知）。 */
  ready_at?: number | null;
  /** 首次进入 installing / verifying 的时刻；进度上报只写一次。 */
  installing_at?: number | null;
  verifying_at?: number | null;
  failure_code?: string | null;
  failure_stage?: string | null;
  /** 沿用「余额不足停机」的墓碑行被用户忽略的时刻；手动销毁的行不使用。 */
  dismissed_at?: number | null;
  daily_price_cents: number;
  billing_anchor_at: number;
  transfer_gib?: number;
  paid_until: number | null;
  billing_state: string;
  /** 扣费口径来自订单行（`LEFT JOIN orders`），服务器表本身不存。 */
  charge_mode?: string | null;
}

const GRACE_MS = 7 * 24 * 3600 * 1000;

/**
 * 单台只有两态（§7.3 / §8）：扣费判据是账号池 `max(0, Σ已用 − Σ已释放)`，
 * 单台超自己那份不产生任何扣费，所以没有 near / over——那两个概念属于账号级。
 */
export type TrafficState = "ok" | "unpaid";

/** `MyServer` 的流量四字段（§7.3）。 */
export interface TrafficFields {
  traffic_used_bytes: number;
  traffic_limit_bytes: number;
  traffic_reset_at: string;
  traffic_state: TrafficState;
}

/**
 * 本周期每台机器的已用字节：一条按账号聚合的查询，列表逐台填，不做 N+1。
 * 没有上报行 = 0（新机首报前就是这种情况）。
 */
async function accountTrafficUsed(
  db: D1Database,
  accountId: string,
  cycleId: string,
): Promise<Map<string, number>> {
  const result = await db
    .prepare(
      "SELECT t.server_id AS server_id, t.bytes AS bytes FROM server_traffic t " +
        "JOIN servers s ON s.id = t.server_id " +
        "WHERE s.account_id = ? AND t.cycle_id = ?",
    )
    .bind(accountId, cycleId)
    .all<{ server_id: string; bytes: number }>();
  const used = new Map<string, number>();
  for (const row of result.results ?? []) {
    used.set(String(row.server_id), Number(row.bytes ?? 0));
  }
  return used;
}

/**
 * 本周期口径（§4.1）：额度按 `releasedBytes` 现算，**不读 `server_traffic.released_bytes`**
 * ——那一列只是上次上报时的快照，新机首报前是空的。
 * 额度照常返回（账号池求和、「明天还能涨多少」都依赖它），但**不拿它跟本台已用比大小**：
 * 单台没有 near / over，只有「因流量超支停机」这一个异常态。
 */
function trafficFields(row: ServerRow, usedBytes: number, cycleId: string, now: number): TrafficFields {
  const limitBytes = releasedBytes(
    {
      transfer_gib: row.transfer_gib ?? null,
      ready_at: row.ready_at ?? null,
      billing_anchor_at: row.billing_anchor_at,
      created_at: row.created_at,
      destroyed_at: row.destroyed_at,
      provider_gone_at: row.provider_gone_at ?? null,
      paid_until: row.paid_until ?? null,
    },
    cycleId,
    now,
  );
  const date = new Date(now);
  const state: TrafficState = row.failure_code === "traffic_overage" ? "unpaid" : "ok";
  return {
    traffic_used_bytes: usedBytes,
    traffic_limit_bytes: limitBytes,
    traffic_reset_at: new Date(Date.UTC(date.getUTCFullYear(), date.getUTCMonth() + 1, 1)).toISOString(),
    traffic_state: state,
  };
}

/** 列表 / 详情共用：同一请求内所有机器共用一个 `now` 与一次聚合查询。 */
async function trafficFieldsFor(
  db: D1Database,
  accountId: string,
  rows: ServerRow[],
  now: number,
): Promise<TrafficFields[]> {
  if (rows.length === 0) return [];
  const cycleId = cycleIdOf(now);
  const used = await accountTrafficUsed(db, accountId, cycleId);
  return rows.map((row) => trafficFields(row, used.get(row.id) ?? 0, cycleId, now));
}


/** 钱去哪了：按账号一次聚合每台服务器的扣费与退款，列表/详情共用，避免 N+1。 */
async function serverMoney(
  db: D1Database,
  accountId: string,
): Promise<Map<string, { chargedCents: number; refundedCents: number }>> {
  const result = await db
    .prepare(
      "SELECT s.id AS server_id, " +
        "COALESCE((SELECT SUM(ABS(w.amount_cents)) FROM wallet_ledger w " +
        "WHERE w.ref_type = 'order' AND w.ref_id = s.order_id AND w.kind = 'charge'), 0) AS charged_cents, " +
        "COALESCE((SELECT SUM(w.amount_cents) FROM wallet_ledger w " +
        "WHERE w.ref_type = 'server_refund' AND w.ref_id = s.id), 0) AS refunded_cents " +
        "FROM servers s WHERE s.account_id = ?",
    )
    .bind(accountId)
    .all<{ server_id: string; charged_cents: number; refunded_cents: number }>();
  const money = new Map<string, { chargedCents: number; refundedCents: number }>();
  for (const row of result.results ?? []) {
    money.set(String(row.server_id), {
      chargedCents: Number(row.charged_cents ?? 0),
      refundedCents: Number(row.refunded_cents ?? 0),
    });
  }
  return money;
}

function serverView(
  row: ServerRow,
  traffic: TrafficFields,
  money?: { chargedCents: number; refundedCents: number },
) {
  // 结算前没有「已付到」的时刻（at_ready 的服务器在 pending 阶段 paid_until = NULL）。
  const paidUntil = row.paid_until == null ? null : Number(row.paid_until);
  const pastDue = row.billing_state === "past_due" || row.billing_state === "expired";
  return {
    server_id: row.id,
    name: row.name,
    region: row.region,
    plan: row.plan,
    state: row.state,
    created_at: new Date(row.created_at).toISOString(),
    // 激活成功那一刻；旧机器没有这一列的值 -> null，界面按「用时未知」显示。
    ready_at: row.ready_at ? new Date(Number(row.ready_at)).toISOString() : null,
    // 首次进入各阶段的时刻；没上报过就是 null（旧机器或脚本丢了进度）。
    installing_at: row.installing_at
      ? new Date(Number(row.installing_at)).toISOString()
      : null,
    verifying_at: row.verifying_at
      ? new Date(Number(row.verifying_at)).toISOString()
      : null,
    ip: row.ip,
    port: row.state === "destroyed" ? null : row.node_port,
    // agent 最近一次上报的版本（已去掉 v 前缀）；没上报过就是 null，界面显示「未知」。
    singbox_version: row.singbox_version ?? null,
    node_id: row.node_id,
    hourly_usd: row.hourly_usd,
    monthly_usd: row.monthly_usd,
    daily_price_cents: Number(row.daily_price_cents ?? 0),
    transfer_gib: Number(row.transfer_gib ?? 0),
    paid_until: paidUntil == null ? null : new Date(paidUntil).toISOString(),
    billing_state: row.billing_state ?? "active",
    // DO 侧确认已不存在（0017）：额度在失联时刻冻结，不再释放、也不再扣费。
    // `state` 仍是 active（用户还没在应用里销毁），客户端只有这个旗标才分得清
    // 「还会涨」和「冻结」，否则会把已消失的机器算进账号上限与每日增量。
    provider_gone: row.provider_gone_at != null,
    // 扣费口径（2.39.0）：存量服务器/订单行缺省按 upfront，新单是 at_ready。
    charge_mode: row.charge_mode ?? "upfront",
    // 本周期流量（2.78.0）：已用 / 已释放额度 / 下个 UTC 月 1 日重置 / 状态。
    ...traffic,
    grace_ends_at:
      pastDue && paidUntil != null
        ? new Date(paidUntil + GRACE_MS).toISOString()
        : null,
    // 钱去哪了：失败机器也要能说清扣了多少、退了多少，不能让人误以为已付到明天。
    charged_cents: money?.chargedCents ?? 0,
    refunded_cents: money?.refundedCents ?? 0,
    failure: row.failure_code
      ? {
          // 失败阶段以 failure_stage 为准；旧行没有该列时退回当时的状态。
          stage: row.failure_stage ?? row.state,
          code: row.failure_code,
          message:
            row.failure_code === "billing_unpaid"
              ? "余额不足，已停机删除"
              : row.failure_code === "traffic_overage"
                ? "流量超支，余额不足已停机"
                : "这台服务器没有创建成功",
          retryable: false,
        }
      : null,
  };
}

async function loadServer(
  db: D1Database,
  accountId: string,
  serverId: string,
): Promise<ServerRow | null> {
  return db
    .prepare(
      "SELECT s.*, o.charge_mode AS charge_mode FROM servers s LEFT JOIN orders o ON o.id = s.order_id " +
        "WHERE s.id = ? AND s.account_id = ?",
    )
    .bind(serverId, accountId)
    .first<ServerRow>();
}

type DestroyOutcome =
  | { ok: true }
  | { ok: false; status: number; reason: string; retryable: boolean };

/** 防火墙名字由服务器 id 决定：enroll 建规则与销毁找规则必须用同一个算法。 */
function firewallNameFor(serverId: string): string {
  return firewallName(`veyl-${serverId.replace(/^srv_/, "").slice(0, 12)}`);
}

/**
 * 删掉这台机器名下的防火墙，返回**仍然存在**的 id（null = 已经不在，可以安全清空 `firewall_id`）。
 *
 * 已知 id 就直接删；id 没落库（防火墙刚建好、进程就被杀掉）时按确定性命名反查，
 * 只认「名字完全一致、且没挂在别的机器上」的那一条——不按前缀扫、不猜。
 * 删除失败或查不到时把 id 留着，下一次销毁（含 `POST /destroy` 的重试）会再来一次。
 */
async function removeServerFirewall(
  env: ServersEnv,
  serverId: string,
  knownId: string | null,
  providerId: string | null,
): Promise<string | null> {
  if (!env.DO_API_TOKEN) return knownId;
  let firewallId = knownId;
  if (!firewallId) {
    const listed = await listFirewalls(env.DO_API_TOKEN);
    // 查不到就当作「没有可删的」：此时库里本来也没有 id，留着也没有下次可试的对象。
    if (!listed.ok) return null;
    const name = firewallNameFor(serverId);
    const match = listed.value.find(
      (fw) =>
        fw.name === name &&
        (fw.droplet_ids.length === 0 ||
          (providerId !== null && fw.droplet_ids.includes(Number(providerId)))),
    );
    firewallId = match?.id ?? null;
  }
  if (!firewallId) return null;
  const removed = await deleteFirewall(env.DO_API_TOKEN, firewallId);
  if (removed.ok || removed.status === 404) return null;
  console.warn(`[servers] firewall_delete_failed id=${firewallId} reason=${removed.reason}`);
  return firewallId;
}

/**
 * 先删远端再改本地状态。反过来做会在 DO 删除失败时留下一台仍在计费、
 * 界面上却已经看不到的机器（用户无从发现、也无从重试）。
 */
async function destroyInstance(
  env: ServersEnv,
  row: ServerRow,
  reason: string,
  options: {
    firewallId?: string | null;
    failureStage?: string | null;
    /** 用户销毁失败态（error）机器时同批关单：补建扫描只认 paid/provisioning，关了才不会复活。 */
    closeOrderOnUser?: boolean;
    /**
     * 失败还原时的落点，默认沿用 `destroying → active`。计费 Cron 补完「建机阶段卡在
     * destroying」的行时传 `"destroying"`：DO 删不掉就留在原状态等下一轮，而不是变成
     * 一台永远不扣费、也连不上的 active 幻影。
     */
    restoreOnFailure?: string;
    /**
     * 连带关单时写进 `orders.failure_stage` 的阶段。默认沿用 `row.state`，
     * 但 `destroy_stuck` 这类行此时已经是 `destroying`，不是合法的失败阶段；
     * 这类订单从未就绪，按建机阶段写 `creating`。
     */
    orderFailureStage?: string;
  } = {},
): Promise<DestroyOutcome> {
  if (!env.DB) return { ok: false, status: 503, reason: "db_unavailable", retryable: true };
  const db = env.DB;

  // 从这一刻起计费的记账守卫拒绝再扣：DO 删除可能几秒，不能让它边删边扣。
  // 所有失败分支都恢复原状态；成功后由下面的 batch 落 destroyed。
  const previousState = options.restoreOnFailure ?? (row.state === "destroying" ? "active" : row.state);
  // 落回 destroying 的重试要保持原 `updated_at`：否则每失败一次就再等 30 分钟才轮到下一轮清扫。
  const previousUpdatedAt = options.restoreOnFailure ? row.updated_at : Date.now();
  await db
    .prepare(
      "UPDATE servers SET state = 'destroying', updated_at = ? WHERE id = ? AND state != 'destroyed'",
    )
    .bind(Date.now(), row.id)
    .run();
  const restore = async () => {
    // 只回滚自己刚写下的 destroying：并发销毁已经把行标成 destroyed 时不能改回 booting。
    await db
      .prepare(
        "UPDATE servers SET state = ?, updated_at = ? WHERE id = ? AND state = 'destroying' AND destroyed_at IS NULL",
      )
      .bind(previousState, previousUpdatedAt, row.id)
      .run()
      .catch(() => {});
  };

  if (row.provider_id) {
    if (!env.DO_API_TOKEN) {
      await restore();
      return { ok: false, status: 0, reason: "credential_missing", retryable: false };
    }
    const deleted = await deleteDroplet(env.DO_API_TOKEN, row.provider_id);
    // 404 说明机器已经不在了，按成功处理，重试保持幂等。
    if (!deleted.ok && deleted.status !== 404) {
      await restore();
      return {
        ok: false,
        status: deleted.status,
        reason: deleted.reason,
        retryable: deleted.retryable,
      };
    }
  }

  // droplet 已经删掉（或本就不在）之后再删防火墙：先删防火墙会让还活着的机器直接裸奔。
  // 激活前就失败时防火墙 id 还没写进库，由调用方通过 options 传进来。
  // 删除成功才清空 `firewall_id`；失败留着，等下一次显式销毁重试——正常情况下销毁请求
  // 走不到第二次，所以 `destroy` 对已销毁的行也会补一次。
  const survivingFirewall = await removeServerFirewall(
    env,
    row.id,
    options.firewallId ?? row.firewall_id ?? null,
    row.provider_id,
  );

  const now = Date.now();
  const refund = await refundPlan(env, row, reason, now);
  const ledgerId = refund ? randomId("led_") : "";

  // 「标记销毁 + 关单 + 退款」必须在同一个 batch（D1 batch 是事务）：
  // 分开做会出现「机器没了、钱没退」，而销毁后的重试会直接返回成功，永远补不回来。
  const statements: D1PreparedStatement[] = [
    env.DB.prepare(
      "UPDATE servers SET state = 'destroyed', destroyed_at = ?, updated_at = ?, failure_code = ?, " +
        "failure_stage = COALESCE(?, failure_stage), firewall_id = ? WHERE id = ?",
    ).bind(
      now,
      now,
      reason === "user" ? null : reason,
      options.failureStage ?? null,
      survivingFirewall,
      row.id,
    ),
    env.DB.prepare("UPDATE credentials SET destroyed_at = ? WHERE server_id = ?").bind(now, row.id),
    env.DB.prepare(
      "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'server.destroy', ?)",
    ).bind(now, row.account_id, row.id, JSON.stringify({ reason })),
  ];

  // 非用户主动销毁（装机失败、enroll 被拒、超时）要连带关单，
  // 否则订单会永远停在 provisioning。
  if (reason !== "user" && row.order_id) {
    statements.push(
      env.DB.prepare(
        "UPDATE orders SET state = 'failed', failure_code = ?, failure_stage = ? WHERE id = ? AND state != 'failed'",
      ).bind(reason, options.orderFailureStage ?? row.state, row.order_id),
    );
  }

  // 失败态（error）行的用户销毁：订单若还停在 paid / provisioning，同批关掉——
  // 补建扫描只认这两种状态，关了它这台机器才不会被重新建出来（§4.4）。
  // `failure_stage` 保留原阶段，只补 `failure_code`。
  if (options.closeOrderOnUser && reason === "user" && row.order_id) {
    statements.push(
      env.DB.prepare(
        "UPDATE orders SET state = 'failed', failure_code = 'user_destroyed' WHERE id = ? AND state IN ('paid', 'provisioning')",
      ).bind(row.order_id),
    );
  }

  if (refund) {
    statements.push(
      env.DB.prepare(
        "INSERT INTO wallet_ledger (id, account_id, kind, amount_cents, balance_after_cents, ref_type, ref_id, note, created_at) " +
          "SELECT ?, a.id, 'adjustment', ?, a.balance_cents + ?, 'server_refund', ?, ?, ? FROM accounts a " +
          "WHERE a.id = ? AND NOT EXISTS (SELECT 1 FROM wallet_ledger w WHERE w.ref_type = 'server_refund' AND w.ref_id = ?)",
      ).bind(ledgerId, refund.amount, refund.amount, row.id, refund.note, now, row.account_id, row.id),
      env.DB.prepare(
        "UPDATE accounts SET balance_cents = balance_cents + ? WHERE id = ? AND EXISTS (SELECT 1 FROM wallet_ledger WHERE id = ?)",
      ).bind(refund.amount, row.account_id, ledgerId),
    );
  }

  await env.DB.batch(statements);
  return { ok: true };
}

const DAY_MS = 24 * 3600 * 1000;

/**
 * 销毁退款（§4.6）：用户主动销毁退「未开始的整天」；非用户原因（装机失败、enroll 超时）
 * 退这台机器已付的全部天数。同一台服务器只退一次，重试撞 `(server_refund, server_id)` 唯一键。
 */
async function refundPlan(
  env: ServersEnv,
  row: ServerRow,
  reason: string,
  now: number,
): Promise<{ amount: number; note: string } | null> {
  if (!row.order_id) return null;
  const order = await env.DB!.prepare(
    "SELECT id, amount_cents, paid_via FROM orders WHERE id = ?",
  )
    .bind(row.order_id)
    .first<{ id: string; amount_cents: number; paid_via: string | null }>();
  if (!order || order.paid_via !== "wallet") return null;

  // 退款必须先确认真的扣过钱：at_ready 的服务器在结算前没有 charge 流水，
  // 失败销毁不能凭空退一笔。存量 upfront 订单在 checkout 时写过一笔 charge。
  const charge = await env.DB!.prepare(
    "SELECT amount_cents FROM wallet_ledger WHERE ref_type = 'order' AND ref_id = ? AND kind = 'charge' " +
      "ORDER BY created_at ASC LIMIT 1",
  )
    .bind(row.order_id)
    .first<{ amount_cents: number }>();
  const chargedCents = Math.abs(Number(charge?.amount_cents ?? 0));
  if (!charge || chargedCents <= 0) {
    await env.DB!.prepare(
      "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'refund_skipped_no_charge', ?)",
    )
      .bind(now, row.account_id, row.id, JSON.stringify({ order_id: row.order_id, reason }))
      .run()
      .catch((error) =>
        console.warn(`[servers] audit_failed action=refund_skipped_no_charge server=${row.id} error=${String(error)}`),
      );
    return null;
  }

  // 从查询到现在可能已被每日 Cron 顺延一天：退款按最新 paid_until 算，
  // 否则会少退一天——用户为没用到的那天付了钱。
  const fresh = await env.DB!.prepare("SELECT * FROM servers WHERE id = ? AND account_id = ?")
    .bind(row.id, row.account_id)
    .first<ServerRow>();
  const daily = chargedCents;
  const anchor = Number(fresh?.billing_anchor_at ?? row.billing_anchor_at ?? 0);
  const paidUntil = Number(fresh?.paid_until ?? row.paid_until ?? 0);
  let amount = 0;

  if (daily > 0 && anchor > 0 && paidUntil > 0) {
    const nPaid = Math.floor((paidUntil - anchor) / DAY_MS);
    // 「余额不足停机」和用户主动销毁同一口径：只退未开始的整天。
    // 照「非用户原因全额退」等于让欠费停机白送已用天数。流量超支停机同属欠费。
    const userLike = reason === "user" || reason === "billing_unpaid" || reason === "traffic_overage";
    if (userLike) {
      // 当天已经用掉，不退；只退还没开始的整天。
      const nNow = Math.floor((now - anchor) / DAY_MS);
      amount = Math.max(0, daily * (nPaid - nNow - 1));
    } else {
      amount = Math.max(0, daily * Math.max(0, nPaid));
    }
  } else if (reason !== "user" && reason !== "billing_unpaid" && reason !== "traffic_overage") {
    amount = chargedCents;
  }

  if (amount <= 0) return null;
  return {
    amount,
    note:
      reason === "user" || reason === "billing_unpaid" || reason === "traffic_overage"
        ? "销毁退还未使用天数"
        : `建机失败退款：${reason}`,
  };
}

/** 结算（就绪后扣款，§4.14）：扣第 0 天 + 订单 ready + 服务器 active，全部同一个 batch。 */
async function settleOrder(
  env: ServersEnv,
  row: ServerRow,
  dailyCents: number,
  info: { nodeId: string; version: string; readyAt: number },
): Promise<{ ok: true } | { ok: false; reason: string }> {
  if (!Number.isFinite(dailyCents) || dailyCents <= 0) {
    return { ok: false, reason: "invalid_price" };
  }
  const db = env.DB!;
  // 计费按 UTC 自然日（§4.0）：锚点取就绪当天的 00:00，首日付到次日 00:00。
  // 代价：建于 10:00 的机器第一天按整天收，实际只服务 14 小时——一天一次、上限一天价。
  const anchor = dayStartOf(info.readyAt);
  const paidUntil = anchor + DAY_MS;
  const result = await recordLedgerEntry(env, {
    accountId: row.account_id,
    kind: "charge",
    amountCents: -dailyCents,
    refType: "order",
    refId: row.order_id,
    // 结算只卡 1 天余额；服务器在这段窗口里被销毁/超时清理时不能再写账。
    guard: {
      sql:
        "SELECT 1 FROM accounts a, servers s WHERE a.id = ? AND a.balance_cents >= ? " +
        "AND s.id = ? AND s.destroyed_at IS NULL AND s.state IN ('booting', 'installing', 'verifying')",
      args: [row.account_id, dailyCents, row.id],
    },
    followUps: (ledgerId) => [
      db
        .prepare(
          "UPDATE orders SET state = 'ready', paid_at = ?, paid_via = 'wallet' " +
            "WHERE id = ? AND state = 'provisioning' AND EXISTS (SELECT 1 FROM wallet_ledger WHERE id = ?)",
        )
        .bind(info.readyAt, row.order_id, ledgerId),
      db
        .prepare(
          "UPDATE servers SET state = 'active', node_id = ?, " +
            "singbox_version = COALESCE(NULLIF(?, ''), singbox_version), " +
            "ready_at = ?, billing_state = 'active', daily_price_cents = ?, billing_anchor_at = ?, " +
            "paid_until = ?, updated_at = ? " +
            "WHERE id = ? AND destroyed_at IS NULL AND state IN ('booting', 'installing', 'verifying') " +
            "AND EXISTS (SELECT 1 FROM wallet_ledger WHERE id = ?)",
        )
        .bind(
          info.nodeId,
          info.version,
          info.readyAt,
          dailyCents,
          anchor,
          paidUntil,
          info.readyAt,
          row.id,
          ledgerId,
        ),
      db
        .prepare(
          "INSERT INTO audit_log (at, account_id, server_id, action, detail) " +
            "SELECT ?, ?, ?, 'settle.ok', ? WHERE EXISTS (SELECT 1 FROM wallet_ledger WHERE id = ?)",
        )
        .bind(
          info.readyAt,
          row.account_id,
          row.id,
          JSON.stringify({ order_id: row.order_id, amount_cents: dailyCents }),
          ledgerId,
        ),
    ],
  });
  if (result.ok) return { ok: true };
  // 已经是同一笔结算（崩溃后重放）：账本与状态都在原批里，按成功处理，不重复扣。
  if (result.reason === "duplicate") return { ok: true };
  return { ok: false, reason: result.reason };
}

/**
 * 结算失败/N 分钟未结算：**先认领订单**（provisioning → failed），抢到的那一次才删远端实例；
 * 抢不到说明别处已经处置（并发结算成功了就是订单 ready），这里绝不能再删——多删一次就是
 * 删掉用户刚付过钱的机器。服务器标成 error 但**不写 destroyed**，列表保留错误行给用户看原因。
 *
 * 认领之后、删除之前进程死掉会留下仍在进度阶段的机器：`sweepExpiredEnrollments` 到
 * enrollment 过期时会按 `destroyInstance` 收尾。新机器用全局共享防火墙、`firewall_id` 恒为
 * NULL，这里只会为存量行按旧模型删掉它自己的那条规则。
 */
async function failSettlement(
  env: ServersEnv,
  row: ServerRow,
  reason: string,
): Promise<boolean> {
  const db = env.DB!;
  const now = Date.now();
  const claimed = await db
    .prepare(
      "UPDATE orders SET state = 'failed', failure_code = ?, failure_stage = ? " +
        "WHERE id = ? AND state = 'provisioning'",
    )
    .bind(reason, "active", row.order_id)
    .run();
  if (Number((claimed as { meta?: { changes?: number } }).meta?.changes ?? 0) !== 1) return false;

  if (row.provider_id && env.DO_API_TOKEN) {
    const deleted = await deleteDroplet(env.DO_API_TOKEN, row.provider_id);
    if (!deleted.ok && deleted.status !== 404) {
      console.warn(`[servers] settle_cleanup_failed server=${row.id} reason=${deleted.reason}`);
    }
  }
  const survivingFirewall = await removeServerFirewall(
    env,
    row.id,
    row.firewall_id ?? null,
    row.provider_id,
  );

  await db.batch([
    db
      .prepare(
        "UPDATE servers SET state = 'error', failure_code = ?, failure_stage = 'active', updated_at = ?, " +
          "firewall_id = ? WHERE id = ? AND destroyed_at IS NULL",
      )
      .bind(reason, now, survivingFirewall, row.id),
    db.prepare("UPDATE credentials SET destroyed_at = ? WHERE server_id = ?").bind(now, row.id),
    db
      .prepare(
        "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'settle_insufficient', ?)",
      )
      .bind(now, row.account_id, row.id, JSON.stringify({ order_id: row.order_id, reason })),
  ]);
  return true;
}

/** 阶段只许前进：installing 只能从 booting 来，verifying 只能从 installing 来。 */
async function advanceStage(
  env: ServersEnv,
  row: ServerRow,
  stage: "installing" | "verifying",
): Promise<Response> {
  const now = Date.now();
  const from = stage === "installing" ? "booting" : "installing";
  const column = stage === "installing" ? "installing_at" : "verifying_at";
  const updated = await env.DB!.prepare(
    `UPDATE servers SET state = ?, ${column} = COALESCE(${column}, ?), updated_at = ? ` +
      "WHERE id = ? AND destroyed_at IS NULL AND state = ?",
  )
    .bind(stage, now, now, row.id, from)
    .run();
  const changed = Number((updated as { meta?: { changes?: number } }).meta?.changes ?? 0);
  if (changed === 1) return json({ ok: true, stage });
  // 乱序 / 回退 / 已销毁：200 + ignored，脚本重试不该变成错误风暴。
  return json({ ok: true, ignored: true });
}

/** 允许被超时清理的阶段：进度上报之后就卡住同样会一直计费。 */
const PROGRESS_STATES = ["booting", "installing", "verifying"];

/** 卡在某阶段超时的失败码：独立可查，不要都混成一个。 */
function stageTimeoutReason(state: string, enrollmentUsedAt: number | null): string {
  if (state === "installing") return "install_timeout";
  if (state === "verifying") return "verify_timeout";
  return enrollmentUsedAt === null ? "enrollment_timeout" : "activate_stalled";
}

/** 失败阶段 → 失败原因码；有明确阶段就用阶段专属码，否则沿用旧的 service_inactive。 */
function failureReason(failedStage: string): string {
  if (failedStage === "installing") return "install_failed";
  if (failedStage === "verifying") return "verify_failed";
  return "service_inactive";
}

type ActivateOutcome =
  | { ok: true; nodeId: string }
  | { ok: false; status: number; reason: string };

/**
 * 就绪激活（legacy enroll 与 agent report 共用）：结算第 0 天（at_ready）、
 * 订单 ready、服务器 active。`node_id` 由 agent enroll 生成并落库，这里优先沿用，
 * 避免「两处各生成一个」导致客户端拿到的 node_id 与控制面不一致。
 */
async function activateServer(
  env: ServersEnv,
  row: ServerRow,
  version: string,
): Promise<ActivateOutcome> {
  const db = env.DB!;
  const nodeId = row.node_id ?? randomId("nd_", 12);
  const readyAt = Date.now();
  const orderRow = await db
    .prepare("SELECT id, amount_cents, charge_mode FROM orders WHERE id = ?")
    .bind(row.order_id)
    .first<{ id: string; amount_cents: number; charge_mode: string | null }>();
  // 存量 upfront 订单在 checkout 已扣过费，这里只做激活；
  // at_ready 订单在就绪这一刻结算第 0 天（§4.14）。
  let activated: number;
  let orderReady: number;
  if (orderRow?.charge_mode === "at_ready") {
    const settled = await settleOrder(env, row, Number(orderRow.amount_cents ?? 0), {
      nodeId,
      version,
      readyAt,
    });
    if (!settled.ok) {
      // token 已消费、凭据已写：必须显式收尾，不能留一台没开通却在跑、也没人管的实例。
      await failSettlement(env, row, "settle_insufficient");
      return { ok: false, status: 409, reason: "settle_insufficient" };
    }
    activated = 1;
    orderReady = 1;
  } else {
    // 激活必须带状态守卫：sweep / refreshBooting 可能在这段窗口里已经把机器销毁并退了钱，
    // 晚到的激活不能把一台 DO 上已删除的机器改回 active（幽灵机器）。
    const activation = await db.batch([
      db.prepare(
        "UPDATE servers SET state = 'active', node_id = ?, " +
          "singbox_version = COALESCE(NULLIF(?, ''), singbox_version), ready_at = ?, updated_at = ? " +
          "WHERE id = ? AND state IN ('booting', 'installing', 'verifying') AND destroyed_at IS NULL",
      ).bind(nodeId, version, readyAt, readyAt, row.id),
      db.prepare(
        "UPDATE orders SET state = 'ready' WHERE id = ? AND state = 'provisioning'",
      ).bind(row.order_id),
    ]);
    activated = Number(
      (activation[0] as { meta?: { changes?: number } } | undefined)?.meta?.changes ?? 0,
    );
    orderReady = Number(
      (activation[1] as { meta?: { changes?: number } } | undefined)?.meta?.changes ?? 0,
    );
  }
  if (activated !== 1) {
    // 并发的两次 active 只有一次能改行；另一次 changes=0 并不代表失败。
    // 重新读状态：行已 active/healthy 就按成功返回；已 destroyed 才走原来的收尾（真 activation_lost）。
    const fresh = await db
      .prepare("SELECT state, destroyed_at FROM servers WHERE id = ?")
      .bind(row.id)
      .first<{ state: string; destroyed_at: number | null }>();
    if (
      fresh &&
      fresh.destroyed_at == null &&
      (fresh.state === "active" || fresh.state === "healthy")
    ) {
      return { ok: true, nodeId };
    }
    // 激活被守卫拦下：本次刚插的凭据要收尾。
    // destroyInstance 幂等：DO 删除 404 按成功；退款撞 `(server_refund, server_id)` 唯一键，
    // 不会因为并发销毁已经退过而退第二次。
    const cleanup = await destroyInstance(env, row, "activation_lost");
    if (!cleanup.ok) {
      console.warn(
        `[servers] activation_lost_cleanup_failed server=${row.id} reason=${cleanup.reason}`,
      );
    }
    await db
      .prepare(
        "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'enroll.activation_lost', ?)",
      )
      .bind(
        Date.now(),
        row.account_id,
        row.id,
        JSON.stringify({
          node_id: nodeId,
          changes: activated,
          cleaned: cleanup.ok,
        }),
      )
      .run()
      .catch((error) =>
        console.warn(
          `[servers] audit_failed action=enroll.activation_lost server=${row.id} error=${String(error)}`,
        ),
      );
    return { ok: false, status: 410, reason: "server_destroyed" };
  }

  if (orderReady !== 1) {
    // 服务器已经 active，订单却没能置 ready：先留证，别让将来出现的半成功无声无息。
    await db
      .prepare(
        "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'enroll.order_ready_lost', ?)",
      )
      .bind(
        Date.now(),
        row.account_id,
        row.id,
        JSON.stringify({ order_id: row.order_id, changes: orderReady }),
      )
      .run()
      .catch((error) =>
        console.warn(
          `[servers] audit_failed action=enroll.order_ready_lost server=${row.id} error=${String(error)}`,
        ),
      );
  }

  await db
    .prepare(
      "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'enroll.ok', ?)",
    )
    .bind(Date.now(), row.account_id, row.id, JSON.stringify({ version }))
    .run()
    // 机器已经 active、订单已经 ready：审计写不进去不能反过来把它判死。
    .catch((error) =>
      console.warn(
        `[servers] audit_failed action=enroll.ok server=${row.id} error=${String(error)}`,
      ),
    );

  return { ok: true, nodeId };
}

/** POST /v1/enroll/{token}：实例回传端口与密码。token 自身就是幂等键，只能消费一次。 */
async function enroll(request: Request, env: ServersEnv, token: string): Promise<Response> {
  if (!env.DB) return json({ ok: false, reason: "unavailable" }, 503);
  const db = env.DB;

  let body: {
    port?: unknown;
    password?: unknown;
    version?: unknown;
    active?: unknown;
    error?: unknown;
    stage?: unknown;
    failed_stage?: unknown;
  };
  try {
    body = (await request.json()) as typeof body;
  } catch {
    return json({ ok: false, reason: "invalid_json" }, 400);
  }

  // 旧脚本没有 stage：它只发最终一报，按 active 处理（失败由 active=false 决定）。
  const rawStage = typeof body.stage === "string" ? body.stage.trim() : "";
  const stage =
    rawStage === "installing" || rawStage === "verifying" || rawStage === "failed"
      ? rawStage
      : "active";

  const hash = await sha256B64u(token);
  const row = await db
    .prepare("SELECT * FROM servers WHERE enrollment_hash = ?")
    .bind(hash)
    .first<ServerRow>();
  if (!row) return json({ ok: false, reason: "unknown_token" }, 404);
  if (row.enrollment_used_at !== null) {
    // token 只在最终 active 消费；消费之后的进度上报回 200 ignored，
    // 不要 409——脚本的重试循环会把 409 变成风暴。
    if (stage === "installing" || stage === "verifying") {
      return json({ ok: true, ignored: true });
    }
    return json({ ok: false, reason: "already_used" }, 409);
  }
  if (row.enrollment_expires_at !== null && row.enrollment_expires_at < Date.now()) {
    await destroyInstance(env, row, "enrollment_expired");
    return json({ ok: false, reason: "expired" }, 410);
  }

  // 进度上报：不消费 token，只按阶段前进；乱序 / 回退 / 已销毁一律 ignored。
  if (stage === "installing" || stage === "verifying") {
    return advanceStage(env, row, stage);
  }

  const port = Number(body.port);
  const password = typeof body.password === "string" ? body.password : "";
  const version = typeof body.version === "string" ? body.version : "";
  // 失败阶段由脚本回传；旧脚本没有这个字段时按当前状态记录。
  const rawFailedStage =
    typeof body.failed_stage === "string" ? body.failed_stage.trim() : "";
  const failedStage = ["booting", "installing", "verifying", "active"].includes(
    rawFailedStage,
  )
    ? rawFailedStage
    : row.state;
  // 脚本自己已经判定失败时端口没有意义（trap 里的 PORT 可能还没赋值）。
  if (stage !== "failed" && port !== row.node_port) {
    await destroyInstance(env, row, "port_mismatch", { failureStage: "active" });
    return json({ ok: false, reason: "port_mismatch" }, 409);
  }
  // active 只认 JSON 布尔；但已有机器可能发的是 1 / "true"，一并接受，别再自己把成功的机器判死。
  const active =
    body.active === true || body.active === 1 || body.active === "true";
  if (stage === "failed" || !active || password.length < 8) {
    // 无论有没有 error，都记下回传的内容（不含密码），否则“服务没起来”这类失败查不到原因。
    await db
      .prepare(
        "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'enroll.rejected', ?)",
      )
      .bind(
        Date.now(),
        row.account_id,
        row.id,
        JSON.stringify({
          stage,
          failed_stage: failedStage,
          active: body.active ?? null,
          password_length: password.length,
          error: typeof body.error === "string" ? body.error.slice(0, 200) : null,
        }),
      )
      .run();
    const reason = failureReason(failedStage);
    await destroyInstance(env, row, reason, { failureStage: failedStage });
    return json(
      {
        ok: false,
        reason,
        failed_stage: failedStage,
        error: typeof body.error === "string" ? body.error.slice(0, 200) : undefined,
      },
      409,
    );
  }

  // 所有可能失败的准备工作都放在消费 token 之前：反过来的话，消费后任一步失败都会
  // 让机器停在 booting 且 used_at≠null，而超时销毁要求 used_at=null——永不过期、永久计费。
  if (!env.CREDENTIAL_ENC_KEY) return json({ ok: false, reason: "storage_unavailable" }, 503);
  // enroll 通常比 DO 分配 IP 更早返回，这时 row.ip 还是 null，必须先补，
  // 否则封存进凭据的 host 就是空，客户端拿到的节点地址不可用。
  // IPv6 也在这里补：建机响应往往还没有 v6，不补的话重入网的 v6 校验永远「无法判定」。
  let host = row.ip;
  if ((!host || !row.ipv6) && env.DO_API_TOKEN && row.provider_id) {
    const droplet = await getDroplet(env.DO_API_TOKEN, row.provider_id);
    if (droplet.ok) {
      if (!host && droplet.value.ipv4) host = droplet.value.ipv4;
      if (droplet.value.ipv4 || droplet.value.ipv6) {
        await db
          .prepare("UPDATE servers SET ip = ?, ipv6 = COALESCE(?, ipv6), updated_at = ? WHERE id = ?")
          .bind(host, droplet.value.ipv6, Date.now(), row.id)
          .run();
      }
    }
  }
  if (!host) return json({ ok: false, reason: "host_unavailable" }, 503);
  const sealed = await sealSecret(
    env.CREDENTIAL_ENC_KEY,
    JSON.stringify({ host, port, password, method: "aes-256-gcm" }),
  );

  // 原子消费：并发或重放只有一次能成功。**保留 enrollment_hash**，
  // 这样消费之后晚到的进度上报还能按 hash 找到行并回 ignored，而不是 404。
  const consumed = await db
    .prepare(
      "UPDATE servers SET enrollment_used_at = ?, updated_at = ? " +
        "WHERE id = ? AND enrollment_hash = ? AND enrollment_used_at IS NULL",
    )
    .bind(Date.now(), Date.now(), row.id, hash)
    .run();
  const changed = (consumed as { meta?: { changes?: number } }).meta?.changes ?? 0;
  if (changed === 0) return json({ ok: false, reason: "already_used" }, 409);

  // 从这里往后已经消费了 token：任何失败都必须销毁机器，不能留一台没人管的计费实例。
  // 防火墙是环境级共享的（建机前由 provision 保证存在），这里不建、不删、也不写 `firewall_id`。
  try {
    await db
      .prepare(
        "INSERT INTO credentials (server_id, key_version, iv, ciphertext, created_at) VALUES (?, 1, ?, ?, ?) " +
          "ON CONFLICT(server_id) DO UPDATE SET iv = excluded.iv, ciphertext = excluded.ciphertext, destroyed_at = NULL",
      )
      .bind(row.id, sealed.iv, sealed.ciphertext, Date.now())
      .run();

    const outcome = await activateServer(env, row, version);
    if (!outcome.ok) {
      return json({ ok: false, reason: outcome.reason }, outcome.status);
    }
    return json({ ok: true, node_id: outcome.nodeId });
  } catch (error) {
    await destroyInstance(env, row, "activate_failed");
    return json({ ok: false, reason: "activate_failed" }, 500);
  }
}

/** 期望状态下发的 sing-box 构建信息：与建机共用同一套校验，脏值绝不下发。 */
function singboxDesired(
  env: ServersEnv,
):
  | { ok: true; build: { version: string; sha256: string; url: string } }
  | { ok: false; reason: "agent_config_missing" | "agent_config_invalid" } {
  const version = env.SING_BOX_VERSION?.trim() ?? "";
  const sha256 = env.SING_BOX_SHA256?.trim() ?? "";
  const url = env.SING_BOX_DOWNLOAD_URL?.trim() ?? "";
  if (version === "" && sha256 === "" && url === "") {
    return { ok: false, reason: "agent_config_missing" };
  }
  if (!usableBuild({ version, sha256, url })) {
    console.warn("[servers] singbox_desired_invalid");
    return { ok: false, reason: "agent_config_invalid" };
  }
  return { ok: true, build: { version, sha256, url } };
}

function bearerToken(request: Request): string | null {
  const header = request.headers.get("authorization") ?? "";
  if (!header.startsWith("Bearer ")) return null;
  const token = header.slice(7).trim();
  return token === "" ? null : token;
}

/** agent 接口一律不缓存：响应里有凭据与一次性令牌。 */
function agentJson(body: unknown, status = 200): Response {
  return json(body, status, { "cache-control": "no-store" });
}

/** 32 位十六进制密码（16 字节随机数）。 */
function randomPassword(): string {
  return Array.from(randomBytes(16), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

async function serverByAgentToken(
  db: D1Database,
  token: string,
): Promise<ServerRow | null> {
  const hash = await sha256B64u(token);
  return db
    .prepare("SELECT * FROM servers WHERE server_token_hash = ?")
    .bind(hash)
    .first<ServerRow>();
}

interface IssuedAgentCert {
  cert_pem: string;
  ca_pem: string;
  not_after: number;
  /** 叶证书 DER 的 SHA-256；只进审计，不进响应。 */
  fingerprint: string;
}

type CertOutcome = { ok: true; cert: IssuedAgentCert } | { ok: false; response: Response };

/** 契约 §1：CSR 是标准 base64 的 DER；空串与非法编码都当坏 CSR，不抛异常。 */
function decodeCsr(value: unknown): Uint8Array | null {
  if (typeof value !== "string") return null;
  const text = value.trim();
  if (text === "") return null;
  let binary: string;
  try {
    binary = atob(text);
  } catch {
    return null;
  }
  if (binary.length === 0) return null;
  const der = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) der[i] = binary.charCodeAt(i);
  return der;
}

/**
 * 用统一根签一张叶证书。失败一律返回响应而不是抛出：调用方按契约 §2 的错误码回给 agent。
 * SAN 越权要写审计——那是有人试图借共享根签别的域名。
 */
async function issueAgentCert(
  env: ServersEnv,
  row: ServerRow,
  csrDer: Uint8Array,
  serverIp: string | null,
): Promise<CertOutcome> {
  const certPem = env.ROOT_CA_CERT_PEM;
  const keyPem = env.ROOT_CA_KEY_PEM;
  if (!certPem || !keyPem) {
    console.warn(`[servers] root_ca_missing server=${row.id}`);
    return { ok: false, response: agentJson({ ok: false, reason: "root_missing" }, 503) };
  }

  let root;
  try {
    root = await loadRoot(certPem, keyPem);
  } catch (error) {
    // 根配置坏了是控制面自己的问题：不把细节回给节点，也不让它变成未捕获异常。
    console.error(`[servers] root_ca_invalid server=${row.id} error=${String(error)}`);
    return { ok: false, response: agentJson({ ok: false, reason: "root_missing" }, 503) };
  }

  try {
    const leaf = await issueLeaf(root, {
      csrDer,
      serverIps: serverIp ? [serverIp] : [],
    });
    return {
      ok: true,
      cert: {
        cert_pem: leaf.certPem,
        ca_pem: root.certificate.toString("pem"),
        not_after: leaf.notAfter,
        fingerprint: leaf.fingerprint,
      },
    };
  } catch (error) {
    if (!(error instanceof CertError)) {
      console.error(`[servers] cert_issue_failed server=${row.id} error=${String(error)}`);
      return { ok: false, response: agentJson({ ok: false, reason: "unavailable" }, 503) };
    }
    if (error.reason === "san_rejected") {
      await env
        .DB!.prepare(
          "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'agent.cert.san_rejected', ?)",
        )
        .bind(
          Date.now(),
          row.account_id,
          row.id,
          JSON.stringify({
            requested: error.rejectedNames.slice(0, 10).map((n) => n.slice(0, 200)),
            ...error.auditDetail,
          }),
        )
        .run()
        .catch((auditError) =>
          console.warn(
            `[servers] audit_failed action=agent.cert.san_rejected server=${row.id} error=${String(auditError)}`,
          ),
        );
      return { ok: false, response: agentJson({ ok: false, reason: "san_rejected" }, 403) };
    }
    if (error.reason === "root_invalid") {
      console.error(`[servers] root_ca_invalid server=${row.id} error=${error.message}`);
      return { ok: false, response: agentJson({ ok: false, reason: "root_missing" }, 503) };
    }
    if (error.reason === "sign_failed") {
      console.error(`[servers] cert_sign_failed server=${row.id} error=${error.message}`);
      return { ok: false, response: agentJson({ ok: false, reason: "unavailable" }, 503) };
    }
    return { ok: false, response: agentJson({ ok: false, reason: error.reason }, 400) };
  }
}

/**
 * 成功签发的审计：只记到期时间与指纹，**不放 PEM**——审计表是要长期留的。
 * 失败不影响这次签发。
 */
async function recordCertIssued(
  env: ServersEnv,
  row: ServerRow,
  cert: IssuedAgentCert,
): Promise<void> {
  await env
    .DB!.prepare(
      "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'agent.cert.issued', ?)",
    )
    .bind(
      Date.now(),
      row.account_id,
      row.id,
      JSON.stringify({ not_after: cert.not_after, fingerprint: cert.fingerprint }),
    )
    .run()
    .catch((error) =>
      console.warn(
        `[servers] audit_failed action=agent.cert.issued server=${row.id} error=${String(error)}`,
      ),
    );
}

/**
 * enroll 的请求体可选：老 agent 什么都不带。空体、或对象里没有 `csr` 字段视为「不要证书」；
 * 其余（`null`、数字、数组、坏 JSON）一律 400——含糊的 body 不能静默走老路径。
 */
async function readEnrollCsr(
  request: Request,
): Promise<{ ok: true; csr: Uint8Array | null } | { ok: false; reason: string }> {
  let text: string;
  try {
    text = await request.text();
  } catch {
    return { ok: false, reason: "invalid_json" };
  }
  if (text.trim() === "") return { ok: true, csr: null };
  let body: unknown;
  try {
    body = JSON.parse(text);
  } catch {
    return { ok: false, reason: "invalid_json" };
  }
  if (!body || typeof body !== "object" || Array.isArray(body)) {
    return { ok: false, reason: "invalid_json" };
  }
  const raw = (body as { csr?: unknown }).csr;
  if (raw === undefined) return { ok: true, csr: null };
  const csr = decodeCsr(raw);
  if (!csr) return { ok: false, reason: "csr_invalid" };
  return { ok: true, csr };
}

/**
 * 运维公钥随 enroll 下发（双钥匙第一步）：没配、配坏都只是不发这个字段。
 * agent 拿不到它时只接受业务票，这是正常中间状态；运维侧配置坏了不能让建机失败。
 */
function opsTokenPublicKey(env: ServersEnv): string | undefined {
  const raw = env.OPS_TOKEN_PUBLIC_JWK?.trim();
  if (!raw) return undefined;
  try {
    const jwk = JSON.parse(raw) as JsonWebKey;
    // 「两个私钥互不持有」：运维私钥一旦出现在控制面环境变量里，说明配置方式错了。
    if (jwk.d) console.warn("[servers] ops_token_public_key_has_private_material");

    const key = publicJwk(raw);
    const publicKey = JSON.parse(key) as JsonWebKey;
    // agent 只认 Ed25519；别的钥匙发下去相当于没发，还会让新 agent 在启动时解析失败。
    if (publicKey.kty !== "OKP" || publicKey.crv !== "Ed25519" || !publicKey.x) {
      throw new Error(`unexpected key kty=${publicKey.kty} crv=${publicKey.crv}`);
    }
    // 两把钥匙相同：运维票等于全权票，能力隔离失效。agent 侧会兜住，但没有理由发下去。
    if (env.AGENT_TOKEN_SIGNING_JWK && key === publicJwk(env.AGENT_TOKEN_SIGNING_JWK)) {
      console.warn("[servers] ops_token_public_key_duplicate_of_business");
      return undefined;
    }
    return key;
  } catch (error) {
    console.warn(`[servers] ops_token_public_key_invalid error=${String(error)}`);
    return undefined;
  }
}

/**
 * 同一 enrollment token 在 TTL 内的重放：换发新的 server_token（旧的立即失效），
 * 复用上一次下发的 host/port/password——重放不是重新签发，客户端拿到的配置不能变。
 * 这是 agent 丢 state.json 或首次 enroll 响应丢失时唯一的恢复路径，所以不做「一次性」拒绝。
 */
async function reEnroll(
  env: ServersEnv,
  row: ServerRow,
  singbox: { version: string; sha256: string; url: string },
  csr: Uint8Array | null,
): Promise<Response> {
  const db = env.DB!;
  // 防把它当免费接口刷：同一服务器 5 分钟最多 3 次。
  if (!(await bumpRateLimit(db, `agent-reenroll:${row.id}`, 3, 5 * 60_000))) {
    return agentJson({ ok: false, reason: "rate_limited" }, 429);
  }

  // 已激活的存量行（迁移前建的机器）没有 ipv6：借重入网补一次，下次来源校验才能按 v6 绑定。
  // 只写 v6、不碰 ip；DO 拿不到或写库失败都只留日志——补查不能把恢复路径变成失败。
  // 本次仍按 origin_ipv6_unknown 放行，收紧从下一次起生效。
  if (!row.ipv6 && env.DO_API_TOKEN && row.provider_id) {
    const droplet = await getDroplet(env.DO_API_TOKEN, row.provider_id, 4_000);
    const fetchedV6 = droplet.ok ? droplet.value.ipv6 : null;
    if (fetchedV6) {
      await db
        .prepare("UPDATE servers SET ipv6 = COALESCE(?, ipv6), updated_at = ? WHERE id = ?")
        .bind(fetchedV6, Date.now(), row.id)
        .run()
        .catch((error) =>
          console.warn(`[servers] ipv6_backfill_failed server=${row.id} error=${String(error)}`),
        );
    } else if (!droplet.ok) {
      console.warn(`[servers] ipv6_backfill_skipped server=${row.id} reason=${droplet.reason}`);
    }
  }

  const stored = await db
    .prepare("SELECT iv, ciphertext FROM credentials WHERE server_id = ? AND destroyed_at IS NULL")
    .bind(row.id)
    .first<{ iv: string; ciphertext: string }>();
  if (!stored) return agentJson({ ok: false, reason: "no_credentials" }, 409);
  const opened = await openSecret(env.CREDENTIAL_ENC_KEY!, stored);
  if (!opened) return agentJson({ ok: false, reason: "credential_corrupt" }, 500);
  let secret: { host?: unknown; port?: unknown; password?: unknown; method?: unknown };
  try {
    secret = JSON.parse(opened) as typeof secret;
  } catch {
    return agentJson({ ok: false, reason: "credential_corrupt" }, 500);
  }
  if (
    typeof secret.host !== "string" ||
    secret.host === "" ||
    typeof secret.password !== "string" ||
    secret.password === "" ||
    typeof secret.port !== "number" ||
    !Number.isInteger(secret.port)
  ) {
    return agentJson({ ok: false, reason: "credential_corrupt" }, 500);
  }

  // 重封同一份明文（新 IV）；失败不动 server_token，旧令牌继续可用。
  const resealed = await sealSecret(
    env.CREDENTIAL_ENC_KEY!,
    JSON.stringify({
      host: secret.host,
      port: secret.port,
      password: secret.password,
      method: typeof secret.method === "string" ? secret.method : "aes-256-gcm",
    }),
  );
  try {
    await db
      .prepare(
        "INSERT INTO credentials (server_id, key_version, iv, ciphertext, created_at) " +
          "SELECT ?, 1, ?, ?, ? WHERE EXISTS (SELECT 1 FROM servers WHERE id = ? AND destroyed_at IS NULL) " +
          "ON CONFLICT(server_id) DO UPDATE SET iv = excluded.iv, ciphertext = excluded.ciphertext, destroyed_at = NULL",
      )
      .bind(row.id, resealed.iv, resealed.ciphertext, Date.now(), row.id)
      .run();
  } catch (error) {
    console.warn(`[servers] agent_re_enroll_credentials_failed server=${row.id} error=${String(error)}`);
    return agentJson({ ok: false, reason: "storage_failed" }, 500);
  }

  const serverToken = randomId("agt_", 32);
  const tokenHash = await sha256B64u(serverToken);
  const now = Date.now();

  // 签发放在限流与凭据检查之后：重放被限流时不该还替人签一张证书。
  let cert: IssuedAgentCert | null = null;
  if (csr) {
    // SAN 统一口径 `row.ip ?? secret.host`：IP 变了以后不能因为来源不同签出两张 SAN 不同的证书。
    const outcome = await issueAgentCert(env, row, csr, row.ip ?? secret.host);
    if (!outcome.ok) return outcome.response;
    cert = outcome.cert;
  }

  const updated = await db
    .prepare(
      "UPDATE servers SET server_token_hash = ?, updated_at = ?, " +
        "cert_not_after = COALESCE(?, cert_not_after) WHERE id = ? AND destroyed_at IS NULL",
    )
    .bind(tokenHash, now, cert?.not_after ?? null, row.id)
    .run();
  if (((updated as { meta?: { changes?: number } }).meta?.changes ?? 0) !== 1) {
    return agentJson({ ok: false, reason: "destroyed" }, 409);
  }

  await db
    .prepare(
      "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'agent.re_enrolled', ?)",
    )
    .bind(now, row.account_id, row.id, JSON.stringify({ port: secret.port }))
    .run()
    .catch((error) =>
      console.warn(
        `[servers] audit_failed action=agent.re_enrolled server=${row.id} error=${String(error)}`,
      ),
    );

  if (cert) await recordCertIssued(env, row, cert);

  const opsPublicKey = opsTokenPublicKey(env);

  return agentJson({
    server_id: row.id,
    server_token: serverToken,
    desired: {
      port: secret.port,
      password: secret.password,
      control_port: row.control_port ?? AGENT_CONTROL_PORT,
      singbox,
    },
    token_public_key: publicJwk(env.AGENT_TOKEN_SIGNING_JWK!),
    ...(opsPublicKey ? { ops_token_public_key: opsPublicKey } : {}),
    ...(cert ? { cert_pem: cert.cert_pem, ca_pem: cert.ca_pem } : {}),
  });
}

/**
 * 来源 IP 归一化，只用于重入网的「来源 == 期望」比较：去空白、小写。
 * CF 边缘给的是规范写法，不做 IPv4-mapped（`::ffff:`）折叠。
 */
function normalizeIp(raw: string): string {
  return raw.trim().toLowerCase();
}

/**
 * POST /v1/agent/enroll：agent 用一次性 enrollment token 换长期 `server_token` 与期望状态。
 * 凭据真源在这里：端口取 `servers.node_port`，密码由控制面生成，之后只经鉴权通道下发。
 */
async function agentEnroll(request: Request, env: ServersEnv): Promise<Response> {
  if (!env.DB) return agentJson({ ok: false, reason: "unavailable" }, 503);
  const db = env.DB;

  const token = bearerToken(request);
  if (!token) return agentJson({ ok: false, reason: "missing_token" }, 401);

  const hash = await sha256B64u(token);
  const row = await db
    .prepare("SELECT * FROM servers WHERE enrollment_hash = ?")
    .bind(hash)
    .first<ServerRow>();
  if (!row) {
    console.warn("[servers] agent_enroll_rejected reason=unknown_token");
    return agentJson({ ok: false, reason: "unknown_token" }, 404);
  }
  if (row.destroyed_at !== null) {
    console.warn(`[servers] agent_enroll_rejected server=${row.id} reason=destroyed`);
    return agentJson({ ok: false, reason: "destroyed" }, 409);
  }
  // 已激活（used_at 非空）的机器，入网令牌就是它的恢复凭据：state.json 丢了以后
  // agent 会带着同一个 token 重新入网。enrollment_expires_at 只在建机时写一次、
  // 激活后从不清空，所以绝不能拿它判死——机器还在跑，删掉用户的线上机器不可接受。
  // 未激活的过期清理由这里的即时销毁与 sweepExpiredEnrollments 负责。
  const activated = row.enrollment_used_at !== null;
  if (
    !activated &&
    row.enrollment_expires_at !== null &&
    row.enrollment_expires_at < Date.now()
  ) {
    console.warn(`[servers] agent_enroll_rejected server=${row.id} reason=expired`);
    await destroyInstance(env, row, "enrollment_expired");
    return agentJson({ ok: false, reason: "expired" }, 409);
  }

  // CSR 在消费 token 之前解析：坏 CSR / 缺根只回错误，不销毁、不消费。
  const csrResult = await readEnrollCsr(request);
  if (!csrResult.ok) {
    console.warn(`[servers] agent_enroll_rejected server=${row.id} reason=${csrResult.reason}`);
    return agentJson({ ok: false, reason: csrResult.reason }, 400);
  }
  const csr = csrResult.csr;

  if (!env.CREDENTIAL_ENC_KEY) return agentJson({ ok: false, reason: "storage_unavailable" }, 503);
  if (!env.AGENT_TOKEN_SIGNING_JWK) {
    return agentJson({ ok: false, reason: "agent_key_missing" }, 503);
  }
  const desiredBuild = singboxDesired(env);
  if (!desiredBuild.ok) return agentJson({ ok: false, reason: desiredBuild.reason }, 503);
  const singbox = desiredBuild.build;

  // TTL 内重放（agent 丢了 state.json / 首次 enroll 响应丢失）：换发新 server_token，
  // 复用上一次下发的凭据；不做「一次性」拒绝，否则这台机器永久失管。
  if (activated) {
    // 已激活机器的入网令牌是永久恢复凭据：拿到它就能换发 server_token、拉端口密码、
    // 冒充节点上报。校验来源 IP 降低令牌被复制滥用的风险；缺任何一侧就放行，
    // 不能因为本地 dev / 测试环境没有真实来源 IP 把机器锁死。
    //
    // 建机开了 IPv6（DO 默认分配的 v6），来源可能是 IPv4 也可能是 IPv6，两边任一相等即通过。
    const originIp = normalizeIp(request.headers.get("cf-connecting-ip") ?? "");
    const expectedV4 = normalizeIp(row.ip ?? "");
    const expectedV6 = normalizeIp(row.ipv6 ?? "");
    if (originIp && (expectedV4 || expectedV6)) {
      const matched =
        (expectedV4 !== "" && originIp === expectedV4) ||
        (expectedV6 !== "" && originIp === expectedV6);
      // 存量行没有 ipv6（迁移前建的机器），IPv6 出口无从判定：放行并留痕，别把恢复路径锁死。
      const undetermined = !matched && expectedV6 === "" && originIp.includes(":");
      if (!matched && !undetermined) {
        console.warn(
          `[servers] agent_enroll_rejected server=${row.id} reason=origin_ip_mismatch ` +
            `origin=${originIp} expected_v4=${expectedV4 || "-"} expected_v6=${expectedV6 || "-"}`,
        );
        return agentJson({ ok: false, reason: "origin_ip_mismatch" }, 403);
      }
      if (undetermined) {
        console.warn(
          `[servers] agent_enroll_allowed server=${row.id} reason=origin_ipv6_unknown ` +
            `origin=${originIp} expected_v4=${expectedV4 || "-"} expected_v6=-`,
        );
      }
    }
    return reEnroll(env, row, singbox, csr);
  }

  // 机器已建好，IP 通常已回填；极端情况下补查一次，别让凭据里的 host 为空。
  // 与 enroll 同一口径：IPv6 缺了也补，重入网的 v6 校验才有东西可比。
  let host = row.ip;
  if ((!host || !row.ipv6) && env.DO_API_TOKEN && row.provider_id) {
    const droplet = await getDroplet(env.DO_API_TOKEN, row.provider_id);
    if (droplet.ok) {
      if (!host && droplet.value.ipv4) host = droplet.value.ipv4;
      if (droplet.value.ipv4 || droplet.value.ipv6) {
        await db
          .prepare("UPDATE servers SET ip = ?, ipv6 = COALESCE(?, ipv6), updated_at = ? WHERE id = ?")
          .bind(host, droplet.value.ipv6, Date.now(), row.id)
          .run();
      }
    }
  }
  if (!host) return agentJson({ ok: false, reason: "host_unavailable" }, 503);

  // 签发放在 host 确定之后：补查回填的 IP 也要进 SAN，不能拿旧的 row.ip。
  let cert: IssuedAgentCert | null = null;
  if (csr) {
    const outcome = await issueAgentCert(env, row, csr, host);
    if (!outcome.ok) return outcome.response;
    cert = outcome.cert;
  }

  const password = randomPassword();
  const sealed = await sealSecret(
    env.CREDENTIAL_ENC_KEY,
    JSON.stringify({ host, port: row.node_port, password, method: "aes-256-gcm" }),
  );
  const serverToken = randomId("agt_", 32);
  const tokenHash = await sha256B64u(serverToken);
  const nodeId = row.node_id ?? randomId("nd_", 12);
  const now = Date.now();

  // 原子消费：token 用过一次即失效；node_id、令牌哈希与证书到期同一笔写入。
  // 已销毁的行即使 token 没用过也不能再 enroll（避免把死机器复活）。
  const consumed = await db
    .prepare(
      "UPDATE servers SET enrollment_used_at = ?, updated_at = ?, node_id = ?, server_token_hash = ?, " +
        "cert_not_after = COALESCE(?, cert_not_after) " +
        "WHERE id = ? AND enrollment_hash = ? AND enrollment_used_at IS NULL AND destroyed_at IS NULL",
    )
    .bind(now, now, nodeId, tokenHash, cert?.not_after ?? null, row.id, hash)
    .run();
  const changed = (consumed as { meta?: { changes?: number } }).meta?.changes ?? 0;
  if (changed === 0) {
    console.warn(`[servers] agent_enroll_rejected server=${row.id} reason=already_used`);
    return agentJson({ ok: false, reason: "already_used" }, 409);
  }

  try {
    await db
      .prepare(
        "INSERT INTO credentials (server_id, key_version, iv, ciphertext, created_at) " +
          "SELECT ?, 1, ?, ?, ? WHERE EXISTS (SELECT 1 FROM servers WHERE id = ? AND destroyed_at IS NULL) " +
          "ON CONFLICT(server_id) DO UPDATE SET iv = excluded.iv, ciphertext = excluded.ciphertext, destroyed_at = NULL",
      )
      .bind(row.id, sealed.iv, sealed.ciphertext, now, row.id)
      .run();
  } catch (error) {
    // token 已消费、凭据没写成：这台机器永远拿不到配置，直接销毁，不留计费实例。
    console.warn(`[servers] agent_enroll_credentials_failed server=${row.id} error=${String(error)}`);
    await destroyInstance(env, row, "agent_enroll_failed");
    return agentJson({ ok: false, reason: "storage_failed" }, 500);
  }

  if (cert) await recordCertIssued(env, row, cert);

  const opsPublicKey = opsTokenPublicKey(env);

  return agentJson({
    server_id: row.id,
    server_token: serverToken,
    desired: {
      port: row.node_port,
      password,
      control_port: AGENT_CONTROL_PORT,
      singbox,
    },
    // Ed25519 公钥 JWK 字符串：agent 用它离线验桌面端的一次性令牌。
    token_public_key: publicJwk(env.AGENT_TOKEN_SIGNING_JWK),
    ...(opsPublicKey ? { ops_token_public_key: opsPublicKey } : {}),
    ...(cert ? { cert_pem: cert.cert_pem, ca_pem: cert.ca_pem } : {}),
  });
}

/** cloud-init 装机失败的固定阶段；只认这几个值，其余一律当未知。 */
const FAIL_STAGES = new Set([
  "download",
  "checksum",
  "install",
  "config",
  "systemd",
  // 来自 agent 的启动探针，不是 cloud-init：冷节点计量不成立时由 agent 自己上报。
  "metering",
  // cloud-init 等 agent 的就绪文件超时（单元 active 但探针没过，或进程崩了）。
  "ready",
]);

/**
 * 防御性脱敏：cloud-init 的 stderr 可能回显命令参数。agent 侧已经脱敏过一次，
 * 但这条是异常路径，控制面再抹一遍凭据形态才写日志与审计。
 */
function redactAgentText(input: string): string {
  return input
    .replace(/agt_[A-Za-z0-9_-]+/g, "agt_***")
    .replace(/enr_[A-Za-z0-9_-]+/g, "enr_***")
    // `Authorization: Bearer <token>` 的值在空格之后，scheme 必须一起吃掉。
    .replace(
      /(password|token|authorization)\s*[=:]\s*(?:(?:bearer|basic)\s+)?[^\s,"}]+/gi,
      "$1=***",
    )
    // 没有 authorization 关键字、只出现 scheme + 值的形态。
    .replace(/\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]+/gi, "$1 ***");
}

interface AgentFailDetail {
  stage: string | null;
  line: number | null;
  error: string | null;
}

/**
 * 解析 cloud-init `on_error` 回传的 `{ stage, line, error }`。
 * body 里不该有凭据（token 只在 Authorization 头），这里也按白名单收敛，
 * 避免把任意文本写进审计或日志。
 */
async function readAgentFailDetail(request: Request): Promise<AgentFailDetail> {
  let body: unknown;
  try {
    body = await request.json();
  } catch {
    return { stage: null, line: null, error: null };
  }
  if (!body || typeof body !== "object") return { stage: null, line: null, error: null };
  const value = body as { stage?: unknown; line?: unknown; error?: unknown };
  const stage =
    typeof value.stage === "string" && FAIL_STAGES.has(value.stage) ? value.stage : null;
  const line =
    typeof value.line === "number" && Number.isInteger(value.line) && value.line > 0
      ? value.line
      : null;
  const error =
    typeof value.error === "string" && value.error.trim() !== ""
      ? redactAgentText(value.error.replace(/\s+/g, " ").trim()).slice(0, 300)
      : null;
  return { stage, line, error };
}

/**
 * POST /v1/agent/fail：cloud-init 装机失败时由 trap 调用（Bearer 一次性 enrollment token）。
 * 只接受「token 未消费且服务器未销毁」的行：消费 token 后销毁，避免留一台计费实例。
 */
async function agentFail(request: Request, env: ServersEnv): Promise<Response> {
  if (!env.DB) return agentJson({ ok: false, reason: "unavailable" }, 503);
  const db = env.DB;

  const token = bearerToken(request);
  if (!token) return agentJson({ ok: false, reason: "missing_token" }, 401);
  const hash = await sha256B64u(token);
  const row = await db
    .prepare("SELECT * FROM servers WHERE enrollment_hash = ?")
    .bind(hash)
    .first<ServerRow>();
  if (!row) return agentJson({ ok: false, reason: "unknown_token" }, 404);
  if (row.destroyed_at !== null) {
    return agentJson({ ok: false, reason: "server_destroyed" }, 409);
  }
  if (row.enrollment_used_at !== null) {
    return agentJson({ ok: false, reason: "already_used" }, 409);
  }

  const now = Date.now();
  const consumed = await db
    .prepare(
      "UPDATE servers SET enrollment_used_at = ?, updated_at = ? " +
        "WHERE id = ? AND enrollment_hash = ? AND enrollment_used_at IS NULL AND destroyed_at IS NULL",
    )
    .bind(now, now, row.id, hash)
    .run();
  const changed = (consumed as { meta?: { changes?: number } }).meta?.changes ?? 0;
  if (changed === 0) return agentJson({ ok: false, reason: "already_used" }, 409);

  // 实例马上销毁，cloud-init 日志随之消失：这条 warn 与审计是唯一的现场证据。
  const detail = await readAgentFailDetail(request);
  console.warn(
    `[servers] agent_install_failed server=${row.id} stage=${detail.stage ?? "unknown"}` +
      (detail.line !== null ? ` line=${detail.line}` : "") +
      ` error=${detail.error ?? "none"}`,
  );

  const outcome = await destroyInstance(env, row, "agent_install_failed");
  if (!outcome.ok) {
    console.warn(`[servers] agent_install_failed_cleanup server=${row.id} reason=${outcome.reason}`);
    return agentJson(
      { ok: false, reason: outcome.reason },
      outcome.retryable ? 502 : 500,
    );
  }
  await db
    .prepare(
      "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'agent.install_failed', ?)",
    )
    .bind(
      now,
      row.account_id,
      row.id,
      JSON.stringify({
        reason: "agent_install_failed",
        stage: detail.stage,
        line: detail.line,
        error: detail.error,
      }),
    )
    .run()
    .catch(() => {});
  return agentJson({ ok: true });
}

/**
 * POST /v1/agent/report：agent 上报阶段与登记信息（Bearer `server_token`）。
 * 三阶段语义沿用旧 enroll：installing / verifying 只前进，active 走激活，failed 销毁。
 */
async function agentReport(request: Request, env: ServersEnv): Promise<Response> {
  if (!env.DB) return agentJson({ ok: false, reason: "unavailable" }, 503);
  const db = env.DB;

  const token = bearerToken(request);
  if (!token) return agentJson({ ok: false, reason: "missing_token" }, 401);
  const row = await serverByAgentToken(db, token);
  if (!row) return agentJson({ ok: false, reason: "unknown_token" }, 401);

  let body: {
    stage?: unknown;
    port?: unknown;
    password?: unknown;
    error?: unknown;
    agent_version?: unknown;
    singbox_version?: unknown;
    control_port?: unknown;
    cert_fingerprint?: unknown;
    ca_pem?: unknown;
    log_excerpt?: unknown;
  };
  try {
    body = (await request.json()) as typeof body;
  } catch {
    return agentJson({ ok: false, reason: "invalid_json" }, 400);
  }

  const stage = typeof body.stage === "string" ? body.stage.trim() : "";
  if (!["installing", "verifying", "active", "failed", "rotated"].includes(stage)) {
    return agentJson({ ok: false, reason: "invalid_stage" }, 400);
  }

  const text = (value: unknown): string | null =>
    typeof value === "string" && value.trim() !== "" ? value.trim().slice(0, 200) : null;
  const controlPort =
    typeof body.control_port === "number" && Number.isInteger(body.control_port)
      ? body.control_port
      : null;
  const agentVersion = text(body.agent_version);
  const singboxVersion = text(body.singbox_version);
  const certFingerprint = text(body.cert_fingerprint);
  // 自签 CA 的 PEM：桌面端优先用它建立信任（指纹作兜底）。
  const caPem =
    typeof body.ca_pem === "string" && body.ca_pem.trim() !== ""
      ? body.ca_pem.trim().slice(0, 8000)
      : null;

  // 每次上报都刷新登记信息：COALESCE 让缺失字段保留上一次的值。
  // 成功上报清空上一次的失败原文；failed 分支随后会把它重新写上。
  await db
    .prepare(
      "UPDATE servers SET last_seen_at = ?, last_error = NULL, agent_version = COALESCE(?, agent_version), " +
        "singbox_version = COALESCE(?, singbox_version), control_port = COALESCE(?, control_port), " +
        "cert_fingerprint = COALESCE(?, cert_fingerprint), ca_pem = COALESCE(?, ca_pem) WHERE id = ?",
    )
    .bind(
      Date.now(),
      agentVersion,
      singboxVersion,
      controlPort,
      certFingerprint,
      caPem,
      row.id,
    )
    .run();

  if (stage === "installing" || stage === "verifying") {
    return advanceStage(env, row, stage);
  }

  if (stage === "failed") {
    const failedStage = ["booting", "installing", "verifying", "active"].includes(row.state)
      ? row.state
      : "active";
    // 只有还在装机的机器才销毁。已经 active/healthy 的机器仍在给用户服务：
    // 期望状态变更（升级）失败只记录，机器继续跑并继续重试，绝不整批销毁。
    const destroyable = ["booting", "installing", "verifying"].includes(row.state);
    // 失败原文截断 300 字：排查要靠它，但不能让一条上报把审计表撑爆。
    const errorText =
      typeof body.error === "string" && body.error.trim() !== ""
        ? body.error.trim().slice(0, 300)
        : null;
    // agent 本地日志随机器销毁消失；这份摘要是唯一的现场副本。agent 侧已脱敏、限 2000 字。
    const logExcerpt =
      typeof body.log_excerpt === "string" && body.log_excerpt.trim() !== ""
        ? body.log_excerpt.trim().slice(0, 2000)
        : null;
    await db
      .prepare("UPDATE servers SET last_error = ? WHERE id = ?")
      .bind(errorText, row.id)
      .run()
      .catch(() => {});
    await db
      .prepare(
        "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'agent.report.failed', ?)",
      )
      .bind(
        Date.now(),
        row.account_id,
        row.id,
        JSON.stringify({ failed_stage: failedStage, error: errorText, log_excerpt: logExcerpt }),
      )
      .run()
      .catch(() => {});
    const reason = failureReason(failedStage);
    // D1 审计是持久的，但真机排查时 wrangler tail 是最快的一手证据。
    console.warn(
      `[servers] agent_report_failed server=${row.id} stage=${failedStage}` +
        ` destroy=${destroyable} error=${errorText ?? "none"}` +
        ` log_chars=${logExcerpt?.length ?? 0}`,
    );
    if (!destroyable) {
      return agentJson({ ok: true, recorded: true });
    }
    await destroyInstance(env, row, reason, { failureStage: failedStage });
    return agentJson(
      { ok: false, reason, failed_stage: failedStage, error: errorText ?? undefined },
      409,
    );
  }

  if (stage === "rotated") {
    // 轮换：agent 已经在机器上换好端口与密码，这里只同步控制面。**任何校验失败都不销毁**，
    // 让 agent 回滚到旧配置；销毁只发生在 failed / 超时路径。
    const port = body.port;
    if (
      typeof port !== "number" ||
      !Number.isInteger(port) ||
      port < NODE_PORT_START ||
      port > NODE_PORT_END
    ) {
      return agentJson({ ok: false, reason: "port_out_of_band" }, 409);
    }
    const password = typeof body.password === "string" ? body.password : "";
    if (password.length < 16) {
      return agentJson({ ok: false, reason: "password_too_short" }, 409);
    }
    if (!env.CREDENTIAL_ENC_KEY) return agentJson({ ok: false, reason: "storage_unavailable" }, 503);
    if (!row.ip) return agentJson({ ok: false, reason: "host_unavailable" }, 409);

    const sealed = await sealSecret(
      env.CREDENTIAL_ENC_KEY,
      JSON.stringify({ host: row.ip, port, password, method: "aes-256-gcm" }),
    );
    const now = Date.now();
    // 端口、凭据、审计必须在同一个事务里：D1 batch 任一步失败整批回滚，
    // 否则会出现「node_port 已是新值、实际仍是旧凭据」的分歧，直到下次轮换才自愈。
    // 两个 EXISTS / destroyed_at 守卫保留：行被并发销毁时三件事都不生效。
    let results: unknown[];
    try {
      results = await db.batch([
        db
          .prepare(
            "UPDATE servers SET node_port = ?, updated_at = ? WHERE id = ? AND destroyed_at IS NULL",
          )
          .bind(port, now, row.id),
        db
          .prepare(
            "INSERT INTO credentials (server_id, key_version, iv, ciphertext, created_at) " +
              "SELECT ?, 1, ?, ?, ? WHERE EXISTS (SELECT 1 FROM servers WHERE id = ? AND destroyed_at IS NULL) " +
              "ON CONFLICT(server_id) DO UPDATE SET iv = excluded.iv, ciphertext = excluded.ciphertext, destroyed_at = NULL",
          )
          .bind(row.id, sealed.iv, sealed.ciphertext, now, row.id),
        db
          .prepare(
            "INSERT INTO audit_log (at, account_id, server_id, action, detail) " +
              "SELECT ?, ?, ?, 'server.rotated', ? " +
              "WHERE EXISTS (SELECT 1 FROM servers WHERE id = ? AND destroyed_at IS NULL)",
          )
          .bind(now, row.account_id, row.id, JSON.stringify({ port }), row.id),
      ]);
    } catch (error) {
      // 唯一索引兜底：同账户其它活着的服务器占着这个端口。
      const message = String((error as Error)?.message ?? error).toLowerCase();
      if (message.includes("unique constraint") && message.includes("node_port")) {
        return agentJson({ ok: false, reason: "port_taken" }, 409);
      }
      console.warn(`[servers] rotation_failed server=${row.id} error=${String(error)}`);
      return agentJson({ ok: false, reason: "rotation_failed" }, 500);
    }

    // changes = 0 说明行已销毁（并发销毁），此时 batch 里的凭据与审计也被守卫跳过。
    const changed = Number(
      (results[0] as { meta?: { changes?: number } } | undefined)?.meta?.changes ?? 0,
    );
    if (changed !== 1) {
      return agentJson({ ok: false, reason: "server_destroyed" }, 409);
    }
    return agentJson({ ok: true, port });
  }

  // active：进度阶段端口必须与期望值一致，否则是配置漂移；但**已经 active 的机器**
  // 端口不一致只可能是轮换后的旧报文竞态——忽略即可，绝不能因此销毁健康机器。
  if (typeof body.port === "number" && body.port !== row.node_port) {
    if (row.state === "active" || row.state === "healthy") {
      console.warn(
        `[servers] active_report_stale_port server=${row.id} reported=${body.port} current=${row.node_port}`,
      );
      return agentJson({ ok: true, ignored: true });
    }
    await destroyInstance(env, row, "port_mismatch", { failureStage: "active" });
    return agentJson({ ok: false, reason: "port_mismatch" }, 409);
  }

  // active 幂等：第一次已经落库、响应丢包后 agent 会补报。已 active 的机器直接确认，
  // 不能再走激活守卫（那会把 healthy 当成「没激活成功」并销毁）。
  if (
    row.destroyed_at === null &&
    (row.state === "active" || row.state === "healthy")
  ) {
    return agentJson({ ok: true, already_active: true });
  }

  const outcome = await activateServer(env, row, singboxVersion ?? row.singbox_version ?? "");
  if (!outcome.ok) {
    return agentJson({ ok: false, reason: outcome.reason }, outcome.status);
  }
  return agentJson({ ok: true });
}

/** `/v1/agent/cert` 请求体上限：一张 base64 CSR 只有几 KB，64 KB 足够且能挡住垃圾流量。 */
const AGENT_CERT_MAX_BODY_BYTES = 64 * 1024;

/**
 * POST /v1/agent/cert：enroll 之后的签发通道（到期续期、换根重签、本地证书丢失）。
 * Bearer `server_token`，只对未销毁的行签发。契约 §2。
 */
async function agentCert(request: Request, env: ServersEnv): Promise<Response> {
  if (!env.DB) return agentJson({ ok: false, reason: "unavailable" }, 503);

  const token = bearerToken(request);
  if (!token) return agentJson({ ok: false, reason: "missing_token" }, 401);
  const row = await serverByAgentToken(env.DB, token);
  if (!row) return agentJson({ ok: false, reason: "unknown_token" }, 401);
  if (row.destroyed_at !== null) {
    return agentJson({ ok: false, reason: "destroyed" }, 409);
  }

  // 与 enroll 重放同一口径：同一台 5 分钟最多 3 次，挡住拿长期令牌刷签发。
  if (!(await bumpRateLimit(env.DB, `agent-cert:${row.id}`, 3, 5 * 60_000))) {
    return agentJson({ ok: false, reason: "rate_limited" }, 429);
  }

  // 有 Content-Length 就先挡掉明显超限的请求，省得把大 body 读进来。
  const declaredLength = Number(request.headers.get("content-length") ?? "");
  if (Number.isFinite(declaredLength) && declaredLength > AGENT_CERT_MAX_BODY_BYTES) {
    return agentJson({ ok: false, reason: "invalid_json" }, 400);
  }

  let text: string;
  try {
    text = await request.text();
  } catch {
    return agentJson({ ok: false, reason: "invalid_json" }, 400);
  }
  if (new TextEncoder().encode(text).byteLength > AGENT_CERT_MAX_BODY_BYTES) {
    return agentJson({ ok: false, reason: "invalid_json" }, 400);
  }
  let body: unknown;
  try {
    body = JSON.parse(text);
  } catch {
    return agentJson({ ok: false, reason: "invalid_json" }, 400);
  }
  const csr = decodeCsr((body as { csr?: unknown } | null)?.csr);
  if (!csr) return agentJson({ ok: false, reason: "csr_invalid" }, 400);

  // 与 enroll 同一口径：IP 还没回填时向 DO 补查一次；仍为空就报错，别静默签一张只有 localhost 的证书。
  let host = row.ip;
  if ((!host || !row.ipv6) && env.DO_API_TOKEN && row.provider_id) {
    const droplet = await getDroplet(env.DO_API_TOKEN, row.provider_id);
    if (droplet.ok) {
      if (!host && droplet.value.ipv4) host = droplet.value.ipv4;
      if (droplet.value.ipv4 || droplet.value.ipv6) {
        await env.DB.prepare(
          "UPDATE servers SET ip = ?, ipv6 = COALESCE(?, ipv6), updated_at = ? WHERE id = ? AND destroyed_at IS NULL",
        )
          .bind(host, droplet.value.ipv6, Date.now(), row.id)
          .run();
      }
    }
  }
  if (!host) return agentJson({ ok: false, reason: "host_unavailable" }, 503);

  const outcome = await issueAgentCert(env, row, csr, host);
  if (!outcome.ok) return outcome.response;

  // 证书已经签出：落库失败只记日志，不能把可用证书扣下（节点会因为没有证书起不了 TLS）。
  await env.DB.prepare(
    "UPDATE servers SET cert_not_after = ?, updated_at = ? WHERE id = ? AND destroyed_at IS NULL",
  )
    .bind(outcome.cert.not_after, Date.now(), row.id)
    .run()
    .catch((error) =>
      console.warn(
        `[servers] cert_not_after_write_failed server=${row.id} error=${String(error)}`,
      ),
    );

  await recordCertIssued(env, row, outcome.cert);

  return agentJson({
    ok: true,
    cert_pem: outcome.cert.cert_pem,
    ca_pem: outcome.cert.ca_pem,
    not_after: outcome.cert.not_after,
  });
}

/** GET /v1/agent/desired-state：轮换与升级都从这里拉最新期望值（Bearer `server_token`）。 */
async function agentDesiredState(request: Request, env: ServersEnv): Promise<Response> {
  if (!env.DB) return agentJson({ ok: false, reason: "unavailable" }, 503);
  if (!env.CREDENTIAL_ENC_KEY) return agentJson({ ok: false, reason: "storage_unavailable" }, 503);
  const token = bearerToken(request);
  if (!token) return agentJson({ ok: false, reason: "missing_token" }, 401);
  const row = await serverByAgentToken(env.DB, token);
  if (!row) return agentJson({ ok: false, reason: "unknown_token" }, 401);
  if (row.destroyed_at !== null) {
    return agentJson({ ok: false, reason: "server_destroyed" }, 409);
  }

  const desiredBuild = singboxDesired(env);
  if (!desiredBuild.ok) return agentJson({ ok: false, reason: desiredBuild.reason }, 503);
  const singbox = desiredBuild.build;

  const sealed = await env.DB.prepare(
    "SELECT iv, ciphertext FROM credentials WHERE server_id = ? AND destroyed_at IS NULL",
  )
    .bind(row.id)
    .first<{ iv: string; ciphertext: string }>();
  if (!sealed) return agentJson({ ok: false, reason: "no_credentials" }, 409);
  const opened = await openSecret(env.CREDENTIAL_ENC_KEY, sealed);
  if (!opened) return agentJson({ ok: false, reason: "credential_corrupt" }, 500);
  const secret = JSON.parse(opened) as { port: number; password: string };

  return agentJson({
    server_id: row.id,
    desired: {
      port: secret.port,
      password: secret.password,
      control_port: row.control_port ?? AGENT_CONTROL_PORT,
      singbox,
    },
  });
}

/**
 * POST /v1/servers/{id}/agent-token：桌面端取这台节点的 agent 端点与一次性令牌。
 * 令牌用独立密钥签名，60 秒过期；jti 是一次性标识，由 agent 侧记账。
 */
async function agentToken(request: Request, env: ServersEnv, serverId: string): Promise<Response> {
  const identity = await authenticate(request, env);
  if (isResponse(identity)) return identity;
  if (!env.DB) return apiError("INTERNAL", "服务还没准备好", { retryable: true, status: 503 });
  if (!env.AGENT_TOKEN_SIGNING_JWK || !env.AGENT_TOKEN_KEY_ID) {
    // 服务端配置缺失，不是调用方的问题：按 503 归类，便于运维按「配置缺失」排查。
    return apiError("INTERNAL", "agent 令牌签名密钥未配置", {
      reason: "agent_key_missing",
      status: 503,
    });
  }

  const row = await loadServer(env.DB, identity.accountId, serverId);
  if (!row) return apiError("NOT_FOUND", "没有这台服务器");
  if (row.state !== "active" && row.state !== "healthy") {
    return apiError("PRECONDITION_FAILED", "这台服务器还没准备好", { reason: "not_ready" });
  }
  if (!row.ip || !row.cert_fingerprint) {
    // agent 还没登记过证书：桌面端拿不到可信任的指纹，不能发令牌。
    return apiError("PRECONDITION_FAILED", "这台服务器的 agent 还没登记", {
      reason: "agent_not_registered",
    });
  }

  const jti = randomId("jti_", 12);
  const exp = Math.floor((Date.now() + AGENT_TOKEN_TTL_MS) / 1000);
  const token = await signAgentToken(env.AGENT_TOKEN_SIGNING_JWK, {
    server_id: row.id,
    jti,
    exp,
  });
  await env.DB.prepare(
    "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'agent.token_issued', ?)",
  )
    .bind(Date.now(), row.account_id, row.id, JSON.stringify({ jti, exp }))
    .run()
    .catch((error) =>
      console.warn(
        `[servers] audit_failed action=agent.token_issued server=${row.id} error=${String(error)}`,
      ),
    );

  return json(
    {
      // 完整 URL：agent 的 MCP 挂在 /mcp，客户端直接用，不要自行拼接路径。
      endpoint: `https://${row.ip}:${row.control_port ?? AGENT_CONTROL_PORT}/mcp`,
      cert_fingerprint: row.cert_fingerprint,
      // 桌面端优先用 CA 建立信任；没有 CA 时才退回指纹 pin。
      ca_pem: row.ca_pem ?? null,
      token,
      key_id: env.AGENT_TOKEN_KEY_ID,
    },
    200,
    { "cache-control": "no-store" },
  );
}

/**
 * 建机中的服务器（booting / installing / verifying）每次列表/详情顺手做两件事：
 * 1. 建机响应（202）里没有 IP —— DO 是异步分配，这里补上，否则凭据里的 host 一直是 null。
 * 2. 超过 enrollment 有效期仍卡在这三个阶段的机器直接销毁。没有 Cron 时这是唯一的兜底入口，
 *    否则装失败的机器会一直计费、界面上还看不到原因。
 */
async function refreshBooting(env: ServersEnv, rows: ServerRow[]): Promise<void> {
  if (!env.DB || !env.DO_API_TOKEN) return;
  for (const row of rows) {
    if (row.state === "destroyed" || row.state === "error") continue;

    // booting / installing / verifying 都可能卡住：只要过了 enrollment 有效期就按超时清理。
    const expired =
      PROGRESS_STATES.includes(row.state) &&
      row.enrollment_expires_at !== null &&
      row.enrollment_expires_at < Date.now();
    if (expired) {
      // 先记住阶段：销毁会改状态，不能拿改过的值写 failure_stage。
      const stage = row.state;
      const reason = stageTimeoutReason(stage, row.enrollment_used_at);
      await destroyInstance(env, row, reason, { failureStage: stage });
      row.state = "destroyed";
      row.destroyed_at = Date.now();
      // 行是查询快照、不会回读：失败码在这里补上，否则这一次响应只说「已销毁」不说原因。
      row.failure_code = reason;
      row.failure_stage = stage;
      continue;
    }

    // 建机响应里没有 IP（DO 异步分配），active 之前要补；v6 同理。
    // 只对进度中的行补：active 存量行缺 v6 不该让每次列表都打一次 DO。
    if (!PROGRESS_STATES.includes(row.state) || (row.ip && row.ipv6) || !row.provider_id) continue;
    const hostMissingBeforeLookup = !row.ip;
    const droplet = await getDroplet(env.DO_API_TOKEN, row.provider_id);
    if (!droplet.ok || (!droplet.value.ipv4 && !droplet.value.ipv6)) continue;
    if (!row.ip && droplet.value.ipv4) row.ip = droplet.value.ipv4;
    // 有地址说明机器已经在跑，接下来就是装服务端（cloud-init 下载 agent →
    // agent 装 sing-box）。让 installing 覆盖这一段，否则界面会一直停在
    // 「等待开机」，真正的安装过程反而看不见。
    // 状态迁移只由「ip 原本为空」触发：单纯补 v6 不改变建机进度。
    const advanced = hostMissingBeforeLookup && row.state === "booting";
    if (advanced) {
      row.state = "installing";
      row.installing_at = Date.now();
    }
    await env.DB.prepare(
      "UPDATE servers SET ip = ?, ipv6 = COALESCE(?, ipv6), updated_at = ?, " +
        "state = CASE WHEN ? = 1 AND state = 'booting' THEN 'installing' ELSE state END, " +
        "installing_at = CASE WHEN ? = 1 AND state = 'booting' THEN ? ELSE installing_at END " +
        "WHERE id = ? AND destroyed_at IS NULL",
    )
      .bind(
        row.ip,
        droplet.value.ipv6,
        Date.now(),
        advanced ? 1 : 0,
        advanced ? 1 : 0,
        row.installing_at ?? Date.now(),
        row.id,
      )
      .run();
  }
}

/** 单页扫描条数、单轮销毁上限与最多扫几页：最老的先修，失败的行不会把后面的挡住。 */
const ENROLL_REAP_SCAN = 50;
const ENROLL_REAP_BATCH = 10;
const ENROLL_REAP_PAGES = 10;
/** 结算兜底：enroll 已消费 token 之后仍未写 charge 流水，超过这个时间视为结算进程已死。 */
const SETTLE_SWEEP_AFTER_MS = 10 * 60 * 1000;
const SETTLE_SWEEP_BATCH = 10;

/**
 * 结算兜底（§4.14）：at_ready 订单已经消费 enrollment token，但没有 charge 流水，
 * 服务器还停在 booting / installing / verifying。正常结算在同一请求里完成；
 * 超过 10 分钟说明 Worker 中途死掉，按「结算失败」同一处置收尾，避免永久占着实例。
 */
export async function sweepUnsettledSettlements(
  env: ServersEnv,
  now = Date.now(),
): Promise<number> {
  if (!env.DB) return 0;
  const db = env.DB;
  const rows = await db
    .prepare(
      "SELECT s.* FROM servers s JOIN orders o ON o.id = s.order_id " +
        "WHERE o.charge_mode = 'at_ready' AND o.state = 'provisioning' " +
        "AND s.destroyed_at IS NULL AND s.state IN ('booting', 'installing', 'verifying') " +
        "AND s.enrollment_used_at IS NOT NULL AND s.enrollment_used_at < ? " +
        "AND NOT EXISTS (SELECT 1 FROM wallet_ledger w " +
        "WHERE w.ref_type = 'order' AND w.ref_id = o.id AND w.kind = 'charge') " +
        "ORDER BY s.enrollment_used_at ASC LIMIT ?",
    )
    .bind(now - SETTLE_SWEEP_AFTER_MS, SETTLE_SWEEP_BATCH)
    .all<ServerRow>();

  let reaped = 0;
  for (const row of rows.results ?? []) {
    // 扫描到处理之间可能已经结算或销毁：以库里的最新状态为准。
    const fresh = await db
      .prepare("SELECT * FROM servers WHERE id = ? AND account_id = ?")
      .bind(row.id, row.account_id)
      .first<ServerRow>();
    if (!fresh || fresh.destroyed_at != null || !PROGRESS_STATES.includes(fresh.state)) {
      continue;
    }
    const charged = await db
      .prepare(
        "SELECT id FROM wallet_ledger WHERE ref_type = 'order' AND ref_id = ? AND kind = 'charge'",
      )
      .bind(fresh.order_id)
      .first<{ id: string }>();
    if (charged) continue;
    const claimed = await failSettlement(env, fresh, "settle_insufficient");
    if (claimed) reaped += 1;
  }
  return reaped;
}

/**
 * 计费 Cron 的兜底（2026-11-18）：enrollment 过期仍停在 booting / installing / verifying 的机器，
 * 用户可能已经关掉 App，list/get 永远不会再触发 `refreshBooting`——它们会一直计费，DO 那边也一直计费。
 * 这里按「没建成」销毁：关单 + 退已扣的钱（destroyInstance 负责）。
 *
 * 不看 `enrollment_used_at`：已回传 enroll 但在 activate 前进程死掉的机器同样永远 booting，
 * 而且正是 consume token 之后最容易出的形态。`used_at` 只用来区分失败原因——
 * 从没回传过是 `enrollment_timeout`，回传过但没激活是 `activate_stalled`。
 *
 * 按 `(enrollment_expires_at, id)` 游标分页扫：销毁失败的行不占销毁名额，
 * 也不会像「单次 LIMIT 50」那样把后面的行挡在窗口外。
 */
export async function sweepExpiredEnrollments(env: ServersEnv): Promise<number> {
  if (!env.DB) return 0;
  const db = env.DB;
  const now = Date.now();

  let destroyed = 0;
  let cursorExpires = -1;
  let cursorId = "";
  for (let page = 0; page < ENROLL_REAP_PAGES && destroyed < ENROLL_REAP_BATCH; page += 1) {
    const rows = await db
      .prepare(
        "SELECT * FROM servers WHERE state IN ('booting', 'installing', 'verifying') " +
          "AND enrollment_expires_at IS NOT NULL AND enrollment_expires_at < ? " +
          "AND destroyed_at IS NULL " +
          "AND (enrollment_expires_at > ? OR (enrollment_expires_at = ? AND id > ?)) " +
          "ORDER BY enrollment_expires_at ASC, id ASC LIMIT ?",
      )
      .bind(now, cursorExpires, cursorExpires, cursorId, ENROLL_REAP_SCAN)
      .all<ServerRow>();
    const pageRows = rows.results ?? [];
    if (pageRows.length === 0) break;

    for (const row of pageRows) {
      if (destroyed >= ENROLL_REAP_BATCH) break;
      // 扫描到处理之间可能已被别处销毁或刚回传：以库里的最新行为准。
      const fresh = await db
        .prepare("SELECT * FROM servers WHERE id = ? AND account_id = ?")
        .bind(row.id, row.account_id)
        .first<ServerRow>();
      if (
        !fresh ||
        !PROGRESS_STATES.includes(fresh.state) ||
        fresh.destroyed_at != null ||
        fresh.enrollment_expires_at == null ||
        Number(fresh.enrollment_expires_at) >= now
      ) {
        continue;
      }

      // 先记住阶段：销毁会改状态，不能拿改过的值写 failure_stage。
      const stage = fresh.state;
      const reason = stageTimeoutReason(stage, fresh.enrollment_used_at);
      const outcome = await destroyInstance(env, fresh, reason, { failureStage: stage });
      if (!outcome.ok) {
        console.error(
          `[billing] enroll_reap_failed server=${fresh.id} reason=${outcome.reason}`,
        );
        continue;
      }
      destroyed += 1;
      await db
        .prepare(
          `INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, 'provision.${reason}', ?)`,
        )
        .bind(
          now,
          fresh.account_id,
          fresh.id,
          JSON.stringify({
            enrollment_expires_at: fresh.enrollment_expires_at,
            enrollment_used_at: fresh.enrollment_used_at,
          }),
        )
        .run()
        // 机器已销毁、钱已退：审计写不进去不能反过来让本轮失败。
        .catch(() => {});
    }

    const last = pageRows[pageRows.length - 1];
    cursorExpires = Number(last.enrollment_expires_at ?? 0);
    cursorId = last.id;
    if (pageRows.length < ENROLL_REAP_SCAN) break;
  }
  return destroyed;
}

async function listServers(request: Request, env: ServersEnv): Promise<Response> {
  const identity = await authenticate(request, env);
  if (isResponse(identity)) return identity;
  if (!env.DB) return apiError("INTERNAL", "服务还没准备好", { retryable: true, status: 503 });

  const result = await env.DB.prepare(
    "SELECT s.*, o.charge_mode AS charge_mode FROM servers s LEFT JOIN orders o ON o.id = s.order_id " +
      "WHERE s.account_id = ? AND (s.state != 'destroyed' OR " +
      "(s.state = 'destroyed' AND s.failure_code IN ('billing_unpaid', 'traffic_overage') AND s.dismissed_at IS NULL)) " +
      "ORDER BY s.created_at DESC",
  )
    .bind(identity.accountId)
    .all<ServerRow>();
  const rows = result.results ?? [];
  await refreshBooting(env, rows);
  const money = await serverMoney(env.DB, identity.accountId);
  const now = Date.now();
  const traffic = await trafficFieldsFor(env.DB, identity.accountId, rows, now);
  // 账号级池子与扣费同源（accountTotals）：列表里看不到的已销毁 / 已 dismiss 机器也计入。
  const pool = await accountTotals(env.DB, identity.accountId, cycleIdOf(now), now);
  return json({
    servers: rows.map((row, index) => serverView(row, traffic[index], money.get(row.id))),
    traffic_pool: { used_bytes: pool.used, limit_bytes: pool.released },
  });
}

async function getServer(request: Request, env: ServersEnv, serverId: string): Promise<Response> {
  const identity = await authenticate(request, env);
  if (isResponse(identity)) return identity;
  if (!env.DB) return apiError("INTERNAL", "服务还没准备好", { retryable: true, status: 503 });

  const row = await loadServer(env.DB, identity.accountId, serverId);
  if (!row) return apiError("NOT_FOUND", "没有这台服务器");
  await refreshBooting(env, [row]);
  const money = await serverMoney(env.DB, identity.accountId);
  const traffic = await trafficFieldsFor(env.DB, identity.accountId, [row], Date.now());
  return json(serverView(row, traffic[0], money.get(row.id)));
}

/** 创建记录时间线（my-server-events.md §2.2 / commands.md §7.31）。 */
type MyServerEventCode =
  | "order.confirmed"
  | "machine.created"
  | "install.started"
  | "verify.started"
  | "activated"
  | "create.failed"
  | "install.failed"
  | "check.failed"
  | "settle.failed"
  | "destroyed"
  | "port.changed"
  | "agent.rejoined"
  | "refunded"
  | "refund.pending";

interface MyServerEvent {
  at: number;
  code: MyServerEventCode;
  count?: number;
  version?: string;
  amount_cents?: number;
  reason?: string;
}

interface AuditRow {
  id: number;
  at: number;
  action: string;
  detail: string | null;
}

const EVENT_LIMIT = 50;
const EVENT_AUDIT_FETCH = 51;
const EVENT_FOLD_MS = 10 * 60 * 1000;

/** `server.destroy` 的 reason 白名单：未知值不下发，按通用句渲染（§3.3）。 */
const DESTROY_REASON_WHITELIST = new Set([
  "user",
  "billing_unpaid",
  "traffic_overage",
  "enrollment_expired",
  "activation_lost",
  "activate_failed",
  "agent_enroll_failed",
  "port_mismatch",
  "install_failed",
  "agent_install_failed",
  "verify_failed",
  "service_inactive",
]);

function auditDetail(raw: string | null): Record<string, unknown> {
  if (!raw) return {};
  try {
    const value = JSON.parse(raw) as unknown;
    return value !== null && typeof value === "object" && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : {};
  } catch {
    // `provision.failed` 的 detail 是纯文本：解析失败就按「没有可出网字段」处理。
    return {};
  }
}

/**
 * 时间线动作白名单：唯一来源。
 *
 * 既供 `eventCodeFor` 映射，也直接派生 SQL 的 `action IN (…)`——否则
 * `billing.failed` / `enroll.*_lost` 这些带 server_id 的运维动作会挤占 51 行窗口，
 * 把 `machine.created` / `enroll.ok` / `destroyed` 挤出时间线。
 * `agent.report.failed` / `enroll.rejected` 的最终 code 还要看 `failed_stage`。
 */
const TIMELINE_ACTION_CODES: Record<string, MyServerEventCode> = {
  "provision.created": "machine.created",
  "enroll.ok": "activated",
  "settle.ok": "activated",
  "agent.install_failed": "install.failed",
  "agent.report.failed": "check.failed",
  "enroll.rejected": "check.failed",
  "provision.failed": "create.failed",
  "settle_insufficient": "settle.failed",
  "server.destroy": "destroyed",
  "server.rotated": "port.changed",
  "agent.re_enrolled": "agent.rejoined",
  "provision.refunded": "refunded",
  "provision.refund_failed": "refund.pending",
};

const TIMELINE_ACTIONS = Object.keys(TIMELINE_ACTION_CODES);

function eventCodeFor(
  action: string,
  detail: Record<string, unknown>,
): MyServerEventCode | null {
  const code = TIMELINE_ACTION_CODES[action];
  if (!code) return null;
  if (action === "agent.report.failed" || action === "enroll.rejected") {
    return detail.failed_stage === "installing" ? "install.failed" : code;
  }
  return code;
}

/** 只把白名单字段搬出网；`detail` 原文、provider_id、端口、错误文本一律丢弃。 */
function auditEvent(row: AuditRow, hasEnrollOk: boolean): MyServerEvent | null {
  // 「已开通」三源只出一条：有 enroll.ok 时 settle.ok 不再重复。
  if (row.action === "settle.ok" && hasEnrollOk) return null;
  const detail = auditDetail(row.detail);
  const code = eventCodeFor(row.action, detail);
  if (!code) return null;

  const event: MyServerEvent = { at: Number(row.at), code };
  if (
    code === "activated" &&
    row.action === "enroll.ok" &&
    typeof detail.version === "string" &&
    detail.version !== ""
  ) {
    event.version = detail.version;
  }
  if (
    (code === "refunded" || code === "refund.pending") &&
    typeof detail.amount_cents === "number"
  ) {
    event.amount_cents = detail.amount_cents;
  }
  if (
    code === "destroyed" &&
    typeof detail.reason === "string" &&
    DESTROY_REASON_WHITELIST.has(detail.reason)
  ) {
    event.reason = detail.reason;
  }
  return event;
}

function milestone(
  at: number | null | undefined,
  code: MyServerEventCode,
): MyServerEvent | null {
  return typeof at === "number" && Number.isFinite(at) ? { at, code } : null;
}

/** 相邻同 `code` 且间隔 ≤10 分钟折叠：保留较晚那条的 `at`，`count` 记次数。 */
function foldEvents(events: MyServerEvent[]): MyServerEvent[] {
  const folded: MyServerEvent[] = [];
  for (const event of events) {
    const last = folded[folded.length - 1];
    if (last && last.code === event.code && last.at - event.at <= EVENT_FOLD_MS) {
      last.count = (last.count ?? 1) + (event.count ?? 1);
    } else {
      folded.push({ ...event });
    }
  }
  return folded;
}

async function events(request: Request, env: ServersEnv, serverId: string): Promise<Response> {
  const identity = await authenticate(request, env);
  if (isResponse(identity)) return identity;
  if (!env.DB) return apiError("INTERNAL", "服务还没准备好", { retryable: true, status: 503 });

  // 归属校验与 getServer 一致：别人的与不存在的一律 404，不泄露是否存在。
  const row = await loadServer(env.DB, identity.accountId, serverId);
  if (!row) return apiError("NOT_FOUND", "没有这台服务器");

  // 归属已由 loadServer 校验；这里只按 server_id 查：账户合并（merge）不迁移
  // audit_log，再带旧的 account_id 会把合并前的历史全部过滤掉。
  // 动作白名单从映射表派生，运维动作不占 51 行窗口。
  const placeholders = TIMELINE_ACTIONS.map(() => "?").join(", ");
  const result = await env.DB.prepare(
    "SELECT id, at, action, detail FROM audit_log " +
      `WHERE server_id = ? AND action IN (${placeholders}) ORDER BY at DESC, id DESC LIMIT ?`,
  )
    .bind(serverId, ...TIMELINE_ACTIONS, EVENT_AUDIT_FETCH)
    .all<AuditRow>();
  const audit = result.results ?? [];
  const hasEnrollOk = audit.some((item) => item.action === "enroll.ok");
  const hasActivationAudit = audit.some(
    (item) => item.action === "enroll.ok" || item.action === "settle.ok",
  );

  const combined: MyServerEvent[] = [];
  for (const item of audit) {
    const event = auditEvent(item, hasEnrollOk);
    if (event) combined.push(event);
  }
  const milestones = [
    milestone(row.created_at, "order.confirmed"),
    milestone(row.installing_at, "install.started"),
    milestone(row.verifying_at, "verify.started"),
    hasActivationAudit ? null : milestone(row.ready_at, "activated"),
  ];
  for (const item of milestones) {
    if (item) combined.push(item);
  }

  combined.sort((left, right) => right.at - left.at);
  const folded = foldEvents(combined);
  // SQL 拿满 51 行也可能还有更早的：截断与否不能只看折叠后的条数。
  const hasMore = folded.length > EVENT_LIMIT || audit.length >= EVENT_AUDIT_FETCH;
  return json({
    events: folded.slice(0, EVENT_LIMIT),
    has_more: hasMore,
  });
}

/** 名字按 Unicode 码点计长：中文与单个 emoji 都算 1。 */
const NAME_MIN_CODE_POINTS = 1;
const NAME_MAX_CODE_POINTS = 24;
/** PATCH /v1/servers/{id} { name }：只能改自己的，允许重名。 */
async function rename(request: Request, env: ServersEnv, serverId: string): Promise<Response> {
  const identity = await authenticate(request, env);
  if (isResponse(identity)) return identity;
  if (!env.DB) return apiError("INTERNAL", "服务还没准备好", { retryable: true, status: 503 });

  let body: { name?: unknown };
  try {
    body = (await request.json()) as typeof body;
  } catch {
    return apiError("PRECONDITION_FAILED", "请求体不是合法 JSON");
  }
  const raw = typeof body.name === "string" ? body.name.trim() : "";
  const length = [...raw].length;
  if (length < NAME_MIN_CODE_POINTS || length > NAME_MAX_CODE_POINTS) {
    return apiError("INVALID_ARGUMENT", "名字需要 1–24 个字符", {
      reason: "invalid_name",
      details: {
        min_length: NAME_MIN_CODE_POINTS,
        max_length: NAME_MAX_CODE_POINTS,
      },
    });
  }

  // 按 account_id 过滤：别人的服务器与不存在一律 404，不泄露是否真的存在。
  const row = await loadServer(env.DB, identity.accountId, serverId);
  if (!row) return apiError("NOT_FOUND", "没有这台服务器");

  // 与销毁并发时要按最新状态判断：销毁中/已销毁的机器不能再改名（会发出误导的 renamed 事件）。
  const updated = await env.DB.prepare(
    "UPDATE servers SET name = ?, updated_at = ? WHERE id = ? AND account_id = ? " +
      "AND destroyed_at IS NULL AND state NOT IN ('destroying', 'destroyed')",
  )
    .bind(raw, Date.now(), serverId, identity.accountId)
    .run();
  if (Number((updated as { meta?: { changes?: number } }).meta?.changes ?? 0) !== 1) {
    return apiError("NOT_FOUND", "没有这台服务器");
  }
  row.name = raw;

  const money = await serverMoney(env.DB, identity.accountId);
  const traffic = await trafficFieldsFor(env.DB, identity.accountId, [row], Date.now());
  return json(serverView(row, traffic[0], money.get(row.id)));
}

/** 用户侧不允许销毁的四态（`provisioning-lockout.md` §3）：系统收尾路径不受此限。 */
const PROVISIONING_STATES = ["creating", "booting", "installing", "verifying"];

async function destroy(request: Request, env: ServersEnv, serverId: string): Promise<Response> {
  const identity = await authenticate(request, env);
  if (isResponse(identity)) return identity;
  if (!env.DB) return apiError("INTERNAL", "服务还没准备好", { retryable: true, status: 503 });
  const db = env.DB;

  // 先读行只为拿后续销毁要用的字段；「能不能销毁」由下面那条条件 UPDATE 判定。
  // 先读后写会在并发下读成 active、写的时候已经是 verifying，所以判断和写必须同一条语句。
  const row = await loadServer(db, identity.accountId, serverId);
  if (!row) return apiError("NOT_FOUND", "没有这台服务器");

  // 创建中（creating/booting/installing/verifying）不允许用户销毁：创建过程自己会收敛到成功或失败，
  // 人工介入只会制造「删了又被补建回来」。系统路径直接调 destroyInstance，不受这条守卫影响。
  const claimed = await db
    .prepare(
      "UPDATE servers SET state = 'destroying', updated_at = ? " +
        "WHERE id = ? AND account_id = ? AND destroyed_at IS NULL " +
        "AND state NOT IN ('creating', 'booting', 'installing', 'verifying')",
    )
    .bind(Date.now(), row.id, identity.accountId)
    .run();
  const claimedOne = Number((claimed as { meta?: { changes?: number } }).meta?.changes ?? 0) === 1;

  // 没抢到：判断瞬间行可能已经被 sweep 改成 destroyed / error，按最新状态回答。
  // 抢到了就不再按旧快照判创建中——UPDATE 成功本身就证明它当时不在那四态里。
  let target = row;
  if (!claimedOne) {
    const fresh = await loadServer(db, identity.accountId, serverId);
    if (!fresh) return apiError("NOT_FOUND", "没有这台服务器");
    if (fresh.state === "destroyed") {
      // 上一次销毁可能停在「防火墙没删掉」：行已经 destroyed，这里是唯一的重试入口。
      // 补删失败也不影响 204——用户要的是「这台机器没了」，多一条规则不该变成报错。
      if (fresh.firewall_id) {
        const surviving = await removeServerFirewall(env, fresh.id, fresh.firewall_id, null);
        if (!surviving) {
          await env.DB.prepare("UPDATE servers SET firewall_id = ?, updated_at = ? WHERE id = ?")
            .bind(null, Date.now(), fresh.id)
            .run()
            .catch(() => {});
        }
      }
      return new Response(null, { status: 204 });
    }
    if (PROVISIONING_STATES.includes(String(fresh.state))) {
      return apiError("PRECONDITION_FAILED", "服务器还在创建中，暂时不能销毁", {
        status: 409,
        retryable: false,
        reason: "server_provisioning",
        details: { state: fresh.state },
      });
    }
    target = fresh;
  }

  const outcome = await destroyInstance(env, target, "user", {
    // 失败态（error）的用户销毁要连带关单：否则订单停在 paid，补建扫描会把这台重新建出来。
    // 读到的旧状态是创建中、但抢到了 UPDATE 时，说明它在两步之间落到了 error（否则不会放行），
    // 同样要关单；订单已经 ready 的话这条守卫自然不命中。
    closeOrderOnUser:
      target.state === "error" || PROVISIONING_STATES.includes(String(row.state)),
  });
  if (!outcome.ok) {
    // 远端没删掉：状态还原，机器继续可见、可以重试。
    await env.DB.prepare("UPDATE servers SET state = ?, updated_at = ? WHERE id = ?")
      .bind(target.state === "destroying" ? "active" : target.state, Date.now(), target.id)
      .run();
    return apiError("UPSTREAM_ERROR", "暂时删不掉这台服务器，它还在运行，稍后再试", {
      retryable: outcome.retryable,
      status: outcome.retryable ? 502 : 500,
      reason: outcome.reason,
    });
  }
  return new Response(null, { status: 204 });
}

/**
 * 计费窗口内扣不动（余额不足）：停机销毁，没有宽限、不可恢复。
 *
 * 由每小时 Cron 与流量超支路径触发。销毁失败（DO 暂时删不掉）返回 `false`，
 * 状态由 `destroyInstance` 还原，下一轮 Cron 继续试；返回 `true` 表示机器已经不在。
 * `reason` 决定墓碑文案：按天续费扣不动是 `billing_unpaid`，流量超支是 `traffic_overage`。
 */
export async function destroyUnpaidServer(
  env: ServersEnv,
  serverId: string,
  accountId: string,
  reason: "billing_unpaid" | "traffic_overage" = "billing_unpaid",
): Promise<boolean> {
  if (!env.DB) return false;
  const row = await loadServer(env.DB, accountId, serverId);
  if (!row) return true;
  if (row.state === "destroyed") return true;
  const outcome = await destroyInstance(env, row, reason);
  return outcome.ok;
}

/**
 * 计费 Cron 补完「建机阶段卡在 destroying」的行（`billing_state='pending'`）。
 *
 * 这类行从没扣过费，不存在退款口径的选择题，所以可以直接补完销毁；`destroyInstance`
 * 本身幂等（DO 404 按成功处理、退款键唯一）。删远端失败时行留在 `destroying`
 * 而不是还原成 active，下一轮 Cron 继续重试。
 *
 * 三态返回：`destroyed` = 本轮真的补完了；`skipped` = 行已被别的路径收尾（不计入
 * 报告、不告警）；`failed` = 这次没删成，下一轮再来。
 */
export type StuckDestroyOutcome = "destroyed" | "skipped" | "failed";

export async function destroyStuckServer(
  env: ServersEnv,
  serverId: string,
  accountId: string,
): Promise<StuckDestroyOutcome> {
  if (!env.DB) return "failed";
  const row = await loadServer(env.DB, accountId, serverId);
  // 行已经没了或已被别的路径收尾：没有可做的事，也不算失败。
  if (!row || row.state === "destroyed") return "skipped";
  // 只处理仍是 destroying 的行：夹在中间被谁改成别的状态时不动它。
  if (row.state !== "destroying") return "skipped";
  const outcome = await destroyInstance(env, row, "destroy_stuck", {
    restoreOnFailure: "destroying",
    orderFailureStage: "creating",
  });
  return outcome.ok ? "destroyed" : "failed";
}

async function credentials(request: Request, env: ServersEnv, serverId: string): Promise<Response> {
  const identity = await authenticate(request, env);
  if (isResponse(identity)) return identity;
  if (!env.DB) return apiError("INTERNAL", "服务还没准备好", { retryable: true, status: 503 });
  if (!env.CREDENTIAL_SIGNING_JWK || !env.CREDENTIAL_ENC_KEY) {
    return apiError("INTERNAL", "控制面还没配置凭据签名", { reason: "credential_key_missing" });
  }

  const row = await loadServer(env.DB, identity.accountId, serverId);
  if (!row) return apiError("NOT_FOUND", "没有这台服务器");
  if (row.state !== "active" && row.state !== "healthy") {
    return apiError("PRECONDITION_FAILED", "这台服务器还没准备好", { reason: "not_ready" });
  }

  const sealed = await env.DB.prepare(
    "SELECT iv, ciphertext FROM credentials WHERE server_id = ? AND destroyed_at IS NULL",
  )
    .bind(row.id)
    .first<{ iv: string; ciphertext: string }>();
  if (!sealed) return apiError("PRECONDITION_FAILED", "这台服务器没有可用凭据", { reason: "no_credentials" });

  const opened = await openSecret(env.CREDENTIAL_ENC_KEY, sealed);
  if (!opened) return apiError("INTERNAL", "凭据读取失败", { reason: "credential_corrupt" });
  const secret = JSON.parse(opened) as { host: string; port: number; password: string; method: string };

  const issuedAt = Date.now();
  const payload = JSON.stringify({
    server_id: row.id,
    node_id: row.node_id,
    host: secret.host ?? row.ip,
    port: secret.port,
    method: secret.method,
    password: secret.password,
    issued_at: new Date(issuedAt).toISOString(),
    expires_at: new Date(issuedAt + CREDENTIAL_TTL_MS).toISOString(),
  });
  // key_id 是发给客户端的验签索引：拿错密钥签出去，客户端会直接拒收。
  // 每个环境在 wrangler 里配自己的 key_id；缺了就拒绝签发，不回退到任何默认值。
  const keyId = env.CREDENTIAL_KEY_ID;
  if (!keyId) {
    return apiError("INTERNAL", "凭据签名密钥未配置", { reason: "credential_key_missing" });
  }

  const signature = await signDetached(env.CREDENTIAL_SIGNING_JWK, payload);

  return json({ payload, signature, key_id: keyId });
}

/**
 * POST /v1/servers/{id}/dismiss：用户忽略「余额不足停机」留下的墓碑行。
 *
 * 只对 `state = 'destroyed'` 且原因是 `billing_unpaid` / `traffic_overage` 的行生效；
 * 重复调用幂等。手动销毁的行不会出现在列表里，也不该有忽略入口。
 */
async function dismiss(request: Request, env: ServersEnv, serverId: string): Promise<Response> {
  const identity = await authenticate(request, env);
  if (isResponse(identity)) return identity;
  if (!env.DB) return apiError("INTERNAL", "服务还没准备好", { retryable: true, status: 503 });

  const row = await loadServer(env.DB, identity.accountId, serverId);
  if (
    !row ||
    row.state !== "destroyed" ||
    (row.failure_code !== "billing_unpaid" && row.failure_code !== "traffic_overage")
  ) {
    return apiError("NOT_FOUND", "没有这台服务器");
  }
  if (row.dismissed_at == null) {
    const now = Date.now();
    await env.DB.prepare(
      "UPDATE servers SET dismissed_at = ?, updated_at = ? WHERE id = ? AND account_id = ?",
    )
      .bind(now, now, serverId, identity.accountId)
      .run();
  }
  return new Response(null, { status: 204 });
}

export async function handleServers(request: Request, env: ServersEnv): Promise<Response | null> {
  const url = new URL(request.url);
  const parts = url.pathname.split("/").filter(Boolean);
  const post = request.method === "POST";

  if (parts[0] === "v1" && parts[1] === "enroll" && parts.length === 3 && post) {
    return enroll(request, env, parts[2]);
  }
  if (parts[0] === "v1" && parts[1] === "agent" && parts.length === 3) {
    if (parts[2] === "enroll" && post) return agentEnroll(request, env);
    if (parts[2] === "cert" && post) return agentCert(request, env);
    if (parts[2] === "fail" && post) return agentFail(request, env);
    if (parts[2] === "report" && post) return agentReport(request, env);
    if (parts[2] === "desired-state" && request.method === "GET") {
      return agentDesiredState(request, env);
    }
    return null;
  }
  if (parts[0] !== "v1" || parts[1] !== "servers") return null;

  if (parts.length === 2 && request.method === "GET") return listServers(request, env);
  if (parts.length === 3 && request.method === "GET") return getServer(request, env, parts[2]);
  if (parts.length === 4 && request.method === "GET" && parts[3] === "events") {
    return events(request, env, parts[2]);
  }
  if (parts.length === 3 && request.method === "PATCH") return rename(request, env, parts[2]);
  if (parts.length === 4 && post) {
    if (parts[3] === "destroy") return destroy(request, env, parts[2]);
    if (parts[3] === "dismiss") return dismiss(request, env, parts[2]);
    if (parts[3] === "credentials") return credentials(request, env, parts[2]);
    if (parts[3] === "agent-token") return agentToken(request, env, parts[2]);
    if (parts[3] === "rebuild") {
      return apiError("PRECONDITION_FAILED", "重建还没接入", {
        reason: "rebuild_not_supported",
      });
    }
  }
  return null;
}
