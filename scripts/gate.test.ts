import { expect, test } from "bun:test";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// Exercise the Windows entry point without invoking the gate recursively.
const windowsTest = test.skipIf(process.platform !== "win32");

function gate(args: string, paths = "", passed = 1): { code: number; output: string } {
  const root = mkdtempSync(join(tmpdir(), "gate test "));
  try {
    mkdirSync(join(root, "src-tauri"));
    mkdirSync(join(root, "scripts"));
    copyFileSync(join(import.meta.dir, "gate.ps1"), join(root, "scripts/gate.ps1"));
    const command = `
      $global:LASTEXITCODE = 0
      function git { if ($args -contains 'diff') { '${paths}'.Split(',') } }
      function bun { Write-Host "bun $args" }
      function bunx { Write-Host "bunx $args" }
      function cargo {
        if ($args[0] -eq 'metadata') {
          $members = foreach ($dir in 'src-tauri','crates/log','crates/store') {
            @{name = (Split-Path $dir -Leaf); manifest_path = [IO.Path]::GetFullPath("$dir/Cargo.toml")}
          }
          @{packages = $members} | ConvertTo-Json -Compress
        } else {
          Write-Host "cargo $args"
          if ($args[0] -eq 'test') { "test result: ok. ${passed} passed; 0 failed" }
        }
      }
      & ./scripts/gate.ps1 ${args}
      exit $LASTEXITCODE
    `;
    const result = Bun.spawnSync(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", command], { cwd: root });
    return { code: result.exitCode, output: result.stdout.toString() + result.stderr.toString() };
  } finally {
    rmSync(root, { force: true, recursive: true });
  }
}

windowsTest("changes confined to src and tests run the source budget and frontend checks only", () => {
  const result = gate("-Changed", "src/main.ts,tests/main.test.ts");
  expect(result.output).toMatch(/bun .*source-budget\.ts/);
  expect(result.output).toContain("bunx tsc --noEmit");
  expect(result.output).toContain("bun test");
  expect(result.output).not.toContain("cargo ");
  expect(result.output).not.toContain("bun run build");
  expect(result.code).toBe(0);
});

windowsTest("Rust changes check each owning package once and skip frontend tests", () => {
  const result = gate("-Changed", "crates/store/src/lib.rs,crates/log/src/lib.rs,crates/log/tests/run.rs");
  expect(result.output).toContain("Rust packages: log, store");
  for (const step of ["check", "fmt", "clippy", "test"]) {
    expect(result.output).toMatch(new RegExp("cargo " + step + " .* -p log -p store"));
  }
  expect(result.output).not.toContain("bun test");
  expect(result.code).toBe(0);
});

windowsTest("unknown Rust paths retain workspace checks; mixed changes include the build", () => {
  const unknown = gate("-Changed", "crates/log/src/lib.rs,crates/deleted/src/lib.rs");
  expect(unknown.output).toContain("--workspace --locked");
  expect(unknown.output).not.toContain("Rust packages:");
  expect(unknown.code).toBe(0);
  const mixed = gate("-Changed", "src/main.ts,src-tauri/src/lib.rs");
  expect(mixed.output).toContain("bun run build");
  expect(mixed.output).toContain("cargo test");
  expect(mixed.code).toBe(0);
});

windowsTest("explicit Rust filters reject missing packages and empty results", () => {
  const args = "-Backend -Package log -Test parses";
  expect(gate("-Backend -Package unknown").code).not.toBe(0);
  expect(gate(args, "", 0).code).not.toBe(0);
  const result = gate(args);
  expect(result.output).toContain("-p log --locked parses");
  expect(result.code).toBe(0);
});
