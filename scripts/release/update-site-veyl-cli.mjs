#!/usr/bin/env node
//
// 用法：
//   node scripts/release/update-site-veyl-cli.mjs 1.0.2
//
// 只重写中英两个站点页面里
// <!-- veyl-cli-release:start --> … <!-- veyl-cli-release:end -->
// 标记块内的 macOS 与 Windows 两张卡片：版本号 + /dl 下载链接。
// 标记块外内容（iOS / Android 卡片、样式与其它区块）保持原样。
//
// 硬规则（任一不满足即非零退出，且不写任何文件）：
//   - 入参必须是 x.y.z，且与 client/pc/package.json、
//     client/pc/src-tauri/tauri.conf.json 一致（版本号三处一致由发布脚本保证）。
//   - 两页都必须恰好有一个标记块，块内必须恰好是 macOS、Windows 两张含
//     class="platform" 的卡片（macOS 在前、Windows 在后）。
//   - GitHub Release veyl-cli-v<version> 必须已公开，且资产里包含
//     veyl-cli-<version>.dmg（通过 gh release view ... --json isDraft,assets 校验；
//     gh 不可用、未登录或失败同样失败关闭）。缺失时先等 macOS 侧上传 DMG 并公开
//     release，再重跑本脚本 / -SiteOnly。
//   - build/packages/veyl-cli-<version>-x64-setup.zip 必须存在（Windows 页面直链的产物）。
//     macOS DMG 直链按版本号生成，不要求本机存在 DMG（远端资产由上面的 gh 门禁校验）。
//   - 幂等：同一版本重复执行不改文件。
//
// 不自动提交、不自动部署，只打印下一步命令。
//
// 发布顺序固定（release-publish.ps1 已把前三步串起来）：
//   构建 → 上传 GitHub Release → 发布 → 本脚本改页面 → 提交推送 → wrangler 部署。

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "../..");
const START = "<!-- veyl-cli-release:start -->";
const END = "<!-- veyl-cli-release:end -->";
const PACKAGES = join(ROOT, "build/packages");

function fail(message) {
  console.error(`update-site-veyl-cli: ${message}`);
  process.exit(1);
}

const version = process.argv[2];
if (!version) fail("缺少版本号。用法：node scripts/release/update-site-veyl-cli.mjs <x.y.z>");
if (!/^\d+\.\d+\.\d+$/.test(version)) {
  fail(`版本号必须是 x.y.z 形式，收到「${version}」。`);
}

function repoVersion(file) {
  const data = JSON.parse(readFileSync(join(ROOT, file), "utf8"));
  return data.version;
}
const pkgVersion = repoVersion("client/pc/package.json");
const tauriVersion = repoVersion("client/pc/src-tauri/tauri.conf.json");
if (version !== pkgVersion || version !== tauriVersion) {
  fail(
    `版本号与仓库不一致：入参 ${version}；client/pc/package.json ${pkgVersion}；` +
      `client/pc/src-tauri/tauri.conf.json ${tauriVersion}。先把版本号改一致。`,
  );
}

// zip 直链只能指向真实存在的本地产物；macOS DMG 不一定在发布机本地产出，
// 因此不检查本地 DMG，改为校验 GitHub Release 已公开且资产里确实已上传 DMG。
const zipFile = `veyl-cli-${version}-x64-setup.zip`;
if (!existsSync(join(PACKAGES, zipFile))) {
  fail(`缺少构建产物 build/packages/${zipFile}，先跑 release-publish.ps1 打包。`);
}
const tag = `veyl-cli-v${version}`;
const macDmgFile = `veyl-cli-${version}.dmg`;
const macReleaseHint =
  "先等 macOS 侧上传 DMG 并公开 release，再重跑本脚本 / -SiteOnly。";

