// Missing data: Kleene `&` and `|` over True, False and NA, computed by Series::and / Series::or;
// and a column whose missing cells you toggle, with the validity bits FrankenPandas keeps for it.
// The build drew both from the engine's answer for the starting column (_nulls.ts); this asks the
// engine again in the tab, for the status line's timing, and redraws the column on every toggle.
import { call } from "../client/engine";
import { computed, logicRequest, maskHtml, START, truthHtml, type Logic } from "./_nulls";
import { latest, ms, part, status, wake } from "./lib";

export default function nulls(el: HTMLElement) {
  const values = [...START];
  const truth = part(el, ".truth");
  const mask = part(el, ".mask");
  const line = part(el, ".status");
  // The column the cells show: the build's, until an answer for another is drawn.
  let drawn = JSON.stringify(START);

  mask.addEventListener("click", (e) => {
    const b = (e.target as Element).closest<HTMLElement>("button.cell");
    if (!b) return;
    const i = Number(b.dataset.i);
    values[i] = values[i] === null ? (START[i] ?? i + 1) : null;
    void run();
  });

  const run = latest(async () => {
    // The values as sent, so each drawing pairs values with the bits computed for them.
    const sent = [...values];
    try {
      const reply = await call<Logic>("core", logicRequest(sent));
      if (!reply.ok) throw Error(reply.error);
      if (!truth.querySelector("table")) truth.innerHTML = truthHtml(reply.data.kleene);
      const key = JSON.stringify(sent);
      if (key !== drawn) {
        drawMask(reply.data.mask, sent);
        drawn = key;
      }
      status(line, computed(ms(reply.ms)), "ok");
    } catch (e) {
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    }
  });

  function drawMask(m: Logic["mask"], shown: (number | null)[]) {
    // The cells are rebuilt each time; keyboard focus goes back to the cell that had it.
    const focused = [...mask.querySelectorAll("button.cell")].indexOf(document.activeElement as Element);
    mask.innerHTML = maskHtml(m, shown);
    if (focused >= 0) mask.querySelectorAll<HTMLElement>("button.cell")[focused]?.focus();
  }

  wake(el);
  void run();
}
