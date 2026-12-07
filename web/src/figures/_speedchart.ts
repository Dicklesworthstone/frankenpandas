// The scorecard as one picture: every certified lane is a dot on a log axis of pandas time ÷
// FrankenPandas time, one row per category; with it, the rest of the speed chapter's two scorecard
// figures: the chart's filter and one lane's details, and the head-to-head race. Pure string
// output, so the build draws both figures into the page and the figures redraw them in the browser.
import { esc, segmentedHtml } from "./lib";

export interface Lane {
  category: string;
  workload: string;
  size: string;
  dtype: string;
  ratio: number;
  ci: (number | null)[];
  fp_us: number | null;
  pd_us: number | null;
  fp_threads: number | null;
  pd_threads: number | null;
  measured: string;
  stale: boolean;
}

export interface Bench {
  overall_geomean: number;
  certified_lanes: number;
  single_thread: { lanes: number; geomean: number };
  categories: Record<string, { certified: number; lanes: number; geomean: number | null; losses: number }>;
  lanes: Lane[];
}

// Two layouts. Wide puts category names in a left column; narrow (phones) is a smaller canvas so the
// text stays legible when it is scaled to the screen, with each category's name above its row.
interface Layout { W: number; LEFT: number; RIGHT: number; TOP: number; ROW: number; narrow: boolean }
const WIDE: Layout = { W: 1000, LEFT: 168, RIGHT: 24, TOP: 30, ROW: 40, narrow: false };
const NARROW: Layout = { W: 400, LEFT: 10, RIGHT: 14, TOP: 30, ROW: 58, narrow: true };
const MIN = Math.log10(0.003);
const MAX = Math.log10(800);
const xOf = (g: Layout) => (r: number) => g.LEFT + ((Math.log10(r) - MIN) / (MAX - MIN)) * (g.W - g.LEFT - g.RIGHT);

export const sameThread = (l: Lane) => l.fp_threads === 1 && l.pd_threads === 1;
/** A ratio with three significant figures, the decimals chosen after rounding (9.996 reads 10.0×). */
export function fmtRatio(r: number) {
  for (const [min, d] of [[100, 0], [10, 1], [1, 2]] as const) if (Number(r.toFixed(d)) >= min) return `${r.toFixed(d)}×`;
  return `${r.toFixed(3)}×`;
}
export const label = (c: string) => c.replaceAll("_", " ");

function geomean(xs: number[]) {
  return xs.length ? Math.exp(xs.reduce((a, b) => a + Math.log(b), 0) / xs.length) : null;
}

/** Category rows, fastest first, by the geomean of the lanes shown. */
export function rows(bench: Bench, only1v1: boolean) {
  const shown = bench.lanes.map((l, i) => ({ l, i })).filter(({ l }) => !only1v1 || sameThread(l));
  const cats = Object.keys(bench.categories)
    .map((c) => {
      const lanes = shown.filter(({ l }) => l.category === c);
      return { c, lanes, g: geomean(lanes.map(({ l }) => l.ratio)) };
    })
    .filter((r) => r.lanes.length)
    .sort((a, b) => (b.g ?? 0) - (a.g ?? 0));
  return { cats, shown, overall: geomean(shown.map(({ l }) => l.ratio))! };
}

/** Dots in a row spread vertically so that none overlap: a deterministic beeswarm. */
function swarm(xs: { x: number; i: number }[], r: number, band: number) {
  const placed: { x: number; y: number; i: number }[] = [];
  for (const p of [...xs].sort((a, b) => a.x - b.x)) {
    let best = 0;
    for (let k = 0; k < 40; k++) {
      const y = k === 0 ? 0 : (k % 2 ? 1 : -1) * Math.ceil(k / 2) * (r * 0.9);
      if (Math.abs(y) > band) break;
      if (placed.every((q) => (q.x - p.x) ** 2 + (q.y - y) ** 2 >= (2 * r + 0.6) ** 2)) {
        best = y;
        break;
      }
      best = y;
    }
    placed.push({ x: p.x, y: best, i: p.i });
  }
  return placed;
}

/**
 * The chart, wide or narrow (phones). Both are drawn into the page and CSS shows the one for the
 * width, so each has its own ids. `selected` marks a lane's dot.
 */
