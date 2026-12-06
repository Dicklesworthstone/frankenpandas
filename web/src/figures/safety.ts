// fp-runtime's admission rule, worked through with its own constants: prior, evidence as
// log-likelihoods, posterior, expected loss of each action, and any override the mode applies.
// The page does the arithmetic so it can draw it (_safety.ts); the engine then makes the real
// decision and the figure shows both, so a disagreement would be visible. The build drew the first
// state with the record fp-runtime wrote for it; this wires the controls and asks fp-runtime again.
import { call } from "../client/engine";
import { confirmLine, decide, decideRequest, exact, human, mathHtml, plotHtml, rowsFromSlider, START, verdictHtml, type Action, type Inputs } from "./_safety";
import { adoptSegmented, h, latest, part, status, wake } from "./lib";

export default function safety(el: HTMLElement) {
  const x: Inputs = { ...START };
  const [what, mode] = el.querySelectorAll<HTMLElement>(".fig-controls .seg");
  adoptSegmented<Inputs["scenario"]>(what!, (v) => {
    x.scenario = v;
    update();
  });
  adoptSegmented<Inputs["mode"]>(mode!, (v) => {
    x.mode = v;
    update();
  });
  const sliders = part(el, ".sliders");
  const [rowsIn, capIn] = sliders.querySelectorAll("input");
  const [rowsOut, capOut] = sliders.querySelectorAll("output");
  const math = part(el, ".dec-math");
  const plot = part(el, ".dec-plot");
  // Not a live region: it changes on every slider step. The status line names the action.
  const verdict = part(el, ".dec-verdict");
  const line = part(el, ".dec-verdict + .status");
  rowsIn!.addEventListener("input", () => {
    x.rows = rowsFromSlider(Number(rowsIn!.value));
    update();
  });
  capIn!.addEventListener("input", () => {
    x.cap = rowsFromSlider(Number(capIn!.value));
    update();
  });

  // Counts updates, so an engine reply for inputs that have since changed is not drawn.
  let version = 0;
  function update() {
    version++;
    // Only hardened mode has a cap, so only there does the row estimate change the decision.
    sliders.hidden = x.scenario !== "join" || x.mode !== "hardened";
    rowsOut!.textContent = human(x.rows);
    capOut!.textContent = human(x.cap);
    rowsIn!.setAttribute("aria-valuetext", `${exact(x.rows)} rows`);
    capIn!.setAttribute("aria-valuetext", `${exact(x.cap)} rows`);
    const d = decide(x);
    math.innerHTML = mathHtml(d);
    plot.innerHTML = plotHtml(d);
    verdict.innerHTML = verdictHtml(d);
    void confirm(d.action, version);
  }

  const confirm = latest(async (want: Action, asked: number) => {
    try {
      const reply = await call<{ action: Action; ledger: { cards: string[] } }>("core", decideRequest(x));
      if (!reply.ok) throw Error(reply.error);
      if (asked !== version) return;
      const got = reply.data.action;
      status(line, confirmLine(got, want), got === want ? "ok" : "err");
      // The record it wrote, under the decision (the build's, for the first inputs, is the same).
      const card = reply.data.ledger.cards[0];
      const pre = verdict.querySelector("pre");
      if (pre && pre.textContent === card) return;
      pre?.remove();
      if (card) verdict.append(h("pre", { class: "card-text" }, card));
    } catch (e) {
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    }
  });

  wake(el);
  void confirm(decide(x).action, version);
}
