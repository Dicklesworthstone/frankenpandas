// Pictures drawn at build time from the repository's own records: the map of pandas' API, the
// crate map, the benchmark funnel and the comparison grid. Each is plain SVG or HTML, so it shows
// before any script runs; the figures in src/figures/ add the interaction where there is any.
import { coverage, crateLines, type Status } from "./facts";
import { escape } from "./parts";

/* ---------- The API map ---------- */
// Every public member of pandas' API is one tile, in blocks by surface (DataFrame, Series, each
// index type, groupby, windows, accessors, scalars, the top-level functions). Blocks fill four
// columns, each placed in the shortest column so far, which keeps the map close to square.
export const MAP = { pitch: 10, tile: 8, cols: 16, columns: 4, gap: 26, label: 19, after: 13 };

export interface Block {
  surface: string;
  x: number;
  y: number;
  n: number;
  live: number;
}
export function mapLayout() {
  const { pitch, cols, columns, gap, label, after } = MAP;
  const colW = cols * pitch;
  const heights = Array(columns).fill(0) as number[];
  const blocks: Block[] = [];
  for (const s of coverage.surfaces) {
    const c = heights.indexOf(Math.min(...heights));
    const rows = Math.ceil(s.members.length / cols);
    blocks.push({ surface: s.name, x: c * (colW + gap), y: heights[c]! + label, n: s.members.length, live: s.members.filter((m) => m.status === "live").length });
    heights[c]! += label + rows * pitch + after;
  }
  return { blocks, width: columns * colW + (columns - 1) * gap, height: Math.max(...heights) - after };
}

/** The label pandas users know: pandas_top_level is the `pd.` namespace. */
export const surfaceLabel = (s: string) => (s === "pandas_top_level" ? "pd.*" : s === "ExponentialMovingWindow" ? "EWM" : s);

export function apiMap() {
  const { pitch, tile, cols } = MAP;
  const { blocks, width, height } = mapLayout();
  const paths: Record<Status, string[]> = { live: [], packet: [], api: [], none: [] };
  coverage.surfaces.forEach((s, i) => {
    const b = blocks[i]!;
    s.members.forEach((m, j) => {
      const x = b.x + (j % cols) * pitch;
      const y = b.y + Math.floor(j / cols) * pitch;
      // A filled tile is drawn as a slightly smaller square with a round-joined stroke of the same
      // colour, which rounds its corners; an empty one is an outline.
      paths[m.status].push(m.status === "none" ? `M${x + 0.6} ${y + 0.6}h${tile - 1.2}v${tile - 1.2}h-${tile - 1.2}z` : `M${x + 0.75} ${y + 0.75}h${tile - 1.5}v${tile - 1.5}h-${tile - 1.5}z`);
    });
  });
  const labels = blocks
    .map((b) => {
      const name = surfaceLabel(b.surface);
      return `<text class="m-name" x="${b.x}" y="${b.y - 6}">${escape(name)}</text><text class="m-count" x="${b.x + cols * pitch - 2}" y="${b.y - 6}">${b.n}</text>`;
    })
    .join("");
  const pct = ((coverage.live / coverage.total) * 100).toFixed(1);
  const rest = [coverage.api ? `${coverage.api} more are part of FrankenPandas' API` : "", coverage.none ? `${coverage.none} are not yet` : ""].filter(Boolean).join(", and ");
  return `<svg class="api-map" viewBox="-2 -2 ${width + 4} ${height + 4}" role="img" aria-label="A map of the ${coverage.total.toLocaleString("en-US")} public members of pandas ${coverage.pandas}, one tile each, grouped by surface. ${coverage.live.toLocaleString("en-US")} (${pct}%) are checked against live pandas by a differential test and ${coverage.packet} by conformance packets${rest ? `; ${rest}` : ""}."><defs><linearGradient id="m-live" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="${width}" y2="${height}"><stop offset="0" stop-color="#c6f75a"/><stop offset="0.55" stop-color="#7fe0a0"/><stop offset="1" stop-color="#6cc8ff"/></linearGradient><linearGradient id="m-scan" x1="0" x2="1" y1="0" y2="0"><stop offset="0" stop-color="#fff" stop-opacity="0"/><stop offset="0.5" stop-color="#e9ffc2" stop-opacity="0.22"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></linearGradient></defs><g class="m-labels" aria-hidden="true">${labels}</g><g class="m-tiles" aria-hidden="true"><path class="t-live" d="${paths.live.join("")}"/><path class="t-packet" d="${paths.packet.join("")}"/><path class="t-api" d="${paths.api.join("")}"/><path class="t-none" d="${paths.none.join("")}"/></g><rect class="m-scan" x="-160" y="-2" width="140" height="${height + 4}" fill="url(#m-scan)" aria-hidden="true"/><g class="m-hi" data-hi></g></svg>`;
}

