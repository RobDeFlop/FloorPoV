import { expect, test } from "bun:test";
import { checkAllowances, inspect, violations } from "./source-budget";

test("the column limit applies per line, not per function", () => {
  const source = ("a".repeat(150) + "\r\n").repeat(600);
  expect(violations(source)).toEqual([]);
  expect(violations(source + "b").join()).toContain("601 lines");
  expect(violations("c".repeat(151)).join()).toContain("150 characters");
  expect(violations("/// |" + "d".repeat(180))).toEqual([]);
});

test("row and width allowances cannot be traded for each other", () => {
  const allowance = { extraRows: 1, wideRows: 1 };
  const existing = "x\n".repeat(600) + "z".repeat(151);
  expect(violations(existing, allowance)).toEqual([]);
  expect(violations(existing + "\ny", allowance)).toHaveLength(1);
  expect(violations(("a".repeat(151) + "\n").repeat(2), allowance)).toHaveLength(1);
  expect(inspect("ok\n")).toEqual({ extraRows: 0, wideRows: 0, conflicts: false });
  expect(violations("<<<<<<< ours\n", allowance)).toEqual(["unresolved merge marker"]);
});

test("allowances may shrink or disappear but cannot grow or transfer", () => {
  const prior = { "src/app.ts": { extraRows: 10, wideRows: 2 } };
  checkAllowances(prior, {});
  checkAllowances(prior, { "src/app.ts": { extraRows: 9, wideRows: 1 } });
  for (const budget of [{ extraRows: 11, wideRows: 1 }, { extraRows: 0, wideRows: 3 }]) {
    expect(() => checkAllowances(prior, { "src/app.ts": budget })).toThrow("src/app.ts");
  }
  expect(() => checkAllowances({}, prior)).toThrow("src/app.ts");
});

test("explicit file checks cannot silently skip missing or unsupported paths", () => {
  const check = (file: string) => Bun.spawnSync([process.execPath, "scripts/source-budget.ts", "--file", file]);
  expect(check("scripts/source-budget.ts").exitCode).toBe(0);
  for (const file of ["src/missing.ts", "package.json"]) {
    const result = check(file);
    expect(result.exitCode).not.toBe(0);
    expect(result.stderr.toString()).toContain("No source file checked");
  }
});
