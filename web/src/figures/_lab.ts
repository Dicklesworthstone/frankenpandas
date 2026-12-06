// Chapter 01's two figures as markup: the data lab (a dataset, its analyses, the engine's answer to
// the one chosen) and the playground (a line of pandas, the calls it made, the answer). String
// functions, so the build draws both in their first state from the engine's answers at build time,
// and the figures draw every later state with the same code.
import { labDatasets, playExamples, tables, type Recipe } from "../samples";
import { parse, type Parsed, type Value } from "./_parse";
import { tableHtml, type Out } from "./_table";
import { esc, fitPlot, highlight, ROOM_MS, segmentedHtml, statusHtml } from "./lib";

/* ---------- The data lab ---------- */
export interface LabSet {
  name: string;
  label: string;
  csv: string;
  source: string;
  recipes: Recipe[];
  rows: number;
  columns: string[];
  /** The reader's own file. */
  mine?: boolean;
}
export type LabReply = Out & { ok: boolean; error?: string; kind?: string; svg?: string };

/** Rows in a CSV: line breaks outside quoted fields, less the header and any final line break. */
export function countRows(csv: string) {
  let n = 0;
  let quoted = false;
  for (let i = 0; i < csv.length; i++) {
    const c = csv.charCodeAt(i);
    if (c === 34) quoted = !quoted;
    else if (c === 10 && !quoted) n++;
  }
  return csv.endsWith("\n") ? n - 1 : n;
}
export const builtIn: LabSet[] = labDatasets.map((d) => ({ ...d, rows: countRows(d.csv), columns: d.csv.slice(0, d.csv.indexOf("\n")).split(",") }));

/** The name a reader's file gets, and the largest file the page reads. */
export const MINE = "data";
export const LIMIT = 25e6;

/** The request that runs analysis `code` on dataset `d`. A reader's file can be large. */
export const labRequest = (d: LabSet, code: string) => ({ op: "run", large: Boolean(d.mine), tables: { [d.name]: d.csv }, ...parse(code, [d.name]) });

/** What came out, in words: a plot, so many rows or values, or one value. */
export function labOut(o: LabReply) {
  if (o.kind === "svg" && o.svg) return "a plot";
  const x = o as { kind?: string; cells?: unknown[]; values?: unknown[]; rows_total?: number };
  const len = (x.rows_total ?? (x.kind === "frame" ? x.cells?.length : x.values?.length) ?? 0).toLocaleString("en-US");
  return x.kind === "frame" ? `${len} rows` : x.kind === "series" ? `${len} values` : "one value";
}
/** The status line after an analysis of `d` that took `t`. */
export const labLine = (d: LabSet, out: string, t: string) => `${d.rows.toLocaleString("en-US")} rows in, ${out} out, in ${t}, in this tab.${d.mine ? " Nothing left your machine." : ""}`;

/** The dataset's source and columns; for a reader's file, a button to choose another. */
export function labMetaHtml(d: LabSet) {
  const shown = d.columns.slice(0, 24);
  const more = d.columns.length > shown.length ? `<span>+${d.columns.length - shown.length} more</span>` : "";
  const again = d.mine ? `<p class="lab-again"><button type="button" class="chip" data-choose>Choose another file</button></p>` : "";
  return `<p>${esc(d.source)}</p><p class="lab-cols"><b>${d.rows.toLocaleString("en-US")} × ${d.columns.length}</b>${shown.map((c) => `<code>${esc(c)}</code>`).join("")}${more}</p>${again}`;
}
export const labListHtml = (d: LabSet, current: number) =>
  d.recipes
    .map((r, i) => `<li><button type="button" class="recipe" aria-pressed="${i === current}" data-i="${i}"><span class="r-n" aria-hidden="true">${String(i + 1).padStart(2, "0")}</span><b>${esc(r.title)}</b><code>${esc(r.code.replace(/^\w+/, "…"))}</code></button></li>`)
    .join("");
export const labCodeHtml = (code: string) => `<span class="prompt">&gt;&gt;&gt;</span> ${highlight(code)}`;
/** The answer: FrankenPandas' own SVG plot (recoloured by the page's CSS), or a table. */
export function labResultHtml(o: LabReply, title: string, plotId?: string) {
  if (o.kind === "svg" && o.svg) return `<div class="fp-plot">${fitPlot(o.svg, `${title}: a plot drawn by FrankenPandas`, plotId)}</div>`;
  return `<div>${tableHtml(o, { maxRows: 10, label: title })}</div>`;
}

/**
 * The lab as the page first shows it: Palmer penguins, its first analysis and the engine's answer
 * to it. The controls are inert until the figure has wired them.
 */