/** What the browser needs to name a tile: the layout and, per member, its status and tests. */
export function apiData() {
  const { blocks } = mapLayout();
  const tests: string[] = [];
  const index = new Map<string, number>();
  const ref = (t: string) => {
    if (!index.has(t)) {
      index.set(t, tests.length);
      tests.push(t);
    }
    return index.get(t)!;
  };
  return {
    map: MAP,
    tests,
    surfaces: coverage.surfaces.map((s, i) => ({
      name: s.name,
      x: blocks[i]!.x,
      y: blocks[i]!.y,
      // [name, status, test count, first test]
      members: s.members.map((m) => [m.name, m.status[0], m.tests.length, m.tests.length ? ref(m.tests[0]!) : -1]),
    })),
  };
}

/* ---------- The crate map ---------- */
// A squarified treemap: each crate's area is its lines of Rust under src/.
const crateRole: Record<string, [string, string]> = {
  "fp-frame": ["DataFrame, Series, accessors, windows, reshaping", "core"],
  "fp-python": ["PyO3 binding: pandas' names from Python", "edge"],
  "fp-conformance": ["Packets, the live pandas oracle, differential tests", "proof"],
  "fp-columnar": ["Typed columns, validity bitmaps, vector kernels", "store"],
  "fp-index": ["Index, MultiIndex, five typed indexes, alignment plans", "core"],
  "fp-io": ["CSV, JSON, Parquet, Excel, SQL and the rest", "edge"],
  "fp-join": ["merge, join, concat, merge_asof", "core"],
  "fp-types": ["Scalars, dtypes, Timestamp, Period, null kinds", "store"],
  "fp-expr": ["The parser behind eval() and query()", "core"],
  "fp-groupby": ["Three groupby paths, one answer", "core"],
  "fp-bench": ["The FrankenPandas side of the timing harness", "proof"],
  "fp-runtime": ["Strict and hardened policy, the evidence ledger", "proof"],
  "fp-dot-kernel": ["The one crate built with AVX2 and FMA", "store"],
  "fp-frankentui": ["Dashboard snapshot types", "proof"],
  frankenpandas: ["The facade: one prelude for everything", "edge"],
};
interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}
function squarify<T extends { value: number }>(items: T[], box: Rect): (T & Rect)[] {
  const out: (T & Rect)[] = [];
  const total = items.reduce((a, b) => a + b.value, 0);
  const scale = (box.w * box.h) / total;
  let rest = items.map((i) => ({ ...i, area: i.value * scale }));
  let r = { ...box };
  const worst = (row: { area: number }[], side: number) => {
    const s = row.reduce((a, b) => a + b.area, 0);
    const max = Math.max(...row.map((x) => x.area));
    const min = Math.min(...row.map((x) => x.area));
    return Math.max((side * side * max) / (s * s), (s * s) / (side * side * min));
  };
  while (rest.length) {
    const side = Math.min(r.w, r.h);
    const row = [rest[0]!];
    let i = 1;
    while (i < rest.length && worst([...row, rest[i]!], side) <= worst(row, side)) row.push(rest[i++]!);
    rest = rest.slice(i);
    const s = row.reduce((a, b) => a + b.area, 0);
    if (r.w >= r.h) {
      const w = s / r.h;
      let y = r.y;
      for (const it of row) {
        const h = it.area / w;
        out.push({ ...(it as unknown as T), x: r.x, y, w, h });
        y += h;
      }
      r = { x: r.x + w, y: r.y, w: r.w - w, h: r.h };
    } else {
      const h = s / r.w;
      let x = r.x;
      for (const it of row) {
        const w = it.area / h;
        out.push({ ...(it as unknown as T), x, y: r.y, w, h });
        x += w;
      }
      r = { x: r.x, y: r.y + h, w: r.w, h: r.h - h };
    }
  }
  return out;
}
export function crateMap(W = 1200, H = 560) {
  const cells = squarify(
    crateLines.filter((c) => c.lines > 0).map((c) => ({ ...c, value: c.lines })),
    { x: 0, y: 0, w: W, h: H },
  );
  const g = 4;
  const body = cells
    .map((c) => {
      const [role, layer] = crateRole[c.name] ?? ["", "core"];
      const w = c.w - g;
      const h = c.h - g;
      const big = w > 230 && h > 120;
      const mid = !big && w > 120 && h > 62;
      const k = c.lines >= 10000 ? `${Math.round(c.lines / 1000)}k` : `${(c.lines / 1000).toFixed(1)}k`;
      const text = big
        ? `<text class="c-name" x="${c.x + 16}" y="${c.y + 30}">${c.name}</text><text class="c-lines" x="${c.x + 16}" y="${c.y + 54}">${k} lines</text><foreignObject x="${c.x + 12}" y="${c.y + h - 58}" width="${w - 24}" height="50"><p xmlns="http://www.w3.org/1999/xhtml" class="c-role">${escape(role)}</p></foreignObject>`
        : mid
          ? `<text class="c-name sm" x="${c.x + 12}" y="${c.y + 24}">${c.name}</text><text class="c-lines sm" x="${c.x + 12}" y="${c.y + 44}">${k}</text>`
          : (() => {
              // A small cell gets a short name (the crate's without its fp- prefix, or its role
              // where two crates would cut to the same letters), cut to what fits (about 7.6
              // units a character at this size); the tooltip carries the full name.
              const short = ({ frankenpandas: "facade", "fp-frankentui": "tui", "fp-dot-kernel": "dot" } as Record<string, string>)[c.name] ?? c.name.replace(/^fp-/, "");
              const fit = Math.floor((w - 12) / 7.6);
              const name = short.length <= fit ? short : fit >= 4 ? `${short.slice(0, fit - 1)}…` : "";
              return name ? `<text class="c-name xs" x="${c.x + 7}" y="${c.y + 18}">${name}</text>` : "";
            })();
      return `<g class="crate l-${layer}"><title>${c.name}: ${c.lines.toLocaleString("en-US")} lines under src/. ${escape(role)}</title><rect x="${c.x}" y="${c.y}" width="${w}" height="${h}" rx="10"/>${text}</g>`;
    })
    .join("");
  const total = crateLines.reduce((a, c) => a + c.lines, 0);
  return `<svg class="crate-map" viewBox="0 0 ${W - g} ${H - g}" role="img" aria-label="The ${crateLines.length} crates drawn by size: ${crateLines.map((c) => `${c.name} ${Math.round(c.lines / 1000)} thousand lines`).join(", ")}; ${Math.round(total / 1000)} thousand lines in all.">${body}</svg>`;
}
/** The same crates as a list of bars, for screens too narrow to read the map's labels. */
export function crateList() {
  const max = crateLines[0]?.lines ?? 1;
  return `<ol class="crate-list" aria-label="Crates by lines of Rust">${crateLines
    .filter((c) => c.lines > 0)
    .map((c) => {
      const [role, layer] = crateRole[c.name] ?? ["", "core"];
      return `<li class="l-${layer}"><span class="cl-top"><b>${c.name}</b><span>${c.lines.toLocaleString("en-US")}</span></span><i style="--w:${(c.lines / max).toFixed(3)}"></i><small>${escape(role)}</small></li>`;
    })
    .join("")}</ol>`;
}

