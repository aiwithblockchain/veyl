// 边缘入口：旧域站点与已安装客户端（1.1.5 及更早）仍把 /v1、/dl 发到这里，
// 由 service binding 转给控制面 Worker——不过公网，也不依赖 workers.dev。
// 新站点已改用 API 主机直连；这一层保留到旧版本客户端完成升级淘汰为止，不要删。

import { download } from "./download";

interface FetcherLike {
  fetch(request: Request): Promise<Response>;
}

export interface EdgeEnv {
  CONTROL_PLANE?: FetcherLike;
}

export async function forward(request: Request, env: EdgeEnv): Promise<Response> {
  if (!env.CONTROL_PLANE) {
    return new Response(JSON.stringify({ ok: false, error: "edge_not_configured" }), {
      status: 500,
      headers: { "content-type": "application/json; charset=utf-8" },
    });
  }
  return env.CONTROL_PLANE.fetch(request);
}

export function onRequest(context: { request: Request; env: EdgeEnv }): Promise<Response> {
  if (new URL(context.request.url).pathname.startsWith("/dl/")) {
    return download(context.request);
  }
  return forward(context.request, context.env);
}
