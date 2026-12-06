// Two editable Series, combined by Series::add_with_policy (and sub/mul/div) with an evidence
// ledger attached. The alignment plan is drawn as arcs from each input row to the answer row it
// feeds (_arcs.ts), with the answer's values in the middle; the ledger's witness sits beside the
// two editors.
import { call } from "../client/engine";
import { alignPresets, type AlignPreset } from "../samples";
import { arcs, type Row } from "./_arcs";
import { tableHtml, type SeriesOut } from "./_table";
import { h, latest, ms, segmented, status } from "./lib";

type Label = string | number;
interface Side {
  index: Label[];
  values: (number | null)[];
}
interface Witness {
  operation: string;
  alignment_mode: string;
  input_index_identity: { role: string; len: number; has_duplicates: boolean; fingerprint: string }[];
  output_index_identity: { len: number; has_duplicates: boolean; fingerprint: string };
  null_nan_policy: string;
  output_ordering_contract: string;
}
interface Reply {
  ok: boolean;
  error?: string;
  plan: { union: string[]; left: (number | null)[]; right: (number | null)[]; duplicates: boolean };
  result: SeriesOut | { kind: "error"; text: string };
  ledger: { records: { action: string; metrics: { posterior_compatible: number } }[]; witnesses: Witness[]; cards: string[] };
}

const OPS = [
  { value: "add", label: "a + b", sym: "+" },
  { value: "sub", label: "a − b", sym: "−" },
  { value: "mul", label: "a × b", sym: "×" },
  { value: "div", label: "a ÷ b", sym: "÷" },
] as const;
type Op = (typeof OPS)[number]["value"];
const MAX_ROWS = 8;

const toLabel = (s: string): Label => (/^-?\d+$/.test(s.trim()) ? Number(s) : s.trim());

// A typed value. Empty or "NaN" is missing on purpose; a comma works as the decimal point. Anything
// else that is not a finite number is flagged, then treated as missing.
function readValue(raw: string): { value: number | null; problem: string } {
  const v = raw.trim();
  if (v === "" || /^nan$/i.test(v)) return { value: null, problem: "" };
  const n = Number(/^[-+]?\d*,\d+$/.test(v) ? v.replace(",", ".") : v);
  if (Number.isNaN(n)) return { value: null, problem: "Not a number, so it is treated as missing (NaN)" };
  if (!Number.isFinite(n)) return { value: null, problem: "This figure sends finite numbers only, so it is treated as missing (NaN)" };
  return { value: n, problem: "" };
}
const short = (fp: string) => fp.replace(/^sha256:/, "").slice(0, 10) + "…";