/* ---------- The benchmark funnel ---------- */
export function funnel(b: { rows: number; total_lanes: number; certified_lanes: number; wins: number; losses: number }) {
  const steps = [
    { n: b.rows, label: "timing rows", note: "every run of every workload, kept" },
    { n: b.total_lanes, label: "lanes", note: "one workload at one size and dtype" },
    { n: b.certified_lanes, label: "certified", note: "the ratio's interval clears an A/A null run" },
  ];
  const max = b.rows;
  const bars = steps
    .map(
      (s, i) =>
        `<li style="--w:${Math.max(0.08, s.n / max).toFixed(3)}" data-i="${i}"><b>${s.n.toLocaleString("en-US")}</b><span>${s.label}</span><small>${s.note}</small></li>`,
    )
    .join("");
  const won = `<li class="won-row" style="--w:${(b.wins / max).toFixed(3)}"><b>${b.wins}</b><span>faster than pandas</span><small>of ${b.certified_lanes} certified lanes</small></li>`;
  return `<ol class="funnel" aria-label="From timing rows to certified results">${bars}${won}</ol>`;
}

/* ---------- The spread of the certified ratios ---------- */
// One log axis from the slowest certified lane to the fastest, with the middle half of the lanes
// shaded and the median marked: where most of the results sit, against the two extremes.
export function spread(ratios: number[]) {
  const r = [...ratios].sort((a, b) => a - b);
  const q = (p: number) => {
    const i = (r.length - 1) * p;
    const lo = Math.floor(i);
    return r[lo]! + (r[Math.ceil(i)]! - r[lo]!) * (i - lo);
  };
  const [q1, med, q3, max] = [q(0.25), q(0.5), q(0.75), r[r.length - 1]!];
  // The axis starts at pandas' own speed (1×), or at the lower quartile if that is below it.
  const base = Math.min(1, q1);
  const lo = Math.log10(base);
  const span = Math.log10(max) - lo;
  const at = (x: number) => (((Math.log10(x) - lo) / span) * 100).toFixed(2);
  const f = (x: number) => (x >= 100 ? `${Math.round(x)}×` : x >= 10 ? `${x.toFixed(1)}×` : x >= 1 ? `${x.toFixed(2)}×` : `${x.toFixed(3)}×`);
  const ticks = [0.01, 0.1, 1, 10, 100].filter((t) => t >= base && t < max);
  return {
    q1: f(q1),
    med: f(med),
    q3: f(q3),
    html: `<div class="spread" role="img" aria-label="The middle half of the certified lanes runs ${f(q1)} to ${f(q3)} faster than pandas, the median lane ${f(med)}, and the fastest ${f(max)}."><div class="sp-axis" aria-hidden="true">${ticks.map((t) => `<i class="sp-tick${t === 1 ? " one" : ""}${t === base ? " base" : ""}" style="left:${at(t)}%"><span>${t === 1 ? "1× = pandas" : `${t}×`}</span></i>`).join("")}<b class="sp-iqr" style="left:${at(q1)}%;right:${(100 - +at(q3)).toFixed(2)}%"></b><b class="sp-med" style="left:${at(med)}%"></b><b class="sp-end hi" style="left:100%"></b></div><div class="sp-labels" aria-hidden="true"><span class="mid" style="left:${at(med)}%"><b>${f(q1)} – ${f(q3)}</b>middle half · median ${f(med)}</span><span class="hi"><b>${f(max)}</b>fastest</span></div></div>`,
  };
}

