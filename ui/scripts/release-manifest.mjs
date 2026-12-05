// Monta o `latest.json` que o app lê para se atualizar. Usado pelo workflow de release.
//   node scripts/release-manifest.mjs check v0.2.0   (antes do build: tag = versão?)
//   node scripts/release-manifest.mjs write v0.2.0   (depois do build: grava o manifesto)
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = "https://github.com/ViniCorrea/ammonite-bot";

export function checkTag(tag, version) {
  if (tag !== `v${version}`) throw new Error(`a tag ${tag} não bate com a versão ${version} do tauri.conf.json`);
}

export function readProtocolSource(rust) {
  const found = /pub const PROTOCOL_VERSION: u32 = (\d+);/.exec(rust);
  if (!found) throw new Error("PROTOCOL_VERSION não encontrado");
  return Number(found[1]);
}

export function buildManifest({ version, protocol, signature, url, date }) {
  return { version, protocol, pub_date: date, platforms: { "windows-x86_64": { signature, url } } };
}

function main([command, tag]) {
  const ui = join(dirname(fileURLToPath(import.meta.url)), "..");
  const { version } = JSON.parse(readFileSync(join(ui, "src-tauri/tauri.conf.json"), "utf8"));
  checkTag(tag, version);
  if (command === "check") return;
  if (command !== "write") throw new Error(`comando desconhecido: ${command}`);

  const bundle = join(ui, "src-tauri/target/release/bundle/nsis");
  const installer = `AMMOnite_${version}_x64-setup.exe`;
  // `readFileSync` falha se o instalador ou a assinatura não existirem: não se publica pela metade.
  // PERF: lê o instalador inteiro só para provar que existe; um `statSync` bastaria.
  readFileSync(join(bundle, installer));
  const manifest = buildManifest({
    version,
    protocol: readProtocolSource(readFileSync(join(ui, "../protocol/src/lib.rs"), "utf8")),
    signature: readFileSync(join(bundle, `${installer}.sig`), "utf8").trim(),
    url: `${REPO}/releases/download/${tag}/${installer}`,
    date: new Date().toISOString(),
  });
  writeFileSync(join(bundle, "latest.json"), JSON.stringify(manifest, null, 2));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main(process.argv.slice(2));
