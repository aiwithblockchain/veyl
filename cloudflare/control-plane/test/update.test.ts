// 自动升级清单服务（app-auto-update.md §4.2）：无鉴权、按部署环境选清单、ETag 304、下载 302。
import { describe, expect, it } from "vitest";

import worker from "../src/index";
import { serveDownload, serveLatest, type UpdateManifest } from "../src/update";
import devManifest from "../src/update/latest.dev.json";
import prodManifest from "../src/update/latest.prod.json";

const PROD_PLATFORMS = ["darwin-aarch64", "darwin-x86_64", "windows-x86_64"];

interface ManifestBody {
  version: string;
  notes: string;
  pub_date: string;
  platforms: Record<string, unknown>;
}

interface ErrorBody {
  code: string;
  details: { reason: string; missing: string[] };
}

function ctx(): ExecutionContext {
  return { waitUntil() {}, passThroughOnException() {} } as unknown as ExecutionContext;
}

function getRequest(path: string, headers: Record<string, string> = {}, method = "GET"): Request {
  return new Request(`https://control-plane.test${path}`, { method, headers });
}

async function fetchAs(
  environment: string | undefined,
  path: string,
  headers: Record<string, string> = {},
  method = "GET",
): Promise<Response> {
  // 不传任何令牌 / DB / secret：这两条路由必须无鉴权。
  return worker.fetch(getRequest(path, headers, method), { ENVIRONMENT: environment } as never, ctx());
}

