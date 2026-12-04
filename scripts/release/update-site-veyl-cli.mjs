#!/usr/bin/env node
//
// 用法：
//   node scripts/release/update-site-veyl-cli.mjs 1.0.2
//
// 只重写中英两个站点页面里
// <!-- veyl-cli-release:start --> … <!-- veyl-cli-release:end -->
// 标记块内的 Windows 卡片：版本号 + 指向 GitHub Release ZIP 资产的下载链接。
// 标记块外内容（macOS / iOS / Android 卡片、样式与其它区块）保持原样。
//
// 硬规则（任一不满足即非零退出，且不写任何文件）：
//   - 入参必须是 x.y.z，且与 client/pc/package.json、
//     client/pc/src-tauri/tauri.conf.json 一致（版本号三处一致由发布脚本保证）。
//   - 两页都必须恰好有一个标记块，块内必须是单个含 class="platform" 的卡片行。
//   - build/packages/veyl-cli-<version>-x64-setup.zip 必须存在（页面直链的产物）。
//   - 幂等：同一版本重复执行不改文件。
//
// 不自动提交、不自动部署，只打印下一步命令。
//
// 发布顺序固定（release-publish.ps1 已把前三步串起来）：
//   构建 → 上传 GitHub Release → 发布 → 本脚本改页面 → 提交推送 → wrangler 部署。

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "../..");
const START = "<!-- veyl-cli-release:start -->";
const END = "<!-- veyl-cli-release:end -->";
const RELEASES = "https://github.com/aiwithblockchain/veyl/releases";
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

// 直链只能指向真实存在的产物。
const zipFile = `veyl-cli-${version}-x64-setup.zip`;
if (!existsSync(join(PACKAGES, zipFile))) {
  fail(`缺少构建产物 build/packages/${zipFile}，先跑 release-publish.ps1 打包。`);
}

function platformCard(downloadLabel, ariaLabel) {
  const href = `${RELEASES}/download/veyl-cli-v${version}/${zipFile}`;
  return (
    `        <div class="platform" role="listitem"><span class="platform__name">Windows</span>` +
    `<span class="platform__state">v${version} · Windows 10/11 · x64</span>` +
    `<a class="platform__dl" href="${href}" aria-label="${ariaLabel}">` +
    `${downloadLabel} <span class="platform__dl-ver">v${version}</span> ` +
    `<span class="arrow" aria-hidden="true">↗</span></a></div>`
  );
}

const PAGES = [
  {
    file: "cloudflare/edge/public/index.html",
    downloadLabel: "下载",
    ariaLabel: `下载 v${version}（veyl-cli Windows 版）`,
  },
  {
    file: "cloudflare/edge/public/en/index.html",
    downloadLabel: "Download",
    ariaLabel: `Download v${version} — veyl-cli for Windows`,
  },
];

// 只做校验与新内容计算，不写盘；两页全部通过后统一写入。
function planPage({ file, downloadLabel, ariaLabel }) {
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
  const cards = inner.match(/<div class="platform"[\s\S]*?<\/div>/g) || [];
  if (cards.length !== 1) {
    fail(
      `${file} 的标记块里必须恰好有一个 <div class="platform"> 卡片，实际 ${cards.length} 个。`,
    );
  }
  // 卡片里有嵌套 <div> 时上面的懒惰匹配会提前截断，仍得到「1 张」；逐字比对才拦得住。
  if (inner.trim() !== cards[0]) {
    fail(
      `${file} 的标记块里除了这张卡片还有其它内容（或卡片内有嵌套 <div>），拒绝改写。`,
    );
  }

  const updated = `${START}\n${platformCard(downloadLabel, ariaLabel)}\n        ${END}`;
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
console.log(`  git commit -m "feat(site): veyl-cli Windows ${version} 下载入口"`);
console.log("  git push origin main");
console.log("  cd cloudflare/edge && npm run deploy");
