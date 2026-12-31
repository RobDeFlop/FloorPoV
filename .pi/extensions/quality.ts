import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { execFile } from "node:child_process";
import { realpath } from "node:fs/promises";
import { isAbsolute, relative, resolve, sep } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);

// Use only the repository hook, not the user's other Claude lifecycle hooks.
export default function quality(pi: ExtensionAPI): void {
  pi.on("tool_result", async (event, ctx) => {
    if (event.isError || (event.toolName !== "edit" && event.toolName !== "write")) return;
    const path = event.input.path;
    if (typeof path !== "string" || !/\.(rs|wgsl|hlsl|ps1|sh|py|c?js|tsx?|css)$/i.test(path)) return;
    const root = await realpath(ctx.cwd);
    const file = await realpath(resolve(root, path)).catch(() => undefined);
    if (!file) return;
    const name = relative(root, file);
    if (name.startsWith(".." + sep) || isAbsolute(name)) return;
    try {
      await run("powershell", [
        "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
        resolve(root, ".claude/hooks/limits-hook.ps1"), "-EditedPath", file,
      ], { cwd: root, windowsHide: true, timeout: 30000 });
    } catch (error) {
      const failure = error as { stderr?: string; message: string };
      return {
        content: [...event.content, {
          type: "text" as const,
          text: "Limits check failed: " + (failure.stderr || failure.message),
        }],
        structuredContent: event.structuredContent,
      };
    }
  });
}