/* ---------- Every cell of a real table, present or missing ---------- */
// The penguins table as a grid: one thin column per bird, one band per field. A missing cell is
// lit gold, so the two unmeasured birds and the missing sexes stand out at a glance.
export function missingness(csv: string) {
  const [head, ...rows] = csv.trim().split("\n");
  const cols = head!.split(",");
  const cells = rows.map((r) => r.split(","));
  const cw = 3;
  const ch = 17;
  const gap = 4;
  const left = 168;
  const W = left + cells.length * cw;
  const H = cols.length * (ch + gap) - gap;
  const missing: string[] = [];
  const present: string[] = [];
  cols.forEach((_, c) => {
    // Runs of present cells are drawn as one rectangle, which keeps the drawing small.
    let start = -1;
    const flush = (end: number) => {
      if (start >= 0) present.push(`M${left + start * cw} ${c * (ch + gap)}h${(end - start) * cw}v${ch}h-${(end - start) * cw}z`);
      start = -1;
    };
    cells.forEach((row, r) => {
      if (row[c] === "NA") {
        flush(r);
        missing.push(`M${left + r * cw - 1} ${c * (ch + gap) - 2}h${cw + 2}v${ch + 4}h-${cw + 2}z`);
      } else if (start < 0) start = r;
    });
    flush(cells.length);
  });
  const counts = cols.map((_, c) => cells.filter((row) => row[c] === "NA").length);
  const labels = cols.map((name, c) => `<text class="mm-l" x="0" y="${c * (ch + gap) + ch - 4}">${escape(name)}</text>${counts[c] ? `<text class="mm-n" x="${left - 10}" y="${c * (ch + gap) + ch - 4}">${counts[c]}</text>` : ""}`).join("");
  const total = counts.reduce((a, b) => a + b, 0);
  return {
    total,
    rows: cells.length,
    cells: cells.length * cols.length,
    svg: `<svg class="mm" viewBox="0 -3 ${W} ${H + 6}" role="img" aria-label="Every cell of the penguins table, ${cells.length} birds by ${cols.length} fields: ${total} cells are missing, ${counts.map((n, c) => (n ? `${n} in ${cols[c]}` : "")).filter(Boolean).join(", ")}."><g aria-hidden="true">${labels}<path class="mm-on" d="${present.join("")}"/><path class="mm-na" d="${missing.join("")}"/></g></svg>`,
  };
}

