// Two editable Series, combined by Series::add_with_policy (and sub/mul/div) with an evidence
// ledger attached: the alignment plan, the result, and the ledger's decision and witness.
import { call } from "../client/engine";
import { alignPresets, type AlignPreset } from "../samples";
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
  // The status line announces each result; the tables are not a live region.
  const result = h("div", { class: "side result" });
  const plan = h("div", { class: "plan" });
  const ledger = h("div", { class: "ledger" });
  const line = h("p", { class: "status", role: "status" });

  el.append(
    h("div", { class: "fig-controls" }, presets, opSeg),
    h("div", { class: "align-grid" }, editA, editB, result),
    line,
    h("div", { class: "align-lower" }, plan, ledger),
  );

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
        result.innerHTML = tableHtml({ kind: "error", text: reply.error ?? "error" });
        plan.replaceChildren();
        ledger.replaceChildren();
        status(line, "FrankenPandas refused these inputs.", "err");
        return;
      }
      const inA = new Set(a.index.map(String));
      const inB = new Set(b.index.map(String));
      if (d.result.kind === "series") {
        const marks = d.result.index.map((l) => (inA.has(l) && inB.has(l) ? "r-both" : inA.has(l) ? "r-left" : "r-right"));
        result.innerHTML = `<p class="side-name"><code>a ${sym} b</code><span>FrankenPandas' answer</span></p>` + tableHtml(d.result, { rowMarks: marks, label: `a ${sym} b` });
      } else {
        result.innerHTML = tableHtml(d.result, { label: `a ${sym} b` });
      }
      drawPlan(d.plan, d.result.kind === "series" ? d.result.index : [], a, b);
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

  function drawPlan(p: Reply["plan"], resultOrder: string[], a: Side, b: Side) {
    const cell = (pos: number | null, side: Side) => {
      const v = pos === null ? undefined : side.values[pos];
      return pos === null ? h("td", { class: "na" }, "NaN") : h("td", { class: v == null ? "na" : "n" }, v == null ? "NaN" : String(v), h("small", {}, `[${pos}]`));
    };
    const rows = p.union.map((label, i) => h("tr", {}, h("th", { scope: "row", class: "ix" }, label), cell(p.left[i] ?? null, a), cell(p.right[i] ?? null, b)));
    const sorted = resultOrder.join("\u0000") !== p.union.join("\u0000");
    plan.replaceChildren(
      h("h3", {}, "The alignment plan"),
      h("p", { class: "muted" }, "align_union pairs every label with its position on each side, or with nothing. The bracketed numbers are positions in a and b."),
      h("div", { class: "tbl" }, h("table", {}, h("thead", {}, h("tr", {}, h("th", { class: "ix", scope: "col" }, "label"), h("th", { scope: "col" }, "from a"), h("th", { scope: "col" }, "from b"))), h("tbody", {}, ...rows))),
      sorted ? h("p", { class: "muted" }, "The answer lists the labels in a different order from the plan: when the two indexes differ, pandas sorts their union, and FrankenPandas follows the same contract (stated in the witness).") : "",
    );
  }

  function drawLedger(l: Reply["ledger"]) {
    const w = l.witnesses[0];
    const rec = l.records[0];
    ledger.replaceChildren(
      h("h3", {}, "What the ledger recorded"),
      w
        ? h(
            "dl",
            { class: "witness" },
            h("dt", {}, "operation"), h("dd", {}, h("code", {}, w.operation), ` · ${w.alignment_mode} alignment`),
            ...w.input_index_identity.flatMap((x) => [h("dt", {}, `${x.role === "left" ? "a" : "b"} index`), h("dd", {}, `${x.len} labels${x.has_duplicates ? ", with repeats" : ""} · `, h("code", { title: x.fingerprint }, short(x.fingerprint)))]),
            h("dt", {}, "output index"), h("dd", {}, `${w.output_index_identity.len} labels${w.output_index_identity.has_duplicates ? ", with repeats" : ""} · `, h("code", { title: w.output_index_identity.fingerprint }, short(w.output_index_identity.fingerprint))),
            h("dt", {}, "ordering"), h("dd", {}, w.output_ordering_contract),
            h("dt", {}, "missing values"), h("dd", {}, w.null_nan_policy),
          )
        : h("p", { class: "muted" }, "No witness was recorded."),
      rec ? h("p", { class: "decision" }, `Admission decision: `, h("b", {}, rec.action), ` (posterior ${(rec.metrics.posterior_compatible * 100).toFixed(1)}% that the join is within bounds). The safety chapter shows how that number is computed.`) : "",
    );
  }

  draw();
  void run();
}
