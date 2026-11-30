import type { CommandError } from "../api";

type Props = {
  error: CommandError | null;
  /** 给了就显示「查看日志」，把用户带到设置页的日志视图。 */
  onShowLogs?: () => void;
};

/** 错误三段式：发生了什么 / 为什么 / 现在做什么。 */
export function ErrorNote({ error, onShowLogs }: Props) {
  if (!error) return null;
  return (
    <div className="error" role="alert">
      <p className="error__message">{error.message}</p>
      {error.reason ? <p className="error__line">{error.reason}</p> : null}
      {error.hint ? <p className="error__line">{error.hint}</p> : null}
      {onShowLogs ? (
        <p className="error__line">
          <button type="button" className="link" onClick={onShowLogs}>
            查看日志
          </button>
        </p>
      ) : null}
    </div>
  );
}