describe("/v1/update/latest", () => {
  it("production 返回 prod 清单：三平台齐全且只下发白名单字段", async () => {
    const res = await fetchAs("production", "/v1/update/latest");
    expect(res.status).toBe(200);
    expect(res.headers.get("cache-control")).toBe("public, max-age=300");
    expect(res.headers.get("content-type")).toContain("application/json");
    expect(res.headers.get("etag")).toBeTruthy();

    const body = (await res.json()) as ManifestBody;
    expect(Object.keys(body).sort()).toEqual(["notes", "platforms", "pub_date", "version"]);
    expect(body).toEqual(prodManifest);
    expect(Object.keys(body.platforms).sort()).toEqual(PROD_PLATFORMS);
  });

  it("ENVIRONMENT 缺失时按 prod 处理（宁可偏严）", async () => {
    const res = await fetchAs(undefined, "/v1/update/latest");
    expect(res.status).toBe(200);
    expect(await res.json()).toEqual(prodManifest);
  });

  it("dev 返回 dev 清单，允许缺平台", async () => {
    const res = await fetchAs("dev", "/v1/update/latest");
    expect(res.status).toBe(200);
    const body = (await res.json()) as ManifestBody;
    expect(body).toEqual(devManifest);
    expect(body.version).not.toBe(prodManifest.version);
    // dev 清单按文件原样下发，平台可以比 prod 少（缺平台不报错的语义见下一条）。
    expect(Object.keys(body.platforms).sort()).toEqual(Object.keys(devManifest.platforms).sort());
  });

  it("prod 清单缺平台键时 500，绝不发残缺清单（dev 仍允许缺）", async () => {
    const broken = structuredClone(prodManifest) as UpdateManifest;
    delete broken.platforms["windows-x86_64"];

    const prodRes = await serveLatest(broken, "prod", getRequest("/v1/update/latest"));
    expect(prodRes.status).toBe(500);
    // 错误态不可被中间层缓存：清单修好后要立刻恢复。
    expect(prodRes.headers.get("cache-control")).toBe("no-store");
    const error = await prodRes.json();
    expect(error).toMatchObject({
      code: "INTERNAL",
      details: { reason: "update_manifest_incomplete", missing: ["windows-x86_64"] },
    });

    const devRes = await serveLatest(broken, "dev", getRequest("/v1/update/latest"));
    expect(devRes.status).toBe(200);
  });

  it("签名或地址为空的平台键同样算残缺", async () => {
    const broken = structuredClone(prodManifest) as UpdateManifest;
    broken.platforms["darwin-x86_64"].signature = "";

    const res = await serveLatest(broken, "prod", getRequest("/v1/update/latest"));
    expect(res.status).toBe(500);
    expect(((await res.json()) as ErrorBody).details.missing).toEqual(["darwin-x86_64"]);
  });

  it("源清单里多出来的键不会下发（白名单字段）", async () => {
    const withExtra = Object.assign(structuredClone(prodManifest), {
      secret: "leak",
    }) as UpdateManifest;
    const res = await serveLatest(withExtra, "prod", getRequest("/v1/update/latest"));
    const body = (await res.json()) as ManifestBody & Record<string, unknown>;
    expect(body).not.toHaveProperty("secret");
    expect(Object.keys(body).sort()).toEqual(["notes", "platforms", "pub_date", "version"]);
  });

  it("ETag 命中返回 304（含弱校验与多值头），不命中照常 200", async () => {
    const first = await fetchAs("production", "/v1/update/latest");
    const etag = first.headers.get("etag");
    expect(etag).toMatch(/^"[0-9a-f]{64}"$/);

    const second = await fetchAs("production", "/v1/update/latest", { "if-none-match": etag! });
    expect(second.status).toBe(304);
    expect(second.headers.get("etag")).toBe(etag);
    expect(second.headers.get("cache-control")).toBe("public, max-age=300");
    expect(await second.text()).toBe("");

    const weak = await fetchAs("production", "/v1/update/latest", { "if-none-match": `W/${etag}` });
    expect(weak.status).toBe(304);

    const listed = await fetchAs("production", "/v1/update/latest", {
      "if-none-match": `"other", ${etag}`,
    });
    expect(listed.status).toBe(304);

    const stale = await fetchAs("production", "/v1/update/latest", { "if-none-match": '"stale"' });
    expect(stale.status).toBe(200);
  });

  it("HEAD 与 GET 同头、无正文", async () => {
    const res = await fetchAs("production", "/v1/update/latest", {}, "HEAD");
    expect(res.status).toBe(200);
    expect(res.headers.get("etag")).toBeTruthy();
    expect(res.headers.get("cache-control")).toBe("public, max-age=300");
    expect(await res.text()).toBe("");
  });

  it("dev 与 prod 的 ETag 不同", async () => {
    const prod = await fetchAs("production", "/v1/update/latest");
    const dev = await fetchAs("dev", "/v1/update/latest");
    expect(dev.headers.get("etag")).not.toBe(prod.headers.get("etag"));
  });

  it("非 GET/HEAD 返回 405", async () => {
    const res = await fetchAs("production", "/v1/update/latest");
    expect(res.status).toBe(200);

    const post = await worker.fetch(
      getRequest("/v1/update/latest", {}, "POST"),
      { ENVIRONMENT: "production" } as never,
      ctx(),
    );
    expect(post.status).toBe(405);
  });
});

