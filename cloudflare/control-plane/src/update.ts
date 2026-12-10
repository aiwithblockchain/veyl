// 应用自动升级清单（app-auto-update.md §4.2）：两条无鉴权、只读路由，不碰用户数据。
// 端点由部署环境决定（prod 客户端拿不到 dev 清单），所以不用 X-Veyl-Channel 之类的请求头。
// 清单随 Worker 部署：改清单 = 改 src/update/latest.{prod,dev}.json + 重新部署。

import { apiError, methodNotAllowed } from "./lib/http";
import latestDevJson from "./update/latest.dev.json";
import latestProdJson from "./update/latest.prod.json";

export interface UpdateEnv {
  ENVIRONMENT?: string;
  PUBLIC_SITE_URL?: string;
}

export interface UpdatePlatform {
  signature: string;
  url: string;
}

export interface UpdateManifest {
  version: string;
  notes: string;
  pub_date: string;
  platforms: Record<string, UpdatePlatform>;
}

export type UpdateScope = "prod" | "dev";

/** prod 清单必须齐全的平台键：缺一个就 5xx，绝不发残缺清单。 */
export const REQUIRED_PLATFORMS = ["darwin-aarch64", "darwin-x86_64", "windows-x86_64"] as const;

/** 下载路由 302 的目标仓库。prod tag 与 scripts/release/release.sh 一致（v<version>）；
 * dev 包单独打 `update-dev-<version>` 草稿 release，正式 release 页面看不到 dev 资产。 */
const RELEASE_REPO = "aiwithblockchain/veyl";
// 与 wrangler.jsonc 的 PUBLIC_SITE_URL 一致；缺省时也给同域下载端点。
const DEFAULT_SITE_BASE = "https://veyl.dessage.org";

const LATEST_PATH = "/v1/update/latest";
const DOWNLOAD_PREFIX = "/v1/update/download/";
const CACHE_CONTROL = "public, max-age=300";

const PROD_MANIFEST: UpdateManifest = latestProdJson;
const DEV_MANIFEST: UpdateManifest = latestDevJson;

/** 只有显式 dev 才给 dev 清单；ENVIRONMENT 缺失或其它值一律按 prod，宁可偏严。 */
function selectManifest(env: UpdateEnv): { scope: UpdateScope; manifest: UpdateManifest } {
  return env.ENVIRONMENT === "dev"
    ? { scope: "dev", manifest: DEV_MANIFEST }
    : { scope: "prod", manifest: PROD_MANIFEST };
}

/** 返回不完整或缺失的平台键；空数组表示 prod 清单可以下发。 */
function prodManifestProblems(manifest: UpdateManifest): string[] {
  return REQUIRED_PLATFORMS.filter((key) => {
    const entry = manifest.platforms?.[key];
    return (
      !entry ||
      typeof entry.signature !== "string" ||
      entry.signature === "" ||
      typeof entry.url !== "string" ||
      entry.url === ""
    );
  });
}

/** prod 清单残缺时两边（清单与下载）都要 5xx：残缺清单不能被缓存 5 分钟再被客户端选中。 */
function prodManifestError(manifest: UpdateManifest): Response | null {
  const missing = prodManifestProblems(manifest);
  if (missing.length === 0) return null;
  console.error(`[update] manifest_incomplete scope=prod missing=${missing.join(",")}`);
  const response = apiError("INTERNAL", "更新清单不完整", {
    status: 500,
    reason: "update_manifest_incomplete",
    details: { missing },
  });
  // 错误态不能被中间层缓存：清单修好后要立刻恢复下发。
  response.headers.set("cache-control", "no-store");
  return response;
}

const ETAGS = new Map<string, Promise<string>>();

function etagFor(body: string): Promise<string> {
  let cached = ETAGS.get(body);
  if (!cached) {
    cached = sha256Hex(body).then((hex) => `"${hex}"`);
    ETAGS.set(body, cached);
  }
  return cached;
}

