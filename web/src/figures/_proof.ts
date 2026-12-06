// The proof figure's markup: the replay board, the packet picker, and one packet replayed (its
// inputs, pandas' recorded answer, FrankenPandas' answer, each check). String functions, so the build
// draws the figure with its first packet replayed by the engine at build time, and the figure draws
// every later packet with the same code.
import { tableHtml, type Cell, type Out } from "./_table";
import { esc, ROOM_MS, ROOM_S, statusHtml } from "./lib";

interface Tagged {
  kind: string;
  value: unknown;
}
export interface Packet {
  packet_id: string;
  case_id: string;
  mode: string;
  operation: string;
  left?: { name: string; index: Tagged[]; values: Tagged[] };
  right?: { name: string; index: Tagged[]; values: Tagged[] };
  frame?: { index: Tagged[]; columns: Record<string, Tagged[]>; column_order?: string[] };
  frame_right?: { index: Tagged[]; columns: Record<string, Tagged[]>; column_order?: string[] };
  [k: string]: unknown;
}
export interface Replay {
  match: boolean;
  actual: Out;
  expected: Out;
  checks: { check: string; ok: boolean; detail: string }[];
}

/** The packet the figure opens on, and the request that replays one. */
export const startIndex = (packets: Packet[]) => Math.max(0, packets.findIndex((p) => p.case_id === "dataframe_merge_column_inner_duplicates_strict"));
export const replayRequest = (packet: Packet) => ({ op: "replay", packet });

/** A tagged scalar from a packet, printed the way the engine prints one. */
function cell(t: Tagged): Cell {
  if (t.kind === "null") return { t: t.value === "na_t" ? "NaT" : t.value === "na_n" ? "NaN" : "None", na: true, k: "null" };
  if (t.kind === "float64") {
    const v = Number(t.value);
    return { t: Number.isInteger(v) ? v.toFixed(1) : String(v), na: false, k: "float64" };
  }
  if (t.kind === "bool") return { t: t.value ? "True" : "False", na: false, k: "bool" };
  return { t: typeof t.value === "object" ? JSON.stringify(t.value) : String(t.value), na: false, k: t.kind };
}
const labelText = (t: Tagged) => cell(t).t;

function seriesOut(s: NonNullable<Packet["left"]>): Out {
  return { kind: "series", name: s.name, index: s.index.map(labelText), values: s.values.map(cell) };
}
// The harness's column order: `column_order` first, then the rest in document order. (No packet
// the page replays has an integer-like column name, which a JS object would move to the front.)
function frameOut(f: NonNullable<Packet["frame"]>): Out {
  const pinned = f.column_order ?? [];
  const cols = [...pinned, ...Object.keys(f.columns).filter((c) => !pinned.includes(c))];
  return { kind: "frame", index: f.index.map(labelText), columns: cols, cells: f.index.map((_, r) => cols.map((c) => (f.columns[c]?.[r] ? cell(f.columns[c]![r]!) : null))) };
}

/** A packet option's value as Python would print it. */
function pyValue(v: unknown): string {
  if (typeof v === "boolean") return v ? "True" : "False";
  if (typeof v === "string") return `'${v.replaceAll("\\", "\\\\").replaceAll("'", "\\'")}'`;
  if (v && typeof v === "object" && "kind" in v) {
    const t = v as Tagged;
    return t.kind === "utf8" ? pyValue(String(t.value)) : cell(t).t;
  }
  return String(v);
}

/** The packet's options other than its inputs, as `key=value` text. */
function options(p: Packet) {
  const skip = new Set(["packet_id", "case_id", "mode", "operation", "left", "right", "frame", "frame_right", "expected_series", "expected_frame", "expected_error_contains"]);
  return Object.entries(p)
    .filter(([k, v]) => !skip.has(k) && v !== null && v !== undefined)
    .map(([k, v]) => `${k}=${pyValue(v)}`);
}

/** The board at the top of the figure: the count, set large, and one square per packet. */
export const boardHtml = (n: number) =>
  `<div class="board" data-board><p class="board-n"><b data-ok>0</b><span>of ${n} packets<br>match pandas</span></p><div class="squares" aria-hidden="true">${`<span class="sq"></span>`.repeat(n)}</div><p class="board-l" data-tally data-room="${esc(replayedAll(ROOM_S))}">Every packet replays once when this comes into view.</p></div>`;
/** The board's line once every packet has replayed, in `t`. */
export const replayedAll = (t: string) => `Replayed in ${t} in this tab. Press a square to open its packet.`;