export function chart(bench: Bench, only1v1: boolean, narrow = false, selected: number | null = null): string {
  const g = narrow ? NARROW : WIDE;
  const { W, LEFT, RIGHT, TOP, ROW } = g;
  const x = xOf(g);
  const { cats, overall } = rows(bench, only1v1);
  const H = TOP + cats.length * ROW + 46;
  const ticks = [0.01, 0.1, 1, 10, 100];
  // On the narrow canvas the dots are smaller and the rows taller, so the swarm has room to spread.
  const r = narrow ? 3.4 : 4.6;
  const band = narrow ? 13 : 15;
  const id = narrow ? "-n" : "";
  let svg = `<svg class="speed-svg${narrow ? " narrow" : ""}" viewBox="0 0 ${W} ${H}" role="img" aria-labelledby="speed-title${id} speed-desc${id}"><title id="speed-title${id}">Certified benchmark lanes, pandas time divided by FrankenPandas time</title><desc id="speed-desc${id}">${only1v1 ? `${bench.single_thread.lanes} lanes where both ran on one thread` : `${bench.certified_lanes} certified lanes`}, one dot each, grouped by category on a log scale. Right of the 1× line FrankenPandas is faster. Geometric mean ${fmtRatio(overall)}.</desc>`;
  // The side of the 1× line where FrankenPandas is faster, lit.
  svg += `<rect class="fast-zone" x="${x(1)}" y="${TOP - 14}" width="${W - RIGHT - x(1)}" height="${cats.length * ROW + 14}"/>`;
  for (const t of ticks) {
    svg += `<line class="tick${t === 1 ? " one" : ""}" x1="${x(t)}" x2="${x(t)}" y1="${TOP - 14}" y2="${TOP + cats.length * ROW}"/><text class="tick-l" x="${x(t)}" y="${TOP + cats.length * ROW + 18}">${t}×</text>`;
  }
  svg += `<text class="zone-l fast" x="${x(1) + 6}" y="${TOP - 2}">FrankenPandas faster →</text>`;
  svg += `<line class="gm" x1="${x(overall)}" x2="${x(overall)}" y1="${TOP - 14}" y2="${TOP + cats.length * ROW + 24}"/><text class="gm-l" x="${x(overall) + 6}" y="${TOP + cats.length * ROW + 38}">geomean ${fmtRatio(overall)}</text>`;
  cats.forEach((row, k) => {
    // Wide: the name sits left of the row. Narrow: the name sits above the dots, which fill the lower part.
    const cy = narrow ? TOP + k * ROW + ROW * 0.62 : TOP + k * ROW + ROW / 2;
    const name = `${label(row.c)}`;
    const sub = `${row.lanes.length} lanes · ${fmtRatio(row.g!)}`;
    svg += `<g class="row" data-cat="${row.c}"><line class="row-rule" x1="${LEFT}" x2="${W - RIGHT}" y1="${cy}" y2="${cy}"/>`;
    svg += narrow
      ? `<text class="cat" x="${LEFT + 2}" y="${TOP + k * ROW + 12}">${name}<tspan class="cat-g" dx="8">${sub}</tspan></text>`
      : `<text class="cat" x="12" y="${cy - 2}">${name}</text><text class="cat-g" x="12" y="${cy + 13}">${sub}</text>`;
    svg += `<line class="cat-gm" x1="${x(row.g!)}" x2="${x(row.g!)}" y1="${cy - band}" y2="${cy + band}"/>`;
    for (const p of swarm(row.lanes.map(({ l, i }) => ({ x: x(l.ratio), i })), r, band)) {
      const l = bench.lanes[p.i]!;
      svg += `<circle class="dot${l.ratio < 1 ? " loss" : ""}${l.stale ? " stale" : ""}${p.i === selected ? " on" : ""}" data-i="${p.i}" cx="${p.x.toFixed(1)}" cy="${(cy + p.y).toFixed(1)}" r="${r}"><title>${l.workload} · ${l.size} · ${l.dtype}: ${fmtRatio(l.ratio)}</title></circle>`;
    }
    svg += `</g>`;
  });
  return svg + `</svg>`;
}

/* ---------- The scorecard figure's filter and lane details ---------- */
/** The lanes the chart shows, slowest first, by their index in `bench.lanes`. */
export const shownOrder = (bench: Bench, only1v1: boolean) =>
  bench.lanes
    .map((l, i) => ({ l, i }))
    .filter(({ l }) => !only1v1 || sameThread(l))
    .sort((a, b) => a.l.ratio - b.l.ratio)
    .map(({ i }) => i);
