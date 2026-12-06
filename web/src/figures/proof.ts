// Replays conformance packets from crates/fp-conformance/fixtures/packets in the browser: the
// inputs, pandas' recorded answer, FrankenPandas' answer computed now, and each check.
import { call } from "../client/engine";
import { tableHtml, type Cell, type Out } from "./_table";
import { h, latest, ms, status } from "./lib";

declare const FP_PACKETS: string;
/** The pandas version the packets were recorded on (fixture_provenance, read at build time). */
declare const FP_PANDAS: string;

interface Tagged {
  kind: string;
  value: unknown;
}
interface Packet {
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
interface Reply {
  match: boolean;
  actual: Out;
  expected: Out;
  checks: { check: string; ok: boolean; detail: string }[];
}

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

export default async function proof(el: HTMLElement) {
  const packets: Packet[] = await fetch(FP_PACKETS).then((r) => {
    if (!r.ok) throw Error(`could not fetch the packets (${r.status})`);
    return r.json();
  });
  const ops = [...new Set(packets.map((p) => p.operation))];
  let index = Math.max(0, packets.findIndex((p) => p.case_id === "dataframe_merge_column_inner_duplicates_strict"));

  const select = h("select", { class: "pick", "aria-label": "Packet to replay" });
  for (const op of ops) {
    const group = h("optgroup", { label: `${op} (${packets.filter((p) => p.operation === op).length})` });
    packets.forEach((p, i) => p.operation === op && group.append(h("option", { value: String(i) }, p.case_id)));
    select.append(group);
  }
  const prev = h("button", { type: "button", class: "btn sm ghost", "aria-label": "Previous packet" }, "←");
  const next = h("button", { type: "button", class: "btn sm ghost", "aria-label": "Next packet" }, "→");
  const all = h("button", { type: "button", class: "btn sm go" }, `Replay all ${packets.length}`);
  const head = h("div", { class: "pk-head" });
  const inputs = h("div", { class: "pk-inputs" });
  // The status line announces each replay; the tables are not a live region.
  const compare = h("div", { class: "pk-compare" });
  const checks = h("ul", { class: "checks" });
  const line = h("p", { class: "status", role: "status" });
  // The board the build drew at the top of the figure (one square per packet, in place from the
  // first paint), or one made here.
  const board = el.querySelector<HTMLElement>("[data-board]") ?? h("div", { class: "board" }, h("p", { class: "board-n" }, h("b", { "data-ok": "" }, "0"), h("span", {}, `of ${packets.length} packets match pandas`)), h("div", { class: "squares" }), h("p", { class: "board-l", "data-tally": "" }));
  const okCount = board.querySelector<HTMLElement>("[data-ok]")!;
  const tally = board.querySelector<HTMLElement>("[data-tally]")!;
  const grid = board.querySelector<HTMLElement>(".squares")!;

  if (!board.isConnected) el.append(board);
  el.append(h("div", { class: "fig-controls pk-controls" }, prev, select, next, all), head, inputs, compare, checks, line);

  // One replay at a time, so a fast run of → presses ends on the packet last chosen.
  const show = latest(async (i: number) => {
    index = (i + packets.length) % packets.length;
    select.value = String(index);
    const p = packets[index]!;
    head.replaceChildren(
      h("p", { class: "pk-id" }, h("code", {}, p.packet_id), h("span", { class: `mode ${p.mode}` }, p.mode), h("code", { class: "op" }, p.operation)),
      options(p).length ? h("p", { class: "pk-opts" }, ...options(p).map((o) => h("code", {}, o))) : "",
    );
    const ins: [string, Out][] = [];
    if (p.left) ins.push([p.operation.startsWith("series_") && p.right ? "left" : "input", seriesOut(p.left)]);
    if (p.right) ins.push(["right", seriesOut(p.right)]);
    if (p.frame) ins.push([p.frame_right ? "left frame" : "input frame", frameOut(p.frame)]);
    if (p.frame_right) ins.push(["right frame", frameOut(p.frame_right)]);
    inputs.innerHTML = ins.map(([name, out]) => `<div class="pk-in"><p class="pk-label">${name}</p>${tableHtml(out, { caption: name })}</div>`).join("");
    status(line, "Replaying…", "wait");
    let reply;
    try {
      reply = await call<Reply>("core", { op: "replay", packet: p });
    } catch (e) {
      compare.replaceChildren();
      checks.replaceChildren();
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
      return;
    }
    if (!reply.ok) {
      compare.innerHTML = tableHtml({ kind: "error", text: reply.error ?? "error" });
      checks.replaceChildren();
      status(line, "The page could not replay this packet.", "err");
      return;
    }
    const d = reply.data;
    const unordered = d.expected.kind === "frame" && (d.expected as { order_recorded?: boolean }).order_recorded === false;
    // Packets do not record dtypes; a blank line under each header keeps both tables' rows level.
    if (d.expected.kind === "frame" && !d.expected.dtypes) d.expected.dtypes = d.expected.columns.map(() => " ");
    if (d.expected.kind === "series" && !d.expected.dtype && d.actual.kind === "series") d.expected.dtype = " ";
    // An error packet records a fragment of pandas' message, not the whole of it.
    const pandasLabel = d.expected.kind === "error" ? `pandas ${FP_PANDAS} raised an error containing` : `pandas ${FP_PANDAS}, recorded`;
    const caption = unordered ? "pandas · this packet records the column names, not their order" : "pandas";
    compare.innerHTML = `<div class="pk-side"><p class="pk-label pandas">${pandasLabel}</p>${tableHtml(d.expected, { caption })}</div><div class="pk-side"><p class="pk-label fp">FrankenPandas, just now</p>${tableHtml(d.actual, { caption: "FrankenPandas" })}</div>`;
    checks.replaceChildren(...d.checks.map((c) => h("li", { class: c.ok ? "ok" : "bad" }, h("b", {}, c.ok ? "✓" : "✗"), ` ${c.check} `, h("span", {}, c.detail))));
    status(line, d.match ? `Matches pandas. Replayed in ${ms(reply.ms)}, in this tab.` : `Differs from pandas. Replayed in ${ms(reply.ms)}.`, d.match ? "ok" : "err");
  });

  // The packet last asked for, ahead of the one shown while a replay is in flight, so three quick
  // presses of → move three packets.
  let wanted = index;
  const open = (i: number) => {
    wanted = (i + packets.length) % packets.length;
    void show(wanted);
  };
  select.addEventListener("change", () => open(Number(select.value)));
  prev.addEventListener("click", () => open(wanted - 1));
  next.addEventListener("click", () => open(wanted + 1));

  // aria-disabled rather than disabled while it runs, so keyboard focus stays on the button.
  let replaying = false;
  let replayed = false;
  all.addEventListener("click", async () => {
    if (replaying) return;
    replaying = true;
    replayed = true;
    all.setAttribute("aria-disabled", "true");
    // Buttons in place of the drawn squares, the same size, so nothing moves.
    const squares = packets.map((p, i) => h("button", { type: "button", class: "sq", title: p.case_id, "aria-label": `${p.case_id}: pending`, onclick: () => open(i) }));
    grid.removeAttribute("aria-hidden");
    grid.setAttribute("role", "group");
    grid.setAttribute("aria-label", "Packets, one square each");
    grid.replaceChildren(...squares);
    let ok = 0;
    let total = 0;
    okCount.textContent = "0";
    const t0 = performance.now();
    for (let i = 0; i < packets.length; i++) {
      const reply = await call<Reply>("core", { op: "replay", packet: packets[i] }).catch(() => null);
      const pass = Boolean(reply?.ok && reply.data.match);
      ok += pass ? 1 : 0;
      total++;
      squares[i]!.classList.add(pass ? "ok" : "bad");
      squares[i]!.setAttribute("aria-label", `${packets[i]!.case_id}: ${pass ? "matches pandas" : "differs"}`);
      okCount.textContent = String(ok);
      tally.textContent = `Replaying… ${total} of ${packets.length}`;
      if (i % 6 === 5) await new Promise((r) => requestAnimationFrame(r));
    }
    board.classList.add("done");
    tally.textContent = `Replayed in ${ms(performance.now() - t0)} in this tab. Press a square to open its packet.`;
    // The tally updates 91 times, so it is not a live region; the outcome goes to the status line.
    status(line, `Replayed all ${packets.length} packets: ${ok} match pandas.`, ok === packets.length ? "ok" : "err");
    all.removeAttribute("aria-disabled");
    replaying = false;
  });

  await show(index);
  // When the figure comes into view, every packet replays once by itself, filling the board.
  const seen = new IntersectionObserver(
    (entries) => {
      if (entries.some((e) => e.isIntersecting)) {
        seen.disconnect();
        if (!replaying && !replayed) all.click();
      }
    },
    { threshold: 0.35 },
  );
  seen.observe(el);
}
