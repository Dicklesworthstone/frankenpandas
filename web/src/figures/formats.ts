// Writes the orders frame in every format FrankenPandas supports in WebAssembly and reads each one
// back with its own reader; then draws the frame with the native SVG plotting. Uses the second,
// larger engine (fp-io.wasm), fetched when the reader asks for it.
import { call, engines, kb, loaded } from "../client/engine";
import { orders } from "../samples";
import { h, latest, ms, segmented, status } from "./lib";

interface Trip {
  same: { name: string; dtype: string; dtype_kept: boolean }[];
  changed: { name: string; why: string }[];
  extra: string[];
  shape: [number, number];
  error?: string;
}
interface Format {
  id: string;
  label: string;
  binary?: boolean;
  bytes?: number;
  preview?: string;
  write_us?: number;
  read_us?: number | null;
  round_trip?: Trip | null;
  error?: string;
}

const magic: Record<string, string> = {
  parquet: "starts with the magic bytes PAR1",
  feather: "starts with ARROW1, the Arrow IPC file magic",
  arrow: "begins with the 0xFFFFFFFF continuation marker of an Arrow IPC stream message",
  excel: "is a ZIP container (PK), as every .xlsx file is",
  pickle: "is a protocol-3 pickle of FrankenPandas' own typed snapshot (dtypes, masks, axis names); it is not a pandas DataFrame object",
  stata: "begins with the <stata_dta> tag of Stata's 117-and-later file format",
};

// The engine's labels, in its order, for the placeholders shown before it runs.
const IDLE = ["CSV", "JSON (records)", "JSON Lines", "HTML", "XML", "Markdown", "LaTeX", "Parquet", "Feather (Arrow IPC file)", "Arrow IPC stream", "Excel (.xlsx)", "pickle", "Stata (.dta)"];

