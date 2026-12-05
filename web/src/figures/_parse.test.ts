import { expect, test } from "bun:test";
import { heroExamples, playExamples } from "../samples";
import { parse, ParseError } from "./_parse";

const names = ["df", "regions"];
const arg = (src: string) => parse(`df.f(${src})`, names).steps[0]!.a[0];

test("splits a chain into calls", () => {
  expect(parse(`df.query("units > 6").groupby("region")["units"].sum()`, names)).toEqual({
    start: "df",
    steps: [
      { m: "query", call: true, a: ["units > 6"], k: {} },
      { m: "groupby", call: true, a: ["region"], k: {} },
      { m: "__getitem__", call: true, a: ["units"], k: {} },
      { m: "sum", call: true, a: [], k: {} },
    ],
  });
});

test("tells an attribute from a call", () => {
  expect(parse("df.T", names).steps).toEqual([{ m: "T", call: false, a: [], k: {} }]);
  expect(parse("df.head", names).steps[0]!.call).toBe(false);
  expect(parse("df.T()", names).steps[0]!.call).toBe(true);
});

test("reads keywords, tuples, lists, dicts, literals and table names", () => {
  const { steps } = parse(`df.agg(total=("units", "sum")).merge(regions, on=["region"], how='left').fillna(-1.5).x({"a": True, "b": None})`, names);
  expect(steps[0]).toEqual({ m: "agg", call: true, a: [], k: { total: ["units", "sum"] } });
  expect(steps[1]).toEqual({ m: "merge", call: true, a: [{ $name: "regions" }], k: { on: ["region"], how: "left" } });
  expect(steps[2]!.a).toEqual([-1.5]);
  expect(steps[3]!.a).toEqual([{ a: true, b: null }]);
});

test("reads Python's numbers, keeping a float a float", () => {
  expect(arg("5")).toBe(5);
  expect(arg("-5")).toBe(-5);
  expect(arg("2.0")).toEqual({ $float: 2 });
  expect(arg("1e3")).toEqual({ $float: 1000 });
  expect(arg("2.5")).toBe(2.5);
  expect(arg(".5")).toBe(0.5);
  expect(arg("-.5")).toBe(-0.5);
  expect(arg("1_000")).toBe(1000);
  expect(arg("0x10")).toBe(16);
  expect(arg("0o17")).toBe(15);
  expect(arg("0b101")).toBe(5);
  expect(() => arg("-.")).toThrow(ParseError);
  expect(() => arg("1e400")).toThrow(/too large/);
  expect(() => arg("9007199254740993")).toThrow(/too large/);
  expect(() => arg("007")).toThrow(/leading zeros/);
  expect(() => arg("5abc")).toThrow(/not valid Python/);
});

test("reads Python's strings", () => {
  expect(arg(String.raw`"a\tb"`)).toBe("a\tb");
  expect(arg(String.raw`"\w+"`)).toBe("\\w+");
  expect(arg(String.raw`r"\w+\""`)).toBe('\\w+\\"');
  expect(arg(String.raw`"\x41é\101\0"`)).toBe("AéA\0");
  expect(arg(`'it''s'`)).toBe("its");
  expect(arg(`"""a"b"""`)).toBe('a"b');
  expect(() => arg(String.raw`"\x4"`)).toThrow(/hex digits/);
  expect(() => arg(`f"x"`)).toThrow(/f-strings/);
  expect(() => arg(`"open`)).toThrow(/never closed/);
});

test("(5) is 5 and (5,) is a tuple", () => {
  expect(arg("(5)")).toBe(5);
  expect(arg("(5,)")).toEqual([5]);
  expect(arg("()")).toEqual([]);
});

test("keeps a __proto__ key and refuses a repeated keyword", () => {
  expect(JSON.stringify(arg(`{"__proto__": 1}`))).toBe('{"__proto__":1}');
  expect(JSON.stringify(parse("df.f(__proto__=1)", names).steps[0]!.k)).toBe('{"__proto__":1}');
  expect(() => parse("df.head(n=1, n=2)", names)).toThrow(/repeated/);
});

test("df.plot.bar() and df.plot() both reach the plot accessor", () => {
  expect(parse("df.plot.bar()", names).steps.map((s) => s.m)).toEqual(["plot", "bar"]);
  expect(parse("df.plot()", names).steps.map((s) => s.m)).toEqual(["plot", "__call__"]);
});

test("explains what it cannot read", () => {
  expect(() => parse("orders.head()", names)).toThrow(/NameError/);
  expect(() => parse("pd.read_csv('x.csv')", names)).toThrow(/pd\.\* functions/);
  expect(() => parse(`df[df.units > 6]`, names)).toThrow(/boolean masks.*df\.query/);
  expect(() => parse(`df[df["units"] >= 6]`, names)).toThrow(/boolean masks/);
  expect(() => parse(`df[df.units == 6]`, names)).toThrow(/boolean masks/);  expect(() => parse(`df.query("units > 6"`, names)).toThrow(/expected `\)`/);
  expect(() => parse(`df.head(n=1, 2)`, names)).toThrow(/positional argument follows/);
  expect(() => parse(`df.units - 1`, names)).toThrow(/does not read `-`/);
});

test("positions point into the text as typed", () => {
  const src = "  df.head(\n  @)";
  try {
    parse(src, names);
    throw Error("parsed");
  } catch (e) {
    expect(e).toBeInstanceOf(ParseError);
    expect(src[(e as ParseError).at]).toBe("@");
  }
});

test("a comment is skipped", () => {
  expect(parse("df.head(2)  # first rows", names).steps).toHaveLength(1);
});

test("every example on the page parses", () => {
  for (const e of [...heroExamples, ...playExamples]) expect(() => parse(e.code, names)).not.toThrow();
});
