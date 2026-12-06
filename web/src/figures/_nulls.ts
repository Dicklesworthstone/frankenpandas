// The missing-data figure's markup: Kleene `&` and `|` over True, False and NA, and a column's
// validity bitmap, both from the engine's `logic` answer. String functions, so the build draws the
// figure from the answer it computes at build time, and the figure redraws it on every toggle.
import type { Cell, ScalarOut, SeriesOut } from "./_table";
import { esc, ROOM_MS, statusHtml } from "./lib";

export interface Logic {
  kleene: { a: Cell[]; b: Cell[]; and: SeriesOut; or: SeriesOut; dtype: string };
  mask: { bits: boolean[]; words: string[]; valid: number; len: number; dtype: string; sum: ScalarOut; mean: ScalarOut; count: number };
}

/** The column the figure starts from, and the request for it. */
export const START: (number | null)[] = [12, 7, 3, null, 20, 9, 14, 5, 11, null, 16, 6, 4, 10, null, 2];
export const logicRequest = (values: (number | null)[]) => ({ op: "logic", values });
/** The status line after an answer that took `t`. */
export const computed = (t: string) => `Computed by FrankenPandas in ${t}, in this tab.`;

export function truthHtml(k: Logic["kleene"]) {
  const label = (c: Cell) => esc(c.na ? "NA" : c.t);
  const grid = (name: string, sym: string, out: SeriesOut) => {
    const head = `<tr><th scope="col" class="corner"><code>a ${esc(sym)} b</code></th>${[0, 1, 2].map((j) => `<th scope="col">${label(k.b[j]!)}</th>`).join("")}</tr>`;
    const rows = [0, 3, 6].map((i) => {
      const cells = [0, 1, 2].map((j) => {
        const c = out.values[i + j]!;
        const touchesNa = k.a[i + j]!.na || k.b[i + j]!.na;
        return `<td class="${c.na ? "na" : touchesNa ? "decided" : c.t === "True" ? "t" : "f"}">${label(c)}</td>`;
      });
      return `<tr><th scope="row">${label(k.a[i]!)}</th>${cells.join("")}</tr>`;
    });
    return `<table class="kleene" aria-label="${esc(`${name}: a ${sym} b`)}"><thead>${head}</thead><tbody>${rows.join("")}</tbody></table>`;
  };
  return `<h3>Three-valued logic</h3><p class="muted">Rows are a, columns are b. Green cells have an NA input and still a definite answer: one side settles the result whatever the missing value is.</p><div class="kleene-pair">${grid("and", "&", k.and)}${grid("or", "|", k.or)}</div>`;
}

/**
 * The column's cells (pressed means missing), its first 64-bit validity word, and three reductions.
 * `inert`: drawn by the build, before the figure can answer a press.
 */
export function maskHtml(m: Logic["mask"], shown: (number | null)[], inert = false) {
  // The name is the visible value and bit, then the row.
  const cells = shown.map(
    (v, i) =>
      `<button type="button" class="cell${v === null ? " na" : ""}" aria-pressed="${v === null}" data-i="${i}"><span class="v">${v === null ? "NaN" : v}</span><span class="bit">${m.bits[i] ? "1" : "0"}</span><span class="sr">, row ${i}, ${v === null ? "missing" : "present"}</span></button>`,
  );
  const word = m.words[0] ?? "0".repeat(16);
  const bin = BigInt("0x" + word).toString(2).padStart(64, "0");
  const used = m.len;
  // 64 digits read aloud help no one; the hex beside them carries the same word.
  const wordHtml = `<div class="word"><span class="word-l">word 0, bit 63 → bit 0</span><code class="bin" aria-hidden="true"><span class="unused">${bin.slice(0, 64 - used)}</span><span class="used">${bin.slice(64 - used)}</span></code><code class="hex">0x${esc(word)}</code></div>`;
  const reduce = [
    ["count()", String(m.count), `popcount of the word: ${m.valid} of ${m.len}`],
    ["sum()", m.sum.value?.t ?? "–", "skips missing rows"],
    ["mean()", m.mean.value?.t ?? "–", `sum ÷ ${m.count}, not ÷ ${m.len}`],
  ]
    .map(([name, value, note]) => `<div><dt><code>${name}</code></dt><dd>${esc(value!)}<small>${esc(note!)}</small></dd></div>`)
    .join("");
  return `<h3>The validity bitmap</h3><p class="muted">Press a value to make it missing, or to bring it back. Each row is one bit: 1 present, 0 missing.</p><div class="cells" role="group" aria-label="Column values"${inert ? " inert" : ""}>${cells.join("")}</div>${wordHtml}<dl class="reduce">${reduce}</dl>`;
}

/** The figure as the page first shows it: the engine's answer for START, and a status line that
 * keeps the height of the one its first answer in the browser writes. */
export const nullsHtml = (first: Logic) =>
  `<div class="nulls-grid"><div class="truth">${truthHtml(first.kleene)}</div><div class="mask">${maskHtml(first.mask, START, true)}</div></div>${statusHtml(computed(ROOM_MS))}`;
