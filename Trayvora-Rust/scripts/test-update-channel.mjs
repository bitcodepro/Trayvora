import { test } from "node:test";
import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { makePolicy, policyKey, signingBytes, signUpdate, verifyUpdate } from "./update-channel.mjs";

const { publicKey, privateKey } = generateKeyPairSync("ed25519");
const policy = makePolicy(publicKey, "https://updates.example.test/rust/manifest.json");
const asset = "https://updates.example.test/rust/Trayvora-0.2.0.exe";
const exe = Buffer.alloc(512);
exe.write("MZ");
exe.writeUInt32LE(64, 60);
exe.write("PE", 64);
exe.writeUInt16LE(0x8664, 68);
exe.writeUInt16LE(240, 84);
exe.writeUInt16LE(2, 86);
exe.writeUInt16LE(0x20b, 88);
exe.writeUInt32LE(16, 196);
const build = (url=asset, bytes=exe, key=privateKey) => signUpdate(policy, "0.2.0", bytes, url, key);
const check = (envelope, bytes=exe) => verifyUpdate(policy, envelope, "0.2.0", bytes);

test("native signing format uses fixed little-endian fields and domain separation", () => {
  const bytes = signingBytes({schema:1,product:"A",channel:"B",artifact:"C",arch:"D",version:"E",size:513,sha256:"F",assetUrl:"G"});
  assert.equal(bytes.subarray(0,33).toString(), "TRAYVORA-RUST-PORTABLE-UPDATE\0v1\0");
  assert.equal(bytes.subarray(33).toString("hex"),
    "0100000001000000410100000042010000004301000000440100000045010200000000000001000000460100000047");
});

test("valid native update, changed file, altered URL and wrong signing key", () => {
  const signed = build();
  check(JSON.parse(JSON.stringify(signed)));
  const edited = Buffer.from(exe);
  edited[511]++;
  assert.throws(() => check(signed, edited));
  signed.payload.assetUrl = "https://updates.example.test/another.exe";
  assert.throws(() => check(signed));
  assert.throws(() => build(asset, exe, generateKeyPairSync("ed25519").privateKey));
});

test("unapproved origins, invalid versions, invalid headers, managed binaries and malformed policies", () => {
  for (const url of ["http://updates.example.test/a.exe", "https://other.example.test/a.exe", asset+"?tag", asset+"#", asset+".zip"]) {
    assert.throws(() => build(url));
  }
  assert.throws(() => signUpdate(policy, "0.02.0", exe, asset, privateKey));
  const managed = Buffer.from(exe);
  managed[312] = 1;
  assert.throws(() => build(asset, managed));
  assert.throws(() => build(asset, Buffer.alloc(1000)));
  assert.throws(() => policyKey({...policy, privateKey:"unwanted"}));
});
