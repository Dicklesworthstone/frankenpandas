// pandas against FrankenPandas on real benchmark lanes, drawn as a race: both bars are elapsed time
// on one clock, pandas' measured time stretched to a few seconds, so FrankenPandas' bar stops early
// and the gap between them is the speedup.
// The clocks count the real medians from the scorecard (src/data/bench.json).
import bench from "../data/bench.json";
import { fmtRatio } from "./_speedchart";
import { h } from "./lib";

interface Lane {
  workload: string;
  size: string;
  ratio: number;
  fp_us: number;
  pd_us: number;
  fp_threads: number | null;
  pd_threads: number | null;
}
// What each race shows, in words a pandas user would use.
const picks: [string, string, string][] = [
  ["groupby_min_str", "1M", `groupby on string keys, then min`],
  ["series_skew", "1M", `skew of a column`],
  ["str_len", "1M", `str.len() on a million strings`],
  ["dt_strftime", "1M", `dt.strftime() on a million dates`],
  ["loc_labels", "1M", `.loc lookups by label`],
  ["json_read_records", "1M", `read_json, records orient`],
];
const STRETCH = 2600;

const fmt = (us: number) => (us >= 1e6 ? `${(us / 1e6).toFixed(2)} s` : us >= 1e3 ? `${(us / 1e3).toFixed(us >= 1e5 ? 0 : 1)} ms` : `${Math.round(us)} µs`);

export default function race(el: HTMLElement) {
  const lanes = picks
    .map(([w, s, what]) => {
      const l = (bench.lanes as Lane[]).find((x) => x.workload === w && x.size === s);
      return l ? { ...l, what } : null;
    })
    .filter((l): l is Lane & { what: string } => l !== null);
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;

  const chips = h("div", { class: "chips race-chips", role: "group", "aria-label": "Races" });
  const title = h("p", { class: "race-title" });
  const track = (name: string, cls: string) => {
    const bar = h("i", {});
    const clock = h("b", {}, "0 ms");
    const row = h("div", { class: `race-row ${cls}` }, h("span", { class: "race-name" }, name), h("span", { class: "race-track" }, bar), clock);
    return { row, bar, clock };
  };
  const pd = track("pandas 2.2.3", "pd");
  const fp = track("FrankenPandas", "fp");
  const say = (l: Lane) => [h("b", {}, `${fmtRatio(l.ratio)} faster`), ` FrankenPandas finished in ${fmt(l.fp_us)}; pandas took ${fmt(l.pd_us)}. Medians from the certified scorecard.`];
  // The verdict is announced when a race ends. Every lane's verdict sits hidden in the same cell, so
  // the cell is as tall as the longest from the start and filling it moves nothing below.
  const verdict = h("span", { role: "status" });
  const again = h("button", { type: "button", class: "btn sm ghost" }, "Race again");
  const twins = lanes.map((l) => h("span", { "aria-hidden": "true" }, ...say(l)));
  el.append(chips, title, h("div", { class: "race-board" }, pd.row, fp.row), h("div", { class: "race-foot" }, h("div", { class: "race-verdict" }, verdict, ...twins), again));

  let current = 0;
  let frame = 0;
  // The title is set before the first race starts, so starting it moves nothing.
  function label(i: number) {
    const l = lanes[i]!;
    const threads = l.fp_threads === l.pd_threads ? (l.fp_threads === 1 ? "both on one thread" : `both on ${l.fp_threads} threads`) : `FrankenPandas on ${l.fp_threads} threads, pandas on ${l.pd_threads}`;
    title.replaceChildren(h("b", {}, l.what), h("span", {}, ` · ${l.size} rows · ${threads}`));
  }
  label(0);
  function run(i: number) {
    current = i;
    cancelAnimationFrame(frame);
    const l = lanes[i]!;
    chips.querySelectorAll("button").forEach((b, j) => b.setAttribute("aria-pressed", String(j === i)));
    label(i);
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
      pd.clock.textContent = fmt(l.pd_us * p);
      fp.clock.textContent = fmt(l.fp_us * f);
      fp.row.classList.toggle("done", f >= 1);
      pd.row.classList.toggle("done", p >= 1);
      if (p < 1) frame = requestAnimationFrame(tick);
      else verdict.replaceChildren(...say(l));
    };
    frame = requestAnimationFrame(tick);
  }
  lanes.forEach((l, i) => chips.append(h("button", { type: "button", class: "chip", "aria-pressed": "false", onclick: () => run(i) }, `${l.workload.replace(/_/g, " ")} · ${fmtRatio(l.ratio)}`)));
  again.addEventListener("click", () => run(current));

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
