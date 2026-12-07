import { useEffect, useRef } from "react";

import { zh } from "../i18n/zh";

const STORAGE_KEY = "veyl.dataNoticeAcknowledged.v1";

export function readDataNoticeAcknowledged(): boolean {
  return window.localStorage.getItem(STORAGE_KEY) === "1";
}

export function writeDataNoticeAcknowledged(): void {
  window.localStorage.setItem(STORAGE_KEY, "1");
}

type Props = {
  onAccept: () => void;
};

/**
 * 首次启动的数据使用说明。整屏显示、没有关闭入口，
 * 唯一的「开始使用」写本地标记后进入主界面。
 */
export function DataNotice({ onAccept }: Props) {
  const dialogRef = useRef<HTMLElement>(null);

  useEffect(() => {
    dialogRef.current?.focus();
  }, []);

  return (
    <section
      ref={dialogRef}
      className="data-notice"
      role="dialog"
      aria-modal="true"
      aria-labelledby="data-notice-title"
      tabIndex={-1}
    >
      <header className="data-notice__head">
        <h1 className="data-notice__title" id="data-notice-title">
          {zh.dataNotice.title}
        </h1>
        <p className="data-notice__lead">{zh.dataNotice.lead}</p>
      </header>

      <div className="data-notice__body">
        <ol className="data-notice__facts" role="list">
          {zh.dataNotice.facts.map((fact) => (
            <li key={fact}>{fact}</li>
          ))}
        </ol>
        <p className="data-notice__promise">{zh.dataNotice.promise}</p>
      </div>

      <footer className="data-notice__foot">
        <button type="button" className="btn btn--primary" onClick={onAccept}>
          {zh.dataNotice.accept}
        </button>
      </footer>
    </section>
  );
}
