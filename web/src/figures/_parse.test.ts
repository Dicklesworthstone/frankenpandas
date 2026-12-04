import { expect, test } from "bun:test";
import { heroExamples, playExamples } from "../samples";
import { parse, ParseError } from "./_parse";

const names = ["df", "regions"];

test("splits a chain into calls", () => {
  expect(parse(`df.query("units > 6").groupby("region")["units"].sum()`, names)).toEqual({
    start: "df",
    steps: [
      { m: "query", a: ["units > 6"], k: {} },
      { m: "groupby", a: ["region"], k: {} },
      { m: "__getitem__", a: ["units"], k: {} },
      { m: "sum", a: [], k: {} },
    ],
  });
});

test("reads keywords, tuples, lists, dicts, literals and table names", () => {
  const { steps } = parse(`df.agg(total=("units", "sum")).merge(regions, on=["region"], how='left').fillna(-1.5).x({"a": True, "b": None})`, names);
  expect(steps[0]).toEqual({ m: "agg", a: [], k: { total: ["units", "sum"] } });
  expect(steps[1]).toEqual({ m: "merge", a: [{ $name: "regions" }], k: { on: ["region"], how: "left" } });
  expect(steps[2]!.a).toEqual([-1.5]);
  expect(steps[3]!.a).toEqual([{ a: true, b: null }]);
});

test("df.plot.bar() and df.plot() both reach the plot accessor", () => {
  expect(parse("df.plot.bar()", names).steps.map((s) => s.m)).toEqual(["plot", "bar"]);
  expect(parse("df.plot()", names).steps.map((s) => s.m)).toEqual(["plot", "__call__"]);
});

test("explains what it cannot read", () => {
  expect(() => parse("orders.head()", names)).toThrow(/NameError/);
  expect(() => parse(`df[df.units > 6]`, names)).toThrow(ParseError);
  expect(() => parse(`df.query("units > 6"`, names)).toThrow(/expected `\)`/);
  expect(() => parse(`df.head(n=1, 2)`, names)).toThrow(/positional argument follows/);
});

test("every example on the page parses", () => {
  for (const e of [...heroExamples, ...playExamples]) expect(() => parse(e.code, names)).not.toThrow();
});