export default function align(el: HTMLElement) {
  let left: Side = structuredClone(alignPresets[0]!.left);
  let right: Side = structuredClone(alignPresets[0]!.right);
  let op: Op = "add";

  const presets = h("div", { class: "chips", role: "group", "aria-label": "Starting points" });
  const presetButtons = alignPresets.map((p, i) =>
    h("button", { type: "button", class: "chip", "aria-pressed": String(i === 0), onclick: () => usePreset(p, i) }, p.label),
  );
  presets.append(...presetButtons);
  const opSeg = segmented("Operation", OPS.map((o) => ({ value: o.value, label: o.label })), op, (v) => {
    op = v;
    void run();
  });

  const editA = h("div", { class: "side", "data-side": "a" });
  const editB = h("div", { class: "side", "data-side": "b" });
  const ledger = h("div", { class: "ledger" });
  // The status line announces each result; the picture is not a live region.
  const line = h("p", { class: "status", role: "status" });
  // The picture the build drew (both inputs, waiting), redrawn here on every reply. It keeps the
  // top of the figure, so the controls and editors added below it move nothing above them.
  const stage = el.querySelector<HTMLElement>("[data-arcs]") ?? h("div", { class: "arc-stage", "data-arcs": "" });
  // A refusal (an error from the engine) shows under the picture.
  const refusal = h("div", { class: "arc-error" });
  if (!stage.isConnected) el.append(stage);
  stage.after(
    h("div", { class: "fig-controls align-controls" }, presets, opSeg),
    line,
    refusal,
    h("div", { class: "align-grid" }, editA, editB, ledger),
  );
  const paint = (a: Side, b: Side, rows: Row[], sym: string, dtype?: string) => {
    stage.innerHTML = arcs(a, b, rows, { sym, dtype, id: "arc-w" }) + arcs(a, b, rows, { sym, dtype, narrow: true, id: "arc-n" });
  };

  function editor(box: HTMLElement, name: "a" | "b", side: Side) {
    const rows = side.index.map((label, i) =>
      h(
        "tr",
        {},
        h("td", {}, h("input", { class: "lab", value: String(label), "aria-label": `${name}: label of row ${i + 1}`, maxlength: 12, oninput: (e) => {
          side.index[i] = toLabel((e.target as HTMLInputElement).value);
          void run();
        } })),
        // No inputmode: the decimal keypad on phones has no minus sign.
        h("td", {}, h("input", { class: "val", value: side.values[i] === null ? "" : String(side.values[i]), placeholder: "NaN", autocomplete: "off", "aria-label": `${name}: value of row ${i + 1} (empty for missing)`, oninput: (e) => {
          const input = e.target as HTMLInputElement;
          const { value, problem } = readValue(input.value);
          if (problem) input.setAttribute("aria-invalid", "true");
          else input.removeAttribute("aria-invalid");
          input.title = problem;
          side.values[i] = value;
          void run();
        } })),
        h("td", {}, h("button", { type: "button", class: "x", "aria-label": `Remove row ${i + 1} from ${name}`, disabled: side.index.length <= 1, onclick: () => {
          side.index.splice(i, 1);
          side.values.splice(i, 1);
          draw();
          void run();
          // The pressed button is gone; focus the row that took its place, or the add button.
          const xs = box.querySelectorAll<HTMLButtonElement>("button.x");
          const near = xs[Math.min(i, xs.length - 1)];
          (near && !near.disabled ? near : box.querySelector<HTMLButtonElement>("button.add"))?.focus();
        } }, "×")),
      ),
    );
    const add = h("button", { type: "button", class: "add", disabled: side.index.length >= MAX_ROWS, onclick: () => {
      const used = new Set(side.index.map(String));
      const next = "abcdefghijklmnopqrstuvwxyz".split("").find((c) => !used.has(c)) ?? "z";
      side.index.push(next);
      side.values.push(side.index.length);
      draw();
      void run();
      (box.querySelectorAll("input.lab")[side.index.length - 1] as HTMLInputElement | undefined)?.focus();
    } }, "+ row");
    box.replaceChildren(
      h("p", { class: "side-name" }, h("code", {}, name), h("span", {}, "Series · edit labels and values")),
      h("table", { class: "edit" }, h("thead", {}, h("tr", {}, h("th", { scope: "col" }, "label"), h("th", { scope: "col" }, "value"), h("th", { scope: "col" }, h("span", { class: "sr" }, "remove")))), h("tbody", {}, ...rows)),
      add,
    );
  }

  function draw() {
    editor(editA, "a", left);
    editor(editB, "b", right);
  }

  function usePreset(p: AlignPreset, i: number) {
    left = structuredClone(p.left);
    right = structuredClone(p.right);
    presetButtons.forEach((b, j) => b.setAttribute("aria-pressed", String(i === j)));
    draw();
    void run();
  }

  const run = latest(async () => {
    status(line, "Aligning…", "wait");
    // The inputs as sent: the reply is drawn against these, even if a row changes meanwhile.
    const a: Side = structuredClone(left);
    const b: Side = structuredClone(right);
    const sym = OPS.find((o) => o.value === op)!.sym;
    try {
      const reply = await call<Reply>("core", { op: "align", operator: op, mode: "strict", left: { name: "a", ...a }, right: { name: "b", ...b } });
      const d = reply.data;
      if (!reply.ok) {
        paint(a, b, [], sym);
        refusal.innerHTML = tableHtml({ kind: "error", text: reply.error ?? "error" });
        ledger.replaceChildren();
        status(line, "FrankenPandas refused these inputs.", "err");
        return;
      }
      if (d.result.kind === "series") refusal.replaceChildren();
      else refusal.innerHTML = tableHtml(d.result);
      paint(a, b, rowsOf(d.plan, d.result), sym, d.result.kind === "series" ? d.result.dtype : undefined);
      drawLedger(d.ledger);
      const missing = d.plan.left.filter((x) => x === null).length + d.plan.right.filter((x) => x === null).length;
      status(
        line,
        `${d.plan.union.length} aligned rows${d.plan.duplicates ? ", repeated labels paired with every match" : ""}${missing ? `, ${missing} filled with NaN because one side lacks the label` : ""}. ${ms(reply.ms)} in this tab.`,
        "ok",
      );
    } catch (e) {
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    }
  });

  /**
   * The answer's rows in the answer's order, each with the positions the plan gives it in a and b.
   * The plan lists the union as aligned; the answer may sort it (pandas sorts the union of two
   * different indexes), so rows are matched by label, and a repeated label by its occurrence.
   */
  function rowsOf(p: Reply["plan"], out: Reply["result"]): Row[] {
    const key = (labels: string[]) => {
      const seen = new Map<string, number>();
      return labels.map((l) => {
        const k = seen.get(l) ?? 0;
        seen.set(l, k + 1);
        return `${l}\u0000${k}`;
      });
    };
    const planKeys = key(p.union);
    if (out.kind !== "series") return p.union.map((label, i) => ({ label, left: p.left[i] ?? null, right: p.right[i] ?? null }));
    const at = new Map(planKeys.map((k, i) => [k, i]));
    return key(out.index).map((k, r) => {
      const i = at.get(k) ?? r;
      const c = out.values[r];
      return { label: out.index[r]!, left: p.left[i] ?? null, right: p.right[i] ?? null, value: c?.t ?? "", na: Boolean(c?.na) };
    });
  }

  // The witness as a receipt: what ran, both inputs' fingerprints and the answer's.
  function drawLedger(l: Reply["ledger"]) {
    const w = l.witnesses[0];
    const rec = l.records[0];
    const fp = (role: string, len: number, dup: boolean, print: string) =>
      h("div", { class: "rc-row" }, h("dt", {}, role), h("dd", {}, h("span", { class: "rc-n" }, `${len} label${len === 1 ? "" : "s"}${dup ? ", repeats" : ""}`), h("code", { title: print }, short(print))));
    ledger.replaceChildren(
      h("p", { class: "rc-head" }, h("span", {}, "Witness"), h("b", {}, w ? w.operation : "none")),
      w
        ? h(
            "dl",
            { class: "receipt-l" },
            h("div", { class: "rc-row" }, h("dt", {}, "alignment"), h("dd", {}, `${w.alignment_mode}, by label`)),
            ...w.input_index_identity.map((x) => fp(`${x.role === "left" ? "a" : "b"} index`, x.len, x.has_duplicates, x.fingerprint)),
            fp("answer", w.output_index_identity.len, w.output_index_identity.has_duplicates, w.output_index_identity.fingerprint),
            rec ? h("div", { class: "rc-row" }, h("dt", {}, "decision"), h("dd", {}, h("b", {}, rec.action), ` · posterior ${(rec.metrics.posterior_compatible * 100).toFixed(1)}%`)) : "",
          )
        : h("p", { class: "muted" }, "No witness was recorded."),
    );
  }

  draw();
  void run();
}
