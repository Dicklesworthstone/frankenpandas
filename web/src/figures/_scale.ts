// The million-row figure's markup: the controls, four counters, one row per operation and the answer
// to the first. String functions, so the build draws the figure with every box the finished run will
// fill (the run's own words and answer in place, kept hidden until the run in this tab ends, since
// the engine builds the same rows from a fixed seed every time), and the figure fills it with the
// same code. A phone starts with half a million rows, so the build draws both starts and the page's
// CSS shows the one for its width (.sc-ph under 700px, .sc-dt from 700px).
import { tableHtml, type Out } from "./_table";
import { esc, ms, ROOM_S, segmentedHtml } from "./lib";

export interface Step {
  code: string;
  what: string;
  ms: number;
  rows: number;
}
export interface Scale {
  rows: number;
  build_ms: number;
  steps: Step[];
  missing_prices: { value?: { t: string } } | null;
  by_region: Out | null;
}

export const sizes = [
  { value: "100000", label: "100k rows" },
  { value: "500000", label: "500k" },
  { value: "1000000", label: "1M" },
  { value: "2000000", label: "2M" },
] as const;
export type Size = (typeof sizes)[number]["value"];
/** Where a phone's start (half a million rows) ends: the CSS's 700px. */
export const PHONE = "(width < 700px)";
export const startSize = (phone: boolean): Size => (phone ? "500000" : "1000000");
export const scaleRequest = (rows: number) => ({ op: "scale", rows });

const n = (x: number) => x.toLocaleString("en-US");
export const runLabel = (rows: number) => `Run on ${n(rows)} rows`;
/** The status line after a run of `d` that took `t`. */
export const scaleLine = (rows: number, steps: number, t: string) => `${n(rows)} rows and ${steps} operations in ${t}, in a worker in this tab. Nothing left your machine.`;

/** The four counters, from a finished run, or waiting ("–") for one. */
export function sumHtml(d: Scale | null, steps = d?.steps.length ?? 7) {
  const cell = (b: string, label: string) => `<div><b>${esc(b)}</b><span>${esc(label)}</span></div>`;
  if (!d) return cell("–", "rows, built in the engine") + cell("–", "to build them") + cell("–", `for all ${steps} operations`) + cell("–", "rows grouped a second");
  const total = d.steps.reduce((a, s) => a + s.ms, 0);
  return (
    cell(n(d.rows), "rows, built in the engine") +
    cell(ms(d.build_ms), "to build them") +
    cell(ms(total), `for all ${d.steps.length} operations`) +
    cell(`${n(Math.round((d.rows / (d.steps[0]!.ms / 1000) / 1e6) * 10) / 10)}M`, "rows grouped a second")
  );
}

/** What a step did, and what came out. */
const said = (d: Scale, s: Step) => `${s.what} · ${s.code.includes("isna") ? `${n(Number(d.missing_prices?.value?.t ?? 0))} missing prices found` : `${n(s.rows)} row${s.rows === 1 ? "" : "s"} out`}`;
/** One row per operation, timed, its bar scaled to the slowest. */
export function stepsHtml(d: Scale) {
  const max = Math.max(...d.steps.map((s) => s.ms));
  return d.steps
    .map((s) => `<li class="sc-step"><code>${esc(s.code)}</code><span class="sc-bar"><i style="--w:${Math.max(0.012, s.ms / max).toFixed(3)}"></i></span><b>${esc(ms(s.ms))}</b><small>${esc(said(d, s))}</small></li>`)
    .join("");
}
const answerLabel = (rows: number) => `The answer to the first line, from all ${n(rows)} rows`;
const answer = (d: Scale) => `<div>${d.by_region ? tableHtml(d.by_region, { maxRows: 8, label: "Sum by region" }) : ""}</div>`;
/** The answer to the first line, once a run has finished. */
export const tableAnswerHtml = (d: Scale) => `<p class="sc-l">${esc(answerLabel(d.rows))}</p>${answer(d)}`;

/**
 * The figure before its first run: the controls (inert until the figure has wired them), the
 * counters waiting, each operation with its row's words in place but hidden, and the answer's box
 * holding the answer, hidden, under a note that it appears when the run finishes. `phone` and
 * `desk` are the engine's runs at build time for the two starts.
 */
export function scaleHtml(phone: Scale, desk: Scale) {
  const both = (cls: string, f: (d: Scale) => string, tag = "span") => `<${tag} class="sc-ph${cls}">${f(phone)}</${tag}><${tag} class="sc-dt${cls}">${f(desk)}</${tag}>`;
  const seg = (d: Scale, cls: string) => segmentedHtml("Rows", [...sizes], String(d.rows), { cls });
  const controls = `<div class="fig-controls sc-controls" inert>${seg(phone, "sc-ph")}${seg(desk, "sc-dt")}<button type="button" class="btn go">${both("", (d) => esc(runLabel(d.rows)))}</button></div>`;
  const steps = desk.steps.map((s, i) => `<li class="sc-step idle"><code>${esc(s.code)}</code><span class="sc-bar"><i></i></span><b>–</b><small>${both("", (d) => esc(said(d, d.steps[i]!)))}</small></li>`).join("");
  const table = `<div class="sc-table"><p class="sc-l">${both("", (d) => esc(answerLabel(d.rows)))}</p><div class="sc-hold">${both("", answer, "div")}<p class="muted sc-wait">Appears when the run finishes.</p></div></div>`;
  // A run can take seconds on a phone.
  const room = (d: Scale) => esc(scaleLine(d.rows, d.steps.length, ROOM_S));
  return `${controls}<div class="sc-sum">${sumHtml(null, desk.steps.length)}</div><div class="sc-body"><ol class="sc-steps" aria-label="Operations and their times">${steps}</ol>${table}</div><p class="status" role="status" data-room="${room(desk)}" data-room-ph="${room(phone)}"></p>`;
}
