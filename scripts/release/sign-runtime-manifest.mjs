#!/usr/bin/env node
// sign-runtime-manifest.mjs — 生成并签名运行时升级清单信封。
//
// 数据源只有一份：随包安装清单 src-tauri/assets/runtime-manifest.json。
// 客户端解析的是 UpdateManifest（version/url/sha256/size），与安装清单形状不同，
// 所以这里做一次显式转换，不要再手工拼 payload。
//
// 用法：
//   node scripts/release/sign-runtime-manifest.mjs --out /tmp/runtime-envelope.json
//   cd cloudflare/control-plane && npx wrangler secret put RUNTIME_MANIFEST < /tmp/runtime-envelope.json
//
// 密钥：默认 ~/keys/veyl/runtime-update-manifest-ed25519-signing.key（PKCS#8 PEM），
//       可用 --key 或 VEYL_RUNTIME_SIGNING_KEY 覆盖；key_id 默认 prod。
// 守卫：
//   - 签名密钥的公钥必须与 src-tauri/runtime-update-pubkeys.txt 里对应 key_id 一致；
//     轮换过渡期可用 --allow-unlisted-key 放行尚未进仓库的新 key。
//   - 信封超过 Workers secret 单条 5 KB 上限直接失败。
// 私钥只从文件读入内存，不打印、不落盘。

