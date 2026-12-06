// A million rows in this tab: the engine builds a frame of orders inside WebAssembly and times
// groupby, sort, query, merge and describe on it. It runs in a Web Worker, so the page stays live.
// The build drew the figure with every box its first run fills (_scale.ts); this keeps the start
// for this width, wires the controls, and fills the boxes when a run ends.
import { call } from "../client/engine";
import { PHONE, runLabel, scaleLine, scaleRequest, startSize, stepsHtml, sumHtml, tableAnswerHtml, type Scale, type Size } from "./_scale";
import { adoptSegmented, ms, part, status, wake } from "./lib";

export default function scale(el: HTMLElement) {
  // A phone gets half a million rows to start with; the reader can ask for more. The build drew
  // both starts; the one for this width stays, and the other goes (it is not shown).
  const phone = matchMedia(PHONE).matches;
  let size: Size = startSize(phone);
  for (const seg of el.querySelectorAll(phone ? ".sc-controls .seg.sc-dt" : ".sc-controls .seg.sc-ph")) seg.remove();
  const segment = part(el, ".sc-controls .seg");
  segment.classList.remove("sc-ph", "sc-dt");
  const go = part<HTMLButtonElement>(el, ".sc-controls .btn.go");
  go.textContent = runLabel(+size);
  adoptSegmented<Size>(segment, (v) => {
    size = v;
    go.textContent = runLabel(+v);
  });
  const sum = part(el, ".sc-sum");
  const board = part(el, ".sc-steps");
  const table = part(el, ".sc-table");
  const line = part(el, ".sc-body + .status");

  let running = false;
  async function run() {
    if (running) return;
    running = true;
    go.setAttribute("aria-disabled", "true");
    el.classList.add("busy");
    const rows = +size;
    status(line, `Building ${rows.toLocaleString("en-US")} rows inside WebAssembly…`, "wait");
    const t0 = performance.now();
    try {
      const reply = await call<Scale>("core", scaleRequest(rows), { long: true });
      if (!reply.ok) throw Error(reply.error);
      const d = reply.data;
      sum.innerHTML = sumHtml(d);
      board.innerHTML = stepsHtml(d);
      table.innerHTML = tableAnswerHtml(d);
      status(line, scaleLine(d.rows, d.steps.length, ms(performance.now() - t0)), "ok");
    } catch (e) {
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    } finally {
      el.classList.remove("busy");
      go.removeAttribute("aria-disabled");
      running = false;
    }
  }
  go.addEventListener("click", () => void run());
  wake(el);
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
