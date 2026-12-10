#!/usr/bin/env node
//
// 用法：
//   node scripts/release/assemble-update-manifest.mjs --env prod [--deploy]
//   node scripts/release/assemble-update-manifest.mjs --env dev  [--deploy]
//   node scripts/release/assemble-update-manifest.mjs --env prod --dry-run
//
// 从 GitHub Release 上**真实存在的**资产读取 .sig，生成
// cloudflare/control-plane/src/update/latest.{prod,dev}.json。
// 清单由控制面 Worker 导入并随部署生效，所以资产与清单必须成对更新。
//
// 规则：
//   - 先传资产、再发清单：release 还是草稿时直接拒绝（草稿资产匿名不可下载，
//     客户端会拿到 401/404）。
//   - prod 必须三个平台键齐全，缺一个就非零退出；dev 允许缺，缺的平台整键省略
//     （不写占位签名——占位会让下载路由把一个不存在的资产当成可下载）。
//   - 每份 .sig 的 key id 必须与 tauri.conf.json 的 updater 公钥一致；
//     不配对时构建和上传都会全绿，但客户端会静默验签失败。
//   - 清单是仓库文件：写完必须提交。--deploy 只部署**已提交**的清单，
//     否则下次从干净树部署会把工作区里的新清单回退成旧版本。
//   - 只写清单文件；--deploy 才会部署 Worker。--dry-run 只读不写。
//   - 签名只校验格式与 key id、只报长度，不打印内容。

import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "../..");
const REPO = "aiwithblockchain/veyl";

const HOSTS = {
  prod: "https://veyl-api.dessage.org",
  dev: "https://veyl-dev-api.dessage.org",
};
const MANIFESTS = {
  prod: "cloudflare/control-plane/src/update/latest.prod.json",
  dev: "cloudflare/control-plane/src/update/latest.dev.json",
};
const REQUIRED_PLATFORMS = ["darwin-aarch64", "darwin-x86_64", "windows-x86_64"];
const TAURI_CONF = "src-tauri/tauri.conf.json";

// 资产名必须与 release.sh / release-windows.ps1 上传时用的名字逐字一致：
// Worker 只放行清单里出现过的资产名。
function assetNames(version) {
  return {
    "darwin-aarch64": `Veyl_${version}_aarch64.app.tar.gz`,
    "darwin-x86_64": `Veyl_${version}_x64.app.tar.gz`,
    "windows-x86_64": `Veyl_${version}_x64-setup.exe`,
  };
}

function fail(message) {
  console.error(`assemble-update-manifest: ${message}`);
  process.exit(1);
}

function parseArgs(argv) {
  const args = { env: null, version: null, notes: null, pubDate: null, deploy: false, dryRun: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    switch (arg) {
      case "--env":
        args.env = argv[++i] ?? null;
        break;
      case "--version":
        args.version = argv[++i] ?? null;
        break;
      case "--notes":
        args.notes = argv[++i] ?? null;
        break;
      case "--pub-date":
        args.pubDate = argv[++i] ?? null;
        break;
      case "--deploy":
        args.deploy = true;
        break;
      case "--dry-run":
        args.dryRun = true;
        break;
      case "-h":
      case "--help":
        console.log(
          [
            "用法：node scripts/release/assemble-update-manifest.mjs --env prod|dev [选项]",
            "  --version <x.y.z>   默认读 package.json（必须与仓库版本一致）",
            "  --notes <文本>      默认用 GitHub release 的说明",
            "  --pub-date <ISO>    默认当前 UTC 时间",
            "  --deploy            写入清单后部署控制面 Worker",
            "  --dry-run           只读、只打印，不写文件不部署",
          ].join("\n"),
        );
        process.exit(0);
        break;
      default:
        fail(`未知参数：${arg}（见 --help）`);
    }
  }
  return args;
}

function repoVersion() {
  return JSON.parse(readFileSync(join(ROOT, "package.json"), "utf8")).version;
}