import { createHash, createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const DEFAULT_INSTALL_MANIFEST = join(ROOT, "src-tauri/assets/runtime-manifest.json");
const PUBKEYS_FILE = join(ROOT, "src-tauri/runtime-update-pubkeys.txt");
const DEFAULT_KEY = join(homedir(), "keys/veyl/runtime-update-manifest-ed25519-signing.key");
/** Cloudflare 只写「5 KB」；按 5000 字节保守取值，超过 4500 提醒。 */
const MAX_ENVELOPE_BYTES = 5000;
const WARN_ENVELOPE_BYTES = 4500;

// 客户端按这些字面量精确筛选，写错不会报错，只会永远匹配不到候选。
const PLATFORMS = new Set(["darwin", "windows", "linux"]);
const ARCHS = new Set(["arm64", "x86_64"]);
const FORMATS = new Set(["tar.gz", "zip"]);
const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$/;

function fail(message) {
	console.error(`错误：${message}`);
	process.exit(1);
}

function usage() {
	const lines = readFileSync(fileURLToPath(import.meta.url), "utf8")
		.split("\n")
		.slice(1)
		.filter((line) => line.startsWith("//"))
		.map((line) => line.replace(/^\/\/ ?/, ""));
	console.log(lines.join("\n"));
}

function parseArgs(argv) {
	const options = {
		out: null,
		key: process.env.VEYL_RUNTIME_SIGNING_KEY || DEFAULT_KEY,
		keyId: process.env.VEYL_RUNTIME_KEY_ID || "prod",
		installManifest: DEFAULT_INSTALL_MANIFEST,
		allowUnlistedKey: false,
	};
	for (let i = 0; i < argv.length; i += 1) {
		const arg = argv[i];
		const value = () => {
			i += 1;
			if (i >= argv.length) fail(`参数 ${arg} 缺少取值`);
			return argv[i];
		};
		if (arg === "--out") options.out = value();
		else if (arg === "--key") options.key = value();
		else if (arg === "--key-id") options.keyId = value();
		else if (arg === "--install-manifest") options.installManifest = value();
		else if (arg === "--allow-unlisted-key") options.allowUnlistedKey = true;
		else if (arg === "--help" || arg === "-h") {
			usage();
			process.exit(0);
		} else fail(`未知参数：${arg}`);
	}
	return options;
}

function parsePubkeys(raw) {
	const keys = new Map();
	for (const item of raw.split(",")) {
		const [id, hex] = item.trim().split("=");
		if (!id || !hex) continue;
		keys.set(id.trim(), hex.trim().toLowerCase());
	}
	return keys;
}

function buildPayload(install) {
	if (!Array.isArray(install.releases) || install.releases.length === 0) {
		fail("安装清单里没有 releases");
	}
	const releases = install.releases.map((release, index) => {
		const artifact = release.artifact ?? {};
		const label = `releases[${index}]`;
		if (typeof release.upstream_version !== "string" || !SEMVER.test(release.upstream_version)) {
			fail(`${label} 的 upstream_version 不是 semver：${release.upstream_version}`);
		}
		if (!PLATFORMS.has(release.platform)) {
			fail(`${label} 的 platform 不在白名单（darwin/windows/linux）：${release.platform}`);
		}
		if (!ARCHS.has(release.arch)) {
			fail(`${label} 的 arch 不在白名单（arm64/x86_64）：${release.arch}`);
		}
		if (!FORMATS.has(artifact.format)) {
			fail(`${label} 的 artifact.format 不在白名单（tar.gz/zip）：${artifact.format}`);
		}
		if (typeof artifact.url !== "string" || !/^https:\/\//.test(artifact.url)) {
			fail(`${label} 的 artifact.url 不是 HTTPS 地址`);
		}
		if (typeof artifact.sha256 !== "string" || !/^[0-9a-f]{64}$/.test(artifact.sha256)) {
			fail(`${label} 的 artifact.sha256 不是 64 位十六进制`);
		}
		if (!Number.isSafeInteger(artifact.size) || artifact.size <= 0) {
			fail(`${label} 的 artifact.size 不是正整数`);
		}
		return {
			version: release.upstream_version,
			platform: release.platform,
			arch: release.arch,
			url: artifact.url,
			sha256: artifact.sha256,
			size: artifact.size,
			format: artifact.format,
			yanked: Boolean(release.yanked),
		};
	});
	return {
		schema: 1,
		channel: install.channel ?? "stable",
		generated_at: new Date().toISOString(),
		releases,
	};
}

function main() {
	const options = parseArgs(process.argv.slice(2));
	const install = JSON.parse(readFileSync(options.installManifest, "utf8"));
	const payload = buildPayload(install);
	const payloadBytes = Buffer.from(`${JSON.stringify(payload, null, 2)}\n`, "utf8");

	const privateKey = createPrivateKey({ key: readFileSync(options.key), format: "pem" });
	if (privateKey.asymmetricKeyType !== "ed25519") {
		fail(`私钥不是 Ed25519（${privateKey.asymmetricKeyType ?? "未知"}）：${options.key}`);
	}
	const publicKey = createPublicKey(privateKey);
	const signature = sign(null, payloadBytes, privateKey);
	if (!verify(null, payloadBytes, publicKey, signature)) {
		fail("自检失败：生成的签名无法用自己的公钥验证");
	}

	const pubHex = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url").toString("hex");
	const listed = parsePubkeys(readFileSync(PUBKEYS_FILE, "utf8"));
	const expected = listed.get(options.keyId);
	if (expected && expected !== pubHex) {
		fail(`签名密钥与 ${PUBKEYS_FILE} 里 key_id=${options.keyId} 的公钥不一致`);
	}
	if (!expected && !options.allowUnlistedKey) {
		fail(`公钥文件里没有 key_id=${options.keyId}；轮换期请显式加 --allow-unlisted-key`);
	}

	const envelope = Buffer.from(
		JSON.stringify({
			payload: payloadBytes.toString("base64"),
			sig: signature.toString("base64"),
			key_id: options.keyId,
		}),
		"utf8",
	);
	if (envelope.length > MAX_ENVELOPE_BYTES) {
		fail(`信封 ${envelope.length} 字节，超过 Workers secret 单条上限 ${MAX_ENVELOPE_BYTES}`);
	}
	if (envelope.length > WARN_ENVELOPE_BYTES) {
		console.error(`警告：信封 ${envelope.length} 字节，接近 secret 上限 ${MAX_ENVELOPE_BYTES}`);
	}

	// stdout 与 --out 写同一字节串，日志里的 sha256 就是实际写入内容；先写临时文件再 rename，
	// 失败不会留下可被误发的旧信封。
	if (options.out) {
		const temp = `${options.out}.tmp-${process.pid}`;
		writeFileSync(temp, envelope);
		renameSync(temp, options.out);
	} else {
		process.stdout.write(envelope);
	}

	const digest = createHash("sha256").update(envelope).digest("hex");
	console.error(
		[
			`key_id=${options.keyId} 公钥=${pubHex}`,
			`generated_at=${payload.generated_at} releases=${payload.releases.length}`,
			`信封 ${envelope.length} 字节 sha256=${digest}`,
			options.out ? `已写入 ${options.out}` : "已输出到 stdout",
		].join("\n"),
	);
}

main();
