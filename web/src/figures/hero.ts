// The hero's notebook cell. The build put a real answer in it; this reruns each example in the
// browser, on the FrankenPandas crates compiled to WebAssembly, and reports the time.
import { call, engines, kb } from "../client/engine";
import { heroExamples, tables } from "../samples";
import { parse } from "./_parse";
import { tableHtml, type Out } from "./_table";
import { handToPlayground, highlight, latest, ms } from "./lib";

export default function hero(el: HTMLElement) {
  const root = el.closest(".hero") ?? document;
  const codeEl = el.querySelector<HTMLElement>("[data-code]")!;
  const result = el.querySelector<HTMLElement>("[data-result]")!;
  const foot = el.querySelector<HTMLElement>("[data-foot]")!;
  const metric = (k: string) => root.querySelector<HTMLElement>(`[data-metric="${k}"]`)!;
  const presets = [...root.querySelectorAll<HTMLButtonElement>("[data-preset]")];
  const size = kb(engines.core.compressed);
  metric("engine").textContent = size;

  codeEl.innerHTML = highlight(heroExamples[0]!.code);
  const edit = document.createElement("a");
  edit.className = "nb-edit";
  edit.href = "#run";
  edit.textContent = "Edit this line in the playground";
  edit.addEventListener("click", () => handToPlayground(heroExamples[current]!.code));
  foot.after(edit);

  let current = 0;
  const run = latest(async (i: number) => {
    const example = heroExamples[i]!;
    codeEl.innerHTML = highlight(example.code);
    el.classList.add("busy");
    foot.textContent = `Running in your browser (the engine is ${size} compressed and downloads once)…`;
    try {
      const reply = await call<Out & { ok: boolean; error?: string }>("core", { op: "run", tables, ...parse(example.code, Object.keys(tables)) });
      if (i !== current) return;
      result.innerHTML = reply.ok ? tableHtml(reply.data, { maxRows: 12, label: "Notebook cell output" }) : tableHtml({ kind: "error", text: reply.error ?? "error" });
      metric("ms").textContent = ms(reply.ms);
      metric("where").textContent = "in this tab";
      foot.textContent = `Computed in your browser by the FrankenPandas crates compiled to WebAssembly, in ${ms(reply.ms)} including parsing the CSV. Nothing was sent to a server.`;
    } catch (e) {
      foot.textContent = `The engine could not run here (${e instanceof Error ? e.message : e}). The answer above was computed when the page was built.`;
    } finally {
      el.classList.remove("busy");
    }
  });

  for (const b of presets) {
    b.addEventListener("click", () => {
      current = Number(b.dataset.preset);
      for (const p of presets) p.setAttribute("aria-pressed", String(p === b));
      // Shown at once, though the run may wait for one in flight: the line on screen is the line
      // "Edit this line" hands over.
      codeEl.innerHTML = highlight(heroExamples[current]!.code);
      void run(current);
    });
  }
  // Rerun the first example live once the page is idle, so the timing shown is this browser's,
  // unless the browser asked to save data; then the engine waits for a button.
  const saveData = (navigator as { connection?: { saveData?: boolean } }).connection?.saveData;
  if (saveData) {
    foot.textContent += " Your browser asked to save data, so the engine downloads only when you press a button.";
    return;
  }
  const idle = (window as { requestIdleCallback?: (f: () => void, o?: object) => void }).requestIdleCallback ?? ((f: () => void) => setTimeout(f, 300));
  idle(() => void run(current), { timeout: 2500 });
}
