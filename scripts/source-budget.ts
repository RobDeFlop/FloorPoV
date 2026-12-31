import { execFileSync } from "node:child_process";
import { existsSync, realpathSync } from "node:fs";
import { relative, resolve } from "node:path";
import allowances from "./source-budget.json";

export interface Budget {
  extraRows: number;
  wideRows: number;
}

const root = realpathSync(resolve(import.meta.dir, ".."));
const limits: Record<string, Budget> = allowances;
const source = /^(?:(?:src|src-tauri|scripts|crates|tests|\.github)\/.*|[^/]+)\.(?:[cm]?[jt]sx?|css|rs|ps1|py|sh|wgsl|hlsl)$/i;

export function inspect(text: string): Budget & { conflicts: boolean } {
  const rows = text.replace(/\r?\n$/, "").split(/\r?\n/);
  const wide = rows.filter(row => row.length > 150 && !/^\s*\/\/[!/]\s*\|/.test(row));
  return {
    extraRows: Math.max(0, rows.length - 600),
    wideRows: wide.length,
    conflicts: /^(?:<{7} |={7}$|>{7} )/m.test(text),
  };
}

export function violations(text: string, budget: Budget = { extraRows: 0, wideRows: 0 }): string[] {
  const { extraRows, wideRows, conflicts } = inspect(text);
  const errors: string[] = [];
  if (conflicts) errors.push("unresolved merge marker");
  if (extraRows > budget.extraRows) errors.push(`${600 + extraRows} lines, maximum ${600 + budget.extraRows}`);
  if (wideRows > budget.wideRows) errors.push(`${wideRows} lines exceed 150 characters, allowed ${budget.wideRows}`);
  return errors;
}

async function main(args: string[]): Promise<void> {
  const single = args[0] === "--file" && args.length === 2;
  const tighten = args.length === 1 && args[0] === "--tighten";
  if (args.length && !single && !tighten) throw new Error("Expected --file <path>, --tighten or no arguments");

  const paths = execFileSync("git", [
    "ls-files", "-z", "--cached", "--others", "--exclude-standard",
  ], { cwd: root, encoding: "utf8" }).split("\0");
  const next: Record<string, Budget> = {};
  let count = 0;
  for (const name of paths) {
    if (!source.test(name) || /^(src-tauri\/gen|src-tauri\/target)\//.test(name)) continue;
    const file = resolve(root, name);
    if (single && file !== resolve(root, args[1])) continue;
    if (!existsSync(file)) continue; // tracked deletion
    const location = relative(root, realpathSync(file)).replaceAll("\\", "/");
    if (location !== name) throw new Error("Check source links manually: " + name);
    const text = await Bun.file(file).text();
    const errors = violations(text, limits[name]);
    count++;
    for (const message of errors) {
      console.error(name + ": " + message);
      process.exitCode = 1;
    }
    if (tighten && Object.hasOwn(limits, name)) {
      const { extraRows, wideRows } = inspect(text);
      if (extraRows || wideRows) next[name] = { extraRows, wideRows };
    }
  }
  if (!single && !count) throw new Error("No source files found");
  if (tighten && !process.exitCode) {
    await Bun.write(resolve(root, "scripts/source-budget.json"), JSON.stringify(next, null, 2) + "\n");
  }
  console.log(`Source budget: checked ${count} files`);
}

if (import.meta.main) await main(Bun.argv.slice(2));