function gh(args, { raw = false } = {}) {
  const result = spawnSync("gh", args, {
    encoding: raw ? "buffer" : "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error) {
    fail(`无法执行 gh：${result.error.message}（需要 gh CLI 且已登录）`);
  }
  if (result.status !== 0) {
    const stderr = result.stderr ? result.stderr.toString().trim() : "";
    fail(`gh ${args.join(" ")} 失败：${stderr || `退出码 ${result.status}`}`);
  }
  return result.stdout;
}

function fetchRelease(tag) {
  const text = gh(["api", `repos/${REPO}/releases/tags/${tag}`]);
  try {
    return JSON.parse(text);
  } catch {
    fail(`无法解析 release ${tag} 的 JSON`);
  }
}

/** 直接读资产内容：.sig 只有几百字节，不落盘。 */
function fetchAssetText(asset) {
  const output = gh(
    ["api", `repos/${REPO}/releases/assets/${asset.id}`, "-H", "Accept: application/octet-stream"],
    { raw: true },
  );
  return output.toString("utf8").trim();
}

function checkSignature(text, assetName) {
  // Tauri 的 .sig 是单行 base64（minisign 签名块），解码后以 "untrusted comment:" 开头，
  // base64 前缀因此是 dW50。
  if (!/^dW50[A-Za-z0-9+/=]+$/.test(text)) {
    fail(
      `签名格式异常：${assetName}（长度 ${text.length}，应为单行 base64 且以 dW50 开头）。` +
        "先确认上传的是 Tauri 产出的 .sig，不是别的东西。",
    );
  }
}

/**
 * minisign 的 key id 是签名块/公钥块的第 2..10 字节（前两字节是算法标识）。
 * .sig 与公钥都是「base64 包一层文本、文本里再一行 base64 数据块」的格式。
 *
 * 不能靠 base64 前缀猜数据块：算法字节 `Ed`（legacy）编码后是 `RW…`，
 * 而 updater 实际用的 `ED`（prehashed）是 `RU…`。按解码后的算法字节判定。
 */
function minisignKeyId(encoded, label) {
  let text;
  try {
    text = Buffer.from(encoded.trim(), "base64").toString("utf8");
  } catch {
    fail(`${label} 不是合法的 base64`);
  }
  for (const line of text.split(/\r?\n/).map((l) => l.trim())) {
    if (line === "" || !/^[A-Za-z0-9+/=]+$/.test(line)) continue; // 跳过注释行
    const blob = Buffer.from(line, "base64");
    if (blob.length < 10) continue;
    const algorithm = blob.subarray(0, 2).toString("latin1");
    if (algorithm !== "Ed" && algorithm !== "ED") continue;
    return blob.subarray(2, 10);
  }
  fail(`${label} 里找不到 minisign 数据块（算法字节既不是 Ed 也不是 ED）`);
}

/** 配置里公钥的 key id；私钥配错时，所有已发出的客户端都会静默验签失败。 */
function configuredKeyId() {
  let conf;
  try {
    conf = JSON.parse(readFileSync(join(ROOT, TAURI_CONF), "utf8"));
  } catch {
    fail(`读取 ${TAURI_CONF} 失败`);
  }
  const pubkey = conf?.plugins?.updater?.pubkey;
  if (typeof pubkey !== "string" || pubkey === "") {
    fail(`${TAURI_CONF} 缺少 plugins.updater.pubkey`);
  }
  return minisignKeyId(pubkey, `${TAURI_CONF} 的 updater 公钥`);
}

function keyIdHex(id) {
  // minisign 的注释与文档按大端展示 key id（blob 里是小端字节序）。
  return Buffer.from(id).reverse().toString("hex").toUpperCase();
}

/** 清单是仓库文件：相对 HEAD 有未提交改动时，干净树部署会把它回退。 */
function manifestIsCommitted(repoRelativePath) {
  const result = spawnSync("git", ["-C", ROOT, "status", "--porcelain", "--", repoRelativePath], {
    encoding: "utf8",
  });
  if (result.error) fail(`无法执行 git：${result.error.message}`);
  if (result.status !== 0) fail(`git status 失败：${(result.stderr || "").trim() || result.status}`);
  return result.stdout.trim() === "";
}

function isoSeconds(value) {
  if (!value) return null;
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return null;
  return date.toISOString().replace(/\.\d{3}Z$/, "Z");
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.env !== "prod" && args.env !== "dev") {
    fail("--env 必须是 prod 或 dev");
  }

  const env = args.env;
  const version = args.version ?? repoVersion();
  if (!/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(version)) {
    fail(`版本号不合法：${version}`);
  }
  const pkgVersion = repoVersion();
  if (args.version && args.version !== pkgVersion) {
    fail(
      `--version ${args.version} 与仓库版本 ${pkgVersion} 不一致。` +
        "清单版本必须等于实际构建的包版本，先改 package.json / Cargo.toml / tauri.conf.json。",
    );
  }

  const tag = env === "dev" ? `update-dev-${version}` : `v${version}`;
  const manifestPath = join(ROOT, MANIFESTS[env]);
  const deployCmd = [
    "npm",
    "--prefix",
    "cloudflare/control-plane",
    "run",
    env === "dev" ? "deploy:dev" : "deploy",
  ];

  console.log(`== 组装更新清单（${env}）==`);
  console.log(`版本：${version}`);
  console.log(`标签：${tag}`);
  console.log(`清单：${MANIFESTS[env]}`);
  console.log("");

  const release = fetchRelease(tag);
  if (release.draft) {
    fail(
      `release ${tag} 还是草稿。草稿资产匿名不可下载，先到 GitHub 上发布它，再组装清单。` +
        "（dev 包应发成已发布的 pre-release。）",
    );
  }
  if (release.tag_name !== tag) {
    fail(`release 标签不匹配：期望 ${tag}，拿到 ${release.tag_name}`);
  }
  if (env === "dev" && !release.prerelease) {
    console.warn(`警告：${tag} 不是 pre-release。dev 包按要求应发布成 pre-release。`);
  }

  const byName = new Map((release.assets ?? []).map((asset) => [asset.name, asset]));
  const expected = assetNames(version);
  const platforms = {};
  const missing = [];
  const expectedKeyId = configuredKeyId();
  console.log(`公钥 key id：${keyIdHex(expectedKeyId)}（${TAURI_CONF}）`);

  for (const key of REQUIRED_PLATFORMS) {
    const name = expected[key];
    const asset = byName.get(name);
    const sigAsset = byName.get(`${name}.sig`);
    if (!asset) {
      missing.push(`${key}（资产 ${name}）`);
      continue;
    }
    if (!sigAsset) {
      missing.push(`${key}（签名 ${name}.sig）`);
      continue;
    }
    const signature = fetchAssetText(sigAsset);
    checkSignature(signature, `${name}.sig`);
    // 私钥放错或换了私钥没换公钥时，构建与上传都会全绿，但所有客户端静默验签失败。
    const sigKeyId = minisignKeyId(signature, `${name}.sig`);
    if (!sigKeyId.equals(expectedKeyId)) {
      fail(
        `私钥与公钥不是一对：${name}.sig 的 key id 是 ${keyIdHex(sigKeyId)}，` +
          `${TAURI_CONF} 里公钥的 key id 是 ${keyIdHex(expectedKeyId)}。\n` +
          "用这对密钥签出的包，已发布客户端会全部验签失败。先确认钥匙串里的私钥与配置里的公钥来源一致。",
      );
    }
    platforms[key] = {
      signature,
      url: `${HOSTS[env]}/v1/update/download/${encodeURIComponent(name)}`,
    };
    console.log(`  ${key}：${name}（签名 ${signature.length} 字节，key id 匹配）`);
  }

  if (missing.length > 0) {
    if (env === "prod") {
      fail(
        `prod 清单要求三个平台齐全，缺少：\n  - ${missing.join("\n  - ")}\n` +
          "先把两个平台的发布脚本都跑完并发布 release，再组装 prod 清单。",
      );
    }
    console.warn(`dev 允许缺平台，以下平台整键省略：\n  - ${missing.join("\n  - ")}`);
  }

  if (Object.keys(platforms).length === 0) {
    fail(`没有找到任何可用平台资产（tag ${tag}）。先运行对应平台的发布脚本上传资产。`);
  }

  const notes = args.notes ?? (release.body ?? "").trim() ?? "";
  const manifest = {
    version,
    // 用 release 的发布时间而不是当前时间：同一 release 重跑要写出同样的字节，
    // 否则 --deploy 前的「已提交」检查永远过不去。
    pub_date:
      args.pubDate ??
      isoSeconds(release.published_at) ??
      isoSeconds(release.created_at) ??
      new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
    notes: notes || `更新到 v${version}`,
    platforms,
  };
  const json = `${JSON.stringify(manifest, null, 2)}\n`;

  console.log("");
  console.log("清单内容：");
  console.log(json);

  if (args.dryRun) {
    console.log(`dry-run：未写入 ${MANIFESTS[env]}，未部署 Worker。`);
    console.log(`将要部署：${deployCmd.join(" ")}`);
    return;
  }

  writeFileSync(manifestPath, json);
  console.log(`已写入 ${MANIFESTS[env]}`);
  console.log("");
  console.log("注意：清单是仓库文件，必须提交：");
  console.log(`  git add ${MANIFESTS[env]} && git commit`);
  console.log("  未提交时，下次从干净树部署会把它回退成仓库里的旧版本（占位 0.0.0），");
  console.log("  客户端静默收不到更新，而且没有任何报错。");

  if (!args.deploy) {
    console.log("");
    console.log("下一步（先提交清单，再部署控制面）：");
    console.log(`  ${deployCmd.join(" ")}`);
    console.log("或提交后重跑本脚本并加 --deploy。");
    return;
  }

  // --deploy 只部署已提交的清单：工作区版本一旦没进提交，干净树部署会把它回退。
  if (!manifestIsCommitted(MANIFESTS[env])) {
    fail(
      `清单 ${MANIFESTS[env]} 还有未提交改动，已停止部署。\n` +
        `  先提交它，再重跑本脚本加 --deploy（同一 release 下内容不变）：\n` +
        `  git add ${MANIFESTS[env]} && git commit -m "chore(更新清单): ${env} ${version}"\n` +
        "  否则下次从干净树部署会把清单回退成旧版本，客户端静默收不到更新。",
    );
  }

  console.log("");
  console.log(`部署控制面（${env}）…`);
  // Windows 上无 shell 时 spawnSync 无法启动 npm.cmd（ENOENT），必须经 cmd 转一手；
  // 经 shell 时整条命令一次传入（参数数组 + shell 会触发 DEP0190 且参数不转义）。
  const result =
    process.platform === "win32"
      ? spawnSync(deployCmd.join(" "), { cwd: ROOT, stdio: "inherit", shell: true })
      : spawnSync(deployCmd[0], deployCmd.slice(1), { cwd: ROOT, stdio: "inherit" });
  if (result.error) fail(`部署失败：${result.error.message}`);
  if (result.status !== 0) fail(`部署失败（退出码 ${result.status}）`);
  console.log(`部署完成。验证：curl ${HOSTS[env]}/v1/update/latest`);
}

main();
