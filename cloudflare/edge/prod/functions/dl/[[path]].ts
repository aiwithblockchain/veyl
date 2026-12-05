import { download } from "../../../download";

export function onRequest(context: { request: Request }): Promise<Response> {
  return download(context.request);
}
