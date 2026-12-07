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
// Import declarations are hoisted, so this section can name what it needs here.
import { readFileSync as readA } from "node:fs";
import { join as joinA } from "node:path";
import { repoRoot as rootA } from "./facts";

/** Colours as hex, for SVG gradient stops (CSS variables do not reach every stop in every engine). */
const HEX = { lime: "#b8f442", pink: "#ff5aa8", gold: "#ffd23f", sky: "#6cc8ff", violet: "#a993ff" } as const;
const f1 = (x: number) => (Math.round(x * 10) / 10).toString();

/** The FrankenPandas mark (layout.ts) with its colours written in, at any size. */
function markAt(x: number, y: number, size: number) {
  const s = size / 36;
  return `<g transform="translate(${f1(x)} ${f1(y)}) scale(${s.toFixed(3)})"><rect x="1.5" y="2.5" width="33" height="27" rx="5.5" fill="rgba(184,244,66,.07)" stroke="${HEX.lime}" stroke-width="1.5"/><path d="M1.5 10h33M11 2.5v27" stroke="rgba(184,244,66,.55)" stroke-width="1.2" fill="none"/><path d="M22.75 3.5v25" stroke="${HEX.pink}" stroke-width="1.2" stroke-dasharray="2.2 2.2" fill="none"/><path d="M20.75 8h4M20.75 14h4M20.75 20h4M20.75 26h4" stroke="${HEX.pink}" stroke-width="1.4" stroke-linecap="round" fill="none"/><g fill="${HEX.lime}"><rect x="13.5" y="12.75" width="6.25" height="3.5" rx="1.2"/><rect x="25.75" y="12.75" width="6.25" height="3.5" rx="1.2"/><rect x="13.5" y="18.25" width="6.25" height="3.5" rx="1.2"/><rect x="25.75" y="18.25" width="6.25" height="3.5" rx="1.2"/><rect x="13.5" y="23.75" width="6.25" height="3.5" rx="1.2"/><rect x="25.75" y="23.75" width="6.25" height="3.5" rx="1.2" fill="${HEX.gold}"/></g><path d="M4.5 14.5h3.5M4.5 20h3.5M4.5 25.5h3.5" stroke="rgba(239,238,248,.45)" stroke-width="1.4" stroke-linecap="round"/></g>`;
}

/* ---------- The lineage: milestones whose threads run into one node ---------- */
export type Stream = "api" | "cols" | "code";
export const streamTone: Record<Stream, keyof typeof HEX> = { api: "pink", cols: "sky", code: "violet" };
export interface Milestone {
  year: string;
  name: string;
  gives: string;
  stream: Stream;
  /** Drawn larger: the milestone the rest of the page is about. */
  key?: boolean;
}
/**
 * Two drawings of one picture: "wide" for a desktop column, "narrow" for a phone, where each label
 * carries its year and leans steeper so the nodes can sit closer. The list beside it carries the
 * words, so the drawing is hidden from assistive technology.
 */
export function lineageArt(items: Milestone[], variant: "wide" | "narrow", sink: { name: string; note: string }) {
  const wide = variant === "wide";
  const id = `lin-${variant}`;
  const W = wide ? 1200 : 360;
  const AXIS = wide ? 300 : 302;
  const x0 = wide ? 64 : 14;
  const x1 = wide ? 784 : 218;
  const S = wide ? { x: 1018, y: 150, box: 92 } : { x: 300, y: 104, box: 58 };
  const top = wide ? 86 : 22;
  const H = wide ? 352 : 318;
  const n = items.length;
  const xs = items.map((_, i) => x0 + ((x1 - x0) * i) / (n - 1));
  const mid = (n - 1) / 2;
  const grads: string[] = [];
  const threads: string[] = [];
  const nodes: string[] = [];
  const labels: string[] = [];
  items.forEach((m, i) => {
    const x = xs[i]!;
    const c = HEX[streamTone[m.stream]];
    const lift = wide ? 150 + (i % 2) * 26 : 96 + (i % 2) * 14;
    const reach = wide ? 330 - i * 8 : 150 - i * 4;
    const spread = wide ? 13 : 7;
    const endX = S.x - S.box / 2 - (wide ? 10 : 6);
    const d = `M${f1(x)} ${AXIS - 8}C${f1(x)} ${AXIS - lift} ${f1(S.x - reach)} ${f1(S.y + (i - mid) * spread)} ${f1(endX)} ${f1(S.y + (i - mid) * (wide ? 4.2 : 2.6))}`;
    grads.push(`<linearGradient id="${id}-g${i}" gradientUnits="userSpaceOnUse" x1="${f1(x)}" y1="${AXIS}" x2="${f1(endX)}" y2="${S.y}"><stop offset="0" stop-color="${c}" stop-opacity=".2"/><stop offset=".62" stop-color="${c}" stop-opacity=".78"/><stop offset="1" stop-color="#eaffc4" stop-opacity=".95"/></linearGradient>`);
    threads.push(`<path class="lin-th s-${m.stream}" d="${d}" stroke="url(#${id}-g${i})" style="--i:${i}"/>`);
    const k = m.key ? 1.45 : 1;
    nodes.push(`<g class="lin-node" style="--i:${i}"><circle cx="${f1(x)}" cy="${AXIS}" r="${f1((wide ? 15 : 10) * k)}" fill="${c}" opacity="${m.key ? ".2" : ".13"}"/><circle cx="${f1(x)}" cy="${AXIS}" r="${f1((wide ? 6.5 : 5) * k)}" fill="#06070f" stroke="${c}" stroke-width="2.2"/><circle cx="${f1(x)}" cy="${AXIS}" r="${f1((wide ? 2.2 : 1.8) * k)}" fill="${c}"/></g>`);
    const cls = `lin-nm${m.key ? " key" : ""}`;
    if (wide) {
      labels.push(`<text class="${cls}" x="${f1(x + 7)}" y="${AXIS - 20}" transform="rotate(-38 ${f1(x + 7)} ${AXIS - 20})">${escape(m.name)}</text><text class="lin-yr" x="${f1(x)}" y="${AXIS + 32}" text-anchor="middle">${m.year}</text>`);
    } else {
      labels.push(`<text class="${cls}" x="${f1(x + 5)}" y="${AXIS - 13}" transform="rotate(-60 ${f1(x + 5)} ${AXIS - 13})">${escape(m.name)}<tspan class="lin-yr" dx="5">${m.year}</tspan></text>`);
    }
  });
  const axis = `<path class="lin-axis" d="M${x0 - (wide ? 34 : 10)} ${AXIS}H${f1(x1 + (wide ? 40 : 14))}"/>`;
  const b = S.box;
  const markSize = b * 0.62;
  const glow = `<radialGradient id="${id}-glow"><stop offset="0" stop-color="${HEX.lime}" stop-opacity=".42"/><stop offset=".38" stop-color="${HEX.lime}" stop-opacity=".12"/><stop offset=".7" stop-color="${HEX.sky}" stop-opacity=".05"/><stop offset="1" stop-color="${HEX.sky}" stop-opacity="0"/></radialGradient><linearGradient id="${id}-rim" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#e9ffc2"/><stop offset=".5" stop-color="${HEX.lime}"/><stop offset="1" stop-color="${HEX.sky}"/></linearGradient><filter id="${id}-blur" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="${wide ? 3.2 : 2.2}"/></filter>`;
  // On a phone the drawing fills the screen, so its glow stops at the right edge instead of past it.
  const sinkArt = `<circle cx="${S.x}" cy="${S.y}" r="${wide ? 200 : W - S.x}" fill="url(#${id}-glow)"/><circle class="lin-ring" cx="${S.x}" cy="${S.y}" r="${f1(b * 0.86)}"/><circle class="lin-ring r2" cx="${S.x}" cy="${S.y}" r="${f1(b * 1.22)}"/><rect x="${f1(S.x - b / 2)}" y="${f1(S.y - b / 2)}" width="${b}" height="${b}" rx="${f1(b * 0.24)}" fill="#070912" stroke="url(#${id}-rim)" stroke-width="${wide ? 2.4 : 1.8}"/>${markAt(S.x - markSize / 2, S.y - markSize * 0.46, markSize)}`;
  const sinkText = wide
    ? `<text class="lin-sink" x="${S.x}" y="${S.y + b / 2 + 34}" text-anchor="middle">${escape(sink.name)}</text><text class="lin-sub" x="${S.x}" y="${S.y + b / 2 + 56}" text-anchor="middle">${escape(sink.note)}</text>`
    : `<text class="lin-sink" x="${S.x}" y="${S.y - b / 2 - 30}" text-anchor="middle">${escape(sink.name)}</text><text class="lin-sub" x="${S.x}" y="${S.y - b / 2 - 15}" text-anchor="middle">${escape(sink.note)}</text>`;
  return `<svg class="lin-art ${variant}" viewBox="0 ${top} ${W} ${H - top + (wide ? 0 : 4)}" aria-hidden="true" focusable="false"><defs>${glow}${grads.join("")}</defs>${axis}<g class="lin-glow" filter="url(#${id}-blur)">${threads.join("")}</g><g class="lin-threads">${threads.join("")}</g>${sinkArt}${sinkText}${nodes.join("")}${labels.join("")}</svg>`;
}

/* ---------- Six jobs: one small picture each ---------- */
// Each is a 400 × 180 drawing, styled by home.css under .jb-art with the card's tone.
const jb = (body: string, label = "") =>
  `<svg viewBox="0 0 400 180" ${label ? `role="img" aria-label="${escape(label)}"` : `aria-hidden="true"`} focusable="false">${body}</svg>`;
const arrowHead = (x: number, y: number, cls = "jb-flow") => `<path class="${cls} jb-head" d="M${x - 7} ${y - 5}L${x} ${y}L${x - 7} ${y + 5}"/>`;
const cross = (x: number, y: number, r = 9) => `<g class="jb-x"><circle cx="${x}" cy="${y}" r="${r + 3}"/><path d="M${x - r / 2} ${y - r / 2}l${r} ${r}M${x + r / 2} ${y - r / 2}l-${r} ${r}"/></g>`;

/** A Rust service: one binary with the engine inside, and no Python beside it. */
export function jobService() {
  return jb(
    `<rect class="jb-box" x="18" y="20" width="236" height="140" rx="16"/><text class="jb-tm jb-dim" x="34" y="44">your-service</text><text class="jb-tm jb-tone" x="238" y="44" text-anchor="end">one binary</text>` +
      `<rect class="jb-layer" x="34" y="58" width="204" height="34" rx="9"/><text class="jb-tm" x="50" y="80">handlers, your code</text>` +
      `<rect class="jb-on" x="34" y="102" width="204" height="40" rx="10"/><text class="jb-tm jb-ink" x="50" y="127">frankenpandas</text>` +
      `<path class="jb-dash" d="M254 90H290"/><rect class="jb-ghost" x="290" y="46" width="94" height="88" rx="12"/><text class="jb-tm jb-faint" x="337" y="78" text-anchor="middle">python</text><text class="jb-tm jb-faint" x="337" y="96" text-anchor="middle">numpy</text><text class="jb-tm jb-faint" x="337" y="114" text-anchor="middle">C ext</text>${cross(372, 50)}<text class="jb-tm jb-dim jb-sm" x="337" y="156" text-anchor="middle">no sidecar</text>`,
  );
}

/** The browser: a file goes into the tab, a table and a chart come out, nothing goes up. */
export function jobBrowser() {
  const rows = [0, 1, 2, 3].map((r) => `<rect class="jb-cell${r === 0 ? " h" : ""}" x="120" y="${66 + r * 17}" width="96" height="12" rx="3"/>`).join("");
  const bars = [44, 62, 30, 72, 52].map((h, i) => `<rect class="jb-bar" x="${244 + i * 24}" y="${136 - h}" width="15" height="${h}" rx="3"/>`).join("");
  return jb(
    `<path class="jb-file" d="M14 52h34l14 14v62a6 6 0 0 1-6 6H14a6 6 0 0 1-6-6V58a6 6 0 0 1 6-6z"/><path class="jb-file-f" d="M48 52v14h14"/><text class="jb-tm jb-sm" x="35" y="104" text-anchor="middle">.csv</text>` +
      `<path class="jb-flow" d="M68 94H96"/>${arrowHead(98, 94)}` +
      `<rect class="jb-box" x="102" y="18" width="286" height="146" rx="14"/><path class="jb-rule" d="M102 44H388"/><circle class="jb-dot" cx="118" cy="31" r="4"/><circle class="jb-dot" cx="132" cy="31" r="4"/><circle class="jb-dot" cx="146" cy="31" r="4"/><rect class="jb-url" x="166" y="24" width="160" height="14" rx="7"/><text class="jb-tm jb-sm jb-dim" x="246" y="34.5" text-anchor="middle">this tab</text>` +
      `${rows}${bars}<path class="jb-rule" d="M236 137H372"/><rect class="jb-on" x="120" y="138" width="58" height="18" rx="6"/><text class="jb-tm jb-ink jb-sm" x="149" y="151" text-anchor="middle">wasm</text><text class="jb-tm jb-dim jb-sm" x="35" y="156" text-anchor="middle">0 bytes up</text>`,
  );
}