/* ---------- A small line and its rolling mean ---------- */
export function sparkline() {
  const n = 64;
  let seed = 7;
  const rnd = () => ((seed = (seed * 16807) % 2147483647) / 2147483647) - 0.5;
  const raw: number[] = [];
  let v = 0;
  for (let i = 0; i < n; i++) raw.push((v += rnd() * 1.6) + Math.sin(i / 7) * 2.2);
  const smooth = raw.map((_, i) => {
    const w = raw.slice(Math.max(0, i - 6), i + 1);
    return w.reduce((a, b) => a + b, 0) / w.length;
  });
  const lo = Math.min(...raw);
  const hi = Math.max(...raw);
  const pt = (y: number, i: number) => `${((i / (n - 1)) * 300).toFixed(1)},${(78 - ((y - lo) / (hi - lo)) * 70).toFixed(1)}`;
  return `<svg class="spark" viewBox="0 0 300 84" aria-hidden="true"><polyline class="sp-raw" points="${raw.map(pt).join(" ")}"/><polyline class="sp-roll" points="${smooth.map(pt).join(" ")}"/></svg>`;
}

/* ---------- The order the harness runs in ---------- */
// In benches/vs_pandas_harness.py, arm A is pandas (the incumbent) and arm B is FrankenPandas.
export function abba(order: string, rounds: number) {
  const cells = [...order].map((c) => `<i class="${c === "A" ? "pd" : "fp"}">${c === "A" ? "pandas" : "FP"}</i>`).join("");
  const spoken = [...order].map((c) => (c === "A" ? "pandas" : "FrankenPandas")).join(", ");
  return `<div class="abba" role="img" aria-label="Each round times the two libraries in this order: ${spoken}; ${rounds} rounds per lane."><span class="abba-row" aria-hidden="true">${cells}</span><span class="abba-x" aria-hidden="true">× ${rounds}</span></div>`;
}

/* ========== Design round, agent A: the opening (hero, why, jobs, compare, box) ========== */

/* ========== Design round, agent B: chapters 01–05 (try it, align, missing, proof, speed) ========== */

/* ========== Design round, agent C: chapters 06–09 (safety, formats, engine, install) ========== */
