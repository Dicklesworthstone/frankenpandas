// Makes the build-drawn scorecard chart interactive: a same-thread filter, and the details of any
// lane (both timings, the confidence interval, the threads each side used). The build drew the
// filter, both drawings of the chart (wide, and narrow for phones; CSS shows one) and the details
// of the typical lane (_speedchart.ts); this wires them.
import bench from "../data/bench.json";
import { charts, detailHtml, sameThread, shownOrder, typicalLane, type Bench } from "./_speedchart";
import { adoptSegmented, part, wake } from "./lib";

const B = bench as unknown as Bench;

export default function speed(el: HTMLElement) {
  const wrap = part(el, "[data-chart]");
  const detail = part(el, "[data-detail]");
  let only1v1 = false;
  let selected: number | null = typicalLane(B);
  const order = () => shownOrder(B, only1v1);
  const draw = () => {
    wrap.innerHTML = charts(B, only1v1, selected);
  };

  adoptSegmented(part(el, ".fig-controls .seg"), (v) => {
    only1v1 = v === "1v1";
    // A selected lane the filter hides gives way to the shown lane with the nearest ratio, so the
    // details panel never describes a lane that is not on the chart.
    if (selected !== null && only1v1 && !sameThread(B.lanes[selected]!)) {
      const r = Math.log(B.lanes[selected]!.ratio);
      selected = order().reduce<number | null>((best, i) => (best === null || Math.abs(Math.log(B.lanes[i]!.ratio) - r) < Math.abs(Math.log(B.lanes[best]!.ratio) - r) ? i : best), null);
    }
    draw();
    if (selected === null) detail.innerHTML = `<p class="muted">Select a dot to see a lane's timings and confidence interval.</p>`;
    else pick(selected);
  });

  function pick(i: number) {
    selected = i;
    for (const c of wrap.querySelectorAll("circle.dot")) c.classList.toggle("on", Number((c as SVGElement).dataset.i) === i);
    // The panel is redrawn on every step and redraw; a stepper that had focus gets it back (or the
    // other one, if this one is now at the end).
    const active = document.activeElement;
    const had = active instanceof HTMLElement && detail.contains(active) ? Number(active.dataset.step) || 0 : 0;
    detail.innerHTML = detailHtml(B, i, order());
    if (had) (by(had) ?? by(-had))?.focus();
  }
  const by = (n: number) => {
    const b = detail.querySelector<HTMLButtonElement>(`[data-step="${n}"]`);
    return b && !b.disabled ? b : null;
  };
  function step(n: number) {
    const o = order();
    const at = selected === null ? -1 : o.indexOf(selected);
    pick(o[at < 0 ? (n > 0 ? 0 : o.length - 1) : Math.min(o.length - 1, Math.max(0, at + n))]!);
  }
  detail.addEventListener("click", (e) => {
    const b = (e.target as Element).closest<HTMLElement>("[data-step]");
    if (b) step(Number(b.dataset.step));
  });

  // A tap selects the nearest dot within reach, since the dots are smaller than a fingertip.
  wrap.addEventListener("click", (e) => {
    const svg = (e.target as Element).closest("svg");
    if (!svg) return;
    let best: SVGElement | null = null;
    let bestD = 24 ** 2;
    for (const c of svg.querySelectorAll<SVGElement>("circle.dot")) {
      const r = c.getBoundingClientRect();
      const d = (r.left + r.width / 2 - e.clientX) ** 2 + (r.top + r.height / 2 - e.clientY) ** 2;
      if (d < bestD) {
        bestD = d;
        best = c;
      }
    }
    if (best) pick(Number(best.dataset.i));
  });
  wrap.addEventListener("keydown", (e) => {
    if (e.key === "Home" || e.key === "End") {
      e.preventDefault();
      const o = order();
      pick(o[e.key === "Home" ? 0 : o.length - 1]!);
    } else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.preventDefault();
      step(e.key === "ArrowRight" ? 1 : -1);
    }
  });

  // The build opened on the typical lane; its details become live (the steppers work).
  if (selected !== null) pick(selected);
  wake(el);
}
