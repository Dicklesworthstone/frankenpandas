// Missing data: Kleene `&` and `|` over True, False and NA, computed by Series::and / Series::or;
// and a column whose missing cells you toggle, with the validity bits FrankenPandas keeps for it.
import { call } from "../client/engine";
import type { Cell, ScalarOut, SeriesOut } from "./_table";
import { h, latest, ms, status } from "./lib";

interface Reply {
  kleene: { a: Cell[]; b: Cell[]; and: SeriesOut; or: SeriesOut; dtype: string };
  mask: { bits: boolean[]; words: string[]; valid: number; len: number; dtype: string; sum: ScalarOut; mean: ScalarOut; count: number };
}

const START: (number | null)[] = [12, 7, 3, null, 20, 9, 14, 5, 11, null, 16, 6, 4, 10, null, 2];

export default function nulls(el: HTMLElement) {
  const values = [...START];
  const truth = h("div", { class: "truth" });
  const mask = h("div", { class: "mask" });
  const line = h("p", { class: "status", role: "status" });
  el.append(h("div", { class: "nulls-grid" }, truth, mask), line);

  let kleeneDrawn = false;
  const run = latest(async () => {
    // The values as sent, so each drawing pairs values with the bits computed for them.
    const sent = [...values];
    try {
      const reply = await call<Reply>("core", { op: "logic", values: sent });
      if (!reply.ok) throw Error(reply.error);
      if (!kleeneDrawn) {
        drawKleene(reply.data.kleene);
        kleeneDrawn = true;
      }
      drawMask(reply.data.mask, sent);
      status(line, `Computed by FrankenPandas in ${ms(reply.ms)}, in this tab.`, "ok");
    } catch (e) {
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    }
  });

  function drawKleene(k: Reply["kleene"]) {
    const label = (c: Cell) => (c.na ? "NA" : c.t);
    const grid = (name: string, sym: string, out: SeriesOut) => {
      const head = h("tr", {}, h("th", { scope: "col", class: "corner" }, h("code", {}, `a ${sym} b`)), ...[0, 1, 2].map((j) => h("th", { scope: "col" }, label(k.b[j]!))));
      const rows = [0, 3, 6].map((i) =>
        h(
          "tr",
          {},
          h("th", { scope: "row" }, label(k.a[i]!)),
          ...[0, 1, 2].map((j) => {
            const c = out.values[i + j]!;
            const touchesNa = k.a[i + j]!.na || k.b[i + j]!.na;
            return h("td", { class: c.na ? "na" : touchesNa ? "decided" : c.t === "True" ? "t" : "f" }, label(c));
          }),
        ),
      );
      return h("table", { class: "kleene", "aria-label": `${name}: a ${sym} b` }, h("thead", {}, head), h("tbody", {}, ...rows));
    };
    truth.replaceChildren(
      h("h3", {}, "Three-valued logic"),
      h("p", { class: "muted" }, "Rows are a, columns are b. Green cells have an NA input and still a definite answer: one side settles the result whatever the missing value is."),
      h("div", { class: "kleene-pair" }, grid("and", "&", k.and), grid("or", "|", k.or)),
    );
  }

  function drawMask(m: Reply["mask"], shown: (number | null)[]) {
    // The cells are rebuilt each time; keyboard focus goes back to the cell that had it.
    const old = [...mask.querySelectorAll("button.cell")];
    const focused = old.indexOf(document.activeElement as Element);
    // The name is the visible value and bit, then the row; pressed means the value is missing.
    const cells = shown.map((v, i) =>
      h(
        "button",
        {
          type: "button",
          class: `cell${v === null ? " na" : ""}`,
          "aria-pressed": String(v === null),
          onclick: () => {
            values[i] = values[i] === null ? (START[i] ?? i + 1) : null;
            void run();
          },
        },
        h("span", { class: "v" }, v === null ? "NaN" : String(v)),
        h("span", { class: "bit" }, m.bits[i] ? "1" : "0"),
        h("span", { class: "sr" }, `, row ${i}, ${v === null ? "missing" : "present"}`),
      ),
    );
    const word = m.words[0] ?? "0".repeat(16);
    const bin = BigInt("0x" + word).toString(2).padStart(64, "0");
    const used = m.len;
    mask.replaceChildren(
      h("h3", {}, "The validity bitmap"),
      h("p", { class: "muted" }, "Press a value to make it missing, or to bring it back. Each row is one bit: 1 present, 0 missing."),
      h("div", { class: "cells", role: "group", "aria-label": "Column values" }, ...cells),
      h(
        "div",
        { class: "word" },
        h("span", { class: "word-l" }, "word 0, bit 63 → bit 0"),
        // 64 digits read aloud help no one; the hex below carries the same word.
        h("code", { class: "bin", "aria-hidden": "true" }, h("span", { class: "unused" }, bin.slice(0, 64 - used)), h("span", { class: "used" }, bin.slice(64 - used))),
        h("code", { class: "hex" }, `0x${word}`),
      ),
      h(
        "dl",
        { class: "reduce" },
        h("div", {}, h("dt", {}, h("code", {}, "count()")), h("dd", {}, String(m.count), h("small", {}, `popcount of the word: ${m.valid} of ${m.len}`))),
        h("div", {}, h("dt", {}, h("code", {}, "sum()")), h("dd", {}, m.sum.value?.t ?? "–", h("small", {}, "skips missing rows"))),
        h("div", {}, h("dt", {}, h("code", {}, "mean()")), h("dd", {}, m.mean.value?.t ?? "–", h("small", {}, `sum ÷ ${m.count}, not ÷ ${m.len}`))),
      ),
    );
    if (focused >= 0) cells[focused]?.focus();
  }

  void run();
}
