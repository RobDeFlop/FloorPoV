import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { readFile, realpath, stat } from "node:fs/promises";
import { relative, resolve, sep } from "node:path";

function hints(source: string): string[] {
  const lines = source.replace(/\r?\n$/, "").split(/\r?\n/);
  const warnings: string[] = [];
  if (lines.length > 600) warnings.push(`File has ${lines.length} lines (>600).`);
  if (/^(?:<<<<<<< |>>>>>>> |=======$)/m.test(source)) warnings.push("Check merge markers.");

  // Approximate block length only for declarations with a brace on the first line.
  const starts = new Map<string, number>();
  for (const [index, line] of lines.entries()) {
    const indent = line.match(/^\s*/)?.[0] ?? "";
    if (line.trimStart().startsWith("}")) {
      const start = starts.get(indent);
      if (start !== undefined && index - start + 1 > 150) {
        warnings.push(`Check function at line ${start + 1} (>150 lines).`);
        break;
      }
      starts.delete(indent);
    }
    const header = line.trim();
    if (!header.endsWith("{")) continue;
    const named = /^(?:(?:pub(?:\(crate\))?|export|default|async)\s+)*(fn|function)\s+\w/;
    const arrow = /^(?:export\s+)?const\s+\w+\s*=.*=>\s*\{$/;
    if (named.test(header) || arrow.test(header)) {
      starts.set(indent, index);
    }
  }
  return warnings;
}

export default function quality(pi: ExtensionAPI): void {
  pi.on("tool_result", async (event, ctx) => {
    if (event.isError || (event.toolName !== "edit" && event.toolName !== "write")) return;
    const path = event.input.path;
    if (typeof path !== "string" || !/\.(?:tsx?|rs|css)$/.test(path)) return;
    try {
      const file = await realpath(resolve(ctx.cwd, path));
      const name = relative(await realpath(ctx.cwd), file).split(sep).join("/");
      if (!/^(?:src|src-tauri\/src|crates|scripts)\//.test(name)) return;
      const info = await stat(file);
      if (!info.isFile() || info.size > 1024 * 1024) return;
      const warnings = hints(await readFile(file, "utf8"));
      if (!warnings.length) return;
      return {
        content: [...event.content, {
          type: "text" as const,
          text: `Advisory: ${name}: ${warnings.join(" ")}`,
        }],
        structuredContent: event.structuredContent,
      };
    } catch {
      // A moved or inaccessible file must not turn a successful edit into a failure.
      return;
    }
  });
}
