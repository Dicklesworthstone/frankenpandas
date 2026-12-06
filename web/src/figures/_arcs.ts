// a + b as a picture: a's rows on the left, b's on the right, the answer in the middle, and an arc
// from each input row to every answer row it feeds. The arcs are the engine's own alignment plan
// (align_union gives each answer row a position in a and in b, or none), so a row with no partner
// shows as a stub into a NaN, and a repeated label fans out. A string function: the build draws the
// two inputs into the page, and the figure redraws the whole picture on every edit.

export type Label = string | number;
export interface Side {
  index: Label[];
  values: (number | null)[];
}
/** One row of the answer: its label, the positions it reads in a and in b, and its value once computed. */
export interface Row {
  label: string;
  left: number | null;
  right: number | null;
  value?: string;
  na?: boolean;
}

interface Geo {
  W: number;
  H: number;
  top: number;
  side: number;
  mid: number;
  label: number;
  value: number;
  big: number;
  cut: number;
  min: number;
}
// Wide for tablets and up; narrow for phones, a smaller canvas so the text stays legible when it is
// scaled to the screen.
const WIDE: Geo = { W: 1000, H: 340, top: 66, side: 210, mid: 250, label: 17, value: 19, big: 24, cut: 10, min: 15 };
const NARROW: Geo = { W: 330, H: 300, top: 58, side: 86, mid: 108, label: 13, value: 14, big: 16, cut: 4, min: 12 };

const esc = (s: string) => s.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
const cut = (s: string, n: number) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);
const f1 = (x: number) => +x.toFixed(1);

/** A value's text and font size, shrunk (then cut) to fit `room` units. */
function fit(text: string, size: number, min: number, room: number) {
  const per = 0.61;
  const s = Math.max(min, Math.min(size, room / (text.length * per)));
  const t = text.length * per * s > room ? cut(text, Math.max(2, Math.floor(room / (per * s)))) : text;
  return { t, s: f1(s) };
}

