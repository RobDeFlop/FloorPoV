import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import install from "../.pi/extensions/quality";

function session() {
  const handlers = new Map<string, Function>();
  install({ on: (name, callback) => handlers.set(name, callback) } as Parameters<typeof install>[0]);
  return async (path: string, toolName = "read") => {
    const result = await handlers.get("tool_result")!(
      { toolName, input: { path }, content: [] }, { cwd: process.cwd() },
    );
    return result?.content[0].text ?? "";
  };
}

test("inject each applicable checklist once, never for another checkout", async () => {
  const run = session();
  expect(await run("../another/src/file.ts")).toBe("");
  const first = await run("src/services/upload.ts");
  for (const name of ["index", "ui", "domain"]) {
    expect(first).toContain(readFileSync(".pi/rules/" + name + ".md", "utf8"));
  }
  expect(await run("src/services/upload.ts")).toBe("");
  expect(await run("crates/media/src/lib.rs")).toContain(".pi/rules/capture.md");
});

test("root and workflow source paths reach the CLI; unsupported extensions are skipped", async () => {
  const run = session();
  expect(await run("vite.config.ts", "edit")).not.toContain("Source check failed");
  for (const path of ["missing.ts", ".github/missing.ps1", ".pi/tools/missing.ts"]) {
    expect(await run(path, "write")).toContain("No source file checked");
  }
  expect(await run(".github/workflows/ci.yml", "edit")).toBe("");
});
