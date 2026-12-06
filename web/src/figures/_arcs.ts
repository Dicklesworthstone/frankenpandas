// a + b as a picture: a's rows on the left, b's on the right, the answer in the middle, and an arc
// from each input row to every answer row it feeds. The arcs are the engine's own alignment plan
// (align_union gives each answer row a position in a and in b, or none), so a row with no partner
// shows as a stub into a NaN, and a repeated label fans out. With it, the rest of the align figure:
// the starting points and operations, the two editors and the ledger's witness. String functions:
// the build draws the figure from the engine's answer at build time, and the figure redraws the
// picture, the editors and the witness with the same code on every edit.
import { tableHtml, type SeriesOut } from "./_table";
import { alignPresets } from "../samples";
import { esc, ROOM_MS, segmentedHtml, statusHtml } from "./lib";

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

const cut = (s: string, n: number) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);
const f1 = (x: number) => +x.toFixed(1);

/** A value's text and font size, shrunk (then cut) to fit `room` units. */
function fit(text: string, size: number, min: number, room: number) {
  const per = 0.61;
  const s = Math.max(min, Math.min(size, room / (text.length * per)));
  const t = text.length * per * s > room ? cut(text, Math.max(2, Math.floor(room / (per * s)))) : text;
  return { t, s: f1(s) };
}

/** `fade`: the answer's values fade in (a redraw after an edit). */
export function arcs(a: Side, b: Side, rows: Row[], o: { sym?: string; dtype?: string; narrow?: boolean; id?: string; fade?: boolean } = {}) {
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
  return `<svg class="arcs${o.narrow ? " narrow" : " wide"}${o.fade ? " fade" : ""}" viewBox="0 -6 ${g.W} ${g.H + 6}" role="img" aria-label="${esc(aria)}">${defs}<g aria-hidden="true">${halos}${wires}${heads}${nodesA}${nodesB}${nodesR}${ends}</g></svg>`;
}

/* ---------- The rest of the align figure ---------- */
interface Witness {
  operation: string;
  alignment_mode: string;
  input_index_identity: { role: string; len: number; has_duplicates: boolean; fingerprint: string }[];
  output_index_identity: { len: number; has_duplicates: boolean; fingerprint: string };
  null_nan_policy: string;
  output_ordering_contract: string;
}
export interface AlignReply {
  ok: boolean;
  error?: string;
  plan: { union: string[]; left: (number | null)[]; right: (number | null)[]; duplicates: boolean };
  result: SeriesOut | { kind: "error"; text: string };
  ledger: { records: { action: string; metrics: { posterior_compatible: number } }[]; witnesses: Witness[]; cards: string[] };
}

export const OPS = [
  { value: "add", label: "a + b", sym: "+" },
  { value: "sub", label: "a − b", sym: "−" },
  { value: "mul", label: "a × b", sym: "×" },
  { value: "div", label: "a ÷ b", sym: "÷" },
] as const;
export type Op = (typeof OPS)[number]["value"];
export const MAX_ROWS = 8;

/** The request: Series::add_with_policy (or sub, mul, div), strict mode, with a ledger attached. */
export const alignRequest = (op: Op, a: Side, b: Side) => ({ op: "align", operator: op, mode: "strict", left: { name: "a", ...a }, right: { name: "b", ...b } });

/**
 * The answer's rows in the answer's order, each with the positions the plan gives it in a and b.
 * The plan lists the union as aligned; the answer may sort it (pandas sorts the union of two
 * different indexes), so rows are matched by label, and a repeated label by its occurrence.
 */
export function rowsOf(p: AlignReply["plan"], out: AlignReply["result"]): Row[] {
  const key = (labels: string[]) => {
    const seen = new Map<string, number>();
    return labels.map((l) => {
      const k = seen.get(l) ?? 0;
      seen.set(l, k + 1);
      return `${l}\u0000${k}`;
    });
  };
  const planKeys = key(p.union);
  if (out.kind !== "series") return p.union.map((label, i) => ({ label, left: p.left[i] ?? null, right: p.right[i] ?? null }));
  const at = new Map(planKeys.map((k, i) => [k, i]));
  return key(out.index).map((k, r) => {
    const i = at.get(k) ?? r;
    const c = out.values[r];
    return { label: out.index[r]!, left: p.left[i] ?? null, right: p.right[i] ?? null, value: c?.t ?? "", na: Boolean(c?.na) };
  });
}

/** The status line after an answer that took `t`. */
export function alignLine(p: AlignReply["plan"], t: string) {
  const missing = p.left.filter((x) => x === null).length + p.right.filter((x) => x === null).length;
  return `${p.union.length} aligned rows${p.duplicates ? ", repeated labels paired with every match" : ""}${missing ? `, ${missing} filled with NaN because one side lacks the label` : ""}. ${t} in this tab.`;
}