async function sha256Hex(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

function stripWeak(validator: string): string {
  return validator.startsWith("W/") ? validator.slice(2) : validator;
}

function etagMatches(header: string | null, etag: string): boolean {
  if (!header) return false;
  const target = stripWeak(etag);
  return header.split(",").some((raw) => {
    const candidate = raw.trim();
    return candidate === "*" || stripWeak(candidate) === target;
  });
}

/** 用户传来的值只按白名单字符进日志：%0A 解码出的换行不能用来伪造日志行。 */
function logSafe(value: string, max = 120): string {
  return Array.from(value.slice(0, max))
    .map((char) =>
      /[A-Za-z0-9._+-]/.test(char) ? char : `\\x${char.codePointAt(0)!.toString(16).padStart(2, "0")}`,
    )
    .join("");
}

/** dev 缺平台是常态（占位清单），每个 isolate 只提示一次，不要每次拉清单都刷一行。 */
let devPartialLogged = false;

/**
 * 只下发白名单字段：源 JSON 里多出来的键（哪怕有人误加）不会跟着出去。
 * prod 必须三平台齐全；dev 允许缺平台，缺了在日志里标注。
 */
export async function serveLatest(
  manifest: UpdateManifest,
  scope: UpdateScope,
  request: Request,
): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD") return methodNotAllowed();

  const broken = scope === "prod" ? prodManifestError(manifest) : null;
  if (broken) return broken;
  if (scope === "dev") {
    const absent = REQUIRED_PLATFORMS.filter((key) => !manifest.platforms?.[key]);
    if (absent.length > 0 && !devPartialLogged) {
      devPartialLogged = true;
      console.warn(`[update] manifest_partial scope=dev missing=${absent.join(",")}`);
    }
  }

  const body = JSON.stringify({
    version: manifest.version,
    notes: manifest.notes,
    pub_date: manifest.pub_date,
    platforms: manifest.platforms,
  });
  const etag = await etagFor(body);
  const headers = {
    "content-type": "application/json; charset=utf-8",
    "cache-control": CACHE_CONTROL,
    etag,
  };

  if (etagMatches(request.headers.get("if-none-match"), etag)) {
    return new Response(null, { status: 304, headers: { "cache-control": CACHE_CONTROL, etag } });
  }
  return new Response(request.method === "HEAD" ? null : body, { status: 200, headers });
}

/** 清单 URL 的最后一段可能带百分号转义；解不开的段跳过，坏 URL 不会成为可下载资产。 */
function assetNameOf(url: string): string | null {
  try {
    const raw = new URL(url).pathname.split("/").pop();
    return raw ? decodeURIComponent(raw) : null;
  } catch {
    return null;
  }
}

/** 当前清单里真实存在的资产名；下载路由只放行这些，路由本身不是开放跳转。 */
function knownAssets(manifest: UpdateManifest): Set<string> {
  const names = new Set<string>();
  for (const entry of Object.values(manifest.platforms ?? {})) {
    if (typeof entry?.url !== "string") continue;
    const name = assetNameOf(entry.url);
    if (name) names.add(name);
  }
  return names;
}

function isSafeAssetName(asset: string): boolean {
  return (
    asset !== "" &&
    asset.length <= 200 &&
    !asset.includes("/") &&
    !asset.includes("\\") &&
    !/[\u0000-\u001f]/.test(asset)
  );
}

function releaseTag(scope: UpdateScope, version: string): string {
  return scope === "dev" ? `update-dev-${version}` : `v${version}`;
}

function releaseAssetUrl(
  scope: UpdateScope,
  version: string,
  asset: string,
  siteBase?: string,
): string {
  if (scope === "prod") {
    // /dl 的 TAG 白名单只接受纯 x.y.z；带后缀的预发布版本走 dev scope。
    const base = (siteBase?.trim() || DEFAULT_SITE_BASE).replace(/\/+$/, "");
    return `${base}/dl/veyl/v${encodeURIComponent(version)}/${encodeURIComponent(asset)}`;
  }
  return `https://github.com/${RELEASE_REPO}/releases/download/${encodeURIComponent(releaseTag(scope, version))}/${encodeURIComponent(asset)}`;
}

// 部署顺序：站点带 /dl 的 Pages 部署先上线，再部署控制面；否则 302 会指向尚不存在的端点。
export async function serveDownload(
  manifest: UpdateManifest,
  scope: UpdateScope,
  rawAsset: string,
  siteBase?: string,
): Promise<Response> {
  const broken = scope === "prod" ? prodManifestError(manifest) : null;
  if (broken) return broken;

  let asset: string;
  try {
    asset = decodeURIComponent(rawAsset);
  } catch {
    return apiError("NOT_FOUND", "没有这个更新包");
  }

  // 不自建代理：302 到 GitHub Release，Worker 不碰大文件流量。
  if (!isSafeAssetName(asset) || !knownAssets(manifest).has(asset)) {
    console.warn(`[update] download_unknown scope=${scope} asset=${logSafe(asset)}`);
    return apiError("NOT_FOUND", "没有这个更新包");
  }

  return new Response(null, {
    status: 302,
    headers: {
      location: releaseAssetUrl(scope, manifest.version, asset, siteBase),
      "cache-control": CACHE_CONTROL,
    },
  });
}

export async function handleUpdate(
  request: Request,
  env: UpdateEnv,
): Promise<Response | null> {
  const { pathname } = new URL(request.url);

  if (pathname === LATEST_PATH) {
    const { scope, manifest } = selectManifest(env);
    return serveLatest(manifest, scope, request);
  }

  if (pathname.startsWith(DOWNLOAD_PREFIX)) {
    if (request.method !== "GET" && request.method !== "HEAD") return methodNotAllowed();
    const { scope, manifest } = selectManifest(env);
    return serveDownload(
      manifest,
      scope,
      pathname.slice(DOWNLOAD_PREFIX.length),
      env.PUBLIC_SITE_URL,
    );
  }

  return null;
}
