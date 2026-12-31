import { expect, test } from "bun:test";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import quality from "../.pi/extensions/quality";

test("Pi adds advisory hints only to successful source edits in the project", async () => {
  const cwd = await mkdtemp(join(tmpdir(), "floorpov-pi-"));
  try {
    await mkdir(join(cwd, "src"));
    let handler;
    quality({ on(name, callback) {
      expect(name).toBe("tool_result");
      handler = callback;
    } });
    const check = (path: string, toolName = "edit", isError = false) =>
      handler({ toolName, isError, input: { path }, content: [], structuredContent: 42 }, { cwd });
    for (const [file, declaration] of [
      ["demo.tsx", "export function demo() {"],
      ["demo.rs", "pub fn demo() {"],
      ["demo.ts", "const demo = () => {"],
    ]) {
      const path = join("src", file);
      const body = (n: number) => declaration + "\r\n".repeat(n - 1) + "}\r\n";
      await writeFile(join(cwd, path), body(150));
      expect(await check(path)).toBeUndefined();
      await writeFile(join(cwd, path), body(151));
      expect((await check(path)).content[0].text).toContain("function at line 1");
    }
    const source = "<<<<<<< ours\n" + "x\n".repeat(600);
    await writeFile(join(cwd, "src/demo.ts"), source);
    await writeFile(join(cwd, "other.ts"), source);
    const result = await check("src/demo.ts", "write");
    expect(result.structuredContent).toBe(42);
    expect(result.content[0].text).toContain("601 lines");
    expect(result.content[0].text).toContain("merge markers");
    expect(await check("src/../other.ts")).toBeUndefined();
    expect(await check("src/demo.ts", "bash")).toBeUndefined();
    expect(await check("src/demo.ts", "write", true)).toBeUndefined();
    expect(await check("src/gone.ts")).toBeUndefined();
  } finally {
    await rm(cwd, { recursive: true, force: true });
  }
});
