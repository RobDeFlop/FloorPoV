import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { Type } from "typebox";
import { reviewSnapshot, run } from "./review-snapshot";

function report(output: string) {
  const text = output.length > 42000
    ? "[Truncated. Read affected files separately.]\n" + output.slice(-42000)
    : output || "(empty)";
  return { content: [{ type: "text" as const, text }], details: {} };
}

export default function reviewTools(pi: ExtensionAPI): void {
  pi.registerTool({
    name: "git_status",
    label: "Review status",
    description: "List working tree changes including new files.",
    parameters: Type.Object({}),
    async execute(_id, _params, signal, _update, ctx) {
      return report(await run(ctx.cwd, "git", [
        "--no-optional-locks", "status", "--short", "--untracked-files=all",
      ], signal));
    },
  });
  for (const action of ["diff", "show"]) {
    pi.registerTool({
      name: "git_" + action,
      label: "Review " + action,
      description: action === "show" ? "Show a commit patch." : "Compare tracked work to the brief's starting commit.",
      parameters: Type.Object({ commit: Type.String({ description: "Full commit hash or HEAD" }) }),
      async execute(_id, { commit }, signal, _update, ctx) {
        if (!/^(HEAD|[a-fA-F0-9]{40})$/.test(commit)) throw new Error("Expected HEAD or a full commit hash");
        return report(await run(ctx.cwd, "git", [
          "--no-pager", action, "--no-ext-diff", "--no-textconv", commit, "--",
        ], signal));
      },
    });
  }
  pi.registerTool({
    name: "quality_gate",
    label: "Review gate",
    description: "Run the selected gate on a disposable working copy. Trusted changes only. Not a security sandbox.",
    parameters: Type.Object({
      mode: Type.Union([Type.Literal("Frontend"), Type.Literal("Backend"), Type.Literal("Full")]),
    }),
    async execute(_id, { mode }, signal, _update, ctx) {
      if (!["Frontend", "Backend", "Full"].includes(mode)) throw new Error("Invalid gate mode");
      try {
        const output = await reviewSnapshot(ctx.cwd, async (copy) => {
          if (mode !== "Backend") {
            await run(copy, "bun", ["install", "--frozen-lockfile", "--ignore-scripts"], signal);
          }
          return run(copy, "powershell", [
            "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "scripts/gate.ps1", "-" + mode,
          ], signal);
        }, signal);
        if (!/^PASS  Source limits/m.test(output) || /^FAIL  /m.test(output)) throw new Error("Missing or failed gate");
        return report(output);
      } catch (error) {
        const failure = error as { message: string; stdout?: string; stderr?: string };
        return { ...report([failure.message, failure.stderr, failure.stdout].join("\n")), isError: true };
      }
    },
  });
}
