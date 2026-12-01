import type { NodeSummary } from "../agent/protocol";
import { t } from "../i18n";
import type { MessageKey } from "../i18n";

/**
 * 种子名里的中文地区 → 地区码。界面按当前语言显示（`美国 01` / `United States 01`），
 * 没收录的地区保持原文。
 */
const REGION_BY_NAME: Record<string, string> = {
  中国大陆: "cn",
  中国: "cn",
  大陆: "cn",
  中国香港: "hk",
  香港: "hk",
  中国台湾: "tw",
  台湾: "tw",
  中国澳门: "mo",
  澳门: "mo",
  日本: "jp",
  美国: "us",
  新加坡: "sg",
  英国: "gb",
  德国: "de",
  法国: "fr",
  加拿大: "ca",
  澳大利亚: "au",
  澳洲: "au",
  韩国: "kr",
};

function localizeCountry(country: string): string {
  const code = REGION_BY_NAME[country];
  return code ? t(`labels.region.${code}` as MessageKey) : country;
}

export function formatLatency(ms: number | null): string {
  return ms === null ? "—" : t("node.latencyMs", { value: Math.round(ms) });
}

/**
 * 免费节点原始名带供应商与括号地区（`meshflux69 [美国]`），用户没法据此选择。
 * 界面按「国家 + 同国序号」显示（`美国 01` / `美国 02`），原名只进 title 与日志。
 * 自建节点已经是「新加坡 01」这类名字，保持原样。
 */
export function displayNodeNames(
  nodes: ReadonlyArray<Pick<NodeSummary, "name" | "source">>,
): string[] {
  const counters = new Map<string, number>();
  return nodes.map((node) => {
    if (node.source !== "seed") return node.name;
    const match = /\[([^\]]+)\]/.exec(node.name);
    if (!match) return node.name;
    // 「美国2」与「美国」是同一个国家，序号连续编。
    const country = match[1].replace(/\d+$/, "").trim();
    if (!country) return node.name;
    const next = (counters.get(country) ?? 0) + 1;
    counters.set(country, next);
    return `${localizeCountry(country)} ${String(next).padStart(2, "0")}`;
  });
}

/** 批次在飞时正在被探测的节点：按并发上限补满队列（与后端 `CONCURRENCY` 一致）。 */
export function nextProbing(
  probing: ReadonlySet<string>,
  queue: string[],
  concurrency = 16,
): { probing: Set<string>; queue: string[] } {
  const next = new Set(probing);
  const rest = [...queue];
  while (next.size < concurrency && rest.length > 0) {
    next.add(rest.shift() as string);
  }
  return { probing: next, queue: rest };
}
