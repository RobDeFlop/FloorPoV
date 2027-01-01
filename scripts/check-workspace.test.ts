import { afterEach, expect, test } from "bun:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { checkDependencies, checkWorkspace, readMetadata } from "./check-workspace";

const directories: string[] = [];
afterEach(() => {
  for (const dir of directories.splice(0)) rmSync(dir, { recursive: true, force: true });
});

// Keep Cargo's working directory in the checkout so rustup uses rust-toolchain.toml.
function workspace(members: Record<string, string>, extra = ""): string {
  const dir = mkdtempSync(join(tmpdir(), "floorpov-workspace-"));
  directories.push(dir);
  const manifest = join(dir, "Cargo.toml");
  writeFileSync(manifest, `[workspace]
resolver = "2"
members = ${JSON.stringify(Object.keys(members).filter(name => name !== "external"))}
exclude = ["external"]
${extra}`);
  for (const [folder, declarations] of Object.entries(members)) {
    const path = join(dir, folder);
    mkdirSync(join(path, "src"), { recursive: true });
    writeFileSync(join(path, "src/lib.rs"), "");
    const name = folder === "external" ? "floorpov-capture" : folder;
    writeFileSync(join(path, "Cargo.toml"), `[package]
name = "${name}"
version = "${folder === "external" ? "2.0.0" : "1.0.0"}"
edition = "2021"
${declarations}`);
  }
  const lock = Bun.spawnSync(["cargo", "generate-lockfile", "--offline", "--manifest-path", manifest]);
  if (lock.exitCode !== 0) throw new Error(lock.stderr.toString());
  return manifest;
}

test("the app can coordinate all five libraries and WCL can use combat-log", () => {
  const manifest = workspace({
    FloorPoV: `[dependencies]
floorpov-recording = { path = "../floorpov-recording" }
floorpov-wcl = { path = "../floorpov-wcl" }
floorpov-storage = { path = "../floorpov-storage" }
floorpov-capture = { path = "../floorpov-capture" }
floorpov-combat-log = { path = "../floorpov-combat-log" }`,
    "floorpov-wcl": `[dependencies]
parser = { package = "floorpov-combat-log", path = "../floorpov-combat-log" }`,
    "floorpov-recording": "",
    "floorpov-storage": "",
    "floorpov-capture": "",
    "floorpov-combat-log": "",
  });
  checkWorkspace(manifest);
});

const capture = "floorpov-capture = { path = '../floorpov-capture' }";
const alias = "alias = { package = 'floorpov-capture', path = '../floorpov-capture' }";
const optional = "floorpov-capture = { path = '../floorpov-capture', optional = true }";
for (const [scenario, table, declaration, kind] of [
  ["direct", "dependencies", capture, "normal"],
  ["renamed", "dependencies", alias, "normal"],
  ["optional", "dependencies", optional, "normal"],
  ["inactive target", "target.'cfg(any())'.dependencies", capture, "normal"],
  ["build", "build-dependencies", capture, "build"],
  ["dev", "dev-dependencies", capture, "dev"],
]) {
  test(`rejects recording -> capture (${scenario})`, () => {
    const manifest = workspace({
      "floorpov-recording": `[${table}]\n${declaration}`,
      "floorpov-capture": "",
    });
    expect(() => checkWorkspace(manifest)).toThrow(`floorpov-recording -> floorpov-capture (${kind})`);
  });
}

function makeCaptureBinaryOnly(manifest: string): void {
  const src = join(manifest, "../floorpov-capture/src");
  renameSync(join(src, "lib.rs"), join(src, "main.rs"));
}

test("checks declarations even when Cargo drops a binary-only provider from the graph", () => {
  const manifest = workspace({
    "floorpov-recording": `[dependencies]\n${capture}`,
    "floorpov-capture": "",
  });
  makeCaptureBinaryOnly(manifest);
  expect(() => checkWorkspace(manifest)).toThrow("floorpov-recording -> floorpov-capture (normal)");
});

const capturePatch = "[patch.crates-io]\nfloorpov-capture = { path = 'floorpov-capture' }";

test("a registry dependency patched to a member uses the resolved package ID", () => {
  const manifest = workspace({
    "floorpov-recording": "[dependencies]\nfloorpov-capture = '1'",
    "floorpov-capture": "",
  }, capturePatch);
  expect(() => checkWorkspace(manifest)).toThrow(
    "Forbidden workspace dependency: floorpov-recording -> floorpov-capture (normal)",
  );
});

test("fails closed when Cargo omits a registry patch to a binary-only member", () => {
  const manifest = workspace({
    "floorpov-recording": "[dependencies]\nfloorpov-capture = '1'",
    "floorpov-capture": "",
  }, capturePatch);
  makeCaptureBinaryOnly(manifest);
  expect(() => checkWorkspace(manifest)).toThrow(
    "Cannot verify dependency: floorpov-recording -> floorpov-capture (normal)",
  );
});

function omittedPatchWithExternalAlias(): string {
  const manifest = workspace({
    "floorpov-recording": `[build-dependencies]
floorpov-capture = "1"
other = { package = "floorpov-capture", path = "../external" }`,
    "floorpov-capture": "",
    external: "",
  }, capturePatch);
  makeCaptureBinaryOnly(manifest);
  return manifest;
}