/** The packet's id, mode, operation and options. */
export function headHtml(p: Packet) {
  const opts = options(p);
  return `<p class="pk-id"><code>${esc(p.packet_id)}</code><span class="mode ${esc(p.mode)}">${esc(p.mode)}</span><code class="op">${esc(p.operation)}</code></p>${opts.length ? `<p class="pk-opts">${opts.map((o) => `<code>${esc(o)}</code>`).join("")}</p>` : ""}`;
}
/** The packet's inputs, as tables. */
export function inputsHtml(p: Packet) {
  const ins: [string, Out][] = [];
  if (p.left) ins.push([p.operation.startsWith("series_") && p.right ? "left" : "input", seriesOut(p.left)]);
  if (p.right) ins.push(["right", seriesOut(p.right)]);
  if (p.frame) ins.push([p.frame_right ? "left frame" : "input frame", frameOut(p.frame)]);
  if (p.frame_right) ins.push(["right frame", frameOut(p.frame_right)]);
  return ins.map(([name, out]) => `<div class="pk-in"><p class="pk-label">${name}</p>${tableHtml(out, { caption: name })}</div>`).join("");
}
/** pandas' recorded answer beside FrankenPandas' own. */
export function compareHtml(d: Replay, pandas: string) {
  const expected = { ...d.expected } as Out;
  const unordered = expected.kind === "frame" && (expected as { order_recorded?: boolean }).order_recorded === false;
  // Packets do not record dtypes; a blank line under each header (a no-break space, which holds the
  // line) keeps both tables' rows level.
  if (expected.kind === "frame" && !expected.dtypes) expected.dtypes = expected.columns.map(() => " ");
  if (expected.kind === "series" && !expected.dtype && d.actual.kind === "series") expected.dtype = " ";
  // An error packet records a fragment of pandas' message, not the whole of it.
  const pandasLabel = expected.kind === "error" ? `pandas ${pandas} raised an error containing` : `pandas ${pandas}, recorded`;
  const caption = unordered ? "pandas · this packet records the column names, not their order" : "pandas";
  return `<div class="pk-side"><p class="pk-label pandas">${esc(pandasLabel)}</p>${tableHtml(expected, { caption })}</div><div class="pk-side"><p class="pk-label fp">FrankenPandas, just now</p>${tableHtml(d.actual, { caption: "FrankenPandas" })}</div>`;
}
export const checksHtml = (d: Replay) => d.checks.map((c) => `<li class="${c.ok ? "ok" : "bad"}"><b>${c.ok ? "✓" : "✗"}</b> ${esc(c.check)} <span>${esc(c.detail)}</span></li>`).join("");
/** The status line after a replay that took `t`. */
export const replayLine = (match: boolean, t: string) => (match ? `Matches pandas. Replayed in ${t}, in this tab.` : `Differs from pandas. Replayed in ${t}.`);

/** The picker's packets, grouped by operation, with packet `index` chosen. */
export function optionsHtml(packets: Packet[], index: number) {
  const ops = [...new Set(packets.map((p) => p.operation))];
  return ops
    .map((op) => {
      const opts = packets.map((p, i) => (p.operation === op ? `<option value="${i}"${i === index ? " selected" : ""}>${esc(p.case_id)}</option>` : "")).join("");
      return `<optgroup label="${esc(`${op} (${packets.filter((p) => p.operation === op).length})`)}">${opts}</optgroup>`;
    })
    .join("");
}

/**
 * Everything under the board as the page first shows it: the picker (inert until the figure has
 * wired it, and holding only the packet shown, since its size is set by the page's CSS, not by its
 * options), the first packet and its replay, from the engine at build time.
 */
export function proofHtml(packets: Packet[], first: Replay, pandas: string) {
  const index = startIndex(packets);
  const shown = `<option value="${index}" selected>${esc(packets[index]!.case_id)}</option>`;
  const controls = `<div class="fig-controls pk-controls" inert><button type="button" class="btn sm ghost" aria-label="Previous packet">←</button><select class="pick" aria-label="Packet to replay">${shown}</select><button type="button" class="btn sm ghost" aria-label="Next packet">→</button><button type="button" class="btn sm go">Replay all ${packets.length}</button></div>`;
  const p = packets[index]!;
  return `${controls}<div class="pk-head">${headHtml(p)}</div><div class="pk-inputs">${inputsHtml(p)}</div><div class="pk-compare">${compareHtml(first, pandas)}</div><ul class="checks">${checksHtml(first)}</ul>${statusHtml(replayLine(first.match, ROOM_MS))}`;
}
