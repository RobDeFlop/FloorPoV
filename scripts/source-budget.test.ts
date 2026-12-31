import { expect, test } from "bun:test";
import { inspect, violations } from "./source-budget";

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