/** One Series as a table of inputs: a label and a value per row, a button to remove it, one to add. */
export function editorHtml(name: "a" | "b", side: Side) {
  const rows = side.index.map(
    (label, i) =>
      // No inputmode on the value: the decimal keypad on phones has no minus sign.
      `<tr><td><input class="lab" value="${esc(String(label))}" aria-label="${name}: label of row ${i + 1}" maxlength="12"></td><td><input class="val" value="${side.values[i] === null ? "" : esc(String(side.values[i]))}" placeholder="NaN" autocomplete="off" aria-label="${name}: value of row ${i + 1} (empty for missing)"></td><td><button type="button" class="x" aria-label="Remove row ${i + 1} from ${name}"${side.index.length <= 1 ? " disabled" : ""}>×</button></td></tr>`,
  );
  return `<p class="side-name"><code>${name}</code><span>Series · edit labels and values</span></p><table class="edit"><thead><tr><th scope="col">label</th><th scope="col">value</th><th scope="col"><span class="sr">remove</span></th></tr></thead><tbody>${rows.join("")}</tbody></table><button type="button" class="add"${side.index.length >= MAX_ROWS ? " disabled" : ""}>+ row</button>`;
}

const short = (fp: string) => fp.replace(/^sha256:/, "").slice(0, 10) + "…";
/** The ledger's witness as a receipt: what ran, both inputs' fingerprints and the answer's. */
export function ledgerHtml(l: AlignReply["ledger"]) {
  const w = l.witnesses[0];
  const rec = l.records[0];
  const row = (dt: string, dd: string) => `<div class="rc-row"><dt>${esc(dt)}</dt><dd>${dd}</dd></div>`;
  const fp = (role: string, len: number, dup: boolean, print: string) =>
    row(role, `<span class="rc-n">${len} label${len === 1 ? "" : "s"}${dup ? ", repeats" : ""}</span><code title="${esc(print)}">${esc(short(print))}</code>`);
  const head = `<p class="rc-head"><span>Witness</span><b>${esc(w ? w.operation : "none")}</b></p>`;
  if (!w) return `${head}<p class="muted">No witness was recorded.</p>`;
  const rows = [
    row("alignment", `${esc(w.alignment_mode)}, by label`),
    ...w.input_index_identity.map((x) => fp(`${x.role === "left" ? "a" : "b"} index`, x.len, x.has_duplicates, x.fingerprint)),
    fp("answer", w.output_index_identity.len, w.output_index_identity.has_duplicates, w.output_index_identity.fingerprint),
    rec ? row("decision", `<b>${esc(rec.action)}</b> · posterior ${(rec.metrics.posterior_compatible * 100).toFixed(1)}%`) : "",
  ];
  return `${head}<dl class="receipt-l">${rows.join("")}</dl>`;
}

/**
 * The figure as the page first shows it: the first starting point added, as the engine answered it
 * at build time, wide and narrow; the controls, the editors and the witness (inert until the figure
 * has wired them), and a status line holding the height of the one its first answer writes.
 */
export function alignHtml(first: AlignReply) {
  const { left: a, right: b } = alignPresets[0]!;
  const dtype = first.result.kind === "series" ? first.result.dtype : undefined;
  const rows = rowsOf(first.plan, first.result);
  const stage = `<div class="arc-stage" data-arcs>${arcs(a, b, rows, { dtype, id: "arc-w0" })}${arcs(a, b, rows, { dtype, narrow: true, id: "arc-n0" })}</div>`;
  const presets = `<div class="chips" role="group" aria-label="Starting points">${alignPresets.map((p, i) => `<button type="button" class="chip" aria-pressed="${i === 0}" data-i="${i}">${esc(p.label)}</button>`).join("")}</div>`;
  const controls = `<div class="fig-controls align-controls" inert>${presets}${segmentedHtml("Operation", OPS.map((o) => ({ value: o.value, label: o.label })), "add")}</div>`;
  const refusal = first.result.kind === "series" ? "" : tableHtml(first.result);
  const grid = `<div class="align-grid"><div class="side" data-side="a" inert>${editorHtml("a", a)}</div><div class="side" data-side="b" inert>${editorHtml("b", b)}</div><div class="ledger">${ledgerHtml(first.ledger)}</div></div>`;
  return `${stage}${controls}${statusHtml(alignLine(first.plan, ROOM_MS))}<div class="arc-error">${refusal}</div>${grid}`;
}
