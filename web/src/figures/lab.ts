// Real data through the real engine: Palmer Penguins, FrankenPandas' own benchmark lanes, or a CSV
// the reader drops in, each with one-line analyses. Picking one runs it on the FrankenPandas crates
// compiled to WebAssembly and shows the table, or the SVG plot FrankenPandas draws, with what to
// notice in it. A reader's file is read in the tab, in the worker, and goes nowhere else. The build
// drew the lab with its first analysis answered (_lab.ts); this wires it, and asks the engine again
// for the timing.
import { call, kb } from "../client/engine";
import type { Recipe } from "../samples";
import { builtIn, countRows, labCodeHtml, labLine, labListHtml, labMetaHtml, labOut, labRequest, labResultHtml, LIMIT, MINE, type LabReply, type LabSet } from "./_lab";
import { parse } from "./_parse";
import { adoptSegmented, h, handToPlayground, latest, ms, part, status, userTables, wake } from "./lib";

// How long the tour stays on each analysis.
const DWELL = 3600;

/** A column name as a Python string literal. */
const lit = (s: string) => JSON.stringify(s);
/**
 * Analyses for any table, chosen from the dtypes and distinct counts the engine reported: a
 * category is a text column with 2 to 50 distinct values; a measure is a numeric column that is not
 * a row number (an integer column with a different value on every row).
 */
function recipesFor(types: [string, string][], distinct: Map<string, number>, rows: number): Recipe[] {
  const t = MINE;
  const count = (c: string) => distinct.get(c) ?? 0;
  const isNum = (d: string) => /^(u?int|float|Int|UInt|Float)/.test(d);
  // A row number: integers, all different, in a table long enough for that to mean something.
  const isId = (c: string, d: string) => /int/i.test(d) && count(c) === rows && (rows >= 50 || /(^|_)id$/i.test(c));
  const measures = types.filter(([c, d]) => isNum(d) && count(c) > 2 && !isId(c, d)).map(([c]) => c);
  const cats = types.filter(([c, d]) => !isNum(d) && count(c) >= 2 && count(c) <= 50).map(([c]) => c);
  // The category with the fewest groups (three or more, if any has that many) reads best; the
  // measure with the most distinct values is the most continuous. Ties keep the file's order.
  const [cat] = [...cats].sort((a, b) => (count(a) < 3 ? 100 : 0) + count(a) - ((count(b) < 3 ? 100 : 0) + count(b)));
  const [num] = [...measures].sort((a, b) => count(b) - count(a));
  const out: Recipe[] = [
    { title: "First rows", code: `${t}.head(8)`, note: "Your file as read_csv parsed it, with the dtype it inferred under each column's name." },
    { title: "Summary statistics", code: `${t}.describe()`, note: "Count, mean, spread and quartiles of every numeric column." },
    { title: "Missing values", code: `${t}.isna().sum()`, note: "The missing cells in each column." },
    { title: "Column types", code: `${t}.dtypes`, note: "The dtype read_csv inferred for each column." },
  ];
  if (cat) out.push({ title: `Most common ${cat}`, code: `${t}[${lit(cat)}].value_counts().head(8).plot.barh()`, note: `The most frequent values of ${cat}, counted and drawn by FrankenPandas.` });
  if (cat && num) out.push({ title: `Mean ${num} by ${cat}`, code: `${t}.groupby(${lit(cat)})[${lit(num)}].mean().sort_values(ascending=False)`, note: `The mean ${num} for each ${cat}, largest first.` });
  if (num) out.push({ title: `Spread of ${num}`, code: `${t}[${lit(num)}].plot.hist()`, note: `How the values of ${num} are distributed, as a histogram FrankenPandas draws.` });
  if (num) out.push({ title: `Largest ${num}`, code: `${t}.nlargest(5, ${lit(num)})`, note: `The five rows with the largest ${num}.` });
  if (measures.length >= 2) {
    out.push({
      title: "Correlations",
      code: `${t}[[${measures.slice(0, 6).map(lit).join(", ")}]].corr()`,
      note: "Pearson correlation between the numeric columns: near 1, two rise together; near -1, one falls as the other rises.",
    });
  }
  return out;
}

