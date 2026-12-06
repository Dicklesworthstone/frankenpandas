// Two editable Series, combined by Series::add_with_policy (and sub/mul/div) with an evidence
// ledger attached. The alignment plan is drawn as arcs from each input row to the answer row it
// feeds (_arcs.ts), with the answer's values in the middle; the ledger's witness sits beside the
// two editors. The build drew all of it from the engine's answer for the first starting point; this
// wires it, asks the engine again for the timing, and redraws on every edit.
import { call } from "../client/engine";
import { alignPresets, type AlignPreset } from "../samples";
import { alignLine, alignRequest, arcs, editorHtml, ledgerHtml, MAX_ROWS, OPS, rowsOf, type AlignReply, type Op, type Row, type Side } from "./_arcs";
import { tableHtml } from "./_table";
import { adoptSegmented, latest, ms, part, status, wake } from "./lib";

type Label = string | number;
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

export default function align(el: HTMLElement) {
  let left: Side = structuredClone(alignPresets[0]!.left);
  let right: Side = structuredClone(alignPresets[0]!.right);
  let op: Op = "add";
  // The inputs whose answer is on show: the build's, until another is drawn. Asking again only
  // updates the status line.
  const key = (a: Side, b: Side, o: Op) => JSON.stringify([a, b, o]);
  let drawn = key(left, right, op);

  // The picture (kept at the top of the figure, so the controls and editors below it move nothing
  // above them), the status line that announces each result, a refusal under the picture, the two
  // editors and the witness.
  const stage = part(el, "[data-arcs]");
  const presets = part(el, ".align-controls .chips");
  const presetButtons = [...presets.querySelectorAll<HTMLButtonElement>("button")];
  const line = part(el, ".align-controls + .status");
  const refusal = part(el, ".arc-error");
  const editA = part(el, '[data-side="a"]');
  const editB = part(el, '[data-side="b"]');
  const ledger = part(el, ".ledger");
  presets.addEventListener("click", (e) => {
    const b = (e.target as Element).closest<HTMLElement>(".chip");
    if (b) usePreset(alignPresets[Number(b.dataset.i)]!, Number(b.dataset.i));
  });
  adoptSegmented<Op>(part(el, ".align-controls .seg"), (v) => {
    op = v;
    void run();
  });
  const paint = (a: Side, b: Side, rows: Row[], sym: string, dtype?: string) => {
    stage.innerHTML = arcs(a, b, rows, { sym, dtype, id: "arc-w", fade: true }) + arcs(a, b, rows, { sym, dtype, narrow: true, id: "arc-n", fade: true });
  };

  /** Wires an editor drawn by editorHtml to `side`. */
  function wire(box: HTMLElement, name: "a" | "b", side: Side) {
    box.querySelectorAll("tbody tr").forEach((tr, i) => {
      const [lab, val] = tr.querySelectorAll("input");
      lab!.addEventListener("input", () => {
        side.index[i] = toLabel(lab!.value);
        void run();
      });
      val!.addEventListener("input", () => {
        const { value, problem } = readValue(val!.value);
        if (problem) val!.setAttribute("aria-invalid", "true");
        else val!.removeAttribute("aria-invalid");
        val!.title = problem;
        side.values[i] = value;
        void run();
      });
      tr.querySelector("button.x")!.addEventListener("click", () => {
        side.index.splice(i, 1);
        side.values.splice(i, 1);
        draw();
        void run();
        // The pressed button is gone; focus the row that took its place, or the add button.
        const xs = box.querySelectorAll<HTMLButtonElement>("button.x");
        const near = xs[Math.min(i, xs.length - 1)];
        (near && !near.disabled ? near : box.querySelector<HTMLButtonElement>("button.add"))?.focus();
      });
    });
    box.querySelector("button.add")!.addEventListener("click", () => {
      if (side.index.length >= MAX_ROWS) return;
      const used = new Set(side.index.map(String));
      const next = "abcdefghijklmnopqrstuvwxyz".split("").find((c) => !used.has(c)) ?? "z";
      side.index.push(next);
      side.values.push(side.index.length);
      draw();
      void run();
      (box.querySelectorAll("input.lab")[side.index.length - 1] as HTMLInputElement | undefined)?.focus();
    });
  }
  function editor(box: HTMLElement, name: "a" | "b", side: Side) {
    box.innerHTML = editorHtml(name, side);
    wire(box, name, side);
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
    const asked = key(a, b, op);
    try {
      const reply = await call<AlignReply>("core", alignRequest(op, a, b));
      const d = reply.data;
      if (!reply.ok) {
        paint(a, b, [], sym);
        refusal.innerHTML = tableHtml({ kind: "error", text: reply.error ?? "error" });
        ledger.replaceChildren();
        drawn = "";
        status(line, "FrankenPandas refused these inputs.", "err");
        return;
      }
      if (asked !== drawn) {
        if (d.result.kind === "series") refusal.replaceChildren();
        else refusal.innerHTML = tableHtml(d.result);
        paint(a, b, rowsOf(d.plan, d.result), sym, d.result.kind === "series" ? d.result.dtype : undefined);
        ledger.innerHTML = ledgerHtml(d.ledger);
        drawn = asked;
      }
      status(line, alignLine(d.plan, ms(reply.ms)), "ok");
    } catch (e) {
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    }
  });

  wire(editA, "a", left);
  wire(editB, "b", right);
  wake(el);
  void run();
}