/** Time on the same scale: pandas' bar, and FrankenPandas' bar divided by its geometric mean. */
export function jobSpeed(lanes: [string, number][]) {
  // One row per category: pandas' time as a full-width bar, FrankenPandas' as the same bar divided
  // by the category's geometric-mean speedup.
  const L = 86;
  const R = 330;
  const body = lanes
    .map(([name, ratio], k) => {
      const y = 22 + k * 36;
      const w = (R - L) / ratio;
      return `<text class="jb-tm" x="10" y="${y + 13}">${escape(name)}</text><rect class="jb-slow" x="${L}" y="${y}" width="${R - L}" height="8" rx="3"/><rect class="jb-on" x="${L}" y="${y + 11}" width="${f1(w)}" height="8" rx="3"/><text class="jb-tm jb-tone jb-big" x="390" y="${y + 15}" text-anchor="end">${ratio.toFixed(2)}×</text>`;
    })
    .join("");
  const key = `<rect class="jb-slow" x="${L}" y="163" width="14" height="6" rx="2"/><text class="jb-tm jb-sm jb-dim" x="${L + 20}" y="169">pandas</text><rect class="jb-on" x="${L + 84}" y="163" width="14" height="6" rx="2"/><text class="jb-tm jb-sm jb-dim" x="${L + 104}" y="169">FrankenPandas, time</text>`;
  return jb(`${body}${key}`, `Time on one scale, as geometric means over the certified lanes: ${lanes.map(([n, r]) => `${n} ${r.toFixed(2)} times faster than pandas`).join(", ")}.`);
}

/** Two engines, one answer: what the harness compares, row by row. */
export function jobVerify() {
  const rows = ["values", "dtypes", "index", "names", "NaN, NA"];
  const body = rows
    .map((r, i) => {
      const y = 46 + i * 25;
      return `<rect class="jb-cell${i === 4 ? " na" : ""}" x="88" y="${y}" width="92" height="18" rx="5"/><rect class="jb-cell on${i === 4 ? " na" : ""}" x="246" y="${y}" width="92" height="18" rx="5"/><text class="jb-tm jb-sm${i === 4 ? " jb-gold" : ""}" x="134" y="${y + 12.5}" text-anchor="middle">${r}</text><text class="jb-tm jb-sm${i === 4 ? " jb-gold" : ""}" x="292" y="${y + 12.5}" text-anchor="middle">${r}</text><path class="jb-eq" d="M205 ${y + 6}h16M205 ${y + 12}h16"/>`;
    })
    .join("");
  return jb(
    `<text class="jb-tm jb-dim" x="134" y="30" text-anchor="middle">pandas</text><text class="jb-tm jb-tone" x="292" y="30" text-anchor="middle">FrankenPandas</text>${body}<g class="jb-ok"><circle cx="370" cy="96" r="15"/><path d="M363 96l5 5 9-10"/></g><text class="jb-tm jb-dim jb-sm" x="40" y="96" text-anchor="middle">same</text><text class="jb-tm jb-dim jb-sm" x="40" y="110" text-anchor="middle">input</text><path class="jb-flow" d="M60 100H78"/>${arrowHead(82, 100)}`,
  );
}

/** Hardened mode's record: each decision, and the action it chose. */
export function jobLedger() {
  const rows: [string, string, string][] = [
    ["merge over its row cap", "repair", "logged, keeps running"],
    ["an option it does not know", "reject", "fails closed"],
    ["groupby().sum()", "allow", "as pandas does"],
  ];
  const body = rows
    .map(([op, act, note], i) => {
      const y = 36 + i * 48;
      return `<circle class="jb-node a-${act}" cx="26" cy="${y + 10}" r="6"/><text class="jb-tm" x="46" y="${y + 8}">${escape(op)}</text><text class="jb-tm jb-dim jb-sm" x="46" y="${y + 25}">${note}</text><rect class="jb-act a-${act}" x="${312}" y="${y - 4}" width="74" height="24" rx="12"/><text class="jb-tm jb-act-t a-${act}" x="349" y="${y + 12}" text-anchor="middle">${act}</text>`;
    })
    .join("");
  return jb(`<path class="jb-rail" d="M26 30V150"/>${body}`);
}

/** One dependency, the crates behind it sized by lines of Rust, none with unsafe code. */
export function jobDeps() {
  const crates = crateLines.filter((c) => c.lines > 0 && c.name !== "frankenpandas");
  const max = Math.max(...crates.map((c) => c.lines));
  const n = crates.length;
  const L = 22;
  const R = 378;
  const nodes = crates
    .map((c, i) => {
      const x = L + ((R - L) * i) / (n - 1);
      const y = 118 + (i % 2) * 18;
      const r = 3 + 9 * Math.sqrt(c.lines / max);
      return `<path class="jb-link" d="M200 46C200 86 ${f1(x)} 74 ${f1(x)} ${f1(y - r)}"/><circle class="jb-crate" cx="${f1(x)}" cy="${y}" r="${f1(r)}"><title>${c.name}</title></circle>`;
    })
    .join("");
  return jb(
    `${nodes}<rect class="jb-on" x="132" y="18" width="136" height="28" rx="10"/><text class="jb-tm jb-ink" x="200" y="37" text-anchor="middle">frankenpandas</text><text class="jb-tm jb-dim jb-sm" x="200" y="168" text-anchor="middle">${crateLines.length} crates · #![forbid(unsafe_code)] in each</text>`,
  );
}

/* ---------- What's in the box: small pictures from the coverage ledger ---------- */
/** A count from the README's capability table, as it is written there ("960+"). */
export function readmeCount(surface: string) {
  const text = readA(joinA(rootA, "README.md"), "utf8");
  const m = new RegExp(`\\*\\*${surface}\\*\\* \\| (\\d[\\d,]*\\+?) methods`).exec(text);
  return m?.[1] ?? "";
}
/** Names per surface, as bars, with the share checked against live pandas lit. */
export function surfaceBars(names: string[], label: (s: string) => string = surfaceLabel) {
  const rows = names.map((name) => coverage.surfaces.find((s) => s.name === name)).filter((s): s is NonNullable<typeof s> => Boolean(s));
  const max = Math.max(...rows.map((s) => s.members.length));
  return `<ul class="bx-bars">${rows
    .map((s) => {
      const live = s.members.filter((m) => m.status === "live" || m.status === "packet").length;
      return `<li><span>${escape(label(s.name))}</span><i style="--w:${(s.members.length / max).toFixed(3)};--c:${(live / s.members.length).toFixed(3)}"></i><b>${s.members.length}</b></li>`;
    })
    .join("")}</ul>`;
}
export const surfaceCount = (names: string[]) => coverage.surfaces.filter((s) => names.includes(s.name)).reduce((a, s) => a + s.members.length, 0);

/** Three groupby paths that meet in one answer. */
export function groupbyArt() {
  const paths = ["dense int keys", "arena", "hash map"];
  const body = paths
    .map((p, i) => {
      const y = 30 + i * 44;
      return `<rect class="bx-lane" x="8" y="${y - 13}" width="128" height="26" rx="8"/><text class="bx-tm" x="20" y="${y + 4}">${p}</text><path class="bx-flow" d="M136 ${y}C206 ${y} 206 74 262 74"/>`;
    })
    .join("");
  return `<svg class="bx-svg" viewBox="0 0 380 148" aria-hidden="true" focusable="false">${body}<circle class="bx-halo" cx="282" cy="74" r="30"/><circle class="bx-hub" cx="282" cy="74" r="18"/><path class="bx-tick" d="M274 74l6 6 10-11"/><text class="bx-tm bx-tone" x="282" y="124" text-anchor="middle">one answer</text><text class="bx-tm bx-dim" x="282" y="140" text-anchor="middle">property-tested</text></svg>`;
}

/** The tree fp-expr parses a query string into. */
export function queryTree() {
  const node = (x: number, y: number, t: string, cls: string) => {
    const w = Math.max(30, t.length * 7.4 + 16);
    return `<rect class="bx-q ${cls}" x="${f1(x - w / 2)}" y="${y - 11}" width="${f1(w)}" height="22" rx="7"/><text class="bx-tm ${cls}" x="${x}" y="${y + 4}" text-anchor="middle">${escape(t)}</text>`;
  };
  const edge = (x1: number, y1: number, x2: number, y2: number) => `<path class="bx-edge" d="M${x1} ${y1 + 11}C${x1} ${y1 + 26} ${x2} ${y2 - 26} ${x2} ${y2 - 11}"/>`;
  return `<svg class="bx-svg" viewBox="0 0 380 150" aria-hidden="true" focusable="false"><text class="bx-tm bx-dim" x="190" y="12" text-anchor="middle">\`unit price\` &gt; @floor and region != 'west'</text>${edge(190, 40, 96, 86)}${edge(190, 40, 284, 86)}${edge(96, 86, 46, 132)}${edge(96, 86, 146, 132)}${edge(284, 86, 236, 132)}${edge(284, 86, 334, 132)}${node(190, 40, "and", "op")}${node(96, 86, ">", "op")}${node(284, 86, "!=", "op")}${node(46, 132, "unit price", "col")}${node(146, 132, "@floor", "var")}${node(236, 132, "region", "col")}${node(334, 132, "'west'", "lit")}</svg>`;
}

/** Real value types on one time axis: a point, a span, a length and a half-open interval. */
export function valueTypes() {
  const rows = ["Timestamp", "Period", "Timedelta", "Interval"];
  const ys = [22, 52, 82, 112];
  const lanes = rows.map((r, i) => `<text class="bx-tm" x="6" y="${ys[i]! + 4}">${r}</text><path class="bx-lanel" d="M96 ${ys[i]}H372"/>`).join("");
  const ticks = [110, 160, 210, 260, 310, 360].map((x) => `<path class="bx-axis" d="M${x} 136v5"/>`).join("");
  return `<svg class="bx-svg" viewBox="0 0 380 150" aria-hidden="true" focusable="false">${lanes}<path class="bx-axis" d="M96 136H372"/>${ticks}<path class="bx-guide" d="M160 22V136"/>` +
    `<circle class="bx-pt" cx="160" cy="22" r="6"/><text class="bx-tm bx-dim" x="174" y="26">2026-10-18 09:30</text>` +
    `<rect class="bx-span" x="110" y="44" width="250" height="16" rx="5"/><text class="bx-tm bx-tone" x="118" y="56">2026-10</text>` +
    `<path class="bx-len" d="M160 82H254M248 76l6 6-6 6M160 76v12"/><text class="bx-tm bx-sky" x="264" y="86">3 days</text>` +
    `<path class="bx-iv" d="M216 104q-8 8 0 16M310 104h6v16h-6M216 112H316"/><text class="bx-tm bx-iv" x="330" y="116">(a, b]</text></svg>`;
}

/** The first rows of a real table as FrankenPandas holds them: an index, typed columns, and under
 * one column the validity bitmap that marks its missing value. */
