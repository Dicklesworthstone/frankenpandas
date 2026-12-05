// Makes the build-drawn scorecard chart interactive: a same-thread filter, and the details of any
// lane (both timings, the confidence interval, the threads each side used).
import bench from "../data/bench.json";
import { chart, fmtRatio, label, sameThread, type Bench, type Lane } from "./_speedchart";
import { h, segmented } from "./lib";

const B = bench as unknown as Bench;

const notes: Record<string, string> = {
  df_transpose_materialize: "Reads one column of a lazy transpose view. Materializing the whole transpose is the slowest lane on the board.",
  df_transpose_full_materialize: "Materializes a full transpose. FrankenPandas stores each column separately, so every output column is built from scratch; pandas keeps same-dtype columns in one 2-D block, which makes its transpose close to free. The scorecard lists block storage as a known structural gap.",
  df_transpose_full_materialize_positional: "The positional variant of the full transpose, with the same structural cost.",
};

// A median in microseconds; the unit and decimals are chosen after rounding (999.6 µs reads 1.0 ms).
function us(x: number | null) {
  if (x === null) return "–";
  if (x >= 999.5) return x >= 9950 ? `${Math.round(x / 1000)} ms` : `${(x / 1000).toFixed(1)} ms`;
  return x >= 9.995 ? `${Math.round(x)} µs` : `${x.toFixed(2)} µs`;
}
const threads = (n: number | null) => (n === null ? "an unrecorded number of threads" : `${n} thread${n === 1 ? "" : "s"}`);