test("a resolved external alias cannot hide an omitted patch of the same name and kind", () => {
  const manifest = omittedPatchWithExternalAlias();
  expect(() => checkWorkspace(manifest)).toThrow("floorpov-recording -> floorpov-capture (build)");
});

for (const duplicate of ["edge", "dep_kinds entry"]) {
  test(`a duplicate external ${duplicate} cannot verify an omitted patch`, () => {
    const metadata = readMetadata(omittedPatchWithExternalAlias());
    const recording = metadata.packages.find(pkg => pkg.name === "floorpov-recording");
    assert(recording);
    const node = metadata.resolve.nodes.find(node => node.id === recording.id);
    assert(node);
    const [edge] = node.deps;
    if (duplicate === "edge") node.deps.push(structuredClone(edge));
    else edge.dep_kinds.push({ ...edge.dep_kinds[0] });
    expect(() => checkDependencies(metadata)).toThrow(
      "Duplicate resolved dependency: floorpov-recording -> floorpov-capture (build)",
    );
  });
}

test("distinct aliases, kinds and targets can resolve packages with the same name", () => {
  checkWorkspace(workspace({
    FloorPoV: `[dependencies]
floorpov-capture = "1"
other = { package = "floorpov-capture", path = "../external" }
[build-dependencies]
floorpov-capture = "1"
[target.'cfg(windows)'.dependencies]
floorpov-capture = "1"`,
    "floorpov-capture": "",
    external: "",
  }, capturePatch));
});

test("a registry patch to a verified external package can share a member's name", () => {
  checkWorkspace(workspace({
    "floorpov-recording": "[dependencies]\nalias = { package = 'floorpov-capture', version = '2' }",
    "floorpov-capture": "",
    external: "",
  }, "[patch.crates-io]\nfloorpov-capture = { path = 'external' }"));
});

test("an external dependency with a member's name has a different package identity", () => {
  checkWorkspace(workspace({
    "floorpov-recording": "[dependencies]\nfloorpov-capture = { path = '../external' }",
    "floorpov-capture": "",
    external: "",
  }));
});

test("rejects unknown workspace members", () => {
  const manifest = workspace({ "floorpov-core": "" });
  expect(() => checkWorkspace(manifest)).toThrow("Unknown workspace member: floorpov-core");
});

test("a broken manifest fails the check", () => {
  const manifest = workspace({ FloorPoV: "" });
  writeFileSync(manifest, "[workspace");
  expect(() => checkWorkspace(manifest)).toThrow("cargo metadata failed");
});

test("an unnamed registry declaration cannot hide an omitted binary-only patch", () => {
  const manifest = workspace({
    FloorPoV: "[dependencies]\nfloorpov-capture = '1'",
    "floorpov-capture": "",
  }, capturePatch);
  makeCaptureBinaryOnly(manifest);
  const metadata = readMetadata(manifest);
  const app = metadata.packages.find(pkg => pkg.name === "FloorPoV");
  assert(app);
  const [dep] = app.dependencies;
  Reflect.deleteProperty(dep, "name");
  expect(() => checkDependencies(metadata)).toThrow("Invalid dependency name");
  for (const name of ["", " ", 42]) {
    Reflect.set(dep, "name", name);
    expect(() => checkDependencies(metadata)).toThrow("Invalid dependency name");
  }
});

test("malformed edge names, package IDs, kinds or targets cannot verify a registry patch", () => {
  const metadata = readMetadata(workspace({
    FloorPoV: "[dependencies]\nfloorpov-capture = '2'",
    "floorpov-capture": "",
    external: "",
  }, "[patch.crates-io]\nfloorpov-capture = { path = 'external' }"));
  const app = metadata.packages.find(pkg => pkg.name === "FloorPoV");
  assert(app);
  const node = metadata.resolve.nodes.find(node => node.id === app.id);
  assert(node);
  const [edge] = node.deps;
  const provider = metadata.packages.find(pkg => pkg.id === edge.pkg);
  assert(provider);
  const [dep] = app.dependencies;
  const [resolved] = edge.dep_kinds;
  const alias = edge.name;
  Reflect.deleteProperty(edge, "name");
  expect(() => checkDependencies(metadata)).toThrow("Invalid resolved dependency name");
  edge.name = alias;
  for (const [field, invalid] of [["kind", "other"], ["target", undefined]] as const) {
    Reflect.set(dep, field, invalid);
    expect(() => checkDependencies(metadata)).toThrow(`Invalid dependency ${field}`);
    Reflect.set(resolved, field, invalid);
    expect(() => checkDependencies(metadata)).toThrow(`Invalid dependency ${field}`);
    dep[field] = resolved[field] = null;
  }
  Reflect.deleteProperty(provider, "name");
  expect(() => checkDependencies(metadata)).toThrow("Invalid package name");
  provider.name = dep.name;
  provider.id = edge.pkg = "";
  expect(() => checkDependencies(metadata)).toThrow("Invalid package ID");
});

test("incomplete and ambiguous Cargo metadata fail closed", () => {
  const metadata = readMetadata(workspace({ FloorPoV: "" }));
  const [pkg] = metadata.packages;
  expect(() => checkDependencies({ ...metadata, packages: [] })).toThrow("Missing workspace package");
  expect(() => checkDependencies({ ...metadata, packages: [pkg, pkg] })).toThrow("Duplicate package ID");
  Reflect.deleteProperty(pkg, "dependencies");
  expect(() => checkDependencies(metadata)).toThrow("Missing dependencies");
});