export function arcs(a: Side, b: Side, rows: Row[], o: { sym?: string; dtype?: string; narrow?: boolean; id?: string } = {}) {
  const g = o.narrow ? NARROW : WIDE;
  const id = o.id ?? (o.narrow ? "arc-n" : "arc-w");
  const sym = o.sym ?? "+";
  const n = Math.max(a.index.length, b.index.length, rows.length, 3);
  const pitch = Math.min(o.narrow ? 54 : 60, (g.H - g.top - 10) / n);
  const nh = Math.max(16, Math.min(44, pitch - 10));
  // The picture sits in the middle of its fixed canvas, and each column is centred on the tallest.
  const oy = Math.max(0, (g.H - g.top - 10 - n * pitch) / 2);
  const y = (i: number, len: number) => g.top + oy + ((n - len) * pitch) / 2 + pitch * (i + 0.5);
  const ax = 0;
  const mx = (g.W - g.mid) / 2;
  const bx = g.W - g.side;
  const pad = o.narrow ? 8 : 14;

  const node = (x: number, w: number, cy: number, label: string, value: string, cls: string, big: number, na: boolean) => {
    const l = esc(cut(label, g.cut));
    const room = w - pad * 2 - l.length * g.label * 0.61 - 8;
    const v = fit(value, big, g.min, room);
    return `<g class="an ${cls}${na ? " na" : ""}"><rect x="${f1(x)}" y="${f1(cy - nh / 2)}" width="${w}" height="${f1(nh)}" rx="${o.narrow ? 9 : 12}"/><text class="an-l" x="${f1(x + pad)}" y="${f1(cy)}" font-size="${g.label}">${l}</text><text class="an-v" x="${f1(x + w - pad)}" y="${f1(cy)}" font-size="${v.s}">${esc(v.t)}</text></g>`;
  };
  const val = (v: number | null) => (v === null || Number.isNaN(v) ? "NaN" : String(v));

  let defs = `<defs><linearGradient id="${id}-a" gradientUnits="userSpaceOnUse" x1="${ax + g.side}" x2="${mx}" y1="0" y2="0"><stop offset="0" stop-color="#6cc8ff"/><stop offset="1" stop-color="#b8f442"/></linearGradient><linearGradient id="${id}-b" gradientUnits="userSpaceOnUse" x1="${bx}" x2="${mx + g.mid}" y1="0" y2="0"><stop offset="0" stop-color="#a993ff"/><stop offset="1" stop-color="#b8f442"/></linearGradient><radialGradient id="${id}-h"><stop offset="0" stop-color="#b8f442" stop-opacity="0.26"/><stop offset="1" stop-color="#b8f442" stop-opacity="0"/></radialGradient></defs>`;
  let wires = "";
  let ends = "";
  let halos = "";
  const curve = (x1: number, y1: number, x2: number, y2: number) => {
    const c = (x1 + x2) / 2;
    return `M${f1(x1)} ${f1(y1)}C${f1(c)} ${f1(y1)} ${f1(c)} ${f1(y2)} ${f1(x2)} ${f1(y2)}`;
  };
  const stub = o.narrow ? 16 : 44;
  rows.forEach((r, i) => {
    const yr = y(i, rows.length);
    if (r.left !== null && r.left < a.index.length) {
      const d = curve(ax + g.side, y(r.left, a.index.length), mx, yr);
      wires += `<path class="arc-glow" d="${d}" stroke="url(#${id}-a)"/><path class="arc" d="${d}" stroke="url(#${id}-a)"/>`;
      ends += `<circle class="arc-end a" cx="${ax + g.side}" cy="${f1(y(r.left, a.index.length))}" r="3.5"/>`;
    } else {
      wires += `<path class="arc-miss" d="M${f1(mx)} ${f1(yr)}h-${stub}"/>`;
      ends += `<circle class="arc-none" cx="${f1(mx - stub)}" cy="${f1(yr)}" r="4"/>`;
    }
    if (r.right !== null && r.right < b.index.length) {
      const d = curve(bx, y(r.right, b.index.length), mx + g.mid, yr);
      wires += `<path class="arc-glow" d="${d}" stroke="url(#${id}-b)"/><path class="arc" d="${d}" stroke="url(#${id}-b)"/>`;
      ends += `<circle class="arc-end b" cx="${bx}" cy="${f1(y(r.right, b.index.length))}" r="3.5"/>`;
    } else {
      wires += `<path class="arc-miss" d="M${f1(mx + g.mid)} ${f1(yr)}h${stub}"/>`;
      ends += `<circle class="arc-none" cx="${f1(mx + g.mid + stub)}" cy="${f1(yr)}" r="4"/>`;
    }
    if (r.value !== undefined && !r.na) halos += `<ellipse cx="${f1(mx + g.mid / 2)}" cy="${f1(yr)}" rx="${f1(g.mid * 0.72)}" ry="${f1(nh * 1.15)}" fill="url(#${id}-h)"/>`;
  });

  const nodesA = a.index.map((l, i) => node(ax, g.side, y(i, a.index.length), String(l), val(a.values[i] ?? null), "an-a", g.value, a.values[i] === null)).join("");
  const nodesB = b.index.map((l, i) => node(bx, g.side, y(i, b.index.length), String(l), val(b.values[i] ?? null), "an-b", g.value, b.values[i] === null)).join("");
  const nodesR = rows.map((r, i) => node(mx, g.mid, y(i, rows.length), r.label, r.value ?? "…", `an-r${r.value === undefined ? " wait" : ""}`, g.big, Boolean(r.na))).join("");

  // The headings sit on an alphabetic baseline (WebKit raises a smaller tspan on a central one).
  const hy = g.top + oy - (o.narrow ? 24 : 27);
  const heads =
    `<text class="ah ah-a" x="${ax + 2}" y="${hy}">a</text>` +
    `<text class="ah ah-r" x="${f1(g.W / 2)}" y="${hy}" text-anchor="middle">a ${esc(sym)} b${o.dtype ? `<tspan class="ah-d" dx="10">${esc(o.dtype)}</tspan>` : ""}</text>` +
    `<text class="ah ah-b" x="${g.W - 2}" y="${hy}" text-anchor="end">b</text>`;

  const said = (s: Side) => s.index.map((l, i) => `${l} ${val(s.values[i] ?? null)}`).join(", ");
  const answer = rows.length && rows.every((r) => r.value !== undefined) ? `a ${sym} b: ${rows.map((r) => `${r.label} ${r.value}`).join(", ")}.` : "The answer appears when FrankenPandas has aligned them.";
  const aria = `Series a (${said(a)}) and Series b (${said(b)}), paired by label. ${answer}`;
  return `<svg class="arcs${o.narrow ? " narrow" : " wide"}" viewBox="0 -6 ${g.W} ${g.H + 6}" role="img" aria-label="${esc(aria)}">${defs}<g aria-hidden="true">${halos}${wires}${heads}${nodesA}${nodesB}${nodesR}${ends}</g></svg>`;
}

/**
 * The picture as the page first shows it, wide and narrow: both inputs, and when neither repeats a
 * label, the pairing by label (the union sorted when the two indexes differ, as pandas does), with
 * the answer's values waiting for the engine. The engine's reply redraws it with the same rows, so
 * only the values change.
 */
export function arcStage(a: Side, b: Side) {
  const A = a.index.map(String);
  const B = b.index.map(String);
  let rows: Row[] = [];
  if (new Set(A).size === A.length && new Set(B).size === B.length) {
    const same = A.length === B.length && A.every((l, i) => l === B[i]);
    const union = same ? A : [...new Set([...A, ...B])].sort();
    const pos = (xs: string[], l: string) => (xs.includes(l) ? xs.indexOf(l) : null);
    rows = union.map((label) => ({ label, left: pos(A, label), right: pos(B, label) }));
  }
  return `<div class="arc-stage" data-arcs>${arcs(a, b, rows, { id: "arc-w0" })}${arcs(a, b, rows, { narrow: true, id: "arc-n0" })}</div>`;
}
