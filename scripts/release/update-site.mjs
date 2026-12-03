#!/usr/bin/env node
//
// 用法：
//   node scripts/release/update-site.mjs 1.2.3
//
// 只重写中英两个站点页面
// （cloudflare/edge/public/index.html 与 cloudflare/edge/public/en/index.html）
// 里 <!-- releases:start --> … <!-- releases:end --> 标记块中的 Windows 行：
// 主下载为 zip，附 exe 直链，并展示 zip 的 SHA-256。
// macOS 行与标记块外内容保持原样。
//
// 硬规则（任一不满足即非零退出，且不写任何文件）：
//   - 入参必须是 x.y.z，且与 package.json / src-tauri/tauri.conf.json 一致。
//   - 标记块必须存在；块内 8 空格缩进的 <div class="dl__row"> 与 </div>
//     必须数量配平；每个行 span 内 <div>/</div> 深度必须在结束行恰好归零，
//     且 span 内不得再出现新的行起始标记。两页全部校验通过后才写盘。
//   - 块内含 <div class="dl__name">Windows</div> 的行必须恰好 1 个。
//   - build/packages/ 下的 zip 与 exe 两个产物必须存在。
//   - 幂等：同一版本同一哈希重复执行不改文件。
//
// 不自动部署，只打印下一步命令。
//
// 产物约定（脚本只读取 zip 与 exe；SHA256SUMS.txt 随同上传，不由脚本校验）：
//   build/packages/Veyl-<version>-x64-setup.zip   页面展示其 SHA-256
//   build/packages/Veyl_<version>_x64-setup.exe   exe 直链
//   build/packages/SHA256SUMS.txt                 随 zip/exe 同批上传
//
// 发布顺序固定：最终构建 → 复制规范名 exe → 压缩 zip → 算哈希 →
// 同批上传 zip/exe/SHA256SUMS.txt，确保页面哈希与上传字节一致。

import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "../..");
const START = "<!-- releases:start -->";
const END = "<!-- releases:end -->";
const RELEASES = "https://github.com/aiwithblockchain/veyl/releases";
const PACKAGES = join(ROOT, "build/packages");

function fail(message) {
  console.error(`update-site: ${message}`);
  process.exit(1);
}

const version = process.argv[2];
if (!version) fail("缺少版本号。用法：node scripts/release/update-site.mjs <x.y.z>");
if (!/^\d+\.\d+\.\d+$/.test(version)) {
  fail(`版本号必须是 x.y.z 形式，收到「${version}」。`);
}

// 页面直链必须指向真实存在的 tag：入参要和仓库里的版本号一致。
function repoVersion(file) {
  const data = JSON.parse(readFileSync(join(ROOT, file), "utf8"));
  return data.version;
}
const pkgVersion = repoVersion("package.json");
const tauriVersion = repoVersion("src-tauri/tauri.conf.json");
if (version !== pkgVersion || version !== tauriVersion) {
  fail(
    `版本号与仓库不一致：入参 ${version}；package.json ${pkgVersion}；` +
      `src-tauri/tauri.conf.json ${tauriVersion}。先把版本号改一致。`,
  );
}

// 直链只能指向真实存在的产物，缺一个就不生成页面。
const zipFile = `Veyl-${version}-x64-setup.zip`;
const exeFile = `Veyl_${version}_x64-setup.exe`;
for (const file of [zipFile, exeFile]) {
  if (!existsSync(join(PACKAGES, file))) {
    fail(`缺少构建产物 build/packages/${file}，先打包再更新站点。`);
  }
}
const sha256 = createHash("sha256")
  .update(readFileSync(join(PACKAGES, zipFile)))
  .digest("hex");

function windowsRow({ downloadLabel, meta, shaLabel, button, exeLabel, allLabel }) {
  return [
    `        <div class="dl__row">`,
    `          <div>`,
    `            <div class="dl__name">Windows</div>`,
    `            <div class="dl__meta">v${version} · ${meta}</div>`,
    `            <div class="dl__meta dl__meta--sha">${shaLabel} · <code>${sha256}</code></div>`,
    `          </div>`,
    `          <div class="dl__action">`,
    `            <a class="btn" href="${RELEASES}/download/v${version}/${zipFile}" aria-label="${downloadLabel}">`,
    `              ${button} <span class="arrow" aria-hidden="true">↗</span>`,
    `            </a>`,
    `            <a class="dl__alt" href="${RELEASES}/download/v${version}/${exeFile}">${exeLabel}</a>`,
    `            <a class="dl__alt" href="${RELEASES}">${allLabel}</a>`,
    `          </div>`,
    `        </div>`,
  ];
}

