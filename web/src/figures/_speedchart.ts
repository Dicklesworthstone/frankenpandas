// The scorecard as one picture: every certified lane is a dot on a log axis of pandas time ÷
// FrankenPandas time, one row per category. Pure string output, so the build can draw it into the
// page and the figure can redraw it in the browser.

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

export function chart(bench: Bench, only1v1: boolean, narrow = false): string {
  const g = narrow ? NARROW : WIDE;
  const { W, LEFT, RIGHT, TOP, ROW } = g;
  const x = xOf(g);
  const { cats, overall } = rows(bench, only1v1);
  const H = TOP + cats.length * ROW + 46;
  const ticks = [0.01, 0.1, 1, 10, 100];
  // On the narrow canvas the dots are smaller and the rows taller, so the swarm has room to spread.
  const r = narrow ? 3.4 : 4.6;
  const band = narrow ? 13 : 15;
  let svg = `<svg class="speed-svg${narrow ? " narrow" : ""}" viewBox="0 0 ${W} ${H}" role="img" aria-labelledby="speed-title speed-desc"><title id="speed-title">Certified benchmark lanes, pandas time divided by FrankenPandas time</title><desc id="speed-desc">${only1v1 ? `${bench.single_thread.lanes} lanes where both ran on one thread` : `${bench.certified_lanes} certified lanes`}, one dot each, grouped by category on a log scale. Right of the 1× line FrankenPandas is faster. Geometric mean ${fmtRatio(overall)}.</desc>`;
  svg += `<rect class="slow-zone" x="${LEFT}" y="${TOP - 14}" width="${x(1) - LEFT}" height="${cats.length * ROW + 14}"/>`;
  for (const t of ticks) {
    svg += `<line class="tick${t === 1 ? " one" : ""}" x1="${x(t)}" x2="${x(t)}" y1="${TOP - 14}" y2="${TOP + cats.length * ROW}"/><text class="tick-l" x="${x(t)}" y="${TOP + cats.length * ROW + 18}">${t}×</text>`;
  }
  svg += `<text class="zone-l slow" x="${x(1) - 6}" y="${TOP - 2}">${narrow ? "pandas" : "pandas faster"}</text><text class="zone-l fast" x="${x(1) + 6}" y="${TOP - 2}">FrankenPandas faster</text>`;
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
      svg += `<circle class="dot${l.ratio < 1 ? " loss" : ""}${l.stale ? " stale" : ""}" data-i="${p.i}" cx="${p.x.toFixed(1)}" cy="${(cy + p.y).toFixed(1)}" r="${r}"><title>${l.workload} · ${l.size} · ${l.dtype}: ${fmtRatio(l.ratio)}</title></circle>`;
    }
    svg += `</g>`;
  });
  return svg + `</svg>`;
}
