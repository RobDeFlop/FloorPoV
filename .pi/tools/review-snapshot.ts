import { execFile } from "node:child_process";
import { copyFile, mkdir, mkdtemp, realpath, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { promisify } from "node:util";

const exec = promisify(execFile);

// Never forward a Git index or a build output directory into the review copy.
export async function run(cwd: string, command: string, args: string[], signal?: AbortSignal): Promise<string> {
  const env = { ...process.env };
  for (const key of Object.keys(env)) {
    if (/^(GIT_|CARGO_TARGET_DIR$|CARGO_BUILD_TARGET_DIR$)/i.test(key)) delete env[key];
  }
  const result = await exec(command, args, {
    cwd, signal, env, windowsHide: true, maxBuffer: 16 * 1024 * 1024, timeout: 1200000,
  });
  return result.stdout;
}

export async function reviewSnapshot(
  cwd: string,
  check: (copy: string) => Promise<string>,
  signal?: AbortSignal,
): Promise<string> {
  const root = await realpath(cwd);
  const files = await run(root, "git", [
    "ls-files", "-z", "--cached", "--others", "--exclude-standard",
  ], signal);
  const copy = await mkdtemp(join(tmpdir(), "floorpov-review-"));
  try {
    for (const name of files.split("\0")) {
      if (!name) continue;
      signal?.throwIfAborted();
      const file = resolve(root, name);
      const actual = await realpath(file).catch((error) => {
        if (error.code === "ENOENT") return undefined; // Tracked deletion.
        throw error;
      });
      if (!actual) continue;
      if (actual !== file || !(await stat(file)).isFile()) {
        throw new Error("Cannot snapshot link or non-file: " + name);
      }
      const target = join(copy, name);
      await mkdir(dirname(target), { recursive: true });
      await copyFile(file, target);
    }
    // A scratch index lets the normal source checker enumerate this copy.
    await run(copy, "git", ["init", "--quiet"], signal);
    return await check(copy);
  } finally {
    await rm(copy, { recursive: true, force: true, maxRetries: 3 });
  }
}
