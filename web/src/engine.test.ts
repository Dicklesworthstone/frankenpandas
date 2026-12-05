// Runs the built engines (engine/dist, from `bun run wasm`) through the browser's WASI shim:
// every example on the page must run, the deliberate mistake must fail with pandas' error, and
// every packet the proof figure offers must match pandas' recorded output.
import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { runCommand } from "./client/wasi";
import { parse } from "./figures/_parse";
import { selectPackets } from "./packets";
import { alignPresets, labDatasets, lanes, penguins, playExamples, tables } from "./samples";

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
    for (const e of playExamples) {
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

  // The data lab prints a sentence beside each answer; these check that each sentence is true.
  test("every data lab analysis runs, and its note is true of the answer", async () => {
    const run = async (name: string, csv: string, code: string) => {
      const reply = await call("core", { op: "run", tables: { [name]: csv }, ...parse(code, [name]) });
      if (!reply.ok) console.error(code, reply.error);
      expect(reply.ok).toBe(true);
      return reply;
    };
    for (const d of labDatasets) for (const r of d.recipes) await run(d.name, d.csv, r.code);
    const text = (cell: { t: string } | null) => cell?.t;
    const p = (code: string) => run("penguins", penguins, code);
    const l = (code: string) => run("lanes", lanes, code);

    const mass = await p(`penguins.groupby("species")["body_mass_g"].mean()`);
    expect(mass.index).toEqual(["Adelie", "Chinstrap", "Gentoo"]);
    const [adelie, , gentoo] = mass.values.map((v: { t: string }) => Number(v.t));
    expect(Math.round(gentoo)).toBe(5076);
    expect(Math.round((gentoo - adelie) / 100) / 10).toBe(1.4);

    const where = await p(`penguins.pivot_table(values="body_mass_g", index="species", columns="island", aggfunc="count")`);
    expect(where.columns).toEqual(["Biscoe", "Dream", "Torgersen"]);
    expect(where.cells.map((row: { t: string }[]) => row.map(text))).toEqual([["44.0", "56.0", "51.0"], ["NaN", "68.0", "NaN"], ["123.0", "NaN", "NaN"]]);

    const gaps = await p(`penguins.isna().sum()`);
    expect(gaps.values.map(text)).toEqual(["0", "0", "2", "2", "2", "2", "11", "0"]);

    const sex = await p(`penguins.pivot_table(values="body_mass_g", index="species", columns="sex", aggfunc="mean")`);
    for (const [female, male] of sex.cells.map((row: { t: string }[]) => row.map((c) => Number(c.t)))) expect(male).toBeGreaterThan(female);
    expect(Math.round(Number(sex.cells[2][1].t))).toBe(5485);

    const corr = await p(`penguins[["flipper_length_mm", "body_mass_g"]].corr()`);
    expect(Number(corr.cells[0][1].t)).toBeCloseTo(0.87, 2);

    const heaviest = await p(`penguins.nlargest(5, "body_mass_g")`);
    for (const row of heaviest.cells) expect([row[0].t, row[1].t, row[6].t]).toEqual(["Gentoo", "Biscoe", "male"]);
    expect(heaviest.cells[0][5].t).toBe("6300.0");

    expect((await p(`penguins.query("species == 'Gentoo' and body_mass_g > 5500")`)).cells).toHaveLength(28);

    const medians = await l(`lanes.groupby("category")["ratio"].median().sort_values(ascending=False)`);
    expect(medians.index.slice(0, 2)).toEqual(["strings", "joins"]);
    expect(Math.round(Number(medians.values[0].t))).toBe(10);
    expect(Number(medians.values[1].t)).toBeCloseTo(8.6, 1);
    for (const v of medians.values) expect(Number(v.t)).toBeGreaterThan(1);
    expect(medians.values).toHaveLength(11);

    const top = await l(`lanes.nlargest(1, "ratio")[["workload", "ratio"]]`);
    expect(Math.round(Number(top.cells[0][1].t))).toBe(533);
    expect((await l(`lanes.query("threads == 1 and ratio > 10")`)).cells).toHaveLength(20);
  });

  test("the million-row figure builds its frame and times every operation", async () => {
    const reply = await call("core", { op: "scale", rows: 100_000 });
    expect(reply.ok).toBe(true);
    expect(reply.rows).toBe(100_000);
    expect(reply.steps).toHaveLength(7);
    for (const s of reply.steps) expect(s.ms).toBeGreaterThanOrEqual(0);
    expect(reply.by_region.cells).toHaveLength(8);
    expect(reply.by_region.columns).toEqual(["units", "price"]);
    // About one price in a hundred is missing.
    const missing = Number(reply.missing_prices.value.t);
    expect(missing).toBeGreaterThan(500);
    expect(missing).toBeLessThan(1500);
    // The hero asks for the groupby alone.
    const one = await call("core", { op: "scale", rows: 100_000, steps: 1 });
    expect(one.steps).toHaveLength(1);
    expect(one.steps[0].code).toContain("groupby");
  });

  test("a reader's own file runs past the page's own limits, and long results come back in part", async () => {
    const csv = ["id,city,units", ...Array.from({ length: 70_000 }, (_, i) => `${i},${["Austin", '"Portland, OR"', "Miami"][i % 3]},${i % 7}`)].join("\n");
    const run = (code: string, large: boolean) => call("core", { op: "run", large, tables: { data: csv }, ...parse(code, ["data"]) });
    // The page's tables stay small; a file the reader brings may be long.
    expect((await run("data.head(3)", false)).error).toContain("this page runs up to 5000");
    const sums = await run('data.groupby("city")["units"].sum()', true);
    expect(sums.ok).toBe(true);
    expect(sums.index).toEqual(["Austin", "Miami", "Portland, OR"]);
    // A result longer than the page shows: its first rows, and its full length.
    const all = await run("data.isna()", true);
    expect(all.ok).toBe(true);
    expect(all.cells).toHaveLength(5000);
    expect(all.rows_total).toBe(70_000);
    // Too wide for the page to draw: the transpose has a column per row.
    expect((await run("data.T", true)).error).toContain("70000 columns; this page shows up to 1000");
    // A wide, long answer comes back in as many rows as fit in the page's 200,000 cells.
    const wide = [Array.from({ length: 50 }, (_, j) => `c${j}`).join(","), ...Array.from({ length: 6000 }, (_, i) => Array.from({ length: 50 }, (_, j) => (i + j) % 9).join(","))].join("\n");
    const cut = await call("core", { op: "run", large: true, tables: { data: wide }, ...parse("data.isna()", ["data"]) });
    expect([cut.ok, cut.cells.length, cut.columns.length, cut.rows_total]).toEqual([true, 4000, 50, 6000]);
    // A histogram summarizes any number of rows; a line draws one mark per row, so it is refused.
    expect((await run('data["units"].plot.hist()', true)).kind).toBe("svg");
    expect((await run('data["units"].plot.line()', true)).error).toContain("one mark per row");
  });

  test("the change-one-import answer is pandas' answer", async () => {
    const reply = await call("core", { op: "run", tables: { penguins }, ...parse(`penguins.groupby("species").agg(mean_mass=("body_mass_g", "mean"))`, ["penguins"]) });
    expect(reply.ok).toBe(true);
    expect(reply.index).toEqual(["Adelie", "Chinstrap", "Gentoo"]);
    // pandas 2.2.3 prints 3700.662252, 3733.088235, 5076.016260 for this line.
    expect(reply.cells.map((r: { t: string }[]) => Number(r[0]!.t).toFixed(6))).toEqual(["3700.662252", "3733.088235", "5076.016260"]);
  });
});
