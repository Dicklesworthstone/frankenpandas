// A million rows in this tab: the engine builds a frame of orders inside WebAssembly and times
// groupby, sort, query, merge and describe on it. It runs in a Web Worker, so the page stays live.
import { call } from "../client/engine";
import { tableHtml, type Out } from "./_table";
import { h, ms, segmented, status } from "./lib";

interface Step {
  code: string;
  what: string;
  ms: number;
  rows: number;
}
interface Scale {
  rows: number;
  build_ms: number;
  steps: Step[];
  missing_prices: { value?: { t: string } } | null;
  by_region: Out | null;
}

const sizes = [
  { value: "100000", label: "100k rows" },
  { value: "500000", label: "500k" },
  { value: "1000000", label: "1M" },
  { value: "2000000", label: "2M" },
] as const;
type Size = (typeof sizes)[number]["value"];
const n = (x: number) => x.toLocaleString("en-US");

export default function scale(el: HTMLElement) {
  // A phone gets half a million rows to start with; the reader can ask for more.
  let size: Size = innerWidth < 700 ? "500000" : "1000000";
  const go = h("button", { type: "button", class: "btn go" }, `Run on ${n(+size)} rows`);
  const pick = segmented("Rows", [...sizes], size, (v) => {
    size = v;
    go.textContent = `Run on ${n(+v)} rows`;
  });
  const board = h("ol", { class: "sc-steps", "aria-label": "Operations and their times" });
  // The summary and the answer have their places from the start, so nothing below moves when the
  // first run fills them in.
  const cell = (label: string) => h("div", {}, h("b", {}, "–"), h("span", {}, label));
  const sum = h("div", { class: "sc-sum" }, cell("rows, built in the engine"), cell("to build them"), cell("for all 7 operations"), cell("rows grouped a second"));
  const table = h("div", { class: "sc-table" }, h("p", { class: "sc-l" }, "The answer to the first line"), h("p", { class: "muted sc-wait" }, "Appears when the run finishes."));
  const line = h("p", { class: "status", role: "status" });
  el.append(h("div", { class: "fig-controls sc-controls" }, pick, go), sum, h("div", { class: "sc-body" }, board, table), line);

  // Placeholder rows, so the figure has its shape before the first run: each holds an empty second
  // line where the run writes what the step did, so filling in moves nothing below.
  const placeholder = [`df.groupby("region")[["units", "price"]].sum()`, `df.groupby("store")["price"].mean()`, `df.sort_values("price")`, `df.query("units > 50 and price < 10")`, `df.merge(managers, on="region")`, `df["price"].isna().sum()`, `df.describe()`];
  board.replaceChildren(...placeholder.map((c) => h("li", { class: "sc-step idle" }, h("code", {}, c), h("span", { class: "sc-bar" }, h("i", {})), h("b", {}, "–"), h("small", {}, " "))));

  let running = false;
  async function run() {
    if (running) return;
    running = true;
    go.setAttribute("aria-disabled", "true");
    el.classList.add("busy");
    const rows = +size;
    status(line, `Building ${n(rows)} rows inside WebAssembly…`, "wait");
    const t0 = performance.now();
    try {
      const reply = await call<Scale>("core", { op: "scale", rows }, { long: true });
      if (!reply.ok) throw Error(reply.error);
      const d = reply.data;
      const total = d.steps.reduce((a, s) => a + s.ms, 0);
      const max = Math.max(...d.steps.map((s) => s.ms));
      sum.replaceChildren(
        h("div", {}, h("b", {}, n(d.rows)), h("span", {}, "rows, built in the engine")),
        h("div", {}, h("b", {}, ms(d.build_ms)), h("span", {}, "to build them")),
        h("div", {}, h("b", {}, ms(total)), h("span", {}, `for all ${d.steps.length} operations`)),
        h("div", {}, h("b", {}, `${n(Math.round((d.rows / (d.steps[0]!.ms / 1000) / 1e6) * 10) / 10)}M`), h("span", {}, "rows grouped a second")),
      );
      board.replaceChildren(
        ...d.steps.map((s) =>
          h(
            "li",
            { class: "sc-step" },
            h("code", {}, s.code),
            h("span", { class: "sc-bar" }, h("i", { style: `--w:${Math.max(0.012, s.ms / max).toFixed(3)}` })),
            h("b", {}, ms(s.ms)),
            h("small", {}, `${s.what} · ${s.code.includes("isna") ? `${n(Number(d.missing_prices?.value?.t ?? 0))} missing prices found` : `${n(s.rows)} row${s.rows === 1 ? "" : "s"} out`}`),
          ),
        ),
      );
      table.replaceChildren(h("p", { class: "sc-l" }, `The answer to the first line, from all ${n(d.rows)} rows`), h("div", { html: d.by_region ? tableHtml(d.by_region, { maxRows: 8, label: "Sum by region" }) : "" }));
      status(line, `${n(d.rows)} rows and ${d.steps.length} operations in ${ms(performance.now() - t0)}, in a worker in this tab. Nothing left your machine.`, "ok");
    } catch (e) {
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    } finally {
      el.classList.remove("busy");
      go.removeAttribute("aria-disabled");
      running = false;
    }
  }
  go.addEventListener("click", () => void run());
  // It runs once by itself when the reader reaches it, off the main thread.
  const seen = new IntersectionObserver(
    (entries) => {
      if (entries.some((e) => e.isIntersecting)) {
        seen.disconnect();
        void run();
      }
    },
    { threshold: 0.3 },
  );
  seen.observe(el);
}
