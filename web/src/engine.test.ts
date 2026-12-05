// Runs the built engines (engine/dist, from `bun run wasm`) through the browser's WASI shim:
// every example on the page must run, the deliberate mistake must fail with pandas' error, and
// every packet the proof figure offers must match pandas' recorded output.
import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { runCommand } from "./client/wasi";
import { parse } from "./figures/_parse";
import { selectPackets } from "./packets";
import { alignPresets, heroExamples, playExamples, tables } from "./samples";

const dist = resolve(import.meta.dir, "../engine/dist");
const have = existsSync(join(dist, "fp-core.wasm")) && existsSync(join(dist, "fp-io.wasm"));
const modules = have
  ? {
      core: await WebAssembly.compile(readFileSync(join(dist, "fp-core.wasm"))),
      io: await WebAssembly.compile(readFileSync(join(dist, "fp-io.wasm"))),
    }
  : null;

async function call(engine: "core" | "io", request: object) {
  const run = await runCommand(modules![engine], JSON.stringify(request));
  expect(run.code).toBe(0);
  return JSON.parse(run.stdout);
}

describe.skipIf(!have)("engine", () => {
  test("every example line runs", async () => {
    for (const e of [...heroExamples, ...playExamples]) {
      const reply = await call("core", { op: "run", tables, ...parse(e.code, Object.keys(tables)) });
      if (e.label === "a mistake") {
        expect(reply.ok).toBe(false);
        expect(reply.error).toContain("regoin");
      } else {
        if (!reply.ok) console.error(e.code, reply.error);
        expect(reply.ok).toBe(true);
      }
    }
  });

  test("the playground follows pandas' signatures and results", async () => {
    const run = (code: string) => call("core", { op: "run", tables, ...parse(code, Object.keys(tables)) });
    const values = (r: { values: { t: string }[] }) => r.values.map((c) => c.t);
    // A missing value and skipna=False: NaN, as pandas returns.
    expect((await run('df["units"].sum(skipna=False)')).value.t).toBe("nan");
    // str.contains reads a regular expression by default.
    expect(values(await run('df["product"].str.contains("^p")')).slice(0, 4)).toEqual(["False", "True", "False", "True"]);
    // merge's second positional parameter is `how`; with no `on`, the shared columns are the keys.
    const left = await run('df.merge(regions, "left")');
    expect([left.cells.length, left.columns.at(-1)]).toEqual([12, "target"]);
    // A list selection keeps a DataFrameGroupBy; a name gives a SeriesGroupBy.
    expect((await run('df.groupby("region")[["units"]].sum()')).kind).toBe("frame");
    expect((await run('df.groupby("region")["units"].sum()')).kind).toBe("series");
    // size(): unnamed, its index named after the key.
    const size = await run('df.groupby("region").size()');
    expect([size.name, size.index_name]).toEqual([null, "region"]);
    // Two keys give a MultiIndex, sent level by level.
    const two = await run('df.groupby(["region", "product"])["units"].sum()');
    expect([two.index_names, two.index_levels[0][0], two.index_levels[1][0]]).toEqual([["region", "product"], "east", "apple"]);
    // Tiny floats in a table are printed in exponent form, not as 0.0.
    expect(values(await run('df.eval("price * 0.0000001")'))[0]).toBe("5.000000e-08");
    // df.plot() draws the numeric columns and skips the text ones.
    expect((await run("df.plot()")).kind).toBe("svg");
    // DataFrame.value_counts keeps the column's name on its index, even over one column.
    expect((await run('df.value_counts(subset=["region"])')).index_name).toBe("region");
    // pivot_table's optional arguments are this page's limit, not a pandas TypeError.
    expect((await run('df.pivot_table(values="units", index="region")')).error).toContain("this page needs");
  });

  test("the playground refuses what it does not wire, and says which call raised", async () => {
    const run = (code: string) => call("core", { op: "run", tables, ...parse(code, Object.keys(tables)) });
    const unknown = await run("df.head(m=2)");
    expect(unknown.ok).toBe(false);
    expect(unknown.error).toContain("`m`");
    expect((await run("df.head(2, 3)")).ok).toBe(false);
    // A cross merge too large for the page is refused before it is built.
    const big = await run('df.merge(df, how="cross").merge(df, how="cross").merge(df, how="cross")');
    expect(big.error).toContain("20736 rows");
    expect(big.trace.map((t: { to: string | null }) => t.to)).toEqual(["DataFrame", "DataFrame", null]);
    expect((await run('df.groupby("nope").sum()')).error).toStartWith("KeyError");
  });

  test("alignment presets run in both modes", async () => {
    for (const p of alignPresets) {
      for (const mode of ["strict", "hardened"]) {
        const reply = await call("core", { op: "align", operator: "add", mode, left: { name: "a", ...p.left }, right: { name: "b", ...p.right } });
        expect(reply.ok).toBe(true);
        expect(reply.result.kind).toBe("series");
      }
    }
  });

  test("the offered packets all match pandas", async () => {
    const packets = selectPackets();
    expect(packets.length).toBeGreaterThan(50);
    const failed: string[] = [];
    for (const p of packets) {
      const reply = await call("core", { op: "replay", packet: p });
      if (!reply.ok || !reply.match) failed.push(`${p.case_id}: ${reply.error ?? JSON.stringify(reply.checks)}`);
    }
    expect(failed).toEqual([]);
  });

  test("decisions match fp-runtime's constants", async () => {
    const over = await call("core", { op: "decide", kind: "join", mode: "hardened", cap: 1000, rows: 5000 });
    expect(over.action).toBe("repair");
    expect(over.ledger.records[0].metrics.posterior_compatible).toBeCloseTo(0.01346, 4);
    const unknown = await call("core", { op: "decide", kind: "unknown", mode: "strict" });
    expect(unknown.action).toBe("reject");
  });

  test("every format writes, and the readable ones read back", async () => {
    const reply = await call("io", { op: "io", csv: tables.df, plot: "bar" });
    expect(reply.ok).toBe(true);
    for (const f of reply.formats) {
      expect(f.error).toBeUndefined();
      if (f.round_trip) expect(f.round_trip.changed).toEqual([]);
    }
    expect(String(reply.svg)).toStartWith("<svg");
  });
});
