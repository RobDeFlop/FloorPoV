import { expect, test } from "bun:test";
import { copyFile, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import quality from "../.pi/extensions/quality";

test("the Pi edit hook checks columns and file growth, not function length", async () => {
  const cwd = await mkdtemp(join(tmpdir(), "floorpov-pi-"));
  try {
    for (const file of ["scripts/check-limits.ps1", ".claude/hooks/limits-hook.ps1"]) {
      await mkdir(join(cwd, file, ".."), { recursive: true });
      await copyFile(file, join(cwd, file));
    }
    await mkdir(join(cwd, "src"));
    let handler;
    quality({ on(name, callback) {
      expect(name).toBe("tool_result");
      handler = callback;
    } });
    const check = (toolName = "edit", isError = false, path = "src/demo.ts") =>
      handler({ toolName, isError, input: { path }, content: [], structuredContent: 42 }, { cwd });
    const path = join(cwd, "src/demo.ts");
    await writeFile(path, "x".repeat(150) + "\r\n" + "x\r\n".repeat(599));
    expect(await check()).toBeUndefined();
    await writeFile(path, "x".repeat(151) + "\n" + "x\n".repeat(600));
    const result = await check("write");
    expect(result.structuredContent).toBe(42);
    expect(result.content[0].text).toContain("601 lines");
    expect(result.content[0].text).toContain("150 characters");
    await writeFile(join(cwd, "scripts/limits-baseline.txt"), "601 1 src/demo.ts\n");
    expect(await check()).toBeUndefined();
    await writeFile(path, "<<<<<<< ours\n" + "x\n".repeat(601));
    const failure = (await check()).content[0].text;
    expect(failure).toContain("may not grow");
    expect(failure).toContain("merge markers");
    expect(await check("bash")).toBeUndefined();
    expect(await check("edit", true)).toBeUndefined();
    expect(await check("edit", false, "gone.ts")).toBeUndefined();
  } finally {
    await rm(cwd, { recursive: true, force: true });
  }
}, 30000);