/** A typical lane rather than an extreme, to open on: the one nearest the overall geometric mean. */
export function typicalLane(bench: Bench) {
  const order = shownOrder(bench, false);
  return order.reduce((best, i) => (Math.abs(Math.log(bench.lanes[i]!.ratio / bench.overall_geomean)) < Math.abs(Math.log(bench.lanes[best]!.ratio / bench.overall_geomean)) ? i : best), order[0]!);
}

const notes: Record<string, string> = {
  df_transpose_materialize: "Reads one column of a lazy transpose view, without building the rest of it.",
  df_transpose_full_materialize: "Builds every column of a full transpose. pandas keeps same-dtype columns in one 2-D block, so its transpose is a view; FrankenPandas stores columns separately.",
  df_transpose_full_materialize_positional: "The positional variant of the full transpose.",
};
// A median in microseconds; the unit and decimals are chosen after rounding (999.6 µs reads 1.0 ms).
function us(x: number | null) {
  if (x === null) return "–";
  if (x >= 999.5) return x >= 9950 ? `${Math.round(x / 1000)} ms` : `${(x / 1000).toFixed(1)} ms`;
  return x >= 9.995 ? `${Math.round(x)} µs` : `${x.toFixed(2)} µs`;
}
const threads = (n: number | null) => (n === null ? "an unrecorded number of threads" : `${n} thread${n === 1 ? "" : "s"}`);

/** One lane's timings, interval and threads, with steppers to the next slower and faster lane. */
export function detailHtml(bench: Bench, i: number, order: number[], inert = false) {
  const l = bench.lanes[i]!;
  const [lo, hi] = l.ci;
  const used = l.fp_threads === l.pd_threads ? `both on ${threads(l.fp_threads)}` : `FrankenPandas on ${threads(l.fp_threads)}, pandas on ${threads(l.pd_threads)}`;
  const at = order.indexOf(i);
  const stepper = (by: number, text: string, aria: string) => `<button class="chip" type="button" aria-label="${aria}" data-step="${by}"${(by < 0 ? at <= 0 : at >= order.length - 1) ? " disabled" : ""}>${text}</button>`;
  const row = (dt: string, dd: string) => `<div><dt>${dt}</dt><dd>${esc(dd)}</dd></div>`;
  return (
    `<div class="ld-step"${inert ? " inert" : ""}><span>${at + 1} of ${order.length}, slowest first</span>${stepper(-1, "← slower", "Show the next slower lane")}${stepper(1, "faster →", "Show the next faster lane")}</div>` +
    `<p class="ld-name"><code>${esc(l.workload)}</code><span>${esc(`${label(l.category)} · ${l.size} rows · ${l.dtype}`)}</span></p>` +
    `<p class="ld-ratio ${l.ratio < 1 ? "loss" : "win"}">${fmtRatio(l.ratio)}<small>${l.ratio < 1 ? "pandas is faster" : "FrankenPandas is faster"}</small></p>` +
    `<dl>${row("pandas, median", us(l.pd_us))}${row("FrankenPandas, median", us(l.fp_us))}${row("95% interval of the ratio", lo && hi ? `${fmtRatio(lo)} to ${fmtRatio(hi)}` : "–")}${row("threads", used)}${row("measured", l.measured)}</dl>` +
    (notes[l.workload] ? `<p class="ld-note">${esc(notes[l.workload]!)}</p>` : "") +
    (l.workload === "floor" && l.size === "100" ? `<p class="ld-note">At 100 rows this lane mostly measures pandas' fixed cost per call.</p>` : "")
  );
}
/** Both drawings of the chart, one shown per width (home.css). */
export const charts = (bench: Bench, only1v1: boolean, selected: number | null) => chart(bench, only1v1, false, selected) + chart(bench, only1v1, true, selected);

/**
 * The scorecard figure under its title bar as the page first shows it: the filter (inert until the
 * figure has wired it) and the legend, the chart with the typical lane selected, and its details.
 */
