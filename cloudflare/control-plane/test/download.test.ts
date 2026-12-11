import { afterEach, describe, expect, it, vi } from "vitest";

import worker from "../src/index";
import { download, downloadTarget } from "../src/download";

function asset(body = "file-bytes", status = 200) {
  return new Response(body, {
    status,
    headers: {
      "content-type": "application/octet-stream",
      "content-length": String(body.length),
    },
  });
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("downloadTarget", () => {
  it("maps main app, veyl-cli and Android tags", () => {
    expect(downloadTarget("/dl/veyl/v1.1.2/Veyl-1.1.2.dmg")?.url).toBe(
      "https://github.com/aiwithblockchain/veyl/releases/download/v1.1.2/Veyl-1.1.2.dmg",
    );
    expect(
      downloadTarget("/dl/veyl/veyl-cli-v1.0.5/veyl-cli_1.0.5_aarch64.app.tar.gz")?.url,
    ).toContain("veyl-cli-v1.0.5");
    expect(
      downloadTarget("/dl/veyl/android-v0.1.2/veyl-cli-0.1.2-android-arm64-v8a.apk")?.url,
    ).toContain("android-v0.1.2");
  });

  it("rejects other repos, bad tags and traversal attempts", () => {
    expect(downloadTarget("/dl/other/v1.1.2/Veyl-1.1.2.dmg")).toBeNull();
    expect(downloadTarget("/dl/veyl/latest/Veyl-1.1.2.dmg")).toBeNull();
    expect(downloadTarget("/dl/veyl/v1.1.2/..%2Fetc%2Fpasswd")).toBeNull();
    expect(downloadTarget("/dl/veyl/v1.1.2/a/b.dmg")).toBeNull();
    expect(downloadTarget("/dl/veyl/v1.1.2/.hidden")).toBeNull();
  });
});

describe("download", () => {
  it("streams the release asset with attachment headers", async () => {
    const fetchMock = vi.fn(async () => asset("abc"));
    vi.stubGlobal("fetch", fetchMock);

    const res = await download(
      new Request("https://veyl-api.dessage.org/dl/veyl/v1.1.2/Veyl-1.1.2.dmg"),
    );

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(res.status).toBe(200);
    expect(res.headers.get("content-disposition")).toBe('attachment; filename="Veyl-1.1.2.dmg"');
    expect(res.headers.get("cache-control")).toBe("public, max-age=3600");
    expect(res.headers.get("access-control-allow-origin")).toBe("*");
    expect(await res.text()).toBe("abc");
  });

  it("forwards range requests without marking partial responses immutable", async () => {
    const fetchMock = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) => {
      const res = asset("abc");
      res.headers.set("content-range", "bytes 0-2/3");
      return new Response("abc", { status: 206, headers: res.headers });
    });
    vi.stubGlobal("fetch", fetchMock);

    const res = await download(
      new Request("https://veyl-api.dessage.org/dl/veyl/v1.1.2/Veyl-1.1.2.dmg", {
        headers: { range: "bytes=0-2" },
      }),
    );

    const forwarded = fetchMock.mock.calls[0][1] as RequestInit;
    expect((forwarded.headers as Headers).get("range")).toBe("bytes=0-2");
    expect(res.status).toBe(206);
    expect(res.headers.get("content-range")).toBe("bytes 0-2/3");
    expect(res.headers.get("cache-control")).toBe("no-store");
  });

  it("rejects unsupported methods and invalid paths without calling upstream", async () => {
    const fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);

    const post = await download(
      new Request("https://veyl-api.dessage.org/dl/veyl/v1.1.2/Veyl-1.1.2.dmg", { method: "POST" }),
    );
    const invalid = await download(
      new Request("https://veyl-api.dessage.org/dl/other/v1.1.2/Veyl-1.1.2.dmg"),
    );

    expect(post.status).toBe(405);
    expect(post.headers.get("allow")).toBe("GET, HEAD");
    expect(invalid.status).toBe(404);
    expect(invalid.headers.get("access-control-allow-origin")).toBe("*");
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("passes through 416 so resumable clients can detect a complete file", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response("range not satisfiable", {
            status: 416,
            headers: { "content-range": "bytes */3" },
          }),
      ),
    );

    const res = await download(
      new Request("https://veyl-api.dessage.org/dl/veyl/v1.1.2/Veyl-1.1.2.dmg", {
        headers: { range: "bytes=999-1000" },
      }),
    );

    expect(res.status).toBe(416);
    expect(res.headers.get("content-range")).toBe("bytes */3");
    expect(res.headers.get("cache-control")).toBe("no-store");
  });

  it("forwards conditionals and returns 304 without a body", async () => {
    const fetchMock = vi.fn(
      async (_url: RequestInfo | URL, init?: RequestInit) => {
        expect((init?.headers as Headers).get("if-none-match")).toBe('"etag-1"');
        return new Response(null, { status: 304, headers: { etag: '"etag-1"' } });
      },
    );
    vi.stubGlobal("fetch", fetchMock);

    const res = await download(
      new Request("https://veyl-api.dessage.org/dl/veyl/v1.1.2/Veyl-1.1.2.dmg", {
        headers: { "if-none-match": '"etag-1"' },
      }),
    );

    expect(res.status).toBe(304);
    expect(res.headers.get("etag")).toBe('"etag-1"');
    expect(await res.text()).toBe("");
  });

  it("returns 502 when the upstream fetch throws", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new Error("boom"))));

    const res = await download(
      new Request("https://veyl-api.dessage.org/dl/veyl/v1.1.2/Veyl-1.1.2.dmg"),
    );

    expect(res.status).toBe(502);
    expect(res.headers.get("cache-control")).toBe("no-store");
  });

  it("does not pass upstream errors through as success", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => asset("missing", 404)));

    const res = await download(
      new Request("https://veyl-api.dessage.org/dl/veyl/v1.1.2/Veyl-1.1.2.dmg"),
    );

    expect(res.status).toBe(404);
    expect(res.headers.get("cache-control")).toBe("no-store");
  });
});

describe("worker routing", () => {
  it("routes /dl to the download endpoint before any API handling", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => asset("abc")));

    const res = await worker.fetch(
      new Request("https://api.example.test/dl/veyl/v1.1.2/Veyl-1.1.2.dmg"),
      {} as never,
      {} as never,
    );

    expect(res.status).toBe(200);
    expect(res.headers.get("content-disposition")).toBe('attachment; filename="Veyl-1.1.2.dmg"');
  });
});