export default function formats(el: HTMLElement) {
  const size = kb(engines.io.compressed);
  const go = h("button", { type: "button", class: "btn go" }, `Write and read back every format`);
  const note = h("p", { class: "muted" }, `Downloads the IO engine once: ${size} compressed, with the Arrow, Parquet and Excel code.`);
  // Until the engine runs, the tiles are placeholders and the pane says what will happen.
  const tiles = h("div", { class: "tiles", tabindex: 0, role: "region", "aria-label": `The ${IDLE.length} formats, not written yet` }, ...IDLE.map((label) => h("div", { class: "tile idle", "aria-hidden": "true" }, h("b", {}, label), h("span", {}, "not written yet"), h("small", {}, "waiting"))));
  const pane = h(
    "div",
    { class: "fmt-pane" },
    h("h3", {}, "One frame, thirteen files"),
    h("p", { class: "trip" }, `The button writes the 12-row orders table in each format, then reads every file back with FrankenPandas' own reader and compares each value and dtype with the original. Nothing leaves this tab.`),
    h("pre", { class: "preview", tabindex: 0, role: "region", "aria-label": "The input, as CSV" }, orders),
  );
  const line = h("p", { class: "status", role: "status" });
  const plotBox = h("div", { class: "plot" });
  el.append(h("div", { class: "fig-controls" }, go, note), line, h("div", { class: "fmt-grid" }, tiles, pane), plotBox);

  let rows: Format[] = [];
  let pick = 0;
  let tabs: HTMLButtonElement[] = [];

  // The tabs are built once per run; choosing one updates them in place, so the tab that was
  // pressed keeps keyboard focus.
  function drawTiles() {
    tiles.classList.remove("running");
    tiles.removeAttribute("tabindex");
    tiles.setAttribute("role", "tablist");
    tiles.setAttribute("aria-label", "Formats");
    pane.id = "fmt-pane";
    pane.setAttribute("role", "tabpanel");
    tabs = rows.map((f, i) => {
      const t = f.round_trip;
      const ok = f.error ? "bad" : !t ? "write" : t.error || t.changed.length ? "bad" : "ok";
      return h(
        "button",
        { type: "button", role: "tab", id: `fmt-tab-${i}`, "aria-controls": "fmt-pane", class: `tile ${ok}`, onclick: () => select(i) },
        h("b", {}, f.label),
        h("span", {}, f.error ? "error" : `${f.bytes!.toLocaleString("en-US")} bytes`),
        h("small", {}, ok === "ok" ? "read back equal" : ok === "write" ? "write only" : "differs"),
      );
    });
    tiles.replaceChildren(...tabs);
  }
  tiles.addEventListener("keydown", (e) => {
    if (!tabs.length) return;
    const n = tabs.length;
    const to =
      e.key === "ArrowRight" || e.key === "ArrowDown" ? (pick + 1) % n
      : e.key === "ArrowLeft" || e.key === "ArrowUp" ? (pick - 1 + n) % n
      : e.key === "Home" ? 0
      : e.key === "End" ? n - 1
      : -1;
    if (to < 0) return;
    e.preventDefault();
    select(to, true);
  });

  function select(i: number, focus = false) {
    pick = i;
    tabs.forEach((b, j) => {
      b.setAttribute("aria-selected", String(i === j));
      b.tabIndex = i === j ? 0 : -1;
    });
    pane.setAttribute("aria-labelledby", `fmt-tab-${i}`);
    if (focus) tabs[i]?.focus();
    const f = rows[i]!;
    if (f.error) {
      pane.replaceChildren(h("h3", {}, f.label), h("p", { class: "out-error" }, f.error));
      return;
    }
    const t = f.round_trip;
    const trip = !t
      ? h("p", { class: "muted" }, "FrankenPandas writes this format; it is an output format in pandas too, with no reader to round-trip through.")
      : t.error
        ? h("p", { class: "out-error" }, t.error)
        : h(
            "p",
            { class: "trip" },
            `Read back as ${t.shape[0]} rows × ${t.shape[1]} columns. `,
            t.changed.length ? `Changed: ${t.changed.map((c) => `${c.name} (${c.why})`).join(", ")}. ` : `All ${t.same.length} columns came back with equal values${t.same.every((c) => c.dtype_kept) ? " and the same dtypes" : ""}. `,
            t.extra.length ? `The extra column ${t.extra.map((x) => `“${x}”`).join(", ")} is the row index, which this writer includes by default; pandas does the same.` : "",
          );
    pane.replaceChildren(
      h("h3", {}, f.label, h("span", { class: "fmt-meta" }, `${f.bytes!.toLocaleString("en-US")} bytes · write ${ms((f.write_us ?? 0) / 1000)}${f.read_us != null ? ` · read ${ms(f.read_us / 1000)}` : ""}`)),
      trip,
      f.binary ? h("p", { class: "muted" }, `First 48 bytes, in hex. The file ${magic[f.id] ?? "is binary"}.`) : "",
      h("pre", { class: `preview${f.binary ? " hex" : ""}`, tabindex: 0, role: "region", "aria-label": `${f.label} file, ${f.binary ? "first bytes" : "start of the text"}` }, f.preview ?? ""),
    );
  }

  // aria-disabled rather than disabled while it runs, so keyboard focus stays on the button.
  let running = false;
  async function runAll() {
    if (running) return;
    running = true;
    go.setAttribute("aria-disabled", "true");
    if (!rows.length) tiles.classList.add("running");
    status(line, loaded("io") ? "Writing and reading…" : `Fetching the IO engine (${size})…`, "wait");
    try {
      const reply = await call<{ formats: Format[] }>("io", { op: "io", csv: orders });
      if (!reply.ok) throw Error(reply.error);
      if (!reply.data.formats.length) throw Error("the engine wrote no formats");
      rows = reply.data.formats;
      drawTiles();
      select(0);
      const back = rows.filter((f) => f.round_trip && !f.round_trip.error && !f.round_trip.changed.length).length;
      status(line, `${rows.length} formats written, ${back} read back with every value equal, in ${ms(reply.ms)} in this tab.`, "ok");
      go.textContent = "Run again";
      drawPlotControls();
    } catch (e) {
      tiles.classList.remove("running");
      status(line, `The IO engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    } finally {
      go.removeAttribute("aria-disabled");
      running = false;
    }
  }
  go.addEventListener("click", () => void runAll());

  let plotDrawn = false;
  function drawPlotControls() {
    if (plotDrawn) return;
    plotDrawn = true;
    const out = h("div", { class: "plot-svg" });
    const pl = h("p", { class: "status", role: "status" });
    // One drawing at a time, so the kind last chosen is the one shown.
    const draw = latest(async (kind: string) => {
      try {
        const reply = await call<{ svg: string | { error: string } }>("io", { op: "io", csv: orders, formats: [], plot: kind });
        if (reply.ok && typeof reply.data.svg === "string") {
          out.innerHTML = reply.data.svg;
          out.querySelector("svg")?.setAttribute("role", "img");
          out.querySelector("svg")?.setAttribute("aria-label", `DataFrame.plot.${kind} of the numeric columns, drawn by FrankenPandas`);
          status(pl, `Drawn by plot_render.rs in ${ms(reply.ms)}, as an SVG string; no matplotlib, no browser charting library.`, "ok");
        } else {
          status(pl, `Could not draw: ${reply.error ?? (reply.data.svg as { error: string } | undefined)?.error ?? "no drawing came back"}`, "err");
        }
      } catch (e) {
        status(pl, `The IO engine could not run: ${e instanceof Error ? e.message : e}`, "err");
      }
    });
    plotBox.replaceChildren(
      h("h3", {}, "Plots, drawn in Rust"),
      h("p", { class: "muted" }, "The same frame through DataFrame.plot. FrankenPandas renders eleven plot kinds to deterministic SVG itself; the drawing below is its unedited output."),
      segmented("Plot kind", ["bar", "line", "area", "hist", "box"].map((k) => ({ value: k, label: k })), "bar", (k) => void draw(k)),
      out,
      pl,
    );
    void draw("bar");
  }
}
