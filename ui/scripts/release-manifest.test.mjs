import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { buildManifest, checkTag, readProtocolSource } from "./release-manifest.mjs";

test("the tag must be v plus the app version", () => {
  checkTag("v0.2.0", "0.2.0");
  assert.throws(() => checkTag("v0.2.1", "0.2.0"));
  assert.throws(() => checkTag("0.2.0", "0.2.0"));
});

test("the protocol is read from the Rust source", () => {
  assert.equal(readProtocolSource("pub const PROTOCOL_VERSION: u32 = 9;"), 9);
  assert.throws(() => readProtocolSource("pub const OTHER: u32 = 9;"));
});

test("the manifest has the shape the updater reads, plus the protocol", () => {
  const manifest = buildManifest({
    version: "0.2.0",
    protocol: 9,
    signature: "sig",
    url: "https://x/y.exe",
    date: "2026-12-05T00:00:00Z",
  });
  assert.deepEqual(manifest, {
    version: "0.2.0",
    protocol: 9,
    pub_date: "2026-12-05T00:00:00Z",
    platforms: { "windows-x86_64": { signature: "sig", url: "https://x/y.exe" } },
  });
});

test("the app only accepts an installer signed for the announced version", () => {
  const conf = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8"));
  assert.equal(conf.plugins.updater.requireSignedVersion, true);
});

// A chave não pode estar no ambiente do build: ele roda o vite e os `build.rs` de toda a árvore.
test("only the signing step of the release workflow sees the key", () => {
  const workflow = readFileSync(new URL("../../.github/workflows/release.yml", import.meta.url), "utf8");
  const steps = workflow.split(/^ {6}- /m).slice(1);
  const withKey = steps.filter((step) => step.includes("secrets.TAURI_SIGNING"));
  assert.equal(withKey.length, 1);
  assert.match(withKey[0], /signer sign --app-version/);
  assert.doesNotMatch(withKey[0], /tauri build/);
  assert.match(workflow, /persist-credentials: false/);
});