export function labHtml(first: LabReply) {
  const d = builtIn[0]!;
  const r = d.recipes[0]!;
  const switcher = segmentedHtml("Dataset", [...builtIn.map((x) => ({ value: x.name, label: `${x.label} · ${x.rows} rows` })), { value: MINE, label: "Your own CSV" }], d.name);
  const play = `<button type="button" class="tour"><span class="tour-i" aria-hidden="true"></span><span>Play the tour</span></button>`;
  const drop = `<div class="lab-drop"><span class="drop-i" aria-hidden="true"></span><p class="drop-t"><b>Drop a CSV file here</b><span> or </span><button type="button" class="btn go sm" data-choose>Choose a CSV file</button></p><p class="drop-n">FrankenPandas reads it in this tab with its own read_csv, compiled to WebAssembly, and suggests analyses from the columns it finds. Nothing is uploaded. Files up to ${LIMIT / 1e6} MB.</p></div>`;
  const head = `<div class="lab-head"><pre class="lab-code">${labCodeHtml(r.code)}</pre><a class="lab-open" href="#play">Edit in the playground ↓</a></div>`;
  const out = `<div class="lab-out">${drop}${head}<div class="lab-result">${labResultHtml(first, r.title, "fp-grad-0")}</div><p class="lab-note">${esc(r.note)}</p>${statusHtml(labLine(d, labOut(first), ROOM_MS))}</div>`;
  const cover = `<div class="lab-over" aria-hidden="true"><b>Drop to analyze it here</b><span>read in this tab, never uploaded</span></div>`;
  return `<div class="lab-top"><div class="lab-ctl" inert>${switcher}${play}</div><div class="lab-meta">${labMetaHtml(d)}</div></div><div class="lab-grid"><ol class="recipes" aria-label="Analyses" inert>${labListHtml(d, 0)}</ol>${out}</div><input type="file" accept=".csv,text/csv" hidden>${cover}`;
}

/* ---------- The playground ---------- */
export interface PlayReply {
  ok: boolean;
  error?: string;
  /** The calls that ran; on an error, the last is the one that raised, with `to: null`. */
  trace?: { m: string; from: string; to: string | null }[];
}

/** The page's tables, then any the reader brought (which take a name the page does not use). */
export const tableNames = (user: Map<string, string>) => [...Object.keys(tables), ...user.keys()];
export const playHelp = (user: Map<string, string>) =>
  `Enter runs the line. The tables are named penguins, lanes, df and regions${user.size ? `, and ${[...user.keys()].join(", ")} holds your file` : ""}.`;

/** The tables a line names (the one it starts from, and any passed as an argument), and no others. */
export function usedTables(p: Parsed, user: Map<string, string>): Record<string, string> {
  const found = new Set([p.start]);
  const visit = (v: Value) => {
    if (Array.isArray(v)) v.forEach(visit);
    else if (v && typeof v === "object") {
      if (typeof v.$name === "string") found.add(v.$name);
      else Object.values(v).forEach(visit);
    }
  };
  for (const s of p.steps) [...s.a, ...Object.values(s.k)].forEach(visit);
  return Object.fromEntries([...found].flatMap((t) => (t in tables ? [[t, tables[t as keyof typeof tables]]] : user.has(t) ? [[t, user.get(t)!]] : [])));
}
/** The request that runs a parsed line. A reader's file can be large. */
export function playRequest(p: Parsed, user: Map<string, string>) {
  const given = usedTables(p, user);
  return { op: "run", large: Object.keys(given).some((t) => user.has(t)), tables: given, ...p };
}

const methodLabel = (m: string) => (m === "__getitem__" ? "[ ]" : m === "__call__" ? "( )" : m);
/** The calls that ran, each with the type it returned. */
export const traceHtml = (start: string, trace: PlayReply["trace"]) =>
  `<li class="t-start"><code>${esc(start)}</code><span>DataFrame</span></li>${(trace ?? []).map((t) => `<li${t.to ? "" : ' class="t-err"'}><code>${esc(methodLabel(t.m))}</code><span>${esc(t.to ?? "raised")}</span></li>`).join("")}`;
/** The answer as pandas would print it, or FrankenPandas' own plot. */
export function playOutHtml(o: Out, plotId?: string) {
  return tableHtml(o.kind === "svg" ? { ...o, svg: fitPlot(o.svg, "A plot drawn by FrankenPandas", plotId) } : o, { label: "Playground output" });
}
export const playLine = (calls: number, t: string) => `${calls} call${calls === 1 ? "" : "s"} in ${t}, in this tab.`;

/**
 * The playground as the page first shows it: the first example line, the calls it made and the
 * engine's answer. The editor, its button, the examples and the tables are inert until the figure
 * has wired them.
 */
export function playHtml(first: Out & PlayReply) {
  const code = playExamples[0]!.code;
  const parsed = parse(code, tableNames(new Map()));
  const editor = `<div class="editor"><span class="prompt">&gt;&gt;&gt;</span><div class="ed"><pre class="ed-hl" aria-hidden="true">${highlight(code)}\n</pre><textarea class="ed-in" spellcheck="false" autocapitalize="off" autocomplete="off" rows="1" aria-label="A line of pandas to run" aria-describedby="play-help" inert>${esc(code)}</textarea></div><button type="button" class="btn go sm run" inert>Run</button></div>`;
  const chips = `<div class="chips" role="group" aria-label="Example lines" inert>${playExamples.map((e, i) => `<button type="button" class="chip" data-i="${i}">${esc(e.label)}</button>`).join("")}</div>`;
  const res = `<div class="play-res"><ol class="trace" aria-label="Calls, and the type each returned">${traceHtml(parsed.start, first.trace)}</ol>${statusHtml(playLine(parsed.steps.length, ROOM_MS))}<div class="play-out">${playOutHtml(first, "fp-grad-p0")}</div></div>`;
  return `${editor}<p class="help" id="play-help">${esc(playHelp(new Map()))}</p>${chips}${res}<details class="data" inert><summary>Show the input tables</summary></details>`;
}
