// pandas against FrankenPandas on real benchmark lanes, drawn as a race: both bars are elapsed time
// on one clock, pandas' measured time stretched to a few seconds, so FrankenPandas' bar stops early
// and the gap between them is the speedup.
// The clocks count the real medians from the scorecard (src/data/bench.json). The build drew the
// figure at the start line (_speedchart.ts); this wires it and runs the races.
import bench from "../data/bench.json";
import { raceLanes, raceTime, raceTitleHtml, verdictHtml } from "./_speedchart";
import { part, wake } from "./lib";

const STRETCH = 2600;

/** A clock's new time, written into its text in place: setting textContent makes a new text node
 * every frame, which then needs its own style and layout. */
function tell(clock: HTMLElement, time: string) {
  const text = clock.firstChild;
  if (text instanceof Text && !text.nextSibling) {
    if (text.data !== time) text.data = time;
  } else clock.textContent = time;
}

export default function race(el: HTMLElement) {
  const lanes = raceLanes(bench);
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;

  const chips = part(el, ".race-chips");
  const buttons = [...chips.querySelectorAll<HTMLButtonElement>("button")];
  const title = part(el, ".race-title");
  const track = (cls: string) => {
    const row = part(el, `.race-row.${cls}`);
    return { row, bar: part(row, ".race-track i"), clock: part(row, ".race-time") };
  };
  const pd = track("pd");
  const fp = track("fp");
  // The verdict is announced when a race ends. Every lane's verdict sits hidden in the same cell, so
  // the cell is as tall as the longest from the start and filling it moves nothing below.
  const verdict = part(el, '.race-verdict [role="status"]');
  const again = part(el, ".race-foot > .btn");

  let current = 0;
  let frame = 0;
  function run(i: number) {
    current = i;
    cancelAnimationFrame(frame);
    const l = lanes[i]!;
    buttons.forEach((b, j) => b.setAttribute("aria-pressed", String(j === i)));
    // The title is in place before a race starts, so starting it moves nothing.
    title.innerHTML = raceTitleHtml(l);
    verdict.textContent = "";
    const fpEnd = STRETCH * (l.fp_us / l.pd_us);
    const t0 = performance.now();
    const tick = (now: number) => {
      const t = reduced ? STRETCH : now - t0;
      const p = Math.min(1, t / STRETCH);
      const f = Math.min(1, t / fpEnd);
      // Both bars are elapsed time on one scale: FrankenPandas' stops where it finished.
      pd.bar.style.width = `${p * 100}%`;
      fp.bar.style.width = `${(Math.min(t, fpEnd) / STRETCH) * 100}%`;
      tell(pd.clock, raceTime(l.pd_us * p));
      tell(fp.clock, raceTime(l.fp_us * f));
      fp.row.classList.toggle("done", f >= 1);
      pd.row.classList.toggle("done", p >= 1);
      if (p < 1) frame = requestAnimationFrame(tick);
      else verdict.innerHTML = verdictHtml(l);
    };
    frame = requestAnimationFrame(tick);
  }
  chips.addEventListener("click", (e) => {
    const b = (e.target as Element).closest<HTMLElement>(".chip");
    if (b) run(Number(b.dataset.i));
  });
  again.addEventListener("click", () => run(current));
  wake(el);

  // The first race starts when the figure comes into view.
  const seen = new IntersectionObserver(
    (entries) => {
      if (entries.some((e) => e.isIntersecting)) {
        seen.disconnect();
        run(0);
      }
    },
    { threshold: 0.4 },
  );
  seen.observe(el);
}