function assertRemoteMacDmg() {
  let raw;
  try {
    raw = execFileSync(
      "gh",
      ["release", "view", tag, "--json", "isDraft,assets"],
      {
        encoding: "utf8",
        maxBuffer: 10 * 1024 * 1024,
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
  } catch (error) {
    const detail =
      error?.code === "ENOENT"
        ? "未找到 gh CLI（请先安装并执行 gh auth login）"
        : `gh release view ${tag} 失败（${
            String(error?.stderr || error?.message || error)
              .trim()
              .split(/\r?\n/)[0] || "未知错误"
          }）`;
    fail(
      `无法确认 GitHub Release ${tag} 已公开且包含 ${macDmgFile}：${detail}。${macReleaseHint}`,
    );
  }
  let release;
  try {
    release = JSON.parse(raw);
  } catch {
    fail(
      `无法确认 GitHub Release ${tag} 已公开且包含 ${macDmgFile}：gh 输出不是合法 JSON。${macReleaseHint}`,
    );
  }
  if (!release || release.isDraft !== false) {
    fail(`GitHub Release ${tag} 仍未公开（或状态未知）。${macReleaseHint}`);
  }
  const assets = Array.isArray(release.assets) ? release.assets : [];
  if (!assets.some((asset) => asset && asset.name === macDmgFile)) {
    fail(
      `GitHub Release ${tag} 里缺少资产 ${macDmgFile}。${macReleaseHint}`,
    );
  }
}
assertRemoteMacDmg();
const macHref = `https://veyl-api.dessage.org/dl/veyl/veyl-cli-v${version}/${macDmgFile}`;
const winHref = `https://veyl-api.dessage.org/dl/veyl/veyl-cli-v${version}/${zipFile}`;

function platformCard(name, state, href, ariaLabel, downloadLabel) {
  return (
    `        <div class="platform" role="listitem"><span class="platform__name">${name}</span>` +
    `<span class="platform__state">${state}</span>` +
    `<a class="platform__dl" href="${href}" aria-label="${ariaLabel}">` +
    `${downloadLabel} <span class="platform__dl-ver">v${version}</span> ` +
    `<span class="arrow" aria-hidden="true">↗</span></a></div>`
  );
}

const PAGES = [
  {
    file: "cloudflare/edge/public/index.html",
    macState: `v${version} · macOS 13+ · 通用 DMG`,
    macAriaLabel: `下载 v${version}（veyl-cli macOS 版）`,
    winAriaLabel: `下载 v${version}（veyl-cli Windows 版）`,
    downloadLabel: "下载",
  },
  {
    file: "cloudflare/edge/public/en/index.html",
    macState: `v${version} · macOS 13+ · Universal DMG`,
    macAriaLabel: `Download v${version} — veyl-cli for macOS`,
    winAriaLabel: `Download v${version} — veyl-cli for Windows`,
    downloadLabel: "Download",
  },
];

// 只做校验与新内容计算，不写盘；两页全部通过后统一写入。
function planPage({
  file,
  macState,
  macAriaLabel,
  winAriaLabel,
  downloadLabel,
}) {
  const path = join(ROOT, file);
  const source = readFileSync(path, "utf8");

  const startAt = source.indexOf(START);
  const endAt = source.indexOf(END);
  if (startAt === -1 || endAt === -1 || endAt < startAt) {
    fail(`在 ${file} 里找不到 ${START} … ${END} 标记块。`);
  }
  if (source.indexOf(START, startAt + START.length) !== -1) {
    fail(`${file} 里出现了多个 ${START}，只允许一个。`);
  }
  if (source.indexOf(END, endAt + END.length) !== -1) {
    fail(`${file} 里出现了多个 ${END}，只允许一个。`);
  }

  const inner = source.slice(startAt + START.length, endAt);
  const cardPattern = /<div class="platform"[\s\S]*?<\/div>/g;
  const cards = inner.match(cardPattern) || [];
  if (cards.length !== 2) {
    fail(
      `${file} 的标记块里必须恰好有 macOS 与 Windows 两张 <div class="platform"> 卡片，实际 ${cards.length} 张。`,
    );
  }
  // 卡片内有嵌套 <div> 时上面的懒惰匹配会提前截断；用剩余内容与内层 div 双重拦截。
  if (inner.replace(cardPattern, "").trim() !== "") {
    fail(
      `${file} 的标记块里除了 macOS 与 Windows 卡片还有其它内容（或卡片内有嵌套 <div>），拒绝改写。`,
    );
  }
  for (const card of cards) {
    if ((card.match(/<div\b/g) || []).length !== 1) {
      fail(`${file} 的标记块卡片包含嵌套 <div>，拒绝改写。`);
    }
  }
  const names = cards.map(
    (card) =>
      /<span class="platform__name">([^<]+)<\/span>/.exec(card)?.[1],
  );
  if (names[0] !== "macOS" || names[1] !== "Windows") {
    fail(
      `${file} 的标记块顺序必须是 macOS 卡片在前、Windows 卡片在后，实际为「${names.join("、")}」。`,
    );
  }

  const macCard = platformCard(
    "macOS",
    macState,
    macHref,
    macAriaLabel,
    downloadLabel,
  );
  const winCard = platformCard(
    "Windows",
    `v${version} · Windows 10/11 · x64`,
    winHref,
    winAriaLabel,
    downloadLabel,
  );
  const updated = `${START}\n${macCard}\n${winCard}\n        ${END}`;
  const next = source.slice(0, startAt) + updated + source.slice(endAt + END.length);
  return { path, changed: next !== source, next };
}

const plans = PAGES.map(planPage);
for (const plan of plans) {
  if (plan.changed) writeFileSync(plan.path, plan.next);
}

const changed = plans.filter((plan) => plan.changed).length;
if (changed === 0) {
  console.log(`update-site-veyl-cli: 页面已是 v${version}，无需改动。`);
} else {
  console.log(`update-site-veyl-cli: 已更新 ${changed} 个页面到 v${version}。`);
}

console.log("");
console.log("下一步：");
console.log("  git add cloudflare/edge/public/index.html cloudflare/edge/public/en/index.html");
console.log(`  git commit -m "feat(site): veyl-cli macOS/Windows ${version} 下载入口"`);
console.log("  git push origin main");
console.log("  cd cloudflare/edge && npm run deploy");
