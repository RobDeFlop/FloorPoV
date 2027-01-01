import assert from "node:assert/strict";
import { realpathSync } from "node:fs";
import { join } from "node:path";

// Direct dependencies approved in docs/architecture/13-target-architecture.md.
const ALLOWED = new Map<string, string[]>([
  ["FloorPoV", [
    "floorpov-recording",
    "floorpov-combat-log",
    "floorpov-wcl",
    "floorpov-capture",
    "floorpov-storage",
  ]],
  ["floorpov-wcl", ["floorpov-combat-log"]],
  ["floorpov-recording", []],
  ["floorpov-combat-log", []],
  ["floorpov-capture", []],
  ["floorpov-storage", []],
]);

interface DependencyKind {
  kind: string | null;
  target: string | null;
}

interface Dependency extends DependencyKind {
  name: string;
}

interface CargoPackage {
  id: string;
  name: string;
  manifest_path: string;
  dependencies: (Dependency & { source: string | null; path?: string })[];
}

interface CargoMetadata {
  version: number;
  workspace_members: string[];
  packages: CargoPackage[];
  resolve: {
    nodes: { id: string; deps: { name: string; pkg: string; dep_kinds: DependencyKind[] }[] }[];
  };
}

function isNonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

function checkDependencyKind({ kind, target }: DependencyKind): void {
  assert(kind === null || kind === "build" || kind === "dev", "Invalid dependency kind");
  assert(target === null || isNonEmptyString(target), "Invalid dependency target");
}

function checkEdge(consumer: string, provider: string, kind: string | null): void {
  assert(
    ALLOWED.get(consumer)?.includes(provider),
    `Forbidden workspace dependency: ${consumer} -> ${provider} (${kind ?? "normal"})`,
  );
}

export function checkDependencies(metadata: CargoMetadata): void {
  const { workspace_members: members, packages, resolve } = metadata;
  assert(metadata.version === 1 && Array.isArray(members) && members.length, "Invalid workspace");
  const byId = new Map(packages.map(pkg => {
    assert(isNonEmptyString(pkg.id), "Invalid package ID");
    assert(isNonEmptyString(pkg.name), `Invalid package name: ${pkg.id}`);
    return [pkg.id, pkg];
  }));
  const nodes = new Map(resolve.nodes.map(node => [node.id, node]));
  assert(byId.size === packages.length && nodes.size === resolve.nodes.length, "Duplicate package ID");

  const memberIds = new Set(members);
  const names = new Set<string>();
  const manifests = new Map<string, CargoPackage>();
  for (const id of members) {
    const pkg = byId.get(id);
    assert(pkg && nodes.has(id), `Missing workspace package: ${id}`);
    assert(ALLOWED.has(pkg.name), `Unknown workspace member: ${pkg.name}`);
    const manifest = realpathSync.native(pkg.manifest_path);
    assert(!names.has(pkg.name) && !manifests.has(manifest), `Ambiguous member: ${pkg.name}`);
    names.add(pkg.name);
    manifests.set(manifest, pkg);
  }

  for (const consumer of manifests.values()) {
    // A registry or Git dependency can resolve to a workspace member via [patch].
    const node = nodes.get(consumer.id);
    assert(node && Array.isArray(node.deps), `Missing dependency graph for ${consumer.name}`);
    const resolved: Dependency[] = [];
    const edgeIds = new Set<string>();
    for (const dep of node.deps) {
      const provider = byId.get(dep.pkg);
      assert(provider, `Unknown dependency of ${consumer.name}: ${dep.pkg}`);
      if (!names.has(provider.name)) continue;
      assert(
        isNonEmptyString(dep.name),
        `Invalid resolved dependency name: ${consumer.name} -> ${provider.name}`,
      );
      assert(Array.isArray(dep.dep_kinds) && dep.dep_kinds.length, "Missing dependency kinds");
      for (const dependencyKind of dep.dep_kinds) {
        checkDependencyKind(dependencyKind);
        const { kind, target } = dependencyKind;
        const edgeId = JSON.stringify([dep.pkg, dep.name, kind, target]);
        assert(
          !edgeIds.has(edgeId),
          `Duplicate resolved dependency: ${consumer.name} -> ${provider.name} (${kind ?? "normal"})`,
        );
        edgeIds.add(edgeId);
        if (memberIds.has(provider.id)) checkEdge(consumer.name, provider.name, kind);
        resolved.push({ name: provider.name, kind, target });
      }
    }

    assert(Array.isArray(consumer.dependencies), `Missing dependencies for ${consumer.name}`);
    for (const dep of consumer.dependencies) {
      assert(isNonEmptyString(dep.name), `Invalid dependency name for ${consumer.name}`);
      checkDependencyKind(dep);
      if (typeof dep.source === "string" && dep.source && !dep.path) {
        if (!names.has(dep.name)) continue;
        // Cargo drops binary-only providers. One resolved alias cannot verify two declarations.
        const matches = (other: Dependency) =>
          other.name === dep.name && other.kind === dep.kind && other.target === dep.target;
        assert(
          resolved.filter(matches).length === consumer.dependencies.filter(matches).length,
          `Cannot verify dependency: ${consumer.name} -> ${dep.name} (${dep.kind ?? "normal"})`,
        );
        continue;
      }
      assert(dep.source === null && dep.path, `Missing dependency path for ${consumer.name}`);
      const provider = manifests.get(realpathSync.native(join(dep.path, "Cargo.toml")));
      if (provider) {
        assert(dep.name === provider.name, `Ambiguous dependency: ${consumer.name} -> ${dep.name}`);
        checkEdge(consumer.name, provider.name, dep.kind);
      }
    }
  }
}

export function readMetadata(manifest: string): CargoMetadata {
  const result = Bun.spawnSync([
    "cargo", "metadata", "--format-version", "1", "--all-features", "--locked",
    "--manifest-path", manifest,
  ]);
  assert(result.exitCode === 0, `cargo metadata failed: ${result.stderr.toString().trim()}`);
  return JSON.parse(result.stdout.toString());
}

export function checkWorkspace(manifest: string): void {
  checkDependencies(readMetadata(manifest));
}

if (import.meta.main) {
  try {
    checkWorkspace(join(import.meta.dir, "../Cargo.toml"));
    console.log("Workspace dependencies OK.");
  } catch (error) {
    console.error("Workspace check failed:", error instanceof Error ? error.message : error);
    process.exitCode = 1;
  }
}
