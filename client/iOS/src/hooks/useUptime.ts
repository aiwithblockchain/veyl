import { useEffect, useState } from "react";

import type { ConnectionSnapshot } from "../types";

/** 已连接时长（秒）。`since` 是 ISO 字符串；未连接时返回 0，不跑计时器。 */
export function useUptime(connection: ConnectionSnapshot): number {
  const connected = connection.state === "connected";
  const since = connected ? connection.since : null;
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!connected || !since) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [connected, since]);

  if (!connected || !since) return 0;
  const startedAt = Date.parse(since);
  if (Number.isNaN(startedAt)) return 0;
  return Math.max(0, Math.floor((now - startedAt) / 1000));
}

export function formatUptime(seconds: number): string {
  const pad = (value: number) => String(value).padStart(2, "0");
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  const rest = seconds % 60;
  return hours > 0
    ? `${hours}:${pad(minutes)}:${pad(rest)}`
    : `${pad(minutes)}:${pad(rest)}`;
}
