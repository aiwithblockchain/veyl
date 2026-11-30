// 云上对账：DO 账号专供 Veyl，一个只读 token（droplet:read）。
// 响应体绝不透出给页面：出错只回稳定 code，页面用固定文案。

const DO_API = "https://api.digitalocean.com/v2";
const TIMEOUT_MS = 8_000;
const PAGE_SIZE = 200;
/** 翻页上限：再多就不是账号异常，而是接口出了问题。 */
const MAX_PAGES = 10;

export type CloudErrorCode = "timeout" | "upstream_error" | "bad_response";

export type CloudOutcome<T> = { ok: true; value: T } | { ok: false; code: CloudErrorCode };

export interface CloudDroplet {
  provider_id: string;
  name: string;
  ip: string;
  tags: string[];
  created_at: string;
}

interface DoV4 {
  ip_address?: unknown;
  type?: unknown;
}

interface DoDroplet {
  id?: unknown;
  name?: unknown;
  tags?: unknown;
  created_at?: unknown;
  networks?: { v4?: DoV4[] };
}

type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

/** droplet 的 id 是数字、库里的 provider_id 是字符串，这里统一成字符串。 */
export function parseDroplet(raw: DoDroplet): CloudDroplet | null {
  const id = raw.id;
  if (typeof id !== "number" && typeof id !== "string") return null;
  const v4: DoV4[] = Array.isArray(raw.networks?.v4) ? (raw.networks?.v4 ?? []) : [];
  const publicV4 = v4.find((entry) => entry && entry.type === "public");
  return {
    provider_id: String(id),
    name: typeof raw.name === "string" ? raw.name : "",
    ip:
      publicV4 && typeof publicV4.ip_address === "string" ? publicV4.ip_address : "",
    tags: Array.isArray(raw.tags)
      ? raw.tags.filter((tag): tag is string => typeof tag === "string")
      : [],
    created_at: typeof raw.created_at === "string" ? raw.created_at : "",
  };
}

async function getJson(
  token: string,
  url: string,
  fetchImpl: FetchLike,
): Promise<CloudOutcome<unknown>> {
  const controller = typeof AbortController === "function" ? new AbortController() : null;
  let timedOut = false;
  const timer = setTimeout(() => {
    timedOut = true;
    if (controller) controller.abort();
  }, TIMEOUT_MS);
  try {
    const response = await fetchImpl(url, {
      headers: { authorization: `Bearer ${token}`, accept: "application/json" },
      ...(controller ? { signal: controller.signal } : {}),
    });
    if (response.status !== 200) return { ok: false, code: "upstream_error" };
    try {
      return { ok: true, value: (await response.json()) as unknown };
    } catch {
      return { ok: false, code: "bad_response" };
    }
  } catch {
    return { ok: false, code: timedOut ? "timeout" : "upstream_error" };
  } finally {
    clearTimeout(timer);
  }
}

export async function countDroplets(
  token: string,
  fetchImpl: FetchLike = fetch,
): Promise<CloudOutcome<{ total: number }>> {
  const result = await getJson(token, `${DO_API}/droplets?per_page=1`, fetchImpl);
  if (!result.ok) return result;
  const body = result.value as { meta?: { total?: unknown } } | null;
  const total = body?.meta?.total;
  if (typeof total !== "number" || !Number.isInteger(total) || total < 0) {
    return { ok: false, code: "bad_response" };
  }
  return { ok: true, value: { total } };
}

export interface DropletList {
  droplets: CloudDroplet[];
  /** 撞到翻页上限还有下一页：结果是残缺的，页面必须说出来。 */
  truncated: boolean;
}

export async function listDroplets(
  token: string,
  fetchImpl: FetchLike = fetch,
): Promise<CloudOutcome<DropletList>> {
  const all: CloudDroplet[] = [];
  for (let page = 1; page <= MAX_PAGES; page += 1) {
    const result = await getJson(
      token,
      `${DO_API}/droplets?per_page=${PAGE_SIZE}&page=${page}`,
      fetchImpl,
    );
    if (!result.ok) return result;
    const body = result.value as {
      droplets?: unknown;
      meta?: { total?: unknown };
      links?: { pages?: { next?: unknown } };
    } | null;
    if (!body || !Array.isArray(body.droplets)) return { ok: false, code: "bad_response" };
    for (const raw of body.droplets) {
      const droplet = parseDroplet(raw as DoDroplet);
      if (droplet) all.push(droplet);
    }
    const total = typeof body.meta?.total === "number" ? body.meta.total : null;
    const hasNext = Boolean(body.links?.pages?.next);
    // total 缺失时只能信 links.next；有 total 时按页码估算就够了。
    const moreByTotal = total === null || page * PAGE_SIZE < total;
    if (!hasNext || !moreByTotal) return { ok: true, value: { droplets: all, truncated: false } };
  }
  return { ok: true, value: { droplets: all, truncated: true } };
}

/** 比对基准：两个环境里未销毁的服务器。provider_id 一律按字符串比。 */
export interface KnownServer {
  id: string;
  account_id: string;
  env: string;
  provider_id: string | null;
}

export interface Orphan {
  provider_id: string;
  name: string;
  ip: string;
  server_id: string;
  account_id: string;
  env: string;
  created_at: string;
}

/** 从 droplet 的 tag 里取值；tag 缺失时留空。 */
function tagOf(tags: string[], prefix: string): string {
  const tag = tags.find((value) => value.startsWith(prefix));
  return tag ? tag.slice(prefix.length) : "";
}

/**
 * 云上有、库里没有的机器。
 * 建机后 provider_id 要过 1–3 秒才写回，而 droplet 创建时就带上了 `veyl:srv:` tag，
 * 所以「已知」同时认 server id——否则刚建出来的机器会被误报成孤儿。
 */
export function diffDroplets(droplets: CloudDroplet[], known: KnownServer[]): Orphan[] {
  const knownProviderIds = new Set<string>();
  const knownServerIds = new Set<string>();
  for (const server of known) {
    if (server.provider_id !== null && server.provider_id !== "") {
      knownProviderIds.add(String(server.provider_id));
    }
    if (server.id !== "") knownServerIds.add(server.id);
  }
  const orphans: Orphan[] = [];
  for (const droplet of droplets) {
    const providerId = String(droplet.provider_id);
    const serverTag = tagOf(droplet.tags, "veyl:srv:");
    if (knownProviderIds.has(providerId)) continue;
    if (serverTag !== "" && knownServerIds.has(serverTag)) continue;
    orphans.push({
      provider_id: providerId,
      name: droplet.name,
      ip: droplet.ip,
      server_id: serverTag,
      account_id: tagOf(droplet.tags, "veyl:acct:"),
      env: tagOf(droplet.tags, "veyl:env:"),
      created_at: droplet.created_at,
    });
  }
  return orphans;
}
