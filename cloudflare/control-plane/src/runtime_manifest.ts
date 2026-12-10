// 运行时升级清单（platform-runtime/design.md §7）：签名信封由发布流程用离线私钥生成，
// 经 `wrangler secret put RUNTIME_MANIFEST` 注入，不随代码提交。未发布时 404，
// 客户端按 SOURCE_UNAVAILABLE 处理；缓存 5 分钟与自动升级清单一致。
//
// 存储上限 5 KB：Cloudflare Workers 的变量与 secret 单条最大 5 KB，客户端侧的
// 64 KiB 只是传输上限。签名脚本必须在写入前挡住超限信封，这里再兜一次。

import { apiError, methodNotAllowed } from "./lib/http";

/** Workers secret 单条上限，见 Cloudflare Workers Limits（variables/secrets 同计）。 */
const MAX_SECRET_BYTES = 5 * 1024;

export interface RuntimeManifestEnv {
  RUNTIME_MANIFEST?: string;
}

export function serveRuntimeManifest(request: Request, env: RuntimeManifestEnv): Response {
  if (request.method !== "GET" && request.method !== "HEAD") return methodNotAllowed();

  const raw = env.RUNTIME_MANIFEST?.trim();
  if (!raw) return apiError("NOT_FOUND", "运行时清单尚未发布");

  if (new TextEncoder().encode(raw).length > MAX_SECRET_BYTES) {
    console.error("[runtime] manifest_env_too_large");
    return apiError("INTERNAL", "运行时清单超出 secret 上限");
  }

  try {
    JSON.parse(raw);
  } catch {
    console.error("[runtime] manifest_env_invalid_json");
    return apiError("INTERNAL", "运行时清单配置损坏");
  }

  return new Response(request.method === "HEAD" ? null : raw, {
    status: 200,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "public, max-age=300",
    },
  });
}