describe("/v1/update/download/:asset", () => {
  it("302 到请求所在的 API 主机 /dl 端点，不自建代理", async () => {
    const asset = `Veyl_${prodManifest.version}_aarch64.app.tar.gz`;
    const res = await fetchAs("production", `/v1/update/download/${asset}`);
    expect(res.status).toBe(302);
    expect(res.headers.get("location")).toBe(
      `https://control-plane.test/dl/veyl/v${prodManifest.version}/${asset}`,
    );
    // prod 统一走自有 API 主机的下载端点，客户端不再访问 github.com。
    expect(res.headers.get("location")).not.toContain("/download/update-dev-");
    expect(res.headers.get("cache-control")).toBe("public, max-age=300");
    expect(await res.text()).toBe("");
  });

  it("302 不依赖站点域名配置，始终回到请求主机", async () => {
    const asset = `Veyl_${prodManifest.version}_aarch64.app.tar.gz`;
    const res = await worker.fetch(
      getRequest(`/v1/update/download/${asset}`),
      { ENVIRONMENT: "production", PUBLIC_SITE_URL: "https://edge.test/" } as never,
      ctx(),
    );
    expect(res.status).toBe(302);
    expect(res.headers.get("location")).toBe(
      `https://control-plane.test/dl/veyl/v${prodManifest.version}/${asset}`,
    );
  });

  it("dev 环境按 dev 清单的版本拼地址，tag 用 update-dev-<version>", async () => {
    // 资产名必须含清单当前版本：版本变了，旧名的包本来就不该 302。
    const asset = `Veyl_${devManifest.version}_aarch64.app.tar.gz`;
    const res = await fetchAs("dev", `/v1/update/download/${asset}`);
    expect(res.status).toBe(302);
    expect(res.headers.get("location")).toBe(
      `https://github.com/aiwithblockchain/veyl/releases/download/update-dev-${devManifest.version}/${asset}`,
    );
    // dev 资产不能落进正式 release 页面。
    expect(res.headers.get("location")).not.toContain(`/download/v${devManifest.version}/`);
  });

  it("HEAD 同样 302，无正文", async () => {
    const asset = `Veyl_${prodManifest.version}_aarch64.app.tar.gz`;
    const res = await fetchAs(
      "production",
      `/v1/update/download/${asset}`,
      {},
      "HEAD",
    );
    expect(res.status).toBe(302);
    expect(res.headers.get("location")).toBe(
      `https://control-plane.test/dl/veyl/v${prodManifest.version}/${asset}`,
    );
    expect(await res.text()).toBe("");
  });

  it("跨环境隔离：dev 资产在 prod 端点 404，prod 资产在 dev 端点也 404", async () => {
    const devAssetOnProd = await fetchAs(
      "production",
      `/v1/update/download/Veyl_${devManifest.version}_aarch64.app.tar.gz`,
    );
    expect(devAssetOnProd.status).toBe(404);

    const prodAssetOnDev = await fetchAs(
      "dev",
      `/v1/update/download/Veyl_${prodManifest.version}_aarch64.app.tar.gz`,
    );
    expect(prodAssetOnDev.status).toBe(404);
  });

  it("prod 清单残缺时下载路由同样 500", async () => {
    const broken = structuredClone(prodManifest) as UpdateManifest;
    delete broken.platforms["darwin-x86_64"];

    const res = await serveDownload(
      broken,
      "prod",
      `Veyl_${prodManifest.version}_aarch64.app.tar.gz`,
      "https://control-plane.test",
    );
    expect(res.status).toBe(500);
    expect(res.headers.get("cache-control")).toBe("no-store");
  });

  it("清单 URL 里百分号转义的资产名按解码后匹配", async () => {
    const custom = structuredClone(prodManifest) as UpdateManifest;
    custom.platforms["darwin-aarch64"].url =
      `https://veyl-api.dessage.org/v1/update/download/Veyl%5F${prodManifest.version}_aarch64.app.tar.gz`;

    const res = await serveDownload(
      custom,
      "prod",
      `Veyl_${prodManifest.version}_aarch64.app.tar.gz`,
      "https://control-plane.test",
    );
    expect(res.status).toBe(302);
  });

  it("不在清单里的资产一律 404，路由不是开放跳转", async () => {
    for (const path of [
      "/v1/update/download/Veyl_9.9.9_aarch64.app.tar.gz",
      "/v1/update/download/..%2F..%2Fsecret",
      "/v1/update/download/",
    ]) {
      const res = await fetchAs("production", path);
      expect(res.status, path).toBe(404);
      expect(res.headers.get("location")).toBeNull();
    }
  });

  it("非 GET/HEAD 返回 405", async () => {
    const res = await worker.fetch(
      getRequest("/v1/update/download/Veyl_0.0.0_aarch64.app.tar.gz", {}, "POST"),
      { ENVIRONMENT: "production" } as never,
      ctx(),
    );
    expect(res.status).toBe(405);
  });
});
