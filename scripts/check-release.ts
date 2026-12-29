import assert from "node:assert/strict";
import { join } from "node:path";
import pkg from "../package.json";
import config from "../src-tauri/tauri.conf.json";

// Check the configured destination against the fork, not a URL supplied by a draft.
const REPOSITORY = "https://github.com/RobDeFlop/FloorPoV";
const EXPECTED_TAG = `v${config.version}`;

export async function checkRelease(tag = EXPECTED_TAG, assets?: string): Promise<void> {
  const tauriDir = join(import.meta.dir, "../src-tauri");
  const cargo = Bun.TOML.parse(await Bun.file(join(tauriDir, "Cargo.toml")).text());
  const lock = Bun.TOML.parse(await Bun.file(join(tauriDir, "Cargo.lock")).text());
  const app = lock.package.find((entry: { name: string }) => entry.name === cargo.package.name);
  assert.equal(tag, EXPECTED_TAG, `Expected release tag ${EXPECTED_TAG}`);
  assert.equal(pkg.version, config.version, "package.json version differs from Tauri");
  assert.equal(cargo.package.version, config.version, "Cargo.toml version differs from Tauri");
  assert.equal(app?.version, config.version, "Cargo.lock app version differs from Tauri");
  const updater = config.plugins.updater;
  assert(updater.pubkey.trim(), "Missing updater public key");
  const [endpoint] = updater.endpoints;
  const suffix = "/releases/latest/download/latest.json";
  assert(
    updater.endpoints.length === 1 &&
      endpoint.endsWith(suffix) &&
      endpoint.slice(0, -suffix.length).toLowerCase() === REPOSITORY.toLowerCase(),
    "Unexpected updater endpoint",
  );
  const { active, createUpdaterArtifacts, targets } = config.bundle;
  assert(active && createUpdaterArtifacts && targets.includes("nsis"), "Expected NSIS updater artifacts");
  if (assets === undefined) return;
  assert(assets.trim(), "Expected an assets directory");

  const installer = `${config.productName}_${config.version}_x64-setup.exe`;
  const executable = Bun.file(join(assets, installer));
  assert(await executable.exists() && executable.size > 0, `Missing or empty ${installer}`);
  const signature = (await Bun.file(join(assets, `${installer}.sig`)).text()).trim();
  assert(signature, "Empty updater signature");
  const manifest = await Bun.file(join(assets, "latest.json")).json();
  assert.equal(manifest.version, config.version, "Wrong manifest version");
  const url = `${REPOSITORY}/releases/download/${tag}/${installer}`;
  for (const platform of ["windows-x86_64", "windows-x86_64-nsis"]) {
    const entry = manifest.platforms?.[platform];
    assert.equal(entry?.url, url, `Wrong ${platform} URL`);
    assert.equal(entry.signature, signature, `Wrong ${platform} signature metadata`);
  }
}

if (import.meta.main) {
  const [tag = EXPECTED_TAG, assets, ...extra] = Bun.argv.slice(2);
  try {
    assert(!extra.length, "Usage: bun run release:check [v<version> [assets-directory]]");
    await checkRelease(tag, assets);
    console.log(`${tag}: local configuration OK. Draft metadata: ${assets ? "matched" : "not checked"}.`);
    console.log("Not checked: signature validity, publication or installation.");
  } catch (error) {
    console.error("Release check failed:", error instanceof Error ? error.message : error);
    process.exitCode = 1;
  }
}