export function frameAnatomy(csv: string, cols: string[], bitsOf: string, rows = 5) {
  const [head, ...lines] = csv.trim().split("\n");
  const names = head!.split(",");
  const at = cols.map((c) => names.indexOf(c));
  const data = lines.slice(0, rows).map((l) => l.split(","));
  const X0 = 8;
  const IX = 34;
  const Y0 = 8;
  const RH = 22;
  // Column widths from the longest text in each, at about 7 units a character.
  const widths = cols.map((c, j) => Math.max(c.length, ...data.map((r) => (r[at[j]!] === "NA" ? 3 : r[at[j]!]!.length))) * 7 + 18);
  const BW = 40;
  const bitAfter = cols.indexOf(bitsOf);
  const xs: number[] = [];
  let x = X0 + IX;
  let bx = 0;
  cols.forEach((_, j) => {
    xs.push(x);
    x += widths[j]!;
    if (j === bitAfter) {
      bx = x;
      x += BW;
    }
  });
  const right = x;
  const bits = data.map((r) => (r[at[bitAfter]!] === "NA" ? 0 : 1));
  const naRow = bits.indexOf(0);
  const yRow = (i: number) => Y0 + RH * (i + 1);
  const header = `<rect class="bx-th" x="${X0}" y="${Y0}" width="${right - X0}" height="${RH}" rx="6"/><text class="bx-tm bx-ix" x="${X0 + 8}" y="${Y0 + 15}">idx</text>${cols.map((c, j) => `<text class="bx-tm bx-head" x="${xs[j]! + 8}" y="${Y0 + 15}">${escape(c)}</text>`).join("")}<text class="bx-tm bx-bith" x="${bx + BW / 2}" y="${Y0 + 15}" text-anchor="middle">valid</text>`;
  const body = data
    .map((r, i) => {
      const y = yRow(i);
      const cells = at
        .map((k, j) => {
          const na = r[k] === "NA";
          return `<text class="bx-tm${na ? " bx-na" : ""}" x="${xs[j]! + 8}" y="${y + 15}">${escape(na ? "NaN" : r[k]!)}</text>`;
        })
        .join("");
      const b = bits[i]!;
      return `<path class="bx-row" d="M${X0} ${y + RH}H${right}"/><text class="bx-tm bx-ixv" x="${X0 + 12}" y="${y + 15}">${i}</text>${cells}<rect class="bx-bit${b ? "" : " off"}" x="${bx + BW / 2 - 8}" y="${y + 3}" width="16" height="16" rx="4"/><text class="bx-tm bx-bitt${b ? "" : " off"}" x="${bx + BW / 2}" y="${y + 15}" text-anchor="middle">${b}</text>`;
    })
    .join("");
  const H = yRow(data.length) + 6;
  const naMark = naRow >= 0 ? `<rect class="bx-nah" x="${X0 + 1}" y="${yRow(naRow) + 2}" width="${right - X0 - 2}" height="${RH - 4}" rx="5"/>` : "";
  const bitBand = `<rect class="bx-bitband" x="${bx + 3}" y="${Y0 + 2}" width="${BW - 6}" height="${H - Y0 - 6}" rx="8"/>`;
  return `<svg class="bx-svg bx-frame" viewBox="0 0 ${right + 8} ${H}" role="img" aria-label="The first ${data.length} penguins as FrankenPandas holds them: an index, typed columns, and beside ${bitsOf} its validity bits, ${bits.join(" ")}, with a 0 where the value is missing."><g aria-hidden="true">${bitBand}${naMark}${header}<path class="bx-ixl" d="M${X0 + IX} ${Y0}V${H - 4}"/>${body}</g></svg>`;
}

/** File formats, each marked with whether the library reads it, writes it, or both. */
export function formatGrid(list: [string, "rw" | "r" | "w"][]) {
  return `<ul class="bx-fmts">${list.map(([f, rw]) => `<li class="f-${rw}"><b>${escape(f)}</b><span aria-hidden="true">${rw === "rw" ? "⇄" : rw === "r" ? "←" : "→"}</span></li>`).join("")}</ul>`;
}

/* ========== Design round, agent B: chapters 01–05 (try it, align, missing, proof, speed) ========== */
// Pictures for the align, proof and speed chapters, read from the repository at build time:
// DISCREPANCIES.md (the cases where FrankenPandas does better than pandas), docs/CLAIMS.md (each
// README claim and the test behind it), the nightly fuzz workflow and the differential fuzzer, and
// the scorecard's best lane in each category.
import { readFileSync as readB } from "node:fs";
import { join as joinB } from "node:path";
import { repoRoot as rootB } from "./facts";
import { fmtRatio as ratioB } from "./figures/_speedchart";

const fromRepo = (p: string) => {
  try {
    return readB(joinB(rootB, p), "utf8");
  } catch {
    return "";
  }
};

/* ----- 05: the best lane in each category, on a log axis ----- */
export interface BestLane {
  category: string;
  workload: string;
  size: string;
  ratio: number;
}
/** One bar per category: the fastest certified lane's speedup, from 1× (pandas) on a log axis, the
 * workload named under it, and a tick at the category's geometric mean. */
export function bestLanes(best: BestLane[], geomean: Record<string, number | null>) {
  const top = Math.max(...best.map((l) => l.ratio));
  const decades = Math.max(1, Math.ceil(Math.log10(top)));
  const at = (r: number) => Math.max(0, Math.min(1, Math.log10(r) / decades)).toFixed(4);
  const ticks = Array.from({ length: decades + 1 }, (_, i) => 10 ** i);
  const name = (c: string) => c.replaceAll("_", " ");
  const axis = `<div class="bl-axis" aria-hidden="true"><span></span><span class="bl-ticks">${ticks.map((t) => `<i style="left:${(+at(t) * 100).toFixed(2)}%">${t === 1 ? `1×<span class="bl-p"> pandas</span>` : `${t.toLocaleString("en-US")}×`}</i>`).join("")}</span><span></span></div>`;
  const rows = best
    .map((l) => {
      const g = geomean[l.category];
      return `<li style="--w:${at(l.ratio)};--d:${decades}"><span class="bl-cat">${escape(name(l.category))}</span><span class="bl-track">${g ? `<i class="bl-gm" style="left:${(+at(g) * 100).toFixed(2)}%" title="${escape(name(l.category))}: geometric mean ${ratioB(g)}"></i>` : ""}<i class="bl-bar"></i></span><b class="bl-x">${ratioB(l.ratio)}</b><code class="bl-w">${escape(l.workload)} · ${escape(l.size)} rows${g ? `<span class="bl-g"> · category geomean ${ratioB(g)}</span>` : ""}</code></li>`;
    })
    .join("");
  return `<div class="bl">${axis}<ol class="bl-rows" aria-label="The fastest certified lane in each category, as a speedup over pandas">${rows}</ol><p class="bl-key" aria-hidden="true"><span class="k-bar">best lane</span><span class="k-gm">category geometric mean</span></p></div>`;
}

