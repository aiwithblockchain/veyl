import type { AgentBridge, OsPlatform } from "./bridge";

/**
 * 平台运行中不会变：按桥缓存，对话框与设置页共用同一份，避免重复走 IPC。
 * 取不到时不要写缓存，下次再问。
 */
const cache = new WeakMap<AgentBridge, OsPlatform>();

export function cachedPlatform(bridge: AgentBridge): OsPlatform | undefined {
  return cache.get(bridge);
}

export function rememberPlatform(bridge: AgentBridge, value: OsPlatform): void {
  cache.set(bridge, value);
}
