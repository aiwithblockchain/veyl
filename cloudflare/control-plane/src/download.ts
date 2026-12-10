// 下载端点：/dl/veyl/<tag>/<asset> → GitHub Release 资产。
// 由边缘从 GitHub 取回并交给客户端，用户无需能访问 github.com。
// 官网站点跨域 HEAD 探测下载可用性，所以响应一律带 access-control-allow-origin: *。

const OWNER = "aiwithblockchain";
const REPO = "veyl";
const TAG = /^(?:v|veyl-cli-v|android-v)\d+\.\d+\.\d+$/;
const ASSET = /^[A-Za-z0-9][A-Za-z0-9._+-]*$/;
const MAX_AGE_SECONDS = 60 * 60;

export function downloadTarget(pathname: string): { tag: string; asset: string; url: string } | null {
  const parts = pathname.split("/").filter(Boolean);
  if (parts.length !== 4 || parts[0] !== "dl" || parts[1] !== "veyl") return null;
  const [, , tag, asset] = parts;
  if (!TAG.test(tag) || !ASSET.test(asset)) return null;
  return {
    tag,
    asset,
    url: `https://github.com/${OWNER}/${REPO}/releases/download/${tag}/${asset}`,
  };
}

function error(status: number, body: string, extra?: HeadersInit): Response {
  const headers = new Headers({
    "content-type": "text/plain; charset=utf-8",
    "cache-control": "no-store",
    "x-content-type-options": "nosniff",
    "access-control-allow-origin": "*",
  });
  if (extra) {
    new Headers(extra).forEach((value, name) => headers.set(name, value));
  }
  return new Response(body, { status, headers });
}

export async function download(request: Request): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return error(405, "method_not_allowed", { allow: "GET, HEAD" });
  }

  const target = downloadTarget(new URL(request.url).pathname);
  if (!target) return error(404, "not_found");

  const headers = new Headers();
  for (const name of ["range", "if-none-match", "if-modified-since"]) {
    const value = request.headers.get(name);
    if (value) headers.set(name, value);
  }

  let upstream: Response;
  try {
    upstream = await fetch(target.url, {
      method: request.method,
      headers,
      redirect: "follow",
      cf: { cacheEverything: true, cacheTtl: MAX_AGE_SECONDS },
    });
  } catch {
    return error(502, "upstream_unreachable");
  }

  if (upstream.status === 304) {
    const out = new Headers({ "cache-control": `public, max-age=${MAX_AGE_SECONDS}` });
    out.set("access-control-allow-origin", "*");
    const etag = upstream.headers.get("etag");
    if (etag) out.set("etag", etag);
    return new Response(null, { status: 304, headers: out });
  }

  if (upstream.status === 416) {
    const out = new Headers();
    for (const name of ["content-range", "content-type", "etag"]) {
      const value = upstream.headers.get(name);
      if (value) out.set(name, value);
    }
    out.set("cache-control", "no-store");
    out.set("x-content-type-options", "nosniff");
    out.set("access-control-allow-origin", "*");
    return new Response(request.method === "HEAD" ? null : upstream.body, {
      status: 416,
      headers: out,
    });
  }

  if (upstream.status !== 200 && upstream.status !== 206) {
    return error(upstream.status === 404 ? 404 : 502, "upstream_error");
  }

  const out = new Headers();
  for (const name of [
    "content-type",
    "content-length",
    "content-range",
    "accept-ranges",
    "etag",
    "last-modified",
  ]) {
    const value = upstream.headers.get(name);
    if (value) out.set(name, value);
  }
  out.set("content-disposition", `attachment; filename="${target.asset}"`);
  out.set("x-content-type-options", "nosniff");
  out.set("access-control-allow-origin", "*");
  out.set(
    "cache-control",
    upstream.status === 206 ? "no-store" : `public, max-age=${MAX_AGE_SECONDS}`,
  );

  return new Response(request.method === "HEAD" ? null : upstream.body, {
    status: upstream.status,
    headers: out,
  });
}