const PAGES = [
  {
    file: "cloudflare/edge/public/index.html",
    row: windowsRow({
      downloadLabel: "下载 Windows 版",
      meta: "Windows 10 / 11 · x64 · ZIP（内含安装程序）",
      shaLabel: "SHA-256（ZIP）",
      button: "下载",
      exeLabel: "exe 直接下载 ↗",
      allLabel: "所有版本 ↗",
    }),
  },
  {
    file: "cloudflare/edge/public/en/index.html",
    row: windowsRow({
      downloadLabel: "Download for Windows",
      meta: "Windows 10 / 11 · x64 · ZIP (installer inside)",
      shaLabel: "SHA-256 (zip)",
      button: "Download",
      exeLabel: "Direct .exe download ↗",
      allLabel: "All releases ↗",
    }),
  },
];

const ROW_START = `        <div class="dl__row">`;
const ROW_END = `        </div>`;
const WINDOWS_NAME = `<div class="dl__name">Windows</div>`;

function countMatches(line, re) {
  return (line.match(re) || []).length;
}

// 在标记块内按行解析行 span，并校验闭合完整性；结构不合法直接 fail。
function parseRows(file, lines) {
  const starts = [];
  const ends = [];
  lines.forEach((line, i) => {
    const trimmed = line.trimEnd();
    if (trimmed === ROW_START) starts.push(i);
    else if (trimmed === ROW_END) ends.push(i);
  });
  if (starts.length !== ends.length) {
    fail(
      `${file} 的下载区里 <div class="dl__row"> 与 8 空格缩进 </div> 数量不配平` +
        `（${starts.length} 个起始、${ends.length} 个结束），疑似行未闭合。`,
    );
  }

  return starts.map((start, k) => {
    const end = ends[k];
    if (end === undefined || end <= start) {
      fail(`${file} 的下载区里第 ${k + 1} 个 <div class="dl__row"> 缺少 8 空格缩进的闭合 </div>。`);
    }
    let depth = 0;
    for (let i = start; i <= end; i++) {
      if (i > start && lines[i].trimEnd() === ROW_START) {
        fail(
          `${file} 的下载区里第 ${k + 1} 个行 span 内又出现新的 <div class="dl__row">，` +
            `行结构不完整。`,
        );
      }
      depth += countMatches(lines[i], /<div(?=[\s>])/g) - countMatches(lines[i], /<\/div>/g);
      if (i < end && depth <= 0) {
        fail(`${file} 的下载区里第 ${k + 1} 个行 span 提前闭合，行结构不完整。`);
      }
    }
    if (depth !== 0) {
      fail(
        `${file} 的下载区里第 ${k + 1} 个行 span 结束时 <div>/</div> 深度为 ${depth}（应为 0），` +
          `行结构不完整。`,
      );
    }
    return { start, end };
  });
}

// 只做校验与新内容计算，不写盘；两页全部通过后由调用方统一写入。
function planPage({ file, row }) {
  const path = join(ROOT, file);
  const source = readFileSync(path, "utf8");
  const startAt = source.indexOf(START);
  const endAt = source.indexOf(END);
  if (startAt === -1 || endAt === -1 || endAt < startAt) {
    fail(`在 ${file} 里找不到 ${START} … ${END} 标记块。`);
  }

  const lines = source.slice(startAt + START.length, endAt).split("\n");
  const rows = parseRows(file, lines);

  const windowsRows = rows.filter(({ start, end }) =>
    lines.slice(start, end + 1).some((line) => line.includes(WINDOWS_NAME)),
  );
  if (windowsRows.length !== 1) {
    fail(
      `${file} 的下载区里应恰好有 1 个含 ${WINDOWS_NAME} 的行，` +
        `实际找到 ${windowsRows.length} 个。`,
    );
  }

  const { start, end } = windowsRows[0];
  const eol = lines[start].endsWith("\r") ? "\r" : "";
  const nextLines = [
    ...lines.slice(0, start),
    ...row.map((line) => line + eol),
    ...lines.slice(end + 1),
  ];
  const next =
    source.slice(0, startAt + START.length) + nextLines.join("\n") + source.slice(endAt);
  return { file, path, changed: next !== source, next };
}

const plans = PAGES.map(planPage);
for (const plan of plans) {
  if (plan.changed) writeFileSync(plan.path, plan.next);
}
for (const plan of plans) {
  console.log(
    plan.changed
      ? `${plan.file}：Windows 行已更新到 v${version}。`
      : `${plan.file}：Windows 行已是 v${version}，无变化。`,
  );
}

console.log(`下一步（先确认再部署）：`);
console.log(`  1) 在草稿 release 上传（或发布时一并上传）以下资产：`);
console.log(`     - build/packages/${zipFile}`);
console.log(`     - build/packages/${exeFile}`);
console.log(`     - build/packages/SHA256SUMS.txt`);
console.log(`  2) 确认 GitHub 上 v${version} 的 release 已发布（不是草稿），且以上资产都在；`);
console.log(`  3) cd cloudflare/edge && npm run deploy`);
console.log("release 未发布时直链必然 404，脚本跑完不等于能下载。");