/* ----- 04: where FrankenPandas does better than pandas, from DISCREPANCIES.md ----- */
const discText = fromRepo("crates/fp-conformance/DISCREPANCIES.md");
/** The body of one DISC entry, up to the next heading. */
function discBody(id: string) {
  const start = discText.indexOf(`### ${id}:`);
  if (start < 0) return "";
  const next = discText.indexOf("\n### ", start + 4);
  return discText.slice(start, next < 0 ? undefined : next);
}
const list = (s: string) => s.replace(/^\[|\]$/g, "").split(/,\s*/);
const chips = (xs: string[], cls: (i: number) => string = () => "") => `<span class="db-vals">${xs.map((x, i) => `<i class="${cls(i)}">${escape(x)}</i>`).join("")}</span>`;
/** Two rows, pandas' answer then FrankenPandas', with the cells where they differ lit. */
function versus(pd: string, fp: string, pdCells: string[], fpCells: string[]) {
  const diff = (i: number) => (pdCells[i] !== fpCells[i] ? " on" : "");
  return `<span class="db-row pd"><b>${pd}</b>${chips(pdCells, (i) => `x${diff(i)}`)}</span><span class="db-row fp"><b>${fp}</b>${chips(fpCells, (i) => `x${diff(i)}`)}</span>`;
}
interface Badge {
  id: string;
  title: string;
  art: string;
  line: string;
}
function badges(pandas: string): Badge[] {
  const out: Badge[] = [];
  // DISC-019: the median of three timestamps, which pandas computes through float64.
  const med = /Series\(\[B, B\+(\d+), B\+(\d+)\]\)\.median\(\)` → `B\+(\d+)`/.exec(discBody("DISC-019"));
  if (med) {
    const [mid, hi, pd] = [+med[1]!, +med[2]!, +med[3]!];
    const x = (ns: number) => (20 + (ns / hi) * 280).toFixed(1);
    out.push({
      id: "DISC-019",
      title: "Exact datetime medians",
      art: `<svg class="db-line" viewBox="0 0 320 96" role="img" aria-label="The median of B, B+${mid} ns and B+${hi} ns: pandas ${pandas} answers B+${pd} ns, which is not one of the inputs; FrankenPandas answers B+${mid} ns."><path class="db-axis" d="M20 48H300"/>${[0, mid, hi].map((ns) => `<circle class="db-in" cx="${x(ns)}" cy="48" r="5"/><text class="db-t" x="${x(ns)}" y="72" text-anchor="middle">${ns ? `B+${ns}` : "B"}</text>`).join("")}<path class="db-pd" d="M${x(pd)} 40V18"/><text class="db-t pd" x="${(+x(pd) + 8).toFixed(1)}" y="10" text-anchor="end">pandas +${pd}</text><path class="db-fp" d="M${x(mid)} 40V18"/><text class="db-t fp" x="${(+x(mid) - 8).toFixed(1)}" y="10" text-anchor="end">FrankenPandas +${mid}</text><text class="db-t dim" x="20" y="92">nanoseconds</text></svg>`,
      line: `pandas averages through float64 and answers with a timestamp that is not one of the inputs.`,
    });
  }
  // DISC-027: argsort with ties.
  const b27 = discBody("DISC-027");
  const arg = /e\.g\. `(\[[^`]+\])`\), pandas emits `(\[[^`]+\])`/.exec(b27);
  const argFp = /tied elements \(`(\[[^`]+\])`/.exec(b27);
  if (arg && argFp) {
    out.push({
      id: "DISC-027",
      title: "Ties keep their order",
      art: `<span class="db-in-l"><code>argsort</code> of ${chips(list(arg[1]!))}</span>${versus(`pandas`, "FrankenPandas", list(arg[2]!), list(argFp[1]!))}`,
      line: "Equal values keep the order they came in, the same on every run.",
    });
  }
  // DISC-033: rank of a nullable Int64 Series with a missing value.
  const b33 = discBody("DISC-033");
  const rk = /`pd\.Series\((\[[^`]+\]), dtype='Int64'\)\.rank\(\)` is `(\[[^`]+\])`/.exec(b33);
  const rkFp = /missing value is missing: `(\[[^`]+\])`/.exec(b33);
  if (rk && rkFp) {
    out.push({
      id: "DISC-033",
      title: "Missing stays missing",
      art: `<span class="db-in-l"><code>rank</code> of ${chips(list(rk[1]!), (i) => (list(rk[1]!)[i] === "None" ? "na" : ""))}<small>Int64</small></span>${versus("pandas", "FrankenPandas", list(rk[2]!), list(rkFp[1]!))}`,
      line: "pandas ranks whatever value lies under the mask. FrankenPandas keeps the gap.",
    });
  }
  // DISC-035: densifying a sparse frame with two columns of one name.
  const b35 = discBody("DISC-035");
  const sIn = /retains the original matrix `(\[\[[^`]+\]\])`/.exec(b35);
  const sPd = /to_numpy\(\)` returns `(\[\[[^`]+\]\])`/.exec(b35);
  const sFp = /The same input returns `(\[\[[^`]+\]\])`/.exec(b35);
  if (sIn && sPd && sFp) {
    const grid = (m: string, cls: string, title: string, ref?: number[][]) => {
      const rows = JSON.parse(m) as number[][];
      return `<span class="db-grid ${cls}"><b>${title}</b><span class="db-cells">${rows.map((r, i) => r.map((v, j) => `<i class="${ref && ref[i]![j] !== v ? "on" : ""}">${v}</i>`).join("")).join("")}</span></span>`;
    };
    const input = JSON.parse(sIn[1]!) as number[][];
    out.push({
      id: "DISC-035",
      title: "No column lost",
      art: `<span class="db-mats">${grid(sIn[1]!, "in", "input")}<em aria-hidden="true">→</em>${grid(sPd[1]!, "pd", "pandas", input)}${grid(sFp[1]!, "fp", "FrankenPandas", input)}</span>`,
      line: "Two sparse columns share a name: pandas' to_dense copies the last over the first.",
    });
  }
  // DISC-031: query over repeated column names.
  const q = /columns=\[([^\]]+)\]\)`: `\.query\('([^']+)'\)` raises `(\w+)/.exec(discBody("DISC-031"));
  if (q) {
    const cols = q[1]!.split(/,\s*/).map((c) => c.replace(/'/g, ""));
    const twice = (c: string) => cols.filter((x) => x === c).length > 1;
    out.push({
      id: "DISC-031",
      title: "Repeated names just work",
      art: `<span class="db-in-l">columns ${chips(cols, (i) => (twice(cols[i]!) ? "dup" : ""))}</span><span class="db-in-l"><code>.query("${escape(q[2]!)}")</code></span><span class="db-row pd"><b>pandas</b><span class="db-vals"><i class="x on err">${escape(q[3]!)}</i></span></span><span class="db-row fp"><b>FrankenPandas</b><span class="db-vals"><i class="x on ok">the matching rows</i></span></span>`,
      line: "query and combine_first answer over repeated column names, where pandas raises.",
    });
  }
  return out;
}
/** The DISC cases where FrankenPandas gives the better answer, one card each, plus a card that opens
 * the whole record. */
export function discCards(pandas: string, href: string) {
  const cards = badges(pandas)
    .map((b) => `<article class="card db"><div class="db-art">${b.art}</div><p class="db-id"><a href="${href}">${b.id}</a></p><h3>${b.title}</h3><p>${b.line}</p></article>`)
    .join("");
  return `<div class="db-grid-cards">${cards}<a class="card db db-all" href="${href}"><span class="db-stack" aria-hidden="true">${Array.from({ length: 5 }, () => "<i></i>").join("")}</span><b>DISCREPANCIES.md</b><span>Every deliberate difference, numbered, with its root cause and the test that pins it.</span></a></div>`;
}

/* ----- 04: the nightly differential fuzzer, as a loop ----- */
const fuzzOps: Record<string, string> = { NanSum: "sum", NanMean: "mean", NanMin: "min", NanMax: "max", SeriesAdd: "a + b", GroupBySum: "groupby sum", DataFrameOpChain: "op chains" };
export function fuzzLoop(targets: number, pandas: string) {
  const fuzz = fromRepo("crates/fp-conformance/src/fuzz.rs");
  const at = fuzz.indexOf("pub fn project_differential_fuzz_case");
  const body = at < 0 ? "" : fuzz.slice(at, fuzz.indexOf("\npub fn ", at + 10));
  const ops = [...new Set([...body.matchAll(/DifferentialFuzzCase::(\w+)/g)].map((m) => m[1]!))].map((o) => fuzzOps[o] ?? o);
  const wf = fromRepo(".github/workflows/fuzz-nightly.yml");
  const secs = /max_total_time=(\d+)/.exec(wf)?.[1];
  const cron = /cron:\s*"(\d+) (\d+) \* \* \*"/.exec(wf);
  const when = cron ? `${cron[2]!.padStart(2, "0")}:${cron[1]!.padStart(2, "0")} UTC` : "";
  // Four stations on an ellipse, joined by arcs that run clockwise; each station's words sit inside
  // the loop, clear of the count in the middle.
  const cx = 180;
  const cy = 172;
  const rx = 148;
  const ry = 124;
  const st: { a: number; lines: string[]; x: number; y: number; anchor: string }[] = [
    { a: -90, lines: ["random bytes", "a frame and an op"], x: cx, y: cy - ry + 30, anchor: "middle" },
    { a: 0, lines: ["both engines", `pandas ${pandas}`, "FrankenPandas"], x: cx + rx - 24, y: cy - 36, anchor: "end" },
    { a: 90, lines: ["compare", "every cell"], x: cx, y: cy + ry - 40, anchor: "middle" },
    { a: 180, lines: ["every night", ...(when ? [when] : [])], x: cx - rx + 24, y: cy - 36, anchor: "start" },
  ];
  const p = (deg: number) => [cx + rx * Math.cos((deg * Math.PI) / 180), cy + ry * Math.sin((deg * Math.PI) / 180)] as const;
  const arcsSvg = st
    .map((s, i) => {
      const [x1, y1] = p(s.a + 13);
      const [x2, y2] = p(st[(i + 1) % 4]!.a + (i === 3 ? 360 : 0) - 13);
      return `<path class="fz-arc" d="M${x1.toFixed(1)} ${y1.toFixed(1)}A${rx} ${ry} 0 0 1 ${x2.toFixed(1)} ${y2.toFixed(1)}" marker-end="url(#fz-head)"/>`;
    })
    .join("");
  const nodes = st
    .map((s) => {
      const [x, y] = p(s.a);
      const words = s.lines.map((l, k) => `<text class="${k ? "fz-s" : "fz-t"}" x="${s.x.toFixed(1)}" y="${(s.y + k * 16).toFixed(1)}" text-anchor="${s.anchor}">${escape(l)}</text>`).join("");
      return `<circle class="fz-halo" cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="17"/><circle class="fz-node" cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="7"/>${words}`;
    })
    .join("");
  const centre = `<text class="fz-n" x="${cx}" y="${cy + 14}" text-anchor="middle">${targets}</text><text class="fz-nl" x="${cx}" y="${cy + 34}" text-anchor="middle">fuzz targets</text>${secs ? `<text class="fz-nl dim" x="${cx}" y="${cy + 50}" text-anchor="middle">${secs} s each</text>` : ""}`;
  const svg = `<svg class="fz" viewBox="0 0 360 340" role="img" aria-label="The nightly differential fuzzer: random bytes become a frame and an operation (${ops.join(", ")}), both pandas ${pandas} and FrankenPandas run it, every cell is compared, and the loop runs again${when ? ` every night at ${when}` : " every night"}, across ${targets} fuzz targets."><defs><marker id="fz-head" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" fill="#ff5aa8"/></marker><radialGradient id="fz-glow"><stop offset="0" stop-color="#ff5aa8" stop-opacity="0.22"/><stop offset="1" stop-color="#ff5aa8" stop-opacity="0"/></radialGradient></defs><g aria-hidden="true"><ellipse cx="${cx}" cy="${cy}" rx="${rx - 30}" ry="${ry - 30}" fill="url(#fz-glow)"/>${arcsSvg}${nodes}${centre}</g></svg>`;
  return `<div class="fz-box">${svg}<p class="fz-ops" aria-hidden="true">${ops.map((o) => `<code>${escape(o)}</code>`).join("")}</p></div>`;
}

/* ----- 04: every README claim, wired to the test and CI job behind it (docs/CLAIMS.md) ----- */
export function claimsGraph() {
  const rows = [...fromRepo("docs/CLAIMS.md").matchAll(/^\| `(\w+)` \| `([^`]+)` \| `crates\/([\w-]+)\/[^`]*` \| `(\w+)` \| `[^`]+` \(`([\w-]+)`\) \|$/gm)].map((m) => ({ id: m[1]!, claim: m[2]!, crate: m[3]!, test: m[4]!, job: m[5]! }));
  if (!rows.length) return { svg: "", list: "", count: 0 };
  const crates = [...new Set(rows.map((r) => r.crate))];
  const jobs = [...new Set(rows.map((r) => r.job))];
  const W = 760;
  const pitch = 26;
  const top = 34;
  const H = top + rows.length * pitch + 6;
  const yRow = (i: number) => top + i * pitch + pitch / 2;
  const spread = (n: number, i: number) => top + ((rows.length * pitch) / n) * (i + 0.5);
  const xc = 306;
  const xj = 560;
  const cw = 158;
  const curve = (x1: number, y1: number, x2: number, y2: number) => `M${x1} ${y1.toFixed(1)}C${(x1 + x2) / 2} ${y1.toFixed(1)} ${(x1 + x2) / 2} ${y2.toFixed(1)} ${x2} ${y2.toFixed(1)}`;
  let wires = "";
  let left = "";
  rows.forEach((r, i) => {
    const y = yRow(i);
    const yc = spread(crates.length, crates.indexOf(r.crate));
    left += `<text class="cg-claim" x="200" y="${(y + 4.5).toFixed(1)}" text-anchor="end"><title>${escape(r.id)}: ${escape(r.test)}</title>${escape(r.claim)}</text><circle class="cg-dot" cx="210" cy="${y.toFixed(1)}" r="3"/>`;
    wires += `<path class="cg-w" d="${curve(214, y, xc, yc)}"/>`;
  });
  const pairs = new Map<string, number>();
  for (const r of rows) pairs.set(`${r.crate}|${r.job}`, (pairs.get(`${r.crate}|${r.job}`) ?? 0) + 1);
  for (const [k, n] of pairs) {
    const [c, j] = k.split("|") as [string, string];
    wires += `<path class="cg-w2" style="stroke-width:${(1.2 + n * 0.9).toFixed(1)}" d="${curve(xc + cw, spread(crates.length, crates.indexOf(c)), xj, spread(jobs.length, jobs.indexOf(j)))}"/>`;
  }
  const crateNodes = crates
    .map((c, i) => {
      const y = spread(crates.length, i);
      const n = rows.filter((r) => r.crate === c).length;
      return `<rect class="cg-c" x="${xc}" y="${(y - 16).toFixed(1)}" width="${cw}" height="32" rx="9"/><text class="cg-ct" x="${xc + 12}" y="${(y + 5).toFixed(1)}">${escape(c)}</text><text class="cg-cn" x="${xc + cw - 12}" y="${(y + 5).toFixed(1)}" text-anchor="end">${n}</text>`;
    })
    .join("");
  const jobNodes = jobs
    .map((j, i) => {
      const y = spread(jobs.length, i);
      const n = rows.filter((r) => r.job === j).length;
      return `<circle class="cg-halo" cx="${xj + 10}" cy="${y.toFixed(1)}" r="34"/><circle class="cg-j" cx="${xj + 10}" cy="${y.toFixed(1)}" r="9"/><text class="cg-jt" x="${xj + 30}" y="${(y - 2).toFixed(1)}">${escape(j)}</text><text class="cg-jn" x="${xj + 30}" y="${(y + 16).toFixed(1)}">${n} claim${n === 1 ? "" : "s"} · CI</text>`;
    })
    .join("");
  const heads = `<text class="cg-h" x="200" y="16" text-anchor="end">README says</text><text class="cg-h" x="${xc}" y="16">tested in</text><text class="cg-h" x="${xj}" y="16">run by CI job</text>`;
  const svg = `<svg class="cg" viewBox="0 0 ${W} ${H}" role="img" aria-label="${rows.length} capability claims in the README, each mapped to a Rust test that is not ignored and to the CI job that runs it: ${crates.map((c) => `${rows.filter((r) => r.crate === c).length} tested in ${c}`).join(", ")}."><g aria-hidden="true">${heads}${wires}${left}${crateNodes}${jobNodes}</g></svg>`;
  // Phones get the same mapping as a list, grouped by crate.
  const listHtml = `<ul class="cg-list">${crates.map((c) => `<li><b>${escape(c)}</b><span>${rows.filter((r) => r.crate === c).map((r) => `<code>${escape(r.claim)}</code>`).join("")}</span></li>`).join("")}</ul>`;
  return { svg, list: listHtml, count: rows.length };
}

/* ----- 02: Int64 × int64, and which side lacks the label ----- */
export function dtypeArt() {
  const col = (dtype: string, cells: string[], cls: string) => `<span class="dt-col ${cls}"><b>${dtype}</b>${cells.map((c) => (c ? `<i>${c}</i>` : `<i class="gap">no c</i>`)).join("")}</span>`;
  const eq = (gapLeft: boolean, out: string, cls: string) =>
    `<span class="dt-eq">${col("Int64", gapLeft ? ["a", "b", ""] : ["a", "b", "c"], "l")}<em>×</em>${col("int64", gapLeft ? ["a", "b", "c"] : ["a", "b", ""], "r")}<em>→</em><span class="dt-out ${cls}">${out}</span></span>`;
  return `<div class="art-box dt" aria-hidden="true">${eq(false, "Float64", "dt-fl")}${eq(true, "Int64", "dt-int")}</div>`;
}

/* ----- 02: the witness the ledger writes, as a receipt ----- */
export function receiptArt() {
  const bars = (seed: number) => {
    let s = seed;
    return Array.from({ length: 22 }, () => {
      s = (s * 16807) % 2147483647;
      return `<i style="--h:${(0.35 + (s % 65) / 100).toFixed(2)}"></i>`;
    }).join("");
  };
  const fp = (k: string, seed: number) => `<span class="rc-r"><span>${k}</span><span class="rc-bars">${bars(seed)}</span></span>`;
  return `<div class="art-box rcpt" aria-hidden="true"><div class="rc-paper"><p class="rc-top"><b>EvidenceLedger</b><span>witness</span></p><span class="rc-r"><span>operation</span><code>series.add</code></span><span class="rc-r"><span>alignment</span><code>outer, by label</code></span>${fp("a index", 7)}${fp("b index", 11)}${fp("answer", 23)}</div></div>`;
}

/* ========== Design round, agent C: chapters 06–09 (safety, formats, engine, install) ========== */
// The back half's pictures, drawn from the repository at build time: the crate graph from every
// crate's Cargo.toml, the runtime's rule from fp-runtime's own constants, the format hub from the IO
// engine this page runs, and the engine's insides from fp-columnar, fp-groupby and fp-dot-kernel.
// Each SVG has a viewBox, so it holds its space from the first paint.
import { readFileSync as cRead } from "node:fs";
import { join as cJoin } from "node:path";
import { repoRoot as cRoot } from "./facts";
import { blob as cBlob } from "./layout";
import { orders as cOrders, penguins as cPenguins } from "./samples";

const cSrc = (p: string) => cRead(cJoin(cRoot, p), "utf8");
/** The 1-based line where `needle` first appears in `text`, or 0. */
const cLine = (text: string, needle: string) => {
  const i = text.indexOf(needle);
  return i < 0 ? 0 : text.slice(0, i).split("\n").length;
};
/** A value read from the repository, or a build error that names what moved. */
function cMust<T>(v: T | null | undefined, what: string): T {
  if (v === null || v === undefined || (typeof v === "number" && !Number.isFinite(v))) throw Error(`diagrams: could not read ${what} from the repository`);
  return v;
}
const cHex = { violet: "#a993ff", pink: "#ff5aa8", lime: "#b8f442", sky: "#6cc8ff", gold: "#ffd23f" } as const;
type CTone = keyof typeof cHex;
const cR = (x: number) => Math.round(x * 10) / 10;
/** Rough text widths, for fitting: the mono face is 0.6em a character, Inter about 0.56em. */
const cMono = (t: string, size: number) => t.length * size * 0.6;
const cSans = (t: string, size: number) => t.length * size * 0.56;
/** One arrowhead per colour, sized in the drawing's own units. */
const cMarkers = (id: string, tones: CTone[]) =>
  tones.map((t) => `<marker id="${id}-${t}" viewBox="0 0 10 10" refX="8.6" refY="5" markerWidth="11" markerHeight="11" markerUnits="userSpaceOnUse" orient="auto-start-reverse"><path d="M0 1L9.6 5L0 9z" fill="${cHex[t]}"/></marker>`).join("");
/** A blur over the whole drawing, for static glows (a filter sized to a path's own box would clip a straight line's glow to nothing). */
const cBlur = (id: string, W: number, H: number, sd = 5) => `<filter id="${id}" filterUnits="userSpaceOnUse" x="0" y="0" width="${W}" height="${H}"><feGaussianBlur stdDeviation="${sd}"/></filter>`;

/* ---------- 06: every crate, the crates it builds on, and its forbid(unsafe_code) line ---------- */
export const crateDeps = (() => {
  const names = crateLines.map((c) => c.name);
  const deps = new Map<string, string[]>();
  for (const name of names) {
    // [dependencies] only: what a crate builds on, not what its tests use.
    const lines = cSrc(`crates/${name}/Cargo.toml`).split("\n");
    const from = lines.findIndex((l) => l.trim() === "[dependencies]");
    const found: string[] = [];
    if (from >= 0)
      for (const l of lines.slice(from + 1)) {
        if (l.startsWith("[")) break;
        const m = /^[\w-]+\s*=\s*\{[^\n]*?\bpath\s*=\s*"\.\.\/([\w-]+)"/.exec(l);
        if (m && names.includes(m[1]!) && !found.includes(m[1]!)) found.push(m[1]!);
      }
    deps.set(name, found);
  }
  // A crate's level is one above the highest crate it builds on, so every edge points down.
  const level = new Map<string, number>();
  const visit = (n: string, trail: string[] = []): number => {
    if (level.has(n)) return level.get(n)!;
    if (trail.includes(n)) throw Error(`diagrams: a dependency cycle through ${n}`);
    const d = Math.max(-1, ...deps.get(n)!.map((x) => visit(x, [...trail, n]))) + 1;
    level.set(n, d);
    return d;
  };
  names.forEach((n) => visit(n));
  const stamp = new Map<string, { file: string; line: number }>();
  for (const n of names)
    for (const f of ["src/lib.rs", "src/main.rs"]) {
      let text = "";
      try {
        text = cSrc(`crates/${n}/${f}`);
      } catch {
        continue;
      }
      const line = cLine(text, "#![forbid(unsafe_code)]");
      if (line) {
        stamp.set(n, { file: `crates/${n}/${f}`, line });
        break;
      }
    }
  const users = new Map(names.map((n) => [n, names.filter((m) => deps.get(m)!.includes(n))]));
  const edges = names.flatMap((n) => deps.get(n)!.map((d): [string, string] => [n, d]));
  return { names, deps, users, level, stamp, edges, top: Math.max(...level.values()) };
})();

/** Each level's crates, ordered so the lines between levels cross as little as they can. */
function crateRows() {
  const { names, deps, users, level, top } = crateDeps;
  // Start from the biggest crate in each level (crateLines is sorted by size), then sweep.
  let rows: string[][] = Array.from({ length: top + 1 }, (_, d) => names.filter((n) => level.get(n) === d));
  const pos = (n: string) => {
    const r = rows[level.get(n)!]!;
    return (r.indexOf(n) + 0.5) / r.length;
  };
  const mean = (xs: number[], own: number) => (xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : own);
  const by = (link: Map<string, string[]>) => (a: string, b: string) => mean(link.get(a)!.map(pos), pos(a)) - mean(link.get(b)!.map(pos), pos(b));
  for (let pass = 0; pass < 8; pass++) {
    for (let d = 1; d <= top; d++) rows = rows.map((r, i) => (i === d ? [...r].sort(by(deps)) : r));
    for (let d = top - 1; d >= 0; d--) rows = rows.map((r, i) => (i === d ? [...r].sort(by(users)) : r));
  }
  return rows;
}

interface CgOpts {
  id: string;
  W: number;
  nodeW: number;
  nodeH: number;
  gapX: number;
  lineGap: number;
  rowGap: number;
  per: number;
  name: number;
  stamp: number;
  short: boolean;
}
const shieldPath = "M12 2.4l7.6 3v6.1c0 4.6-3.2 8.6-7.6 10.1-4.4-1.5-7.6-5.5-7.6-10.1V5.4z";
function crateGraphSvg(o: CgOpts) {
  const { names, deps, users, stamp, edges } = crateDeps;
  const rows = crateRows();
  const at = new Map<string, { x: number; y: number }>();
  const pad = 8;
  let y = pad;
  for (let d = rows.length - 1; d >= 0; d--) {
    const row = rows[d]!;
    for (let i = 0; i < row.length; i += o.per) {
      const line = row.slice(i, i + o.per);
      const w = line.length * o.nodeW + (line.length - 1) * o.gapX;
      line.forEach((n, j) => at.set(n, { x: (o.W - w) / 2 + j * (o.nodeW + o.gapX), y }));
      y += o.nodeH + (i + o.per < row.length ? o.lineGap : o.rowGap);
    }
  }
  const H = cR(y - o.rowGap + pad);
  const cx = (n: string) => at.get(n)!.x + o.nodeW / 2;
  const outs = new Map(names.map((n) => [n, [...deps.get(n)!].sort((a, b) => cx(a) - cx(b))]));
  const ins = new Map(names.map((n) => [n, [...users.get(n)!].sort((a, b) => cx(a) - cx(b))]));
  // Where a line leaves or meets a box: spread along its edge, in the order of the far ends.
  const port = (n: string, list: string[], other: string) => {
    const k = list.length;
    const span = Math.min(o.nodeW * 0.66, 15 * (k - 1));
    return cx(n) + (k > 1 ? -span / 2 + (span * list.indexOf(other)) / (k - 1) : 0);
  };
  const paths = edges.map(([a, b]) => {
    const x0 = port(a, outs.get(a)!, b);
    const y0 = at.get(a)!.y + o.nodeH;
    const x1 = port(b, ins.get(b)!, a);
    const y1 = at.get(b)!.y;
    const c = Math.max(22, (y1 - y0) * 0.5);
    return { a, b, d: `M${cR(x0)} ${cR(y0)}C${cR(x0)} ${cR(y0 + c)} ${cR(x1)} ${cR(y1 - c)} ${cR(x1)} ${cR(y1)}` };
  });
  const stampText = o.short ? "forbid(unsafe_code)" : "#![forbid(unsafe_code)]";
  const nodes = names
    .map((n) => {
      const { x, y: top } = at.get(n)!;
      const s = stamp.get(n);
      // `ugx-<m>`: lit while crate m is pointed at (see `rules` below).
      const rel = [...deps.get(n)!, ...users.get(n)!].map((m) => `ugx-${m}`).join(" ");
      const icon = o.stamp * 1.25;
      const tw = cMono(stampText, o.stamp) + icon + 4;
      const sx = cx(n) - tw / 2;
      const sy = top + o.nodeH * 0.77;
      const box = `<rect class="ug-halo" x="${cR(x - 3)}" y="${cR(top - 3)}" width="${o.nodeW + 6}" height="${o.nodeH + 6}" rx="14" filter="url(#ug-${o.id}-soft)"/><rect class="ug-box" x="${cR(x)}" y="${cR(top)}" width="${o.nodeW}" height="${o.nodeH}" rx="12"/><text class="ug-name" x="${cR(cx(n))}" y="${cR(top + o.nodeH * 0.43)}" font-size="${o.name}">${escape(n)} </text>`;
      // The space after the name is not drawn; it keeps the name and the stamp two words when the
      // link's text is read as one string (the accessible name, from aria-label, starts with both).
      const mark = s
        ? `<g class="ug-stamp"><path class="ug-sh" transform="translate(${cR(sx)} ${cR(sy - icon * 0.82)}) scale(${cR((icon / 24) * 100) / 100})" d="${shieldPath}"/><text x="${cR(sx + icon + 4)}" y="${cR(sy)}" font-size="${o.stamp}">${escape(stampText)}</text></g>`
        : "";
      // The accessible name starts with the visible text, then says where the line is.
      const said = `${n} ${s ? `${stampText}, line ${s.line} of ${s.file}` : "(no forbid(unsafe_code) line found)"}. ${deps.get(n)!.length ? `Builds on ${deps.get(n)!.join(", ")}.` : "Builds on no other crate here."}`;
      return s
        ? `<a class="ug-n ugn-${n} ${rel}" href="${cBlob(s.file)}#L${s.line}" aria-label="${escape(said)}">${box}${mark}</a>`
        : `<g class="ug-n ugn-${n} ${rel}" role="img" aria-label="${escape(said)}">${box}</g>`;
    })
    .join("");
  // Pointing at a crate lights the lines to and from it, and the crates at their other ends: each
  // of those carries the class `ugx-<crate>`. One class at the end of each rule, not an :is() of
  // several: Chrome files a rule that ends in :is(.a, .b, .c) with the rules for every element and
  // tries it on each one. These 45 rules (three drawings of 15 crates) were more than half of the
  // page's selector match attempts.
  const sel = `.ug-${o.id}.ug-svg`;
  const rules = names.map((n) => `${sel}:has(.ugn-${n}:is(:hover,:focus-visible)) .ugx-${n}{opacity:1}`).join("");
  const lines = paths.map((p) => `<path d="${p.d}"/>`).join("");
  return `<svg class="ug-svg ug-${o.id}" viewBox="0 0 ${o.W} ${H}" role="group" aria-label="The ${names.length} crates of FrankenPandas and the crates each builds on, each linked to its forbid(unsafe_code) line"><style>${rules}</style><defs><linearGradient id="ug-${o.id}-g" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="${H}"><stop offset="0" stop-color="${cHex.violet}"/><stop offset="1" stop-color="${cHex.sky}"/></linearGradient>${cBlur(`ug-${o.id}-blur`, o.W, H, 4)}${cBlur(`ug-${o.id}-soft`, o.W, H, 7)}</defs><g aria-hidden="true" fill="none" stroke="url(#ug-${o.id}-g)"><g class="ug-glow" filter="url(#ug-${o.id}-blur)">${lines}</g><g class="ug-edges">${paths.map((p) => `<path class="ug-e ugx-${p.a} ugx-${p.b}" d="${p.d}"/>`).join("")}</g></g>${nodes}</svg>`;
}

/** The supply-chain test's rules, as ci_supply_chain_policy.rs writes them. */
export const supplyChain = (() => {
  const file = "crates/fp-conformance/src/tests/ci_supply_chain_policy.rs";
  const rs = cSrc(file);
  const fn = cMust(/fn cargo_lock_excludes_tokio_runtime_family\(\)[\s\S]*?\n\}/.exec(rs)?.[0], "the no-Tokio test");
  const banned = [...fn.matchAll(/"name = \\"([^"\\]+)\\""/g)].map((m) => m[1]!);
  const scans = [...rs.matchAll(/contains\("(cargo (?:audit|deny) [^"]+)"\)/g)].map((m) => m[1]!);
  if (!banned.length) throw Error("diagrams: the no-Tokio test names no crates");
  // How many of them Cargo.lock holds today (the test keeps it at zero).
  const lock = cSrc("Cargo.lock");
  const inLock = banned.filter((b) => lock.includes(`name = "${b}"\n`)).length;
  return { file, banned, scans, inLock, line: cLine(rs, "fn cargo_lock_excludes_tokio_runtime_family") };
})();

/** The crate graph in three sizes (wide, medium, phone), each shown at the widths it reads at. */
export function crateGraph() {
  return [
    crateGraphSvg({ id: "wide", W: 1000, nodeW: 222, nodeH: 68, gapX: 22, lineGap: 16, rowGap: 46, per: 4, name: 18, stamp: 13, short: false }),
    crateGraphSvg({ id: "mid", W: 740, nodeW: 172, nodeH: 64, gapX: 12, lineGap: 14, rowGap: 40, per: 4, name: 16, stamp: 12, short: true }),
    crateGraphSvg({ id: "narrow", W: 360, nodeW: 172, nodeH: 62, gapX: 10, lineGap: 12, rowGap: 34, per: 2, name: 15, stamp: 12, short: true }),
  ].join("");
}

/* ---------- 06: what the runtime does with input it does not recognize ---------- */
/** fp-runtime's rule for an unknown feature, worked through with its own constants. */
export const runtimeOdds = (() => {
  const file = "crates/fp-runtime/src/lib.rs";
  const rs = cSrc(file);
  const prior = cMust(Number(/const UNKNOWN_FEATURE_PRIOR: f64 = ([\d.]+);/.exec(rs)?.[1]), "UNKNOWN_FEATURE_PRIOR");
  const block = cMust(/const UNKNOWN_FEATURE_EVIDENCE[\s\S]*?\];/.exec(rs)?.[0], "UNKNOWN_FEATURE_EVIDENCE");
  const terms = [...block.matchAll(/log_likelihood_if_compatible: (-?[\d.]+),\s*log_likelihood_if_incompatible: (-?[\d.]+)/g)].map((m) => +m[1]! - +m[2]!);
  const lossBlock = cMust(/impl Default for LossMatrix[\s\S]*?Self \{([\s\S]*?)\}/.exec(rs)?.[1], "LossMatrix::default");
  const loss = Object.fromEntries([...lossBlock.matchAll(/(\w+): (-?[\d.]+)/g)].map((m) => [m[1]!, +m[2]!]));
  if (!terms.length) throw Error("diagrams: no evidence terms for an unknown feature");
  const logOdds = Math.log(prior / (1 - prior)) + terms.reduce((a, b) => a + b, 0);
  const p = 1 / (1 + Math.exp(-logOdds));
  const e = (a: string) => cMust(loss[`${a}_if_compatible`], `the ${a} loss`) * p + cMust(loss[`${a}_if_incompatible`], `the ${a} loss`) * (1 - p);
  const losses = { reject: e("reject"), repair: e("repair"), allow: e("allow") };
  return { file, p, losses, pct: `${(p * 100).toFixed(2)}%` };
})();

type CSide = "l" | "r" | "t" | "b";
interface PfNode {
  id: string;
  x: number;
  y: number;
  w: number;
  h: number;
}
interface PfEdge {
  from: string;
  a: CSide;
  fa?: number;
  to: string;
  b: CSide;
  fb?: number;
  tone: CTone;
  label: string;
  dash?: boolean;
  /** How far the curve leaves each end along its side's normal. */
  reach?: [number, number];
  at?: number;
}
const pfNodes: Record<string, { tone: CTone; title: string; sub: string; icon: string }> = {
  unknown: { tone: "violet", title: "An unrecognized option", sub: "IssueKind::UnknownFeature", icon: "q" },
  join: { tone: "violet", title: "A join over its row cap", sub: "IssueKind::JoinCardinality", icon: "join" },
  reject: { tone: "pink", title: "Reject", sub: "fails closed", icon: "x" },
  repair: { tone: "violet", title: "A logged repair", sub: "bounded, not stopped", icon: "fix" },
  running: { tone: "lime", title: "Pipeline keeps running", sub: "flagged for review", icon: "play" },
  ledger: { tone: "sky", title: "The ledger", sub: "EvidenceLedger", icon: "rec" },
};
const pfIcons: Record<string, string> = {
  q: '<path d="M9.2 9.3a2.9 2.9 0 1 1 3.9 2.7c-.7.3-1.1.9-1.1 1.6v.6"/><path d="M12 17.2v.1"/>',
  join: '<circle cx="9.5" cy="12" r="4.6"/><circle cx="14.5" cy="12" r="4.6"/>',
  x: '<path d="M8.5 8.5l7 7M15.5 8.5l-7 7"/>',
  fix: '<path d="M7 12a5 5 0 0 1 8.6-3.5M17 12a5 5 0 0 1-8.6 3.5"/><path d="M15.8 5.8v2.9h-2.9M8.2 18.2v-2.9h2.9"/>',
  play: '<path d="M10 8.2v7.6l6-3.8z" fill="currentColor"/>',
  rec: '<path d="M8 8h8M8 12h8M8 16h5"/>',
};
function pfAnchor(n: PfNode, s: CSide, f = 0.5): [number, number, number, number] {
  return s === "l" ? [n.x, n.y + n.h * f, -1, 0] : s === "r" ? [n.x + n.w, n.y + n.h * f, 1, 0] : s === "t" ? [n.x + n.w * f, n.y, 0, -1] : [n.x + n.w * f, n.y + n.h, 0, 1];
}
const bez = (a: number, b: number, c: number, d: number, t: number) => (1 - t) ** 3 * a + 3 * (1 - t) ** 2 * t * b + 3 * (1 - t) * t ** 2 * c + t ** 3 * d;

/** The decision flow: nodes at the given places, joined by luminous curves with labelled pills. */
function policySvg(id: string, W: number, H: number, place: PfNode[], edges: PfEdge[], s: { title: number; sub: number; pill: number }) {
  const at = new Map(place.map((n) => [n.id, n]));
  const odds = runtimeOdds;
  const node = (n: PfNode) => {
    const k = pfNodes[n.id];
    if (n.id === "weigh") {
      // The arithmetic, with fp-runtime's constants: a posterior, then the expected loss of each action.
      const bx = n.x + 22;
      const rows: [string, number, CTone][] = [
        ["reject", odds.losses.reject, "pink"],
        ["repair", odds.losses.repair, "violet"],
        ["allow", odds.losses.allow, "lime"],
      ];
      const lo = Math.log10(0.3);
      const hi = Math.log10(Math.max(...rows.map((r) => r[1])) * 1.15);
      const barX = bx + s.sub * 4.4;
      const barW = n.w - (barX - n.x) - s.sub * 3.6 - 16;
      const top = n.y + s.title + 18;
      const big = s.title * 2.35;
      const bars = rows
        .map(([name, v, t], i) => {
          const yy = top + big + s.sub * 3.4 + i * (s.sub + 13);
          const w = Math.max(4, ((Math.log10(v) - lo) / (hi - lo)) * barW);
          return `<text class="pf-mono${i ? " pf-dim" : " pf-win"}" x="${bx}" y="${cR(yy)}" font-size="${s.sub}">${name}</text><rect class="pf-bar" x="${cR(barX)}" y="${cR(yy - s.sub * 0.72)}" width="${cR(w)}" height="${cR(s.sub * 0.72)}" rx="3" fill="${cHex[t]}" opacity="${i ? 0.55 : 1}"/><text class="pf-mono${i ? " pf-dim" : " pf-win"}" x="${cR(barX + w + 8)}" y="${cR(yy)}" font-size="${s.sub}">${v >= 10 ? v.toFixed(1) : v.toFixed(2)}</text>`;
        })
        .join("");
      return `<g class="pf-node" data-tone="violet"><rect class="pf-box" x="${n.x}" y="${n.y}" width="${n.w}" height="${n.h}" rx="16"/><text class="pf-title" x="${bx}" y="${cR(n.y + s.title + 14)}" font-size="${s.title}">Weigh the evidence</text><text class="pf-big" x="${bx}" y="${cR(top + big * 0.86)}" font-size="${cR(big)}">${odds.pct}</text><text class="pf-mono pf-dim" x="${cR(bx + cSans(odds.pct, big) + 14)}" y="${cR(top + big * 0.42)}" font-size="${s.sub}">chance the</text><text class="pf-mono pf-dim" x="${cR(bx + cSans(odds.pct, big) + 14)}" y="${cR(top + big * 0.42 + s.sub * 1.35)}" font-size="${s.sub}">input is safe</text><text class="pf-cap" x="${bx}" y="${cR(top + big + s.sub * 1.5)}" font-size="${cR(s.sub * 0.86)}">EXPECTED LOSS</text>${bars}</g>`;
    }
    const ic = s.title * 1.7;
    const tx = n.x + 18 + ic + 12;
    const cy = n.y + n.h / 2;
    return `<g class="pf-node" data-tone="${k!.tone}"><rect class="pf-halo" x="${n.x}" y="${n.y}" width="${n.w}" height="${n.h}" rx="16" fill="${cHex[k!.tone]}" filter="url(#${id}-soft)"/><rect class="pf-box" x="${n.x}" y="${n.y}" width="${n.w}" height="${n.h}" rx="16"/><g class="pf-ic" transform="translate(${cR(n.x + 18)} ${cR(cy - ic / 2)}) scale(${cR((ic / 24) * 100) / 100})" color="${cHex[k!.tone]}"><circle cx="12" cy="12" r="11"/>${pfIcons[k!.icon]}</g><text class="pf-title" x="${cR(tx)}" y="${cR(cy - 2)}" font-size="${s.title}">${escape(k!.title)}</text><text class="pf-mono pf-dim" x="${cR(tx)}" y="${cR(cy + s.sub + 5)}" font-size="${s.sub}">${escape(k!.sub)}</text></g>`;
  };
  const curves = edges.map((e) => {
    const [x0, y0, nx0, ny0] = pfAnchor(at.get(e.from)!, e.a, e.fa);
    const [x3, y3, nx3, ny3] = pfAnchor(at.get(e.to)!, e.b, e.fb);
    const dist = Math.hypot(x3 - x0, y3 - y0);
    const [r0, r1] = e.reach ?? [Math.max(28, dist * 0.42), Math.max(28, dist * 0.42)];
    const p = [x0, y0, x0 + nx0 * r0, y0 + ny0 * r0, x3 + nx3 * r1, y3 + ny3 * r1, x3, y3].map(cR);
    const t = e.at ?? 0.5;
    return { e, d: `M${p[0]} ${p[1]}C${p[2]} ${p[3]} ${p[4]} ${p[5]} ${p[6]} ${p[7]}`, lx: bez(p[0]!, p[2]!, p[4]!, p[6]!, t), ly: bez(p[1]!, p[3]!, p[5]!, p[7]!, t) };
  });
  const glow = curves.map((c) => `<path d="${c.d}" stroke="${cHex[c.e.tone]}"/>`).join("");
  const lines = curves.map((c) => `<path class="pf-e${c.e.dash ? " pf-dash" : ""}" d="${c.d}" stroke="${cHex[c.e.tone]}" marker-end="url(#${id}-m-${c.e.tone})"/>`).join("");
  const pills = curves
    .map((c) => {
      const w = cMono(c.e.label, s.pill) + 22;
      const h = s.pill + 12;
      return `<g class="pf-pill"><rect x="${cR(c.lx - w / 2)}" y="${cR(c.ly - h / 2)}" width="${cR(w)}" height="${cR(h)}" rx="${cR(h / 2)}" stroke="${cHex[c.e.tone]}"/><text x="${cR(c.lx)}" y="${cR(c.ly + s.pill * 0.36)}" font-size="${s.pill}" fill="${cHex[c.e.tone]}">${escape(c.e.label)}</text></g>`;
    })
    .join("");
  const tones = [...new Set(edges.map((e) => e.tone))];
  return `<svg class="pf-svg pf-${id}" viewBox="0 0 ${W} ${H}" aria-hidden="true" focusable="false"><defs>${cMarkers(`${id}-m`, tones)}${cBlur(`${id}-blur`, W, H, 4)}${cBlur(`${id}-soft`, W, H, 14)}</defs><g class="pf-glow" fill="none" filter="url(#${id}-blur)">${glow}</g><g fill="none">${lines}</g>${place.map(node).join("")}${pills}</svg>`;
}

/** Two inputs the runtime does not take at face value, and what each mode does with them. */
export function policyFlow() {
  const E = (from: string, a: CSide, to: string, b: CSide, tone: CTone, label: string, more: Partial<PfEdge> = {}): PfEdge => ({ from, a, to, b, tone, label, ...more });
  // Wide: two rows, the ledger between them on the right.
  const wide = policySvg(
    "pfw",
    1280,
    520,
    [
      { id: "unknown", x: 12, y: 160, w: 304, h: 96 },
      { id: "weigh", x: 414, y: 100, w: 352, h: 216 },
      { id: "reject", x: 864, y: 164, w: 204, h: 88 },
      { id: "ledger", x: 1046, y: 276, w: 222, h: 96 },
      { id: "join", x: 12, y: 404, w: 304, h: 96 },
      { id: "repair", x: 414, y: 404, w: 300, h: 96 },
      { id: "running", x: 812, y: 404, w: 322, h: 96 },
    ],
    [
      E("unknown", "t", "reject", "t", "pink", "strict: by rule", { reach: [150, 150] }),
      E("unknown", "r", "weigh", "l", "violet", "hardened"),
      E("weigh", "r", "reject", "l", "pink", "cheapest"),
      E("reject", "r", "ledger", "t", "sky", "recorded", { dash: true, reach: [60, 50], fb: 0.5, at: 0.42 }),
      E("join", "r", "repair", "l", "violet", "hardened"),
      E("repair", "r", "running", "l", "lime", "runs"),
      E("repair", "t", "ledger", "l", "sky", "recorded", { dash: true, fa: 0.82, reach: [60, 110], fb: 0.62, at: 0.55 }),
    ],
    { title: 19, sub: 14, pill: 13 },
  );
  // Medium: the two inputs side by side, each flowing down, the ledger below them.
  const mid = policySvg(
    "pfm",
    900,
    664,
    [
      { id: "unknown", x: 16, y: 12, w: 300, h: 92 },
      { id: "weigh", x: 112, y: 160, w: 300, h: 212 },
      { id: "reject", x: 16, y: 434, w: 250, h: 86 },
      { id: "ledger", x: 334, y: 564, w: 236, h: 92 },
      { id: "join", x: 548, y: 12, w: 300, h: 92 },
      { id: "repair", x: 548, y: 172, w: 300, h: 92 },
      { id: "running", x: 548, y: 332, w: 336, h: 92 },
    ],
    [
      E("unknown", "b", "reject", "t", "pink", "strict", { fa: 0.18, fb: 0.21, reach: [120, 120], at: 0.5 }),
      E("unknown", "b", "weigh", "t", "violet", "hardened", { fa: 0.72, fb: 0.45 }),
      E("weigh", "b", "reject", "t", "pink", "cheapest", { fa: 0.25, fb: 0.75, reach: [24, 24] }),
      E("reject", "b", "ledger", "l", "sky", "recorded", { dash: true, reach: [50, 70] }),
      E("join", "b", "repair", "t", "violet", "hardened"),
      E("repair", "b", "running", "t", "lime", "runs"),
      E("running", "b", "ledger", "r", "sky", "recorded", { dash: true, fa: 0.35, reach: [70, 70] }),
    ],
    { title: 18, sub: 13.5, pill: 13 },
  );
  // Phone: one column, the strict path down the left edge.
  const tall = policySvg(
    "pft",
    400,
    1072,
    [
      { id: "unknown", x: 12, y: 8, w: 330, h: 90 },
      { id: "weigh", x: 92, y: 158, w: 296, h: 210 },
      { id: "reject", x: 12, y: 426, w: 236, h: 84 },
      { id: "ledger", x: 12, y: 568, w: 260, h: 88 },
      { id: "join", x: 12, y: 716, w: 330, h: 90 },
      { id: "repair", x: 12, y: 846, w: 300, h: 88 },
      { id: "running", x: 12, y: 976, w: 376, h: 88 },
    ],
    [
      E("unknown", "b", "reject", "t", "pink", "strict", { fa: 0.12, fb: 0.17, reach: [60, 60], at: 0.5 }),
      E("unknown", "b", "weigh", "t", "violet", "hardened", { fa: 0.68, fb: 0.55, reach: [24, 24] }),
      E("weigh", "b", "reject", "t", "pink", "cheapest", { fa: 0.25, fb: 0.78, reach: [22, 22] }),
      E("reject", "b", "ledger", "t", "sky", "recorded", { dash: true, fa: 0.4, fb: 0.35, reach: [24, 24] }),
      E("join", "b", "repair", "t", "violet", "hardened", { fa: 0.3, fb: 0.3, reach: [16, 16] }),
      E("repair", "b", "running", "t", "lime", "runs", { fa: 0.3, fb: 0.27, reach: [16, 16] }),
      E("repair", "r", "ledger", "r", "sky", "recorded", { dash: true, reach: [62, 92], at: 0.5 }),
    ],
    { title: 18, sub: 13.5, pill: 13 },
  );
  const label = `How the runtime treats input it does not take at face value. An unrecognized option: strict mode rejects it by rule; hardened mode weighs the evidence, finds a ${runtimeOdds.pct} chance it is safe, and rejects it as the cheapest action (expected loss ${runtimeOdds.losses.reject.toFixed(2)}, against ${runtimeOdds.losses.repair.toFixed(2)} to repair and ${runtimeOdds.losses.allow.toFixed(1)} to allow). A join over its row cap: hardened mode runs it as a logged repair, so the pipeline keeps running. Both decisions are recorded in the evidence ledger.`;
  return { svg: wide + mid + tall, label };
}

/* ---------- 07: the formats, around the frame they read into and write from ---------- */
/** The formats the IO engine on this page writes, and which of them it reads back, from its source. */
export const ioRun = (() => {
  const rs = cSrc("web/engine/src/figures.rs");
  const list = [...rs.matchAll(/(text|binary)_format!\(\s*"(\w+)",\s*"([^"]+)",([\s\S]*?)\);\n/g)].map((m) => ({
    id: m[2]!,
    label: m[3]!,
    binary: m[1] === "binary",
    // A text format whose reader is `|_s: &str| None` is written only.
    read: !/\|\s*_\w*\s*:\s*&str\s*\|\s*None/.test(m[4]!),
  }));
  if (!list.length) throw Error("diagrams: the IO engine's format list moved");
  return list;
})();

export interface HubFormat {
  name: string;
  rw: "rw" | "r" | "w";
  /** The IO engine's ids for this format, when the page runs it. */
  ids: string[];
  note: string;
}
/** The frame the formats figure writes: its first rows, and its size. */
function framePeek() {
  const [head, ...rows] = cOrders.trim().split("\n");
  const cols = head!.split(",");
  const cells = rows.map((r) => r.split(","));
  return { cols, cells, missing: cells.flat().filter((v) => v === "").length };
}
export function formatHub(list: HubFormat[]) {
  const W = 1280;
  const H = 664;
  const cx = 640;
  const cy = 332;
  const RX = 518;
  const RY = 262;
  const NW = 212;
  const NH = 78;
  const FW = 316;
  const FH = 206;
  const runs = (ids: string[]) => (ids.some((id) => ioRun.find((f) => f.id === id)?.read) ? "trip" : ids.some((id) => ioRun.some((f) => f.id === id)) ? "write" : "");
  const placed = list.map((f, i) => {
    const a = -Math.PI / 2 + (i * 2 * Math.PI) / list.length;
    return { ...f, x: cx + RX * Math.cos(a), y: cy + RY * Math.sin(a), live: runs(f.ids) };
  });
  // Where the line from one box's centre toward another leaves the first box (with a margin).
  const exit = (px: number, py: number, hw: number, hh: number, dx: number, dy: number): [number, number] => {
    const t = Math.min(dx ? hw / Math.abs(dx) : Infinity, dy ? hh / Math.abs(dy) : Infinity);
    return [px + dx * t, py + dy * t];
  };
  const spokes = placed
    .map((f) => {
      const len = Math.hypot(f.x - cx, f.y - cy);
      const dx = (f.x - cx) / len;
      const dy = (f.y - cy) / len;
      const [fx, fy] = exit(cx, cy, FW / 2 + 8, FH / 2 + 8, dx, dy);
      const [nx, ny] = exit(f.x, f.y, NW / 2 + 7, NH / 2 + 7, -dx, -dy);
      const lane = (side: number, bend: number, read: boolean) => {
        const [ox, oy] = [-dy * side, dx * side];
        const [ax, ay, bx, by] = read ? [nx + ox, ny + oy, fx + ox, fy + oy] : [fx + ox, fy + oy, nx + ox, ny + oy];
        const qx = (ax + bx) / 2 - dy * bend;
        const qy = (ay + by) / 2 + dx * bend;
        const tone = read ? "sky" : "lime";
        return `<path class="fh-l ${read ? "fh-read" : "fh-write"}${f.live ? " on" : ""}" d="M${cR(ax)} ${cR(ay)}Q${cR(qx)} ${cR(qy)} ${cR(bx)} ${cR(by)}" stroke="${cHex[tone]}" marker-end="url(#fh-m-${tone})"/>`;
      };
      return f.rw === "rw" ? lane(-6, -16, true) + lane(6, 16, false) : lane(0, f.rw === "r" ? -10 : 10, f.rw === "r");
    })
    .join("");
  const rwText = (rw: HubFormat["rw"], x: number, y: number, size: number) =>
    `<text class="fh-rw" x="${cR(x)}" y="${cR(y)}" font-size="${size}">${rw.includes("r") ? `<tspan fill="${cHex.sky}">read</tspan>` : ""}${rw === "rw" ? `<tspan class="fh-dot"> · </tspan>` : ""}${rw.includes("w") ? `<tspan fill="${cHex.lime}">write</tspan>` : ""}</text>`;
  const nodes = placed
    .map((f) => {
      const x = f.x - NW / 2;
      const y = f.y - NH / 2;
      const tag = f.live === "trip" ? "round-trips here" : "written here";
      const badge = f.live ? `<g class="fh-tag"><rect x="${cR(x + NW - cMono(tag, 12.5) - 30)}" y="${cR(y - 12)}" width="${cR(cMono(tag, 12.5) + 20)}" height="24" rx="12"/><text x="${cR(x + NW - 20)}" y="${cR(y + 4.4)}" font-size="12.5" text-anchor="end">${tag}</text></g>` : "";
      const said = `${f.name}: ${f.rw === "rw" ? "read and write" : f.rw === "r" ? "read" : "write"}. ${f.note}.${f.live ? ` ${f.live === "trip" ? "Round-trips in this tab." : "Written in this tab."}` : ""}`;
      return `<g class="fh-n${f.live ? ` live fh-${f.live}` : ""}"><title>${escape(said)}</title><rect class="fh-halo" x="${cR(x)}" y="${cR(y)}" width="${NW}" height="${NH}" rx="16" filter="url(#fh-soft)"/><rect class="fh-box" x="${cR(x)}" y="${cR(y)}" width="${NW}" height="${NH}" rx="16"/><text class="fh-name" x="${cR(f.x)}" y="${cR(y + 36)}" font-size="19">${escape(f.name)}</text>${rwText(f.rw, f.x, y + 59, 14.5)}${badge}</g>`;
    })
    .join("");
  // The frame in the middle: the orders table the figure above writes and reads back.
  const peek = framePeek();
  const colW = peek.cols.map((c) => Math.max(...[c, ...peek.cells.slice(0, 4).map((r) => r[peek.cols.indexOf(c)] || "NaN")].map((v) => cMono(v, 14))) + 14);
  const tableW = colW.reduce((a, b) => a + b, 0);
  const fx = cx - FW / 2;
  const fy = cy - FH / 2;
  let colX = cx - tableW / 2;
  const xs = colW.map((w) => {
    const at = colX;
    colX += w;
    return at;
  });
  const head = peek.cols.map((c, j) => `<text class="fh-th" x="${cR(xs[j]!)}" y="${cR(fy + 62)}" font-size="14">${escape(c)}</text>`).join("");
  const body = peek.cells
    .slice(0, 4)
    .map((r, i) => r.map((v, j) => `<text class="fh-td${v === "" ? " na" : ""}" x="${cR(xs[j]!)}" y="${cR(fy + 90 + i * 24)}" font-size="14">${escape(v === "" ? "NaN" : v)}</text>`).join(""))
    .join("");
  const frame = `<g class="fh-frame"><rect class="fh-fglow" x="${fx}" y="${fy}" width="${FW}" height="${FH}" rx="22" filter="url(#fh-wide)"/><rect class="fh-fbox" x="${fx}" y="${fy}" width="${FW}" height="${FH}" rx="22"/><text class="fh-ft" x="${cR(fx + 22)}" y="${cR(fy + 32)}" font-size="16">DataFrame</text><text class="fh-fs" x="${cR(fx + FW - 22)}" y="${cR(fy + 32)}" font-size="13">${peek.cells.length} rows × ${peek.cols.length} columns</text><path class="fh-rule" d="M${fx + 18} ${fy + 70}H${fx + FW - 18}"/>${head}${body}<text class="fh-more" x="${cx}" y="${cR(fy + FH - 14)}" font-size="12.5">${peek.cells.length - 4} more rows</text></g>`;
  const label = `The file formats FrankenPandas reads and writes, around a DataFrame: ${list.map((f) => `${f.name} (${f.rw === "rw" ? "read and write" : f.rw === "r" ? "read" : "write"})`).join(", ")}.`;
  const svg = `<svg class="fh-svg" viewBox="0 0 ${W} ${H}" role="img" aria-label="${escape(label)}"><defs>${cMarkers("fh-m", ["sky", "lime"])}${cBlur("fh-blur", W, H, 3.5)}${cBlur("fh-soft", W, H, 10)}${cBlur("fh-wide", W, H, 26)}</defs><g class="fh-glow" fill="none" filter="url(#fh-blur)">${spokes.replace(/ marker-end="[^"]*"/g, "")}</g><g fill="none">${spokes}</g>${frame}${nodes}</svg>`;
  const tiles = `<ul class="fh-tiles" aria-label="File formats">${placed
    .map((f) => `<li class="fh-t${f.live ? ` fh-${f.live}` : ""}"><b>${escape(f.name)}</b><span class="fh-trw">${f.rw.includes("r") ? `<i class="r">read</i>` : ""}${f.rw.includes("w") ? `<i class="w">write</i>` : ""}</span><small>${escape(f.note)}</small>${f.live ? `<em>${f.live === "trip" ? "round-trips here" : "written here"}</em>` : ""}</li>`)
    .join("")}</ul>`;
  return { svg, tiles, frame: peek };
}

/* ---------- 08: inside the engine ---------- */
/** A real column as FrankenPandas stores it: the penguins' body masses, one f64 buffer, and the
 * validity bitmap in u64 words, 64 rows to a word, each word counted with one popcount. */
export function bitmapArt() {
  const [head, ...rows] = cPenguins.trim().split("\n");
  const col = head!.split(",").indexOf("body_mass_g");
  const vals = rows.map((r) => r.split(",")[col]!);
  const valid = vals.map((v) => v !== "NA");
  const words = Math.ceil(vals.length / 64);
  const W = 330;
  const L = 30;
  const cw = 4;
  const ch = 11;
  const top = 80;
  const vw = 43;
  const cells = vals
    .slice(0, 7)
    .map((v, i) => {
      const x = i * vw;
      const na = v === "NA";
      return `<rect class="bm-v${na ? " na" : ""}" x="${x}" y="22" width="${vw - 4}" height="26" rx="5"/><text class="bm-vt${na ? " na" : ""}" x="${cR(x + (vw - 4) / 2)}" y="39.5" font-size="12.5">${na ? "NA" : v}</text>`;
    })
    .join("");
  const bitRows = Array.from({ length: words }, (_, w) => {
    const y = top + w * (ch + 4);
    const bits = Array.from({ length: 64 }, (_, b) => {
      const i = w * 64 + b;
      const cls = i >= vals.length ? "pad" : valid[i] ? "on" : "off";
      return `<rect class="bm-b ${cls}" x="${cR(L + b * cw)}" y="${y}" width="${cR(cw - 1)}" height="${ch}" rx="1"/>`;
    }).join("");
    const count = valid.slice(w * 64, w * 64 + 64).filter(Boolean).length;
    return `<text class="bm-l" x="${L - 6}" y="${y + 9.5}" font-size="11.5">w${w}</text>${bits}<text class="bm-c${count < Math.min(64, vals.length - w * 64) ? " miss" : ""}" x="${W}" y="${y + 9.5}" font-size="12">${count}</text>`;
  }).join("");
  const naAt = valid.indexOf(false);
  const fromX = naAt * vw + (vw - 4) / 2;
  const toX = L + naAt * cw + cw / 2;
  const link = naAt >= 0 && naAt < 7 ? `<path class="bm-link" d="M${cR(fromX)} 50C${cR(fromX)} 68 ${cR(toX)} 60 ${cR(toX)} ${top - 3}"/>` : "";
  const total = valid.filter(Boolean).length;
  const capY = top + words * (ch + 4) + 16;
  const H = capY + 26;
  return {
    svg: `<svg class="ie-svg" viewBox="0 0 ${W} ${H}" role="img" aria-label="The body_mass_g column of all ${vals.length} penguins: values in one buffer, and a validity bitmap of ${words} 64-bit words with a 0 for each of the ${vals.length - total} missing masses; the popcounts add up to ${total}."><g aria-hidden="true"><text class="bm-cap" x="0" y="12" font-size="11.5">VALUES · ONE f64 BUFFER</text>${cells}<text class="bm-dim" x="${7 * vw + 2}" y="39.5" font-size="13">…</text><text class="bm-cap" x="${W}" y="${top - 8}" font-size="11.5" text-anchor="end">POPCNT</text>${link}${bitRows}<text class="bm-cap" x="0" y="${capY}" font-size="11.5">VALIDITY · ${words} × u64, LOWEST BIT FIRST</text><text class="bm-sum" x="0" y="${H - 2}" font-size="13">${total} of ${vals.length} valid, from ${words} popcounts</text></g></svg>`,
    rows: vals.length,
    total,
    words,
  };
}

/** fp-groupby's three paths, with the thresholds in its source, meeting in one answer. */
export function groupPathsArt() {
  const file = "crates/fp-groupby/src/lib.rs";
  const rs = cSrc(file);
  const dense = cMust(Number(/const DENSE_INT_KEY_RANGE_LIMIT: i128 = ([\d_]+);/.exec(rs)?.[1]?.replaceAll("_", "")), "DENSE_INT_KEY_RANGE_LIMIT");
  const arenaExpr = cMust(/pub const DEFAULT_ARENA_BUDGET_BYTES: usize = ([\d\s*_]+);/.exec(rs)?.[1], "DEFAULT_ARENA_BUDGET_BYTES");
  const arena = arenaExpr.split("*").reduce((a, b) => a * Number(b.trim().replaceAll("_", "")), 1);
  const tests = ["groupby_isomorphism_generic_vs_dense", "arena_groupby_matches_global_allocator_behavior", "arena_groupby_dense_path_matches_global"].filter((t) => rs.includes(`fn ${t}(`));
  const mib = `${arena / 1024 / 1024} MiB`;
  const lanes: [string, string, CTone][] = [
    ["dense array", `int keys, span ≤ ${dense.toLocaleString("en-US")}`, "gold"],
    ["arena", `scratch within ${mib}`, "sky"],
    ["hash map", "any other keys", "violet"],
  ];
  const W = 330;
  const H = 184;
  const mid = 92;
  const lx = 66;
  const lw = 196;
  const hub = 302;
  const body = lanes
    .map(([name, sub, t], i) => {
      const y = 6 + i * 62;
      const c = y + 24;
      return `<path class="gp-in" d="M50 ${mid}C60 ${mid} 56 ${c} ${lx} ${c}" stroke="${cHex[t]}"/><path class="gp-out" d="M${lx + lw} ${c}C${lx + lw + 14} ${c} ${hub - 34} ${mid} ${hub - 22} ${mid}" stroke="${cHex[t]}"/><rect class="gp-lane" x="${lx}" y="${y}" width="${lw}" height="48" rx="11" stroke="${cHex[t]}"/><text class="gp-n" x="${lx + 13}" y="${y + 20}" font-size="14" fill="${cHex[t]}">${i + 1} · ${name}</text><text class="gp-s" x="${lx + 13}" y="${y + 38}" font-size="12">${escape(sub)}</text>`;
    })
    .join("");
  return {
    svg: `<svg class="ie-svg" viewBox="0 0 ${W} ${H}" role="img" aria-label="fp-groupby tries three paths in order: a dense array for integer keys spanning at most ${dense.toLocaleString("en-US")} values, an arena when its scratch space fits in ${mib}, and a hash map for any other keys. All three give one answer."><defs>${cBlur("gp-blur", W, H, 8)}</defs><g aria-hidden="true"><rect class="gp-keys" x="0" y="${mid - 18}" width="50" height="36" rx="10"/><text class="gp-k" x="25" y="${mid + 4.5}" font-size="13">keys</text>${body}<circle class="gp-halo" cx="${hub}" cy="${mid}" r="24" filter="url(#gp-blur)"/><circle class="gp-hub" cx="${hub}" cy="${mid}" r="21"/><path class="gp-tick" d="M${hub - 9} ${mid}l6 6 11-12"/><text class="gp-a" x="${hub}" y="${mid + 42}" font-size="12.5">one</text><text class="gp-a" x="${hub}" y="${mid + 57}" font-size="12.5">answer</text></g></svg>`,
    dense,
    mib,
    tests,
    file,
  };
}

/** The one crate built with AVX2 and FMA: four f64 lanes in one instruction, beside the portable
 * path the same kernels take everywhere else, as in this tab's WebAssembly. */
export function simdArt() {
  const rs = cSrc("crates/fp-dot-kernel/src/lib.rs");
  const lanes = cMust(Number(/Simd<f64,\s*(\d+)>/.exec(rs)?.[1]), "the f64 lane count");
  const [head, ...rows] = cOrders.trim().split("\n");
  const cols = head!.split(",");
  const ui = cols.indexOf("units");
  const pi = cols.indexOf("price");
  // The first run of whole rows (no missing units), one per lane.
  const all = rows.map((r) => r.split(","));
  const start = all.findIndex((_, i) => all.slice(i, i + lanes).length === lanes && all.slice(i, i + lanes).every((r) => r[ui] !== ""));
  const pick = all.slice(start, start + lanes);
  const a = pick.map((r) => +r[ui]!);
  const b = pick.map((r) => +r[pi]!);
  const out = a.map((v, i) => v * b[i]!);
  const W = 330;
  const lw = 64;
  const L = 58;
  // Printed as the f64 values they are.
  const fmt = (x: number) => (Number.isInteger(x) ? x.toFixed(1) : `${x}`);
  const reg = (y: number, vals: number[], cls: string) => vals.map((v, i) => `<rect class="sd-c ${cls}" x="${L + i * (lw + 4)}" y="${y}" width="${lw}" height="24" rx="5"/><text class="sd-t ${cls}" x="${L + i * (lw + 4) + lw / 2}" y="${y + 16.5}" font-size="13">${fmt(v)}</text>`).join("");
  const rw = lanes * (lw + 4) - 4;
  const steps = out.map((v, i) => `<rect class="sd-c s" x="${L + i * (lw + 4)}" y="148" width="${lw}" height="24" rx="5"/><text class="sd-t s" x="${L + i * (lw + 4) + lw / 2}" y="164.5" font-size="13">${fmt(v)}</text><text class="sd-step" x="${L + i * (lw + 4) + lw / 2}" y="188" font-size="11.5">${i + 1}${i ? "" : "st"}${i === 1 ? "nd" : i === 2 ? "rd" : i === 3 ? "th" : ""}</text>`).join("");
  return {
    svg: `<svg class="ie-svg" viewBox="0 0 ${W} 194" role="img" aria-label="units times price for ${lanes} orders: with AVX2 and FMA, all ${lanes} products in one ${lanes * 64}-bit instruction; on the baseline path, as in this tab's WebAssembly, one value at a time."><g aria-hidden="true"><text class="sd-cap" x="0" y="12" font-size="11.5">AVX2 + FMA · ${lanes} × f64, ONE ${lanes * 64}-BIT REGISTER</text><text class="sd-l" x="${L - 10}" y="38.5" font-size="12">units</text>${reg(22, a, "a")}<text class="sd-l" x="${L - 10}" y="66.5" font-size="12">× price</text>${reg(50, b, "b")}<path class="sd-br" d="M${L} 78v5H${L + rw}v-5"/><text class="sd-l" x="${L - 10}" y="104.5" font-size="12">=</text>${reg(88, out, "o")}<rect class="sd-ring" x="${L - 4}" y="17" width="${rw + 8}" height="100" rx="9"/><text class="sd-cap" x="0" y="138" font-size="11.5">BASELINE · THIS TAB'S WASM, ONE BY ONE</text><text class="sd-l" x="${L - 10}" y="164.5" font-size="12">=</text>${steps}</g></svg>`,
    lanes,
  };
}

/** The README's quick example: its data and the output it prints, for the install section. */
export const quickExample = (() => {
  const readme = cSrc("README.md");
  const block = /## Quick Example\s*```rust\n([\s\S]*?)```/.exec(readme)?.[1] ?? "";
  const csv = /read_csv_str\("([^"]+)"\)/.exec(block)?.[1] ?? "";
  const out = (/println!\("\{\}", summary\);\n((?:\s*\/\/.*\n?)+)/.exec(block)?.[1] ?? "")
    .split("\n")
    .map((l) => l.replace(/^\s*\/\/ ?/, ""))
    .filter((l) => l.trim());
  return { csv, out };
})();
/** The pinned toolchain, from rust-toolchain.toml. */
export const toolchain = /channel\s*=\s*"([^"]+)"/.exec(cSrc("rust-toolchain.toml"))?.[1] ?? "";
