// Every count the site prints, read from the repository at build time, so that a rebuild after a
// commit restates them. The benchmark numbers come from src/data/bench.json, which tools/bench.py
// writes with the repository's own scorecard code.
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import bench from "./data/bench.json";

export const repoRoot = resolve(import.meta.dir, "../..");
const read = (p: string) => readFileSync(join(repoRoot, p), "utf8");

function walk(dir: string, keep: (f: string) => boolean, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    if (name === "target" || name.startsWith(".")) continue;
    const path = join(dir, name);
    if (statSync(path).isDirectory()) walk(path, keep, out);
    else if (keep(name)) out.push(path);
  }
  return out;
}

/* ---------- Version and crates ---------- */
const cargo = read("Cargo.toml");
export const version = /\[workspace\.package\][^[]*?version\s*=\s*"([^"]+)"/s.exec(cargo)?.[1] ?? "0.0.0";
const crateDirs = readdirSync(join(repoRoot, "crates")).filter((d) => {
  try {
    return statSync(join(repoRoot, "crates", d, "Cargo.toml")).isFile();
  } catch {
    return false;
  }
});
const forbidding = crateDirs.filter((d) => {
  for (const entry of ["src/lib.rs", "src/main.rs"]) {
    try {
      if (/#!\[forbid\(unsafe_code\)\]/.test(readFileSync(join(repoRoot, "crates", d, entry), "utf8"))) return true;
    } catch {}
  }
  return false;
});
const rustFiles = walk(join(repoRoot, "crates"), (f) => f.endsWith(".rs"));
let rustLines = 0;
let testMarkers = 0;
for (const file of rustFiles) {
  const text = readFileSync(file, "utf8");
  rustLines += text.split("\n").length - (text.endsWith("\n") ? 1 : 0);
  testMarkers += text.match(/#\[test\]/g)?.length ?? 0;
}

/* ---------- Conformance ---------- */
const packetDir = join(repoRoot, "crates/fp-conformance/fixtures/packets");
export const packetFiles = readdirSync(packetDir).filter((f) => f.endsWith(".json")).sort();
const packetIds = new Set<string>();
const operations = new Set<string>();
let pandasVersion = "";
for (const f of packetFiles) {
  const p = JSON.parse(readFileSync(join(packetDir, f), "utf8"));
  if (p.packet_id) packetIds.add(p.packet_id);
  if (p.operation) operations.add(p.operation);
  pandasVersion ||= p.fixture_provenance?.pandas_version ?? "";
}
const disc = read("crates/fp-conformance/DISCREPANCIES.md");
const [activePart = "", resolvedPart = ""] = disc.split(/^## Resolved Divergences/m);
const discIn = (s: string) => [...s.matchAll(/^### (DISC-\d+): (.+)$/gm)].map((m) => ({ id: m[1]!, title: m[2]! }));
const active = discIn(activePart);
const resolved = discIn(resolvedPart);

/* ---------- Python ---------- */
const pyTests = walk(join(repoRoot, "crates/fp-python/tests"), (f) => f.endsWith(".py"));
const pytestCount = pyTests.reduce((n, f) => n + (readFileSync(f, "utf8").match(/^\s*def test_/gm)?.length ?? 0), 0);

export const facts = {
  version,
  pandas: pandasVersion || "2.2.3",
  crates: crateDirs.length,
  forbidUnsafe: forbidding.length,
  rustLines,
  rustFiles: rustFiles.length,
  testMarkers,
  fuzzTargets: readdirSync(join(repoRoot, "fuzz/fuzz_targets")).filter((f) => f.endsWith(".rs")).length,
  packets: packetFiles.length,
  packetIds: packetIds.size,
  operations: operations.size,
  disc: { active, resolved },
  pytest: { tests: pytestCount, files: pyTests.length },
  bench,
};

/** 853893 → "853,893"; 3.97 → "3.97". */
export const n = (x: number, digits = 0) =>
  x.toLocaleString("en-US", { minimumFractionDigits: digits, maximumFractionDigits: digits });
/** Rounded down to a friendly floor: 853893 → "850,000+". */
export const floorTo = (x: number, step: number) => `${n(Math.floor(x / step) * step)}+`;
