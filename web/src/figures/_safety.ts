// fp-runtime's admission rule as markup: the evidence and its arithmetic, the expected loss of each
// action against the posterior, and the decision with the record fp-runtime wrote. String
// functions, so the build draws the figure in its first state (with the record the engine wrote for
// it at build time) and the figure redraws it with the same code on every change.
import { esc, segmentedHtml, statusHtml } from "./lib";

interface Term {
  name: string;
  c: number;
  i: number;
}
interface Loss {
  allow: [number, number];
  reject: [number, number];
  repair: [number, number];
}
// From crates/fp-runtime/src/lib.rs.
const UNKNOWN = {
  prior: 0.25,
  loss: { allow: [0, 100], reject: [6, 0.5], repair: [2, 3] } as Loss,
  terms: [
    { name: "compatibility_allowlist_miss", c: -3.5, i: -0.2 },
    { name: "unknown_protocol_field", c: -2.0, i: -0.1 },
  ] as Term[],
};
const JOIN = {
  prior: 0.6,
  loss: { allow: [0, 130], reject: [5, 0.5], repair: [1.5, 3] } as Loss,
  within: [
    { name: "estimator_overflow_risk", c: -0.3, i: -1.2 },
    { name: "memory_budget_signal", c: -0.4, i: -1.5 },
  ] as Term[],
  over: [
    { name: "estimator_overflow_risk", c: -2.8, i: -0.1 },
    { name: "memory_budget_signal", c: -2.2, i: -0.2 },
  ] as Term[],
};
export type Action = "allow" | "reject" | "repair";
const ACTIONS: Action[] = ["allow", "repair", "reject"];
const expected = (l: Loss, p: number) => ({
  allow: l.allow[0] * p + l.allow[1] * (1 - p),
  reject: l.reject[0] * p + l.reject[1] * (1 - p),
  repair: l.repair[0] * p + l.repair[1] * (1 - p),
});
// fp-runtime breaks ties in the order allow, repair, reject.
const argmin = (e: Record<Action, number>): Action => {
  let best: Action = "allow";
  if (e.repair < e[best]) best = "repair";
  if (e.reject < e[best]) best = "reject";
  return best;
};
// Numbers as the figure prints them, with a true minus sign to match the equation's operators.
const minus = (s: string) => s.replace(/^-/, "−");
const num = (x: number, d: number) => minus(x.toFixed(d));
const fmt = (x: number, d = 3) => num(x, Math.abs(x) >= 100 ? 1 : d);
export const rowsFromSlider = (v: number) => Math.round(10 ** v);
// 250k, 1.5M; the unit is chosen after rounding, so 999,600 reads 1M rather than 1000k.
export function human(n: number) {
  const unit = (v: number, suffix: string) => `${+v.toFixed(v >= 10 ? 0 : 1)}${suffix}`;
  return n >= 999_500 ? unit(n / 1e6, "M") : n >= 1000 ? unit(n / 1e3, "k") : String(n);
}
export const exact = (n: number) => n.toLocaleString("en-US");

export interface Inputs {
  scenario: "join" | "unknown";
  mode: "strict" | "hardened";
  rows: number;
  cap: number;
}
/** The figure's first inputs. */
export const START: Inputs = { scenario: "join", mode: "hardened", rows: 250_000, cap: 1_000_000 };
/** The request that has fp-runtime make the real decision. */
export const decideRequest = (x: Inputs) => ({ op: "decide", kind: x.scenario, mode: x.mode, rows: x.rows, cap: x.mode === "hardened" ? x.cap : null, subject: "read_csv", detail: "engine='calamine'" });
export const confirmLine = (got: string, want: string) => (got === want ? `fp-runtime, run in this tab, returned ${got}; the record it wrote is below.` : `fp-runtime returned ${got}, which differs from the arithmetic above.`);