export default function speed(el: HTMLElement) {
  const wrap = el.querySelector<HTMLElement>("[data-chart]")!;
  const detail = el.querySelector<HTMLElement>("[data-detail]")!;
  let only1v1 = false;
  let selected: number | null = null;
  // Phones get the compact layout; the build draws the wide one.
  const phone = matchMedia("(max-width: 640px)");
  function draw() {
    wrap.innerHTML = chart(B, only1v1, phone.matches);
    wire();
  }
  phone.addEventListener("change", draw);

  const seg = segmented(
    "Lanes shown",
    [
      { value: "all", label: `All ${B.certified_lanes} lanes` },
      { value: "1v1", label: `Both on one thread (${B.single_thread.lanes})` },
    ],
    "all",
    (v) => {
      only1v1 = v === "1v1";
      // A selected lane the filter hides gives way to the shown lane with the nearest ratio, so the
      // details panel never describes a lane that is not on the chart.
      if (selected !== null && only1v1 && !sameThread(B.lanes[selected]!)) {
        const r = Math.log(B.lanes[selected]!.ratio);
        selected = shownOrder().reduce<number | null>((best, i) => (best === null || Math.abs(Math.log(B.lanes[i]!.ratio) - r) < Math.abs(Math.log(B.lanes[best]!.ratio) - r) ? i : best), null);
      }
      draw();
      if (selected === null) detail.replaceChildren(h("p", { class: "muted" }, "Select a dot to see a lane's timings and confidence interval."));
    },
  );
  const legend = h(
    "p",
    { class: "legend" },
    h("span", { class: "lg win" }, "faster than pandas"),
    h("span", { class: "lg loss" }, "slower"),
    h("span", { class: "lg stale" }, "stale binary"),
    h("span", { class: "lg gm" }, "category geomean"),
  );
  el.querySelector(".fig-tag")!.after(h("div", { class: "fig-controls" }, seg, legend));

  const shownOrder = () =>
    B.lanes
      .map((l, i) => ({ l, i }))
      .filter(({ l }) => !only1v1 || sameThread(l))
      .sort((a, b) => a.l.ratio - b.l.ratio)
      .map(({ i }) => i);

  function pick(i: number | null) {
    selected = i;
    for (const c of wrap.querySelectorAll("circle.dot")) c.classList.toggle("on", Number((c as SVGElement).dataset.i) === i);
    if (i === null) return;
    showDetail(B.lanes[i]!);
  }

  function step(by: number) {
    const order = shownOrder();
    const at = selected === null ? -1 : order.indexOf(selected);
    pick(order[at < 0 ? (by > 0 ? 0 : order.length - 1) : Math.min(order.length - 1, Math.max(0, at + by))]!);
  }

  function showDetail(l: Lane) {
    const [lo, hi] = l.ci;
    const used = l.fp_threads === l.pd_threads ? `both on ${threads(l.fp_threads)}` : `FrankenPandas on ${threads(l.fp_threads)}, pandas on ${threads(l.pd_threads)}`;
    const order = shownOrder();
    const at = order.indexOf(B.lanes.indexOf(l));
    const stepper = (by: number, text: string, aria: string) => {
      const b = h("button", { class: "chip", type: "button", "aria-label": aria, "data-step": String(by) }, text) as HTMLButtonElement;
      b.disabled = by < 0 ? at <= 0 : at >= order.length - 1;
      b.addEventListener("click", () => step(by));
      return b;
    };
    // The panel is rebuilt on every step and redraw; a stepper that had focus gets it back (or the
    // other one, if this one is now at the end).
    const active = document.activeElement;
    const had = active instanceof HTMLElement && detail.contains(active) ? Number(active.dataset.step) || 0 : 0;
    const prev = stepper(-1, "← slower", "Show the next slower lane");
    const next = stepper(1, "faster →", "Show the next faster lane");
    detail.replaceChildren(
      h("div", { class: "ld-step" }, h("span", {}, `${at + 1} of ${order.length}, slowest first`), prev, next),
      h("p", { class: "ld-name" }, h("code", {}, l.workload), h("span", {}, `${label(l.category)} · ${l.size} rows · ${l.dtype}`)),
      h("p", { class: `ld-ratio ${l.ratio < 1 ? "loss" : "win"}` }, fmtRatio(l.ratio), h("small", {}, l.ratio < 1 ? "pandas is faster" : "FrankenPandas is faster")),
      h(
        "dl",
        {},
        h("div", {}, h("dt", {}, "pandas, median"), h("dd", {}, us(l.pd_us))),
        h("div", {}, h("dt", {}, "FrankenPandas, median"), h("dd", {}, us(l.fp_us))),
        h("div", {}, h("dt", {}, "95% interval of the ratio"), h("dd", {}, lo && hi ? `${fmtRatio(lo)} to ${fmtRatio(hi)}` : "–")),
        h("div", {}, h("dt", {}, "threads"), h("dd", {}, used)),
        h("div", {}, h("dt", {}, "measured"), h("dd", {}, l.measured + (l.stale ? " · on an older binary; due for a re-measure" : ""))),
      ),
      notes[l.workload] ? h("p", { class: "ld-note" }, notes[l.workload]!) : "",
      l.workload === "floor" && l.size === "100" ? h("p", { class: "ld-note" }, "At 100 rows this lane mostly measures pandas' fixed cost per call.") : "",
    );
    if (had) (by(had) ?? by(-had))?.focus();
  }
  const by = (n: number) => {
    const b = detail.querySelector<HTMLButtonElement>(`[data-step="${n}"]`);
    return b && !b.disabled ? b : null;
  };

  function wire() {
    const svg = wrap.querySelector("svg")!;
    // A tap selects the nearest dot within reach, since the dots are smaller than a fingertip.
    svg.addEventListener("click", (e) => {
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
    if (selected !== null) pick(selected);
  }

  wrap.tabIndex = 0;
  // A named group: aria-label is not allowed on a div with no role.
  wrap.setAttribute("role", "group");
  wrap.setAttribute("aria-label", "Benchmark chart. Use the left and right arrow keys to step through lanes from slowest to fastest, Home and End for the ends.");
  wrap.addEventListener("keydown", (e) => {
    if (e.key === "Home" || e.key === "End") {
      e.preventDefault();
      const order = shownOrder();
      pick(order[e.key === "Home" ? 0 : order.length - 1]!);
    } else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.preventDefault();
      step(e.key === "ArrowRight" ? 1 : -1);
    }
  });

  if (phone.matches) draw();
  else wire();
  // Open on a typical lane rather than an extreme: the one nearest the overall geometric mean.
  const typical = shownOrder().reduce((best, i) => (Math.abs(Math.log(B.lanes[i]!.ratio / B.overall_geomean)) < Math.abs(Math.log(B.lanes[best]!.ratio / B.overall_geomean)) ? i : best), shownOrder()[0]!);
  pick(typical);
}
