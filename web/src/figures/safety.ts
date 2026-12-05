// fp-runtime's admission rule, worked through with its own constants: prior, evidence as
// log-likelihoods, posterior, expected loss of each action, and any override the mode applies.
// The page does the arithmetic so it can draw it; the engine then makes the real decision and the
// figure shows both, so a disagreement would be visible.
import { call } from "../client/engine";
import { h, latest, s, segmented, status } from "./lib";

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
type Action = "allow" | "reject" | "repair";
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
const rowsFromSlider = (v: number) => Math.round(10 ** v);
// 250k, 1.5M; the unit is chosen after rounding, so 999,600 reads 1M rather than 1000k.
function human(n: number) {
  const unit = (v: number, suffix: string) => `${+v.toFixed(v >= 10 ? 0 : 1)}${suffix}`;
  return n >= 999_500 ? unit(n / 1e6, "M") : n >= 1000 ? unit(n / 1e3, "k") : String(n);
}
const exact = (n: number) => n.toLocaleString("en-US");

export default function safety(el: HTMLElement) {
  let scenario: "join" | "unknown" = "join";
  let mode: "strict" | "hardened" = "hardened";
  let rows = 250_000;
  let cap = 1_000_000;

  const rowsIn = h("input", { type: "range", min: 1, max: 7, step: 0.01, value: Math.log10(rows), "aria-label": "Estimated rows in the join result" }) as HTMLInputElement;
  const capIn = h("input", { type: "range", min: 1, max: 7, step: 0.01, value: Math.log10(cap), "aria-label": "Row cap for hardened mode" }) as HTMLInputElement;
  const rowsOut = h("output", {});
  const capOut = h("output", {});
  const rowsBox = h("label", { class: "slider" }, h("span", {}, "estimated rows"), rowsIn, rowsOut);
  const capBox = h("label", { class: "slider" }, h("span", {}, "hardened row cap"), capIn, capOut);
  const sliders = h("div", { class: "sliders" }, rowsBox, capBox);

  const math = h("div", { class: "dec-math" });
  const plot = h("div", { class: "dec-plot" });
  // Not a live region: it changes on every slider step. The status line names the action.
  const verdict = h("div", { class: "dec-verdict" });
  const line = h("p", { class: "status", role: "status" });

  el.append(
    h(
      "div",
      { class: "fig-controls" },
      segmented("What is being decided", [{ value: "join", label: "Admit a join" }, { value: "unknown", label: "An unrecognized option" }], scenario, (v) => {
        scenario = v;
        update();
      }),
      segmented("Mode", [{ value: "strict", label: "strict" }, { value: "hardened", label: "hardened" }], mode, (v) => {
        mode = v;
        update();
      }),
    ),
    sliders,
    h("div", { class: "dec-grid" }, math, plot),
    verdict,
    line,
  );
  rowsIn.addEventListener("input", () => {
    rows = rowsFromSlider(Number(rowsIn.value));
    update();
  });
  capIn.addEventListener("input", () => {
    cap = rowsFromSlider(Number(capIn.value));
    update();
  });

  function setup() {
    if (scenario === "unknown") return { prior: UNKNOWN.prior, loss: UNKNOWN.loss, terms: UNKNOWN.terms, over: false };
    const effectiveCap = mode === "hardened" ? cap : Infinity;
    const over = rows > effectiveCap;
    return { prior: JOIN.prior, loss: JOIN.loss, terms: over ? JOIN.over : JOIN.within, over };
  }

  // Counts updates, so an engine reply for inputs that have since changed is not drawn.
  let version = 0;
  function update() {
    version++;
    // Only hardened mode has a cap, so only there does the row estimate change the decision.
    sliders.hidden = scenario !== "join" || mode !== "hardened";
    rowsOut.textContent = human(rows);
    capOut.textContent = human(cap);
    rowsIn.setAttribute("aria-valuetext", `${exact(rows)} rows`);
    capIn.setAttribute("aria-valuetext", `${exact(cap)} rows`);
    const { prior, loss, terms, over } = setup();
    const llr = terms.reduce((a, t) => a + (t.c - t.i), 0);
    const logOdds = Math.log(prior / (1 - prior)) + llr;
    const p = 1 / (1 + Math.exp(-logOdds));
    const e = expected(loss, p);
    const best = argmin(e);
    let action: Action = best;
    let override = "";
    if (scenario === "unknown" && mode === "strict") {
      action = "reject";
      override = "Strict mode rejects any unrecognized option, whatever the arithmetic says.";
    } else if (scenario === "join" && mode === "hardened" && over) {
      action = "repair";
      override = `Hardened mode admits a join over its cap as repair, so it runs and is recorded (${exact(rows)} rows, over the cap of ${exact(cap)}).`;
    }
    const note =
      scenario === "join" && mode === "strict"
        ? "Strict mode has no row cap, so the size of the join does not enter the decision. It runs this calculation when a ledger is attached, as here; without a ledger it admits the join directly."
        : scenario === "join" && !over
          ? "Within the cap, repair still has the lowest expected loss: allow wins only above a posterior of 0.988. The join runs either way; only reject would stop it."
          : "";

    math.replaceChildren(
      h("h3", {}, "Evidence"),
      h(
        "table",
        { class: "terms" },
        h("thead", {}, h("tr", {}, h("th", { scope: "col" }, "term"), h("th", { scope: "col" }, "ln P(e | ok)"), h("th", { scope: "col" }, "ln P(e | not ok)"), h("th", { scope: "col" }, "log ratio"))),
        h("tbody", {}, ...terms.map((t) => h("tr", {}, h("td", {}, h("code", {}, t.name)), h("td", { class: "n" }, num(t.c, 1)), h("td", { class: "n" }, num(t.i, 1)), h("td", { class: `n ${t.c - t.i < 0 ? "neg" : "pos"}` }, (t.c - t.i > 0 ? "+" : "") + num(t.c - t.i, 1))))),
      ),
      h(
        "p",
        { class: "eq" },
        h("span", {}, `log-odds = ln(${prior} / ${+(1 - prior).toFixed(2)}) ${llr >= 0 ? "+" : "−"} ${Math.abs(llr).toFixed(1)} = ${num(logOdds, 3)}`),
        h("span", {}, "P(ok | evidence) = ", h("b", {}, p < 0.01 ? p.toFixed(5) : p.toFixed(4))),
      ),
      h(
        "table",
        { class: "terms loss" },
        h("thead", {}, h("tr", {}, h("th", { scope: "col" }, "action"), h("th", { scope: "col" }, "loss if ok"), h("th", { scope: "col" }, "loss if not"), h("th", { scope: "col" }, "expected"))),
        h("tbody", {}, ...ACTIONS.map((a) => h("tr", { class: a === best ? "best" : "" }, h("td", {}, h("code", {}, a)), h("td", { class: "n" }, String(loss[a][0])), h("td", { class: "n" }, String(loss[a][1])), h("td", { class: "n" }, fmt(e[a]))))),
      ),
    );
    drawPlot(loss, p, best);
    verdict.replaceChildren(
      h("p", { class: "dec-line" }, "Lowest expected loss: ", h("b", { class: `act ${best}` }, best), override ? h("span", { class: "dec-over" }, ` → policy: `, h("b", { class: `act ${action}` }, action)) : ""),
      override ? h("p", { class: "muted" }, override) : "",
      note ? h("p", { class: "muted" }, note) : "",
    );
    void confirm(action, version);
  }

  function drawPlot(loss: Loss, p: number, best: Action) {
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
    const svg = s("svg", { viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": `Expected loss of each action against the posterior; the posterior is ${p.toFixed(3)} and ${best} has the lowest expected loss.` });
    // The action with the lowest loss, shaded across the axis.
    let start = 0;
    let prev = argmin(expected(loss, 0));
    for (let k = 1; k <= 400; k++) {
      const v = k / 400;
      const a = argmin(expected(loss, v));
      if (a !== prev || k === 400) {
        svg.append(s("rect", { class: `zone ${prev}`, x: X(start), y: T, width: X(v) - X(start), height: H - T - B }));
        start = v;
        prev = a;
      }
    }
    for (const t of [0, 0.25, 0.5, 0.75, 1]) svg.append(s("text", { class: "ax", x: X(t), y: H - 16 }, String(t)));
    svg.append(s("text", { class: "ax-l", x: X(0.5), y: H - 2 }, "P(ok | evidence)"));
    for (const v of [0, max / 2, max]) svg.append(s("text", { class: "ax", x: L - 6, y: Y(v) + 4, "text-anchor": "end" }, String(v)));
    svg.append(s("line", { class: "now", x1: X(p), x2: X(p), y1: T, y2: H - B }));
    for (const a of ACTIONS) {
      const v0 = enters(a);
      svg.append(s("line", { class: `ln ${a}`, x1: X(v0), y1: Y(expected(loss, v0)[a]), x2: X(1), y2: Y(loss[a][0]) }));
      const e = expected(loss, p)[a];
      if (e <= max) svg.append(s("circle", { class: `pt ${a}`, cx: X(p), cy: Y(e), r: 4.5 }));
    }
    const lab = (a: Action, at: number, dy: number) => s("text", { class: `ln-l ${a}`, x: X(at) + 5, y: Math.max(T + 12, Y(expected(loss, at)[a]) + dy) }, a);
    // allow's label sits left of its steep line, at the top where the line enters.
    const allowLabel = s("text", { class: "ln-l allow", x: X(enters("allow")) - 6, y: T + 14, "text-anchor": "end" }, "allow");
    svg.append(allowLabel, lab("reject", 0.02, -12), lab("repair", 0.02, -9));
    const offTop = loss.allow[1];
    plot.replaceChildren(
      h("h3", {}, "Expected loss"),
      svg,
      h("p", { class: "muted" }, `Each line is one action's expected loss as the posterior moves; allow's line starts off the chart, at ${offTop} when P = 0. The shading marks the cheapest action and the dashed line is the posterior for these inputs.`),
    );
  }

  const confirm = latest(async (want: Action, asked: number) => {
    try {
      const reply = await call<{ action: Action; ledger: { cards: string[] } }>("core", {
        op: "decide",
        kind: scenario,
        mode,
        rows,
        cap: mode === "hardened" ? cap : null,
        subject: "read_csv",
        detail: "engine='calamine'",
      });
      if (!reply.ok) throw Error(reply.error);
      if (asked !== version) return;
      const got = reply.data.action;
      status(line, got === want ? `fp-runtime, run in this tab, returned ${got}; the record it wrote is below.` : `fp-runtime returned ${got}, which differs from the arithmetic above.`, got === want ? "ok" : "err");
      const card = reply.data.ledger.cards[0];
      verdict.querySelector("pre")?.remove();
      if (card) verdict.append(h("pre", { class: "card-text" }, card));
    } catch (e) {
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    }
  });

  update();
}