/** The arithmetic for `x`: the evidence, posterior, expected losses, and the action taken. */
export function decide(x: Inputs) {
  const over = x.scenario === "join" && x.mode === "hardened" && x.rows > x.cap;
  const { prior, loss, terms } = x.scenario === "unknown" ? UNKNOWN : { prior: JOIN.prior, loss: JOIN.loss, terms: over ? JOIN.over : JOIN.within };
  const llr = terms.reduce((a, t) => a + (t.c - t.i), 0);
  const logOdds = Math.log(prior / (1 - prior)) + llr;
  const p = 1 / (1 + Math.exp(-logOdds));
  const e = expected(loss, p);
  const best = argmin(e);
  let action: Action = best;
  let override = "";
  if (x.scenario === "unknown" && x.mode === "strict") {
    action = "reject";
    override = "Strict mode rejects any unrecognized option, whatever the arithmetic says.";
  } else if (over) {
    action = "repair";
    override = `Hardened mode admits a join over its cap as repair, so it runs and is recorded (${exact(x.rows)} rows, over the cap of ${exact(x.cap)}).`;
  }
  const note =
    x.scenario === "join" && x.mode === "strict"
      ? "Strict mode has no row cap, so the size of the join does not enter the decision. It runs this calculation when a ledger is attached, as here; without a ledger it admits the join directly."
      : x.scenario === "join" && !over
        ? "Within the cap, repair still has the lowest expected loss: allow wins only above a posterior of 0.988. The join runs either way; only reject would stop it."
        : "";
  return { prior, loss, terms, llr, logOdds, p, e, best, action, override, note };
}
type Decision = ReturnType<typeof decide>;

export function mathHtml(d: Decision) {
  const terms = d.terms
    .map((t) => `<tr><td><code>${t.name}</code></td><td class="n">${num(t.c, 1)}</td><td class="n">${num(t.i, 1)}</td><td class="n ${t.c - t.i < 0 ? "neg" : "pos"}">${(t.c - t.i > 0 ? "+" : "") + num(t.c - t.i, 1)}</td></tr>`)
    .join("");
  const losses = ACTIONS.map((a) => `<tr class="${a === d.best ? "best" : ""}"><td><code>${a}</code></td><td class="n">${d.loss[a][0]}</td><td class="n">${d.loss[a][1]}</td><td class="n">${fmt(d.e[a])}</td></tr>`).join("");
  return (
    `<h3>Evidence</h3><table class="terms"><thead><tr><th scope="col">term</th><th scope="col">ln P(e | ok)</th><th scope="col">ln P(e | not ok)</th><th scope="col">log ratio</th></tr></thead><tbody>${terms}</tbody></table>` +
    `<p class="eq"><span>log-odds = ln(${d.prior} / ${+(1 - d.prior).toFixed(2)}) ${d.llr >= 0 ? "+" : "−"} ${Math.abs(d.llr).toFixed(1)} = ${num(d.logOdds, 3)}</span><span>P(ok | evidence) = <b>${d.p < 0.01 ? d.p.toFixed(5) : d.p.toFixed(4)}</b></span></p>` +
    `<table class="terms loss"><thead><tr><th scope="col">action</th><th scope="col">loss if ok</th><th scope="col">loss if not</th><th scope="col">expected</th></tr></thead><tbody>${losses}</tbody></table>`
  );
}

