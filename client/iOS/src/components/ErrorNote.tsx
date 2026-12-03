import type { ReactNode } from "react";

import type { CommandError } from "../types";

/** 三段式错误：第一行红色（发生了什么），其余保持正文色。 */
export function ErrorNote({
  error,
  actions,
}: {
  error: CommandError | null;
  actions?: ReactNode;
}) {
  if (!error) return null;
  return (
    <div className="notice notice--error" role="alert">
      <p>{error.message}</p>
      {error.reason ? <p>{error.reason}</p> : null}
      {error.hint ? <p>{error.hint}</p> : null}
      {actions ? <div className="notice__actions">{actions}</div> : null}
    </div>
  );
}