export function speedHtml(bench: Bench) {
  const typical = typicalLane(bench);
  const seg = segmentedHtml("Lanes shown", [{ value: "all", label: `All ${bench.certified_lanes} lanes` }, { value: "1v1", label: `Both on one thread (${bench.single_thread.lanes})` }], "all", { inert: true });
  const controls = `<div class="fig-controls">${seg}<p class="legend"><span class="lg win">a certified lane</span><span class="lg gm">category geomean</span></p></div>`;
  // A named group: aria-label is not allowed on a div with no role.
  const wrap = `<div class="chart-wrap" data-chart tabindex="0" role="group" aria-label="Benchmark chart. Use the left and right arrow keys to step through lanes from slowest to fastest, Home and End for the ends.">${charts(bench, false, typical)}</div>`;
  return `${controls}${wrap}<div class="lane-detail" data-detail aria-live="polite">${detailHtml(bench, typical, shownOrder(bench, false), true)}</div>`;
}

/* ---------- The race ---------- */
export interface RaceLane {
  workload: string;
  size: string;
  ratio: number;
  fp_us: number;
  pd_us: number;
  fp_threads: number | null;
  pd_threads: number | null;
  /** What it shows, in words a pandas user would use. */
  what: string;
}
const picks: [string, string, string][] = [
  ["groupby_min_str", "1M", `groupby on string keys, then min`],
  ["series_skew", "1M", `skew of a column`],
  ["str_len", "1M", `str.len() on a million strings`],
  ["dt_strftime", "1M", `dt.strftime() on a million dates`],
  ["loc_labels", "1M", `.loc lookups by label`],
  ["json_read_records", "1M", `read_json, records orient`],
];
/** The races, from the scorecard's lanes. */
export const raceLanes = (bench: { lanes: unknown[] }) =>
  picks
    .map(([w, s, what]) => {
      const l = (bench.lanes as RaceLane[]).find((x) => x.workload === w && x.size === s);
      return l ? { ...l, what } : null;
    })
    .filter((l): l is RaceLane => l !== null);
/** A median, in the unit that reads best. */
export const raceTime = (us: number) => (us >= 1e6 ? `${(us / 1e6).toFixed(2)} s` : us >= 1e3 ? `${(us / 1e3).toFixed(us >= 1e5 ? 0 : 1)} ms` : `${Math.round(us)} µs`);
export const raceTitleHtml = (l: RaceLane) => {
  const threads = l.fp_threads === l.pd_threads ? (l.fp_threads === 1 ? "both on one thread" : `both on ${l.fp_threads} threads`) : `FrankenPandas on ${l.fp_threads} threads, pandas on ${l.pd_threads}`;
  return `<b>${esc(l.what)}</b><span>${esc(` · ${l.size} rows · ${threads}`)}</span>`;
};
export const verdictHtml = (l: RaceLane) => `<b>${fmtRatio(l.ratio)} faster</b> FrankenPandas finished in ${raceTime(l.fp_us)}; pandas took ${raceTime(l.pd_us)}. Medians from the certified scorecard.`;

/**
 * The race as the page first shows it: the races (inert until the figure has wired them), the first
 * one's title, both bars at the start line, and the verdict's cell holding every race's verdict,
 * hidden, so it is as tall as the longest and the finish moves nothing below it.
 */
export function raceHtml(bench: { lanes: unknown[] }) {
  const lanes = raceLanes(bench);
  const chips = `<div class="chips race-chips" role="group" aria-label="Races" inert>${lanes.map((l, i) => `<button type="button" class="chip" aria-pressed="false" data-i="${i}">${esc(`${l.workload.replace(/_/g, " ")} · ${fmtRatio(l.ratio)}`)}</button>`).join("")}</div>`;
  // Each bar sits in a lane, and each clock's text in a box of its own: what a race changes every
  // frame (home.css, "05 The race").
  const track = (name: string, cls: string) => `<div class="race-row ${cls}"><span class="race-name">${name}</span><span class="race-track"><span class="race-lane"><i></i></span></span><b><span class="race-time">0 ms</span></b></div>`;
  const verdict = `<div class="race-verdict"><span role="status"></span>${lanes.map((l) => `<span aria-hidden="true">${verdictHtml(l)}</span>`).join("")}</div>`;
  return `${chips}<p class="race-title">${raceTitleHtml(lanes[0]!)}</p><div class="race-board">${track("pandas 2.2.3", "pd")}${track("FrankenPandas", "fp")}</div><div class="race-foot">${verdict}<button type="button" class="btn sm ghost" inert>Race again</button></div>`;
}
