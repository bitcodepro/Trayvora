// Offline publisher. Keep the private PEM on the signing host, outside the app and repository.
import { createHash, createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { readFileSync, statSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

function requireValue(valid, reason) {
  if (!valid) throw new Error(reason);
}

function url(text) {
  requireValue(typeof text === "string" && text.length <= 2048 && /^https:\/\/[^\s?#\\]+$/.test(text),
    "Use a direct HTTPS URL without a query or fragment.");
  const parsed = new URL(text);
  requireValue(!parsed.username && !parsed.password && parsed.href === text, "Use a canonical HTTPS URL without credentials.");
  return parsed;
}

function exactFields(value, keys) {
  requireValue(value && typeof value === "object" && Object.keys(value).length === keys.length &&
    keys.every(k => Object.hasOwn(value, k)), "Unexpected or missing JSON fields.");
}

export function makePolicy(publicKey, manifestUrl) {
  requireValue(publicKey.type === "public" && publicKey.asymmetricKeyType === "ed25519", "Expected an Ed25519 public key.");
  const bytes = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url");
  return { manifestUrl, approvedOrigin: url(manifestUrl).origin, publicKey: bytes.toString("base64") };
}

function githubBase(repository) {
  requireValue(typeof repository === "string" &&
    /^(?!-)[A-Za-z0-9-]{1,39}(?<!-)\/(?!\.{1,2}$)[A-Za-z0-9._-]{1,100}$/.test(repository),
    "Expected a public GitHub repository in owner/repo form.");
  return `https://github.com/${repository}/releases/download`;
}

export function makeGithubPolicy(publicKey, githubRepository) {
  const manifestUrl = githubBase(githubRepository) + "/trayvora-rust-channel/manifest.json";
  return { ...makePolicy(publicKey, manifestUrl), githubRepository };
}

export function policyKey(policy) {
  const fields = ["manifestUrl", "approvedOrigin", "publicKey"];
  if (Object.hasOwn(policy, "githubRepository")) {
    fields.push("githubRepository");
    requireValue(policy.manifestUrl === githubBase(policy.githubRepository) + "/trayvora-rust-channel/manifest.json",
      "Expected the pinned GitHub Releases manifest.");
  }
  exactFields(policy, fields);
  requireValue(url(policy.manifestUrl).origin === policy.approvedOrigin, "Channel origin mismatch.");
  const bytes = Buffer.from(policy.publicKey, "base64");
  requireValue(bytes.length === 32 && bytes.toString("base64") === policy.publicKey, "Expected a base64 Ed25519 public key.");
  return createPublicKey({ format: "jwk", key: { kty: "OKP", crv: "Ed25519", x: bytes.toString("base64url") } });
}

function le32(n) {
  const b = Buffer.alloc(4);
  b.writeUInt32LE(n);
  return b;
}

// Byte-for-byte equivalent to portable_update.rs::signing_bytes, independent of JSON ordering.
export function signingBytes(payload) {
  const bytes = [Buffer.from("TRAYVORA-RUST-PORTABLE-UPDATE\0v1\0"), le32(payload.schema)];
  const append = text => {
    const b = Buffer.from(text);
    bytes.push(le32(b.length), b);
  };
  for (const field of ["product", "channel", "artifact", "arch", "version"]) append(payload[field]);
  const size = Buffer.alloc(8);
  size.writeBigUInt64LE(BigInt(payload.size));
  bytes.push(size);
  append(payload.sha256);
  append(payload.assetUrl);
  return Buffer.concat(bytes);
}

export function manifest(policy, version, exe, assetUrl) {
  const asset = url(assetUrl);
  requireValue(asset.origin === policy.approvedOrigin && /\.exe$/i.test(asset.pathname) &&
    asset.href !== policy.manifestUrl, "The update must be a separate EXE on the pinned origin.");
  const part = "(0|[1-9][0-9]*)";
  requireValue(typeof version === "string" && version.length <= 64 &&
    new RegExp("^" + [part, part, part].join("\\.") + "$").test(version) &&
    version.split(".").every(n => BigInt(n) < (1n << 64n)), "Expected a stable version such as 1.2.3.");
  if (policy.githubRepository !== undefined) {
    requireValue(assetUrl === githubBase(policy.githubRepository) + "/trayvora-rust-v" + version + "/Trayvora-Rust.exe",
      "Expected the versioned executable from the pinned GitHub repository.");
  }
  requireValue(exe.length >= 256 && exe.length <= 512 * 1024 * 1024, "Invalid executable size.");
  const pe = exe.readUInt32LE(60), opt = pe + 24;
  requireValue(exe.readUInt16LE(0) === 0x5a4d && pe <= 60000 && opt + 240 <= exe.length &&
    exe.readUInt32LE(pe) === 0x4550 && exe.readUInt16LE(pe + 4) === 0x8664 &&
    (exe.readUInt16LE(pe + 22) & 0x2002) === 2 && exe.readUInt16LE(pe + 20) >= 240 &&
    opt + exe.readUInt16LE(pe + 20) <= exe.length && exe.readUInt16LE(opt) === 0x20b &&
    exe.readUInt32LE(opt + 108) >= 15 && exe.readBigUInt64LE(opt + 224) === 0n,
    "Expected the native Windows x64 executable.");
  return {
    schema: 1, product: "trayvora-rust", channel: "rust-portable", artifact: "portable-exe",
    arch: "windows-x86_64", version, size: exe.length,
    sha256: createHash("sha256").update(exe).digest("hex"), assetUrl
  };
}

export function verifyUpdate(policy, envelope, version, exe) {
  const key = policyKey(policy);
  exactFields(envelope, ["payload", "signature"]);
  const payload = envelope.payload;
  const expected = manifest(policy, version, exe, payload.assetUrl);
  exactFields(payload, Object.keys(expected));
  requireValue(Object.keys(expected).every(k => expected[k] === payload[k]), "The executable and manifest differ.");
  const sig = Buffer.from(envelope.signature, "base64");
  requireValue(sig.length === 64 && sig.toString("base64") === envelope.signature &&
    verify(null, signingBytes(payload), key, sig), "The signature does not match the pinned channel key.");
}

export function signUpdate(policy, version, exe, assetUrl, privateKey) {
  requireValue(privateKey.asymmetricKeyType === "ed25519", "Expected an Ed25519 signing key.");
  const payload = manifest(policy, version, exe, assetUrl);
  const signature = sign(null, signingBytes(payload), privateKey).toString("base64");
  const envelope = { payload, signature };
  verifyUpdate(policy, envelope, version, exe);
  return envelope;
}

function readJson(file, limit) {
  requireValue(statSync(file).size <= limit, "JSON file too large.");
  return JSON.parse(readFileSync(file, "utf8"));
}

function save(file, value) {
  writeFileSync(file, JSON.stringify(value, null, 2) + "\n", { flag: "wx" });
}

function main([command, ...args]) {
  const [file, second, third, output] = args;
  if (["init", "init-github"].includes(command) && args.length === 3) {
    const pem = readFileSync(file, "utf8");
    requireValue(pem.startsWith("-----BEGIN PUBLIC KEY-----"), "Supply a public SPKI PEM file.");
    const init = command === "init-github" ? makeGithubPolicy : makePolicy;
    save(third, init(createPublicKey(pem), second));
    return;
  }
  if (command === "check-policy" && args.length === 2) {
    const policy = readJson(file, 8192);
    policyKey(policy);
    // Only normalized, public fields can be staged by the installer.
    writeFileSync(second, JSON.stringify(policy, null, 2) + "\n");
    return;
  }
  requireValue((command === "sign" && args.length === 4) || (command === "verify" && args.length === 3),
    "Expected init, init-github, check-policy, sign, or verify. See RELEASE.md.");
  const policy = readJson(file, 8192);
  policyKey(policy);
  const exePath = resolve(second);
  requireValue(statSync(exePath).size <= 512 * 1024 * 1024, "Executable too large.");
  const exe = readFileSync(exePath);
  const info = spawnSync("pwsh.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
    "$ErrorActionPreference='Stop'; $item=Get-Item -LiteralPath $env:TRAYVORA_RELEASE_EXE; " +
    "if($item.VersionInfo.ProductName -notin @('Trayvora','Trayvora Rust')){exit 1}; " +
    "$item.VersionInfo.ProductVersion"], {
    encoding: "utf8", windowsHide: true, env: { ...process.env, TRAYVORA_RELEASE_EXE: exePath }
  });
  requireValue(info.status === 0, "Expected a Trayvora executable with Windows version metadata.");
  const version = info.stdout.trim();
  if (command === "verify") {
    verifyUpdate(policy, readJson(third, 32768), version, exe);
    console.log("Verified Trayvora " + version);
    return;
  }
  const keyFile = process.env.TRAYVORA_UPDATE_KEY_FILE;
  requireValue(keyFile, "Set TRAYVORA_UPDATE_KEY_FILE to the external Ed25519 private key file.");
  const key = createPrivateKey(readFileSync(keyFile));
  save(output, signUpdate(policy, version, exe, third, key));
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  try { main(process.argv.slice(2)); }
  catch (error) { console.error(error.message); process.exitCode = 1; }
}
