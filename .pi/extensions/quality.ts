import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { isAbsolute, relative, resolve } from "node:path";
import { promisify } from "node:util";

const exec = promisify(execFile);

export default function install(pi: ExtensionAPI): void {
  const suggested = new Set<string>();
  pi.on("session_start", async () => { suggested.clear(); });
  pi.on("tool_result", async (event, ctx) => {
    if (event.isError || !["read", "write", "edit"].includes(event.toolName)) return;
    if (!("path" in event.input) || typeof event.input.path !== "string") return;
    const file = relative(ctx.cwd, resolve(ctx.cwd, event.input.path)).replaceAll("\\", "/");
    if (!file || file === ".." || file.startsWith("../") || isAbsolute(file)) return;
    const notes: string[] = [];
    const rules = ["index", /^(src|docs\/design)\//.test(file) ? "ui" : "domain"];
    if (/^(src-tauri|crates)\//.test(file)) rules.push("capture");
    if (/^src\/(services|contexts|utils)\//.test(file)) rules.push("domain");
    for (const rule of rules) {
      if (suggested.has(rule)) continue;
      const path = ".pi/rules/" + rule + ".md";
      try {
        const content = await readFile(resolve(ctx.cwd, path), "utf8");
        suggested.add(rule);
        notes.push(path + " for " + file + ":\n" + content);
      } catch {
        notes.push("Missing local checklist: " + path);
      }
    }
    const script = resolve(ctx.cwd, "scripts/source-budget.ts");
    if (event.toolName !== "read" && existsSync(script)) {
      try {
        await exec("bun", [script, "--edited", file], { cwd: ctx.cwd, windowsHide: true });
      } catch (e) {
        const err = e as { stderr?: string; message: string };
        notes.push("Source check failed: " + (err.stderr || err.message));
      }
    }
    if (notes.length) return {
      content: [...event.content, { type: "text" as const, text: notes.join("\n") }],
      structuredContent: event.structuredContent,
    };
  });
}
