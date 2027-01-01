import { expect, test } from "bun:test";
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { reviewSnapshot, run } from "../.pi/tools/review-snapshot";

test("review copy includes current and new files but not deletions, ignored files or output", async () => {
  const root = await mkdtemp(join(tmpdir(), "floorpov-source-"));
  try {
    await run(root, "git", ["init", "--quiet"]);
    await mkdir(join(root, "src"));
    await writeFile(join(root, "src/main.ts"), "before");
    await writeFile(join(root, "removed.ts"), "");
    await run(root, "git", ["add", "src/main.ts", "removed.ts"]);
    await writeFile(join(root, "src/main.ts"), "after");
    await rm(join(root, "removed.ts"));
    await writeFile(join(root, ".gitignore"), "private.txt\n");
    await writeFile(join(root, "private.txt"), "not copied");
    await writeFile(join(root, "new file.ts"), "new");

    let temp = "";
    await expect(reviewSnapshot(root, async (copy) => {
      temp = copy;
      expect(await readFile(join(copy, "src/main.ts"), "utf8")).toBe("after");
      expect(await readFile(join(copy, "new file.ts"), "utf8")).toBe("new");
      for (const file of ["removed.ts", "private.txt"]) {
        await expect(access(join(copy, file))).rejects.toThrow();
      }
      await writeFile(join(copy, "src/main.ts"), "gate output");
      throw new Error("failed gate");
    })).rejects.toThrow("failed gate");
    expect(temp).not.toBe("");
    await expect(access(temp)).rejects.toThrow();
    expect(await readFile(join(root, "src/main.ts"), "utf8")).toBe("after");
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
