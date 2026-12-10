import { describe, expect, it } from "vitest";

import worker from "../src/index";
import { serveRuntimeManifest } from "../src/runtime_manifest";

const ENVELOPE = '{"payload":"eyJ2ZXJzaW9uIjoxfQ==","sig":"c2ln","key_id":"prod"}';

function request(method = "GET"): Request {
  return new Request("https://control-plane.test/runtime/manifest-v1.json", { method });
}

describe("运行时升级清单", () => {
  it("经入口路由返回注入的签名信封", async () => {
    const res = await worker.fetch(
      request(),
      { ENVIRONMENT: "production", RUNTIME_MANIFEST: ENVELOPE } as never,
      { waitUntil() {}, passThroughOnException() {} } as never,
    );
    expect(res.status).toBe(200);
    expect(res.headers.get("content-type")).toBe("application/json; charset=utf-8");
    expect(res.headers.get("cache-control")).toBe("public, max-age=300");
    expect(await res.text()).toBe(ENVELOPE);
  });

  it("HEAD 走路由层无正文；未发布时 404", async () => {
    const head = await worker.fetch(
      request("HEAD"),
      { ENVIRONMENT: "production", RUNTIME_MANIFEST: ENVELOPE } as never,
      { waitUntil() {}, passThroughOnException() {} } as never,
    );
    expect(head.status).toBe(200);
    expect(await head.text()).toBe("");

    const missing = serveRuntimeManifest(request(), {});
    expect(missing.status).toBe(404);
    const body = (await missing.json()) as { code?: string };
    expect(body.code).toBe("NOT_FOUND");
  });

  it("路由层 POST 返回 405", async () => {
    const res = await worker.fetch(
      request("POST"),
      { ENVIRONMENT: "production", RUNTIME_MANIFEST: ENVELOPE } as never,
      { waitUntil() {}, passThroughOnException() {} } as never,
    );
    expect(res.status).toBe(405);
  });

  it("超过 secret 5 KB 上限时 500；信封不是合法 JSON 时 500 且不外泄内容", async () => {
    const tooLarge = serveRuntimeManifest(request(), { RUNTIME_MANIFEST: "x".repeat(5 * 1024 + 1) });
    expect(tooLarge.status).toBe(500);

    const broken = serveRuntimeManifest(request(), { RUNTIME_MANIFEST: "{not json" });
    expect(broken.status).toBe(500);
    expect(await broken.text()).not.toContain("not json");
  });
});
