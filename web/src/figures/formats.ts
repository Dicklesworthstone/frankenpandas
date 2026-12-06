// Writes the orders frame in every format FrankenPandas supports in WebAssembly and reads each one
// back with its own reader. The figure's frame (button, counters, a tile per format, the pane) is
// drawn by home.ts at build time; this fills it in, so nothing moves when the engine answers. Uses
// the second, larger engine (fp-io.wasm), fetched when the reader asks for it.
import { call, engines, kb, loaded } from "../client/engine";
import { orders } from "../samples";
import { h, ms, status } from "./lib";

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

const outcome = (f: Format) => {
  const t = f.round_trip;
  return f.error ? "bad" : !t ? "write" : t.error || t.changed.length ? "bad" : "ok";
};
const said = { ok: "✓ equal", write: "written", bad: "differs" } as const;

export default function formats(el: HTMLElement) {
  const need = <T extends Element>(sel: string) => {
    const x = el.querySelector<T>(sel);
    if (!x) throw Error(`the figure is missing ${sel}`);
    return x;
  };
  const go = need<HTMLButtonElement>(".btn.go");
  const tiles = need<HTMLElement>(".fr-tiles");
  const pane = need<HTMLElement>(".fr-pane");
  const inner = need<HTMLElement>(".fr-in");
  const line = need<HTMLElement>(".fr-status");
  const buttons = [...tiles.querySelectorAll<HTMLButtonElement>(".fr-tile")];
  const count = (k: string) => need<HTMLElement>(`[data-k="${k}"]`);
  const size = kb(engines.io.compressed);
  need<HTMLElement>(".fr-size").textContent = `IO engine: ${size}, compressed`;
  go.disabled = false;
  buttons.forEach((b) => (b.disabled = false));

  let rows: Format[] = [];
  let pick = -1;
  // Each tile's format, once the engine has written it (the tiles hold the engine's ids).
  const formatOf = (b: HTMLButtonElement) => rows.find((f) => f.id === b.dataset.id);

  function fillTiles() {
    tiles.setAttribute("role", "tablist");
    tiles.setAttribute("aria-label", "Formats");
    pane.id = "fr-pane";
    pane.setAttribute("role", "tabpanel");
    const most = Math.max(1, ...rows.map((f) => f.bytes ?? 0));
    buttons.forEach((b, i) => {
      const f = formatOf(b);
      const ok = f ? outcome(f) : "bad";
      b.className = `fr-tile ${ok}`;
      b.setAttribute("role", "tab");
      b.id = `fr-tab-${i}`;
      b.setAttribute("aria-controls", "fr-pane");
      b.querySelector(".fr-st")!.textContent = f ? said[ok] : "not run";
      b.querySelector<HTMLElement>(".fr-bar i")!.style.setProperty("--w", String((f?.bytes ?? 0) / most));
      b.querySelector(".fr-bytes")!.textContent = f?.bytes != null ? `${f.bytes.toLocaleString("en-US")} bytes` : "error";
    });
  }
  tiles.addEventListener("keydown", (e) => {
    if (!rows.length) return;
    const n = buttons.length;
    const at = Math.max(0, pick);
    const to =
      e.key === "ArrowRight" || e.key === "ArrowDown" ? (at + 1) % n
      : e.key === "ArrowLeft" || e.key === "ArrowUp" ? (at - 1 + n) % n
      : e.key === "Home" ? 0
      : e.key === "End" ? n - 1
      : -1;
    if (to < 0) return;
    e.preventDefault();
    select(to, true);
  });

  function select(i: number, focus = false) {
    pick = i;
    buttons.forEach((b, j) => {
      b.setAttribute("aria-selected", String(i === j));
      b.tabIndex = i === j ? 0 : -1;
    });
    pane.setAttribute("aria-labelledby", `fr-tab-${i}`);
    if (focus) buttons[i]?.focus();
    const f = formatOf(buttons[i]!);
    if (!f || f.error) {
      inner.replaceChildren(h("div", { class: "fr-info" }, h("p", { class: "fr-h" }, h("b", {}, f?.label ?? buttons[i]!.dataset.id ?? "")), h("p", { class: "out-error" }, f?.error ?? "The engine did not write this format.")));
      return;
    }
    const t = f.round_trip;
    const cols = t && !t.error
      ? h(
          "ul",
          { class: "fr-cols", "aria-label": "Columns read back" },
          ...t.same.map((c) => h("li", { class: c.dtype_kept ? "ok" : "warn" }, h("code", {}, c.name), h("span", {}, c.dtype), h("i", { "aria-label": c.dtype_kept ? "dtype kept" : "dtype changed" }, c.dtype_kept ? "✓" : "≠"))),
          ...t.changed.map((c) => h("li", { class: "bad" }, h("code", {}, c.name), h("span", {}, c.why))),
        )
      : "";
    const trip = !t
      ? h("p", { class: "trip" }, `FrankenPandas writes ${f.label}; pandas has no reader for it either, so there is nothing to read back. The file starts like this.`)
      : t.error
        ? h("p", { class: "out-error" }, t.error)
        : h(
            "p",
            { class: "trip" },
            `Read back as ${t.shape[0]} rows × ${t.shape[1]} columns. `,
            t.changed.length ? `Changed: ${t.changed.map((c) => c.name).join(", ")}. ` : `Every value equal${t.same.every((c) => c.dtype_kept) ? ", every dtype kept" : ""}. `,
            t.extra.length ? `The extra column ${t.extra.map((x) => `“${x}”`).join(", ")} is the row index, which this writer includes by default, as pandas does.` : "",
          );
    inner.replaceChildren(
      h(
        "div",
        { class: "fr-info" },
        h("p", { class: "fr-h" }, h("b", {}, f.label), h("span", { class: "fmt-meta" }, `${f.bytes!.toLocaleString("en-US")} bytes · write ${ms((f.write_us ?? 0) / 1000)}${f.read_us != null ? ` · read ${ms(f.read_us / 1000)}` : ""}`)),
        cols,
        trip,
        f.binary ? h("p", { class: "muted" }, `First 48 bytes, in hex. The file ${magic[f.id] ?? "is binary"}.`) : "",
      ),
      h("pre", { class: `preview${f.binary ? " hex" : ""}`, tabindex: 0, role: "region", "aria-label": `${f.label} file, ${f.binary ? "first bytes" : "start of the text"}` }, f.preview ?? ""),
    );
  }

  // aria-disabled rather than disabled while it runs, so keyboard focus stays on the button.
  let running = false;
  async function runAll(show = 0) {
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
      fillTiles();
      select(show);
      const readers = rows.filter((f) => f.round_trip).length;
      const back = rows.filter((f) => outcome(f) === "ok").length;
      count("written").replaceChildren(String(rows.filter((f) => !f.error).length), h("small", {}, `/${rows.length}`));
      count("equal").replaceChildren(String(back), h("small", {}, `/${readers}`));
      count("bytes").textContent = rows.reduce((a, f) => a + (f.bytes ?? 0), 0).toLocaleString("en-US");
      count("time").textContent = ms(reply.ms);
      // The button keeps its label, so nothing beside it moves.
      status(line, `Done: every file written and read back in this tab.`, "ok");
    } catch (e) {
      status(line, `The IO engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    } finally {
      tiles.classList.remove("running");
      go.removeAttribute("aria-disabled");
      running = false;
    }
  }
  go.addEventListener("click", () => void runAll(Math.max(0, pick)));
  // Before the first run a tile starts it and then shows that format; after it, a tile is a tab.
  buttons.forEach((b, i) => b.addEventListener("click", () => (rows.length ? select(i) : void runAll(i))));
}