export default function lab(el: HTMLElement) {
  let ds = builtIn[0]!;
  let mine: LabSet | null = null;
  let current = 0;
  // The dataset the reader last chose, which a file still being read must not override.
  let wanted = ds.name;
  // Bumped whenever the view changes, so an answer that arrives for an older view is dropped.
  let view = 0;
  // The analysis whose answer is on show ("dataset:index"): the build's, until another is drawn.
  // Running it again only updates the status line.
  let drawn = `${ds.name}:0`;

  const meta = part(el, ".lab-meta");
  const list = part(el, ".recipes");
  const code = part(el, ".lab-code");
  const open = part(el, ".lab-open");
  const result = part(el, ".lab-result");
  const note = part(el, ".lab-note");
  const line = part(el, ".lab-out > .status");
  const switcher = adoptSegmented(part(el, ".lab-ctl .seg"), (v) => {
    tour(false);
    wanted = v;
    if (v === MINE) {
      if (mine) show(mine);
      else empty();
      return;
    }
    show(builtIn.find((d) => d.name === v)!);
  });
  // Its label says what a press does (play or pause), so it is a plain button, not a toggle.
  const play = part<HTMLButtonElement>(el, ".tour");
  const playLabel = play.lastElementChild!;
  play.addEventListener("click", () => tour(!touring));
  el.style.setProperty("--dwell", `${DWELL}ms`);

  // A file, dropped anywhere on the figure or chosen with a button ([data-choose]).
  const picker = part<HTMLInputElement>(el, 'input[type="file"]');
  el.addEventListener("click", (e) => {
    if ((e.target as Element).closest("[data-choose]")) picker.click();
  });
  list.addEventListener("click", (e) => {
    const b = (e.target as Element).closest<HTMLElement>(".recipe");
    if (!b) return;
    tour(false);
    void run(Number(b.dataset.i));
  });
  open.addEventListener("click", () => handToPlayground(ds.recipes[current]!.code));
  picker.addEventListener("change", () => {
    const f = picker.files?.[0];
    picker.value = "";
    if (f) void read(f);
  });
  let depth = 0;
  el.addEventListener("dragenter", (e) => {
    if (!e.dataTransfer?.types.includes("Files")) return;
    depth++;
    el.classList.add("dragging");
  });
  el.addEventListener("dragleave", () => {
    if (--depth <= 0) {
      depth = 0;
      el.classList.remove("dragging");
    }
  });
  el.addEventListener("dragover", (e) => {
    if (e.dataTransfer?.types.includes("Files")) e.preventDefault();
  });
  el.addEventListener("drop", (e) => {
    if (!e.dataTransfer?.files.length) return;
    e.preventDefault();
    depth = 0;
    el.classList.remove("dragging");
    void read(e.dataTransfer.files[0]!);
  });
  // A file let go just outside the figure would otherwise open in place of the page: elsewhere a
  // drop is refused, with the no-drop cursor.
  window.addEventListener("dragover", (e) => {
    if (!e.dataTransfer?.types.includes("Files") || el.contains(e.target as Node)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "none";
  });
  window.addEventListener("drop", (e) => {
    if (e.dataTransfer?.types.includes("Files") && !el.contains(e.target as Node)) e.preventDefault();
  });

  // The tour steps through the dataset's analyses on its own, each held for DWELL, and stops at
  // the last one, when the reader picks something, or when the figure leaves the screen.
  let touring = false;
  let timer = 0;
  function tour(on: boolean) {
    touring = on && !el.classList.contains("lab-empty");
    clearTimeout(timer);
    el.classList.toggle("touring", touring);
    playLabel.textContent = touring ? "Pause the tour" : "Play the tour";
    if (touring) void step(current + 1 < ds.recipes.length ? current + 1 : 0);
  }
  async function step(i: number) {
    await run(i);
    if (!touring) return;
    if (i + 1 >= ds.recipes.length) {
      // Let the last analysis's bar run out before the button resets.
      timer = window.setTimeout(() => tour(false), DWELL);
      return;
    }
    timer = window.setTimeout(() => touring && void step(i + 1), DWELL);
  }
  new IntersectionObserver((entries) => {
    if (touring && !entries.at(-1)!.isIntersecting) tour(false);
  }).observe(el);

  function show(d: LabSet) {
    ds = d;
    current = 0;
    view++;
    drawn = "";
    el.classList.remove("lab-empty");
    play.disabled = false;
    drawList();
    void run(0);
  }
  /** "Your own CSV" before a file: the drop zone in place of the analyses. */
  function empty() {
    view++;
    drawn = "";
    el.classList.add("lab-empty");
    play.disabled = true;
    meta.replaceChildren(h("p", {}, "Any CSV with a header row: sales, logs, survey answers, an export from a spreadsheet."));
    list.replaceChildren();
    code.textContent = "";
    result.replaceChildren();
    note.textContent = "";
    status(line, "");
  }
  /** Marks "Your own CSV" as chosen, for a file dropped while another dataset was showing. */
  function markMine() {
    const radios = [...switcher.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    radios.forEach((b, i) => {
      const on = i === radios.length - 1;
      b.setAttribute("aria-checked", String(on));
      b.tabIndex = on ? 0 : -1;
    });
  }

  // A second file dropped while the first is read wins; the first is dropped when it finishes.
  let reading = 0;
  async function read(f: File) {
    const mark = ++reading;
    tour(false);
    wanted = MINE;
    markMine();
    // An analysis still on its way would overwrite what this read reports.
    view++;
    // While it is read, the drop zone shows, unless an earlier file of the reader's is on show.
    if (ds !== mine || el.classList.contains("lab-empty")) empty();
    if (f.size > LIMIT) {
      // This file replaces any still being read, so nothing is left waiting on that one.
      el.classList.remove("busy");
      status(line, `${f.name} is ${kb(f.size)}; this page reads files up to ${LIMIT / 1e6} MB.`, "err");
      return;
    }
    el.classList.add("busy");
    status(line, `Reading ${f.name} (${kb(f.size)}) with FrankenPandas' read_csv…`, "wait");
    try {
      // Line endings as one "\n", no blank lines at the end (read_csv skips those), and no byte
      // order mark (U+FEFF, which some spreadsheets write first).
      const text = await f.text();
      const csv = `${(text.charCodeAt(0) === 0xfeff ? text.slice(1) : text).replace(/\r\n?/g, "\n").replace(/\n+$/, "")}\n`;
      const rows = countRows(csv);
      if (rows < 1) throw Error("it needs a header row and at least one row of data");
      const ask = async (src: string) => {
        const r = await call<LabReply>("core", { op: "run", large: true, tables: { [MINE]: csv }, ...parse(src, [MINE]) }, { long: true });
        if (!r.ok) throw Error(r.error);
        return r.data as unknown as { index: string[]; values: { t: string }[] };
      };
      const types = await ask(`${MINE}.dtypes`);
      const uniq = await ask(`${MINE}.nunique()`);
      if (mark !== reading) return;
      const pairs = types.index.map((c, i) => [String(c), types.values[i]!.t] as [string, string]);
      const distinct = new Map(uniq.index.map((c, i) => [String(c), Number(uniq.values[i]!.t)]));
      mine = {
        name: MINE,
        label: "Your own CSV",
        csv,
        source: `${f.name}, ${kb(f.size)}, read in this tab. Nothing was uploaded; in the playground below it is named ${MINE}.`,
        recipes: recipesFor(pairs, distinct, rows),
        rows,
        columns: pairs.map(([c]) => c),
        mine: true,
      };
      userTables.set(MINE, csv);
      document.dispatchEvent(new CustomEvent("fp:tables"));
      const radio = [...switcher.querySelectorAll<HTMLButtonElement>('[role="radio"]')].at(-1);
      if (radio) radio.textContent = `Your CSV · ${rows.toLocaleString("en-US")} rows`;
      // The reader may have picked another dataset while the file was read; it waits under its button.
      if (wanted === MINE) show(mine);
    } catch (e) {
      if (wanted === MINE && mark === reading) status(line, `FrankenPandas could not read ${f.name}: ${e instanceof Error ? e.message : e}`, "err");
    } finally {
      if (mark === reading) el.classList.remove("busy");
    }
  }

  function drawList() {
    meta.innerHTML = labMetaHtml(ds);
    list.innerHTML = labListHtml(ds, current);
  }

  const run = latest(async (i: number) => {
    current = i;
    const d = ds;
    const seen = view;
    const r = d.recipes[i]!;
    // Its answer already on show (the build's, when the figure starts): only the timing is new.
    const fresh = drawn === `${d.name}:${i}`;
    list.querySelectorAll<HTMLButtonElement>(".recipe").forEach((b, j) => b.setAttribute("aria-pressed", String(j === i)));
    // On a phone the list is a strip that scrolls sideways; keep the chosen analysis in it.
    const chosen = list.querySelectorAll<HTMLElement>(".recipe")[i];
    if (chosen && list.scrollWidth > list.clientWidth) {
      const left = chosen.getBoundingClientRect().left - list.getBoundingClientRect().left + list.scrollLeft;
      list.scrollTo({ left, behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
    }
    if (!fresh) {
      code.innerHTML = labCodeHtml(r.code);
      note.textContent = "";
      el.classList.add("busy");
    }
    status(line, "Running…", "wait");
    try {
      // A reader's file can be large, so it waits in the worker for long requests, not ahead of
      // the other figures' requests.
      const reply = await call<LabReply>("core", labRequest(d, r.code), { long: Boolean(d.mine) });
      if (seen !== view) return;
      if (!reply.ok) throw Error(reply.error);
      const o = reply.data;
      if (!fresh) {
        result.innerHTML = labResultHtml(o, r.title);
        note.textContent = r.note;
      }
      drawn = `${d.name}:${i}`;
      status(line, labLine(d, labOut(o), ms(reply.ms)), "ok");
    } catch (e) {
      if (seen !== view) return;
      result.replaceChildren();
      note.textContent = "";
      drawn = "";
      status(line, `The engine could not run this: ${e instanceof Error ? e.message : e}`, "err");
    } finally {
      el.classList.remove("busy");
    }
  });

  wake(el);
  return run(0);
}
