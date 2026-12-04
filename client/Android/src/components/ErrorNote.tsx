import type { ReactNode } from "react";

import type { CommandError } from "../types";

type Props = {
  error: CommandError;
  actions?: ReactNode;
};

/** 错误三段式：发生了什么 / 为什么 / 现在做什么。 */
export function ErrorNote({ error, actions }: Props) {
  return (
    <div className="error-note" role="alert">
      <p className="error-note__title">{error.message}</p>
      {error.reason ? <p className="error-note__text">{error.reason}</p> : null}
      {error.hint ? <p className="error-note__text">{error.hint}</p> : null}
      {actions ? <div className="error-note__actions">{actions}</div> : null}
    </div>
  );
}