export function plotHtml({ loss, p, best }: Decision) {
  const W = 460, H = 230, L = 40, R = 12, T = 14, B = 34;
  // Scaled to repair and reject, which are close together; allow's line runs off the top.
  const max = Math.ceil(Math.max(loss.reject[0], loss.reject[1], loss.repair[0], loss.repair[1]) * 1.6);
  const X = (v: number) => L + v * (W - L - R);
  const Y = (v: number) => T + (1 - v / max) * (H - T - B);
  // Where a line from (0, ifNot) to (1, ifOk) comes down through the top of the plot.
  const enters = (a: Action) => {
    const [ifOk, ifNot] = loss[a];
    return ifNot > max ? (ifNot - max) / (ifNot - ifOk) : 0;
  };
  let svg = "";
  // The action with the lowest loss, shaded across the axis.
  let start = 0;
  let prev = argmin(expected(loss, 0));
  for (let k = 1; k <= 400; k++) {
    const v = k / 400;
    const a = argmin(expected(loss, v));
    if (a !== prev || k === 400) {
      svg += `<rect class="zone ${prev}" x="${X(start)}" y="${T}" width="${X(v) - X(start)}" height="${H - T - B}"/>`;
      start = v;
      prev = a;
    }
  }
  for (const t of [0, 0.25, 0.5, 0.75, 1]) svg += `<text class="ax" x="${X(t)}" y="${H - 16}">${t}</text>`;
  svg += `<text class="ax-l" x="${X(0.5)}" y="${H - 2}">P(ok | evidence)</text>`;
  for (const v of [0, max / 2, max]) svg += `<text class="ax" x="${L - 6}" y="${Y(v) + 4}" text-anchor="end">${v}</text>`;
  svg += `<line class="now" x1="${X(p)}" x2="${X(p)}" y1="${T}" y2="${H - B}"/>`;
  for (const a of ACTIONS) {
    const v0 = enters(a);
    svg += `<line class="ln ${a}" x1="${X(v0)}" y1="${Y(expected(loss, v0)[a])}" x2="${X(1)}" y2="${Y(loss[a][0])}"/>`;
    const e = expected(loss, p)[a];
    if (e <= max) svg += `<circle class="pt ${a}" cx="${X(p)}" cy="${Y(e)}" r="4.5"/>`;
  }
  const lab = (a: Action, at: number, dy: number) => `<text class="ln-l ${a}" x="${X(at) + 5}" y="${Math.max(T + 12, Y(expected(loss, at)[a]) + dy)}">${a}</text>`;
  // allow's label sits left of its steep line, at the top where the line enters.
  svg += `<text class="ln-l allow" x="${X(enters("allow")) - 6}" y="${T + 14}" text-anchor="end">allow</text>${lab("reject", 0.02, -12)}${lab("repair", 0.02, -9)}`;
  const aria = `Expected loss of each action against the posterior; the posterior is ${p.toFixed(3)} and ${best} has the lowest expected loss.`;
  return `<h3>Expected loss</h3><svg viewBox="0 0 ${W} ${H}" role="img" aria-label="${esc(aria)}">${svg}</svg><p class="muted">Each line is one action's expected loss as the posterior moves; allow's line starts off the chart, at ${loss.allow[1]} when P = 0. The shading marks the cheapest action and the dashed line is the posterior for these inputs.</p>`;
}

/** The decision, any override the mode applies, and (once fp-runtime has run) the record it wrote. */
export function verdictHtml(d: Decision, card = "") {
  const over = d.override ? `<span class="dec-over"> → policy: <b class="act ${d.action}">${d.action}</b></span>` : "";
  return `<p class="dec-line">Lowest expected loss: <b class="act ${d.best}">${d.best}</b>${over}</p>${d.override ? `<p class="muted">${esc(d.override)}</p>` : ""}${d.note ? `<p class="muted">${esc(d.note)}</p>` : ""}${card ? `<pre class="card-text">${esc(card)}</pre>` : ""}`;
}

const slider = (label: string, aria: string, v: number) =>
  `<label class="slider"><span>${label}</span><input type="range" min="1" max="7" step="0.01" value="${Math.log10(v)}" aria-label="${aria}" aria-valuetext="${exact(v)} rows"><output>${human(v)}</output></label>`;

/**
 * The figure as the page first shows it: a join admitted in hardened mode, its arithmetic, and the
 * record fp-runtime wrote for it at build time (`card`). The controls are inert until the figure
 * has wired them; the status line holds the height of the one fp-runtime's answer in the tab writes.
 */
export function safetyHtml(card: string, got: string) {
  const x = START;
  const d = decide(x);
  const controls = `<div class="fig-controls" inert>${segmentedHtml("What is being decided", [{ value: "join", label: "Admit a join" }, { value: "unknown", label: "An unrecognized option" }], x.scenario)}${segmentedHtml("Mode", [{ value: "strict", label: "strict" }, { value: "hardened", label: "hardened" }], x.mode)}</div>`;
  const sliders = `<div class="sliders" inert>${slider("estimated rows", "Estimated rows in the join result", x.rows)}${slider("hardened row cap", "Row cap for hardened mode", x.cap)}</div>`;
  return `${controls}${sliders}<div class="dec-grid"><div class="dec-math">${mathHtml(d)}</div><div class="dec-plot">${plotHtml(d)}</div></div><div class="dec-verdict">${verdictHtml(d, card)}</div>${statusHtml(confirmLine(got, d.action))}`;
}
