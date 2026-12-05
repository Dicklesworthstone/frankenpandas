// Real data through the real engine: Palmer Penguins and FrankenPandas' own benchmark lanes, each
// with one-line analyses. Picking one runs it on the FrankenPandas crates compiled to WebAssembly
// and shows the table, or the SVG plot FrankenPandas draws, with what to notice in it.
import { call } from "../client/engine";
import { labDatasets as datasets } from "../samples";
import { parse } from "./_parse";
import { tableHtml, type Out } from "./_table";
import { fitPlot, h, handToPlayground, highlight, latest, ms, segmented, status } from "./lib";

const shape = (csv: string) => {
  const lines = csv.split("\n");
  return { rows: lines.length - 1, columns: lines[0]!.split(",") };
};

// FrankenPandas' plot SVGs come with a white background; on this page CSS recolours them.
function plot(svg: string, label: string) {
  const box = h("div", { class: "fp-plot", html: svg });
  fitPlot(box.querySelector("svg"), label);
  return box;
}

export default function lab(el: HTMLElement) {
  let ds = datasets[0]!;
  let current = 0;

  const meta = h("div", { class: "lab-meta" });
  const list = h("ol", { class: "recipes", "aria-label": "Analyses" });
  const code = h("pre", { class: "lab-code" });
  const open = h("a", { class: "lab-open", href: "#play" }, "Edit in the playground ↓");
  const result = h("div", { class: "lab-result" });
  const note = h("p", { class: "lab-note" });
  const line = h("p", { class: "status", role: "status" });
  const switcher = segmented(
    "Dataset",
    datasets.map((d) => ({ value: d.name, label: `${d.label} · ${shape(d.csv).rows} rows` })),
    ds.name,
    (v) => {
      ds = datasets.find((d) => d.name === v)!;
      drawList();
      void run(0);
    },
  );

  el.append(
    h("div", { class: "lab-top" }, switcher, meta),
    h("div", { class: "lab-grid" }, list, h("div", { class: "lab-out" }, h("div", { class: "lab-head" }, code, open), result, note, line)),
  );
  open.addEventListener("click", () => handToPlayground(ds.recipes[current]!.code));

  function drawList() {
    const { rows, columns } = shape(ds.csv);
    meta.replaceChildren(
      h("p", {}, ds.source),
      h("p", { class: "lab-cols" }, h("b", {}, `${rows} × ${columns.length}`), ...columns.map((c) => h("code", {}, c))),
    );
    list.replaceChildren(
      ...ds.recipes.map((r, i) =>
        h("li", {}, h("button", { type: "button", class: "recipe", "aria-pressed": String(i === current), onclick: () => void run(i) }, h("b", {}, r.title), h("code", {}, r.code.replace(/^\w+/, "…")))),
      ),
    );
  }

  const run = latest(async (i: number) => {
    current = i;
    const r = ds.recipes[i]!;
    list.querySelectorAll<HTMLButtonElement>(".recipe").forEach((b, j) => b.setAttribute("aria-pressed", String(j === i)));
    code.innerHTML = `<span class="prompt">&gt;&gt;&gt;</span> ${highlight(r.code)}`;
    note.textContent = "";
    el.classList.add("busy");
    status(line, "Running…", "wait");
    try {
      const reply = await call<Out & { ok: boolean; error?: string; kind?: string; svg?: string }>("core", {
        op: "run",
        tables: { [ds.name]: ds.csv },
        ...parse(r.code, [ds.name]),
      });
      if (!reply.ok) throw Error(reply.error);
      const d = reply.data;
      const rows = shape(ds.csv).rows;
      let out = "a plot";
      if (d.kind === "svg" && d.svg) {
        result.replaceChildren(plot(d.svg, `${r.title}: a plot drawn by FrankenPandas`));
      } else {
        result.replaceChildren(h("div", { html: tableHtml(d, { maxRows: 10, label: r.title }) }));
        const o = d as { kind?: string; cells?: unknown[]; values?: unknown[] };
        out = o.kind === "frame" ? `${o.cells?.length ?? 0} rows` : o.kind === "series" ? `${o.values?.length ?? 0} values` : "one value";
      }
      note.textContent = r.note;
      status(line, `${rows} rows in, ${out} out, in ${ms(reply.ms)}, in this tab.`, "ok");
    } catch (e) {
      result.replaceChildren();
      status(line, `The engine could not run this: ${e instanceof Error ? e.message : e}`, "err");
    } finally {
      el.classList.remove("busy");
    }
  });

  drawList();
  return run(0);
}
