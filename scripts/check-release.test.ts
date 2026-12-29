import { expect, test } from "bun:test";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { productName, version } from "../src-tauri/tauri.conf.json";
import { checkRelease } from "./check-release";

const tag = `v${version}`;

test("the checkout agrees on the release version and rejects another tag", async () => {
  await checkRelease(tag);
  await expect(checkRelease(`${tag}-other`)).rejects.toThrow("Expected release tag");
});

test("draft metadata must match the local NSIS assets and the fork", async () => {
  const dir = await mkdtemp(join(tmpdir(), "floorpov-release-"));
  const installer = `${productName}_${version}_x64-setup.exe`;
  const entry = {
    url: `https://github.com/RobDeFlop/FloorPoV/releases/download/${tag}/${installer}`,
    signature: "fixture",
  };
  const manifest = {
    version,
    platforms: { "windows-x86_64": entry, "windows-x86_64-nsis": { ...entry } },
  };
  const save = () => Bun.write(join(dir, "latest.json"), JSON.stringify(manifest));
  try {
    await expect(checkRelease(tag, dir)).rejects.toThrow("Missing or empty");
    await Bun.write(join(dir, installer), "synthetic placeholder");
    await Bun.write(join(dir, `${installer}.sig`), " \n");
    await expect(checkRelease(tag, dir)).rejects.toThrow("Empty updater signature");
    await Bun.write(join(dir, `${installer}.sig`), "fixture\n");
    await save();
    await checkRelease(tag, dir);

    manifest.version = "0.0.0-wrong";
    await save();
    await expect(checkRelease(tag, dir)).rejects.toThrow("Wrong manifest version");
    manifest.version = version;
    manifest.platforms["windows-x86_64-nsis"].signature = "different";
    await save();
    await expect(checkRelease(tag, dir)).rejects.toThrow("signature metadata");
    manifest.platforms["windows-x86_64-nsis"].signature = "fixture";
    entry.url = "https://example.invalid/another-installer.exe";
    await save();
    await expect(checkRelease(tag, dir)).rejects.toThrow("Wrong windows-x86_64 URL");
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
