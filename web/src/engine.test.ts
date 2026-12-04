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
