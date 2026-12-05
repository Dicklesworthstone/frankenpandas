// The home page: a hero with the map of pandas' API, why the project exists, then nine chapters.
// Every number comes from facts.ts (read from the repository at build time) or bench.json (the
// scorecard), and every picture that is not a live figure is drawn by diagrams.ts from the same.
import { abba, apiMap, crateList, crateMap, funnel, missingness, sparkline, spread } from "./diagrams";
import { coverage, crateLines, facts, n } from "./facts";
import { chart, fmtRatio, type Bench } from "./figures/_speedchart";
import { blob, repo } from "./layout";
import { escape, icon, md } from "./parts";
import { selectPackets } from "./packets";
import { labDatasets, penguins } from "./samples";

const bench = facts.bench as unknown as Bench & typeof facts.bench;
const gm = fmtRatio(bench.overall_geomean);
const wins = bench.lanes.filter((l) => l.ratio >= 1).length;
const pct = (x: number) => `${((x / coverage.total) * 100).toFixed(1)}%`;
const totalLines = crateLines.reduce((a, c) => a + c.lines, 0);
const label = (c: string) => c.replace("_", " ");
const checked = coverage.live + coverage.packet;
const labCount = labDatasets.reduce((a, d) => a + d.recipes.length, 0);
/** The packets the proof figure offers to replay. */
const offered = selectPackets().length;

export interface Chapter {
  id: string;
  num: string;
  label: string;
  tone: string;
  kicker: string;
  /** The headline, as HTML; `<em class="g">` marks the coloured words. */
  title: string;
  /** One sentence, for the chapter page's description and share card. */
  blurb: string;
}
export const chapters: Chapter[] = [
  { id: "run", num: "01", label: "Try it", tone: "lime", kicker: "Real data, in your browser", title: `Real data, <em class="g">analyzed in this tab</em>.`, blurb: "Palmer Penguins and FrankenPandas' own benchmark results, analyzed by the real engine compiled to WebAssembly, with tables and plots it draws itself." },
  { id: "align", num: "02", label: "Align", tone: "sky", kicker: "Index alignment", title: `Rows match by label, <em class="g">before any arithmetic</em>.`, blurb: "In pandas, a + b pairs rows by index label. FrankenPandas plans that alignment before it touches data, and can record the plan." },
  { id: "missing", num: "03", label: "Missing", tone: "gold", kicker: "Missing data", title: `Every kind of missing, <em class="g">one bit per row</em>.`, blurb: "NaN, NaT and NA kept apart, three-valued logic for nullable dtypes, and missingness stored as a validity bitmap." },
  { id: "proof", num: "04", label: "Proof", tone: "pink", kicker: "Conformance", title: `pandas is the <em class="g">test oracle</em>.`, blurb: `${n(facts.packets)} conformance packets, each replayed against live pandas ${facts.pandas}. Replay them in your browser.` },
  { id: "speed", num: "05", label: "Speed", tone: "lime", kicker: "Performance", title: `Faster than pandas on <em class="g">${wins} of ${bench.certified_lanes} lanes</em>.`, blurb: `A ${gm} geometric-mean speedup over pandas across ${bench.certified_lanes} certified benchmark lanes, and a million rows grouped, sorted and joined in your browser tab.` },
  { id: "safety", num: "06", label: "Safety", tone: "violet", kicker: "Safety and policy", title: `No <code class="h">unsafe</code>, and <em class="g">a rule for the unknown</em>.`, blurb: "No unsafe code in any crate, and a strict or hardened runtime that decides, and records, what to do with input it does not recognize." },
  { id: "formats", num: "07", label: "Formats", tone: "sky", kicker: "Input and output", title: `Reads and writes <em class="g">what pandas does</em>.`, blurb: "CSV, JSON, Parquet, Feather, Arrow, Excel, SQL, HTML, XML, Stata and more, read and written in Rust and round-tripped in your browser." },
  { id: "engine", num: "08", label: "Engine", tone: "gold", kicker: "Architecture", title: `Fifteen crates, <em class="g">one data model</em>.`, blurb: `The ${facts.crates} crates of FrankenPandas drawn by size, ${Math.round(totalLines / 1000)} thousand lines of Rust, and how they fit together.` },
  { id: "start", num: "09", label: "Install", tone: "lime", kicker: "Get started", title: `Use it from <em class="g">Rust or Python</em>.`, blurb: "cargo add frankenpandas, or pip install frankenpandas and keep the pandas code you have." },
];
export const homeNav = chapters
  .map((c) => `<a href="#${c.id}" data-spy="${c.id}" data-tone="${c.tone}"><span class="dot" aria-hidden="true"></span>${c.label}</a>`)
  .join("");

function opener(c: Chapter, lede: string, index: [string, string][] = []) {
  return `<header class="opener"><div class="wrap" data-num="${c.num}"><div class="reveal"><p class="kick" data-tone="${c.tone}"><span class="dot" aria-hidden="true"></span><span class="num">${c.num}</span><i aria-hidden="true"></i>${c.kicker}</p><h2 id="${c.id}-h" class="d2">${c.title}</h2><p class="lede">${lede}</p>${index.length ? `<ul class="opener-index">${index.map(([id, text]) => `<li><a href="#${id}">${text}</a></li>`).join("")}</ul>` : ""}<p class="opener-link"><a href="/${c.id}/" title="A link to this chapter, with its own preview card">frankenpandas.com/${c.id}/</a></p></div></div></header>`;
}
function chapter(id: string, lede: string, body: string, index: [string, string][] = []) {
  const c = chapters.find((x) => x.id === id)!;
  return `<section class="chapter" id="${c.id}" data-chapter="${c.id}" data-tone="${c.tone}" aria-labelledby="${c.id}-h">${opener(c, lede, index)}<div class="wrap ch-body">${body}</div></section>`;
}
/** One idea inside a chapter: an eyebrow, a headline whose `<em class="g">` words take the
 * chapter's colour, a sentence or two, then the figure or cards that show it. */
const beat = (id: string, eyebrow: string, title: string, text: string, body: string, link = "") =>
  `<div class="beat" id="${id}"><div class="beat-head reveal"><div><p class="beat-kick">${eyebrow}</p><h3 class="d3">${title}</h3>${text ? `<p class="beat-lede">${text}</p>` : ""}</div>${link}</div>${body}</div>`;
const more = (href: string, text: string) => `<a class="more" href="${href}">${text}${icon("right")}</a>`;
/** A process in four steps, read left to right (top to bottom on a phone). */
const flow = (label: string, steps: [string, string][]) =>
  `<ol class="flow reveal" aria-label="${escape(label)}">${steps.map(([t, d], i) => `<li><span class="f-n" aria-hidden="true">${i + 1}</span><b>${t}</b><span class="f-d">${d}</span></li>`).join("")}</ol>`;

/** A figure's title bar: what it shows on the left, how it runs on the right. Keeps the class
 * `fig-tag`, which the speed figure hangs its controls after. */
const figHead = (title: string, badge: string) =>
  `<div class="fig-tag"><p class="fig-title">${title}</p><span class="fig-badge"><span class="pulse" aria-hidden="true"></span>${badge}</span></div>`;
const needsJs = (what: string) => `<noscript><p class="fig-note">${what} runs FrankenPandas in your browser and needs JavaScript.</p></noscript>`;
const code = (src: string, label: string) =>
  `<div class="code"><pre tabindex="0" role="region" aria-label="${escape(label.replace(/^the /, "").replace(/^./, (c) => c.toUpperCase()))}"><code>${escape(src)}</code></pre><button class="copy" type="button" data-copy="${escape(src)}" aria-label="Copy ${escape(label)}">${icon("copy")}<span>Copy</span></button></div>`;
const yes = `<span class="mk yes" role="img" aria-label="yes">${icon("check")}</span>`;
const no = `<span class="mk no" role="img" aria-label="no">${icon("cross")}</span>`;
const part = `<span class="mk part" role="img" aria-label="partly">${icon("minus")}</span>`;

/* ---------- Hero ---------- */
function hero() {
  const legend = [
    `<span class="lg-live">checked against live pandas <b>${n(coverage.live)}</b></span>`,
    `<span class="lg-packet">checked by packets <b>${coverage.packet}</b></span>`,
    coverage.api ? `<span class="lg-api">in the API <b>${coverage.api}</b></span>` : "",
    coverage.none ? `<span class="lg-none">not yet <b>${coverage.none}</b></span>` : "",
  ].join("");
  return `<section class="hero" aria-labelledby="hero-h"><div class="hero-bg" aria-hidden="true"></div><div class="wrap hero-grid"><div class="hero-copy"><p class="eyebrow"><span>Open source</span><span>pandas ${facts.pandas} semantics</span><span>v${facts.version}</span></p><h1 id="hero-h" class="d1">pandas, rebuilt in <em class="g">safe&nbsp;Rust</em><span class="stop">.</span></h1><p class="lede">The pandas API, rebuilt from scratch in Rust with zero <code>unsafe</code> code. The same answers, checked against pandas ${facts.pandas} running live, and faster than pandas on ${wins} of ${bench.certified_lanes} certified benchmark lanes. Use it as a Rust crate, from Python as <code>import frankenpandas as pd</code>, or in the browser, like this page.</p><div class="cta"><a class="btn go" href="#run">See it on real data${icon("down")}</a><a class="btn ghost" href="${repo}">${icon("star")}Star on GitHub</a></div><p class="live-run" data-live hidden><span class="pulse" aria-hidden="true"></span><span data-live-text></span></p></div>
<figure class="hero-map" data-figure="hero"><figcaption class="map-head"><span class="map-title">All ${n(coverage.total)} public names in pandas ${coverage.pandas}</span><span class="map-legend">${legend}</span></figcaption><div class="map-stage">${apiMap()}<div class="map-tip" data-tip hidden></div></div></figure></div>
<div class="wrap"><div class="strip" data-strip><div class="look"><label class="look-l" for="look">Look up a pandas name<kbd class="kbd" aria-hidden="true" title="Press / to search from anywhere on the page">/</kbd></label><div class="look-row"><input id="look" type="search" placeholder="pivot_table, str.contains, merge_asof…" autocomplete="off" spellcheck="false" data-look disabled><div class="seg-row" data-try role="group" aria-label="Examples">${["pivot_table", "merge_asof", "str.contains", "resample", "from_tuples", "cut"].map((t) => `<button type="button" class="chip" data-q="${t}" disabled>${t}</button>`).join("")}</div></div><div class="look-out" data-found aria-live="polite"><p class="muted">${n(coverage.total)} public names in pandas ${coverage.pandas}, from the project's coverage ledger (${coverage.date}). Point at a tile, or type a name.</p></div></div><div class="cover" aria-hidden="true"><b>${pct(checked)}</b><span>checked against pandas</span><i style="--a:${coverage.live / coverage.total};--b:${coverage.packet / coverage.total}"></i></div></div></div>
<div class="wrap"><ul class="stats reveal" aria-label="FrankenPandas in numbers"><li data-tone="lime"><b>${n(checked)}</b><strong>pandas names, checked</strong><span>against live pandas ${facts.pandas}, by ${n(coverage.liveTests)} differential tests and the packet corpus</span></li><li data-tone="lime"><b>${gm}</b><strong>faster, geometric mean</strong><span>over ${bench.certified_lanes} certified lanes timed against pandas</span></li><li data-tone="pink"><b>${n(facts.packets)}</b><strong>conformance packets</strong><span>replayed against pandas ${facts.pandas} daily and on every pull request</span></li><li data-tone="violet"><b>0</b><strong>lines of unsafe</strong><span>all ${facts.crates} crates declare <code>forbid(unsafe_code)</code></span></li><li data-tone="sky"><b>${n(facts.testMarkers)}</b><strong>Rust tests</strong><span>plus ${n(facts.pytest.tests)} Python tests and ${facts.fuzzTargets} fuzz targets</span></li><li data-tone="gold"><b>14+</b><strong>file formats</strong><span>CSV to Parquet to Stata, with no Python involved</span></li></ul></div></section>`;
}

/* ---------- Why ---------- */
const matrixRows: [string, string, string, string][] = [
  ["pandas' method names and signatures", yes, `${no}<small>its own API</small>`, yes],
  ["Row labels, with arithmetic aligned by label", yes, `${no}<small>no index</small>`, yes],
  ["MultiIndex on rows and columns", yes, no, yes],
  ["<code>eval()</code> and <code>query()</code> strings", yes, `${part}<small>expressions, SQL</small>`, yes],
  ["Runs with no Python interpreter", no, yes, yes],
  ["The compiler rules out unsafe code", `${no}<small>C and Cython</small>`, `${part}<small>Rust, with <code>unsafe</code></small>`, yes],
  ["An evidence ledger for every decision", no, no, yes],
];
const matrix = `<div class="matrix-wrap reveal"><table class="matrix"><caption class="sr">pandas, Polars and FrankenPandas compared</caption><thead><tr><th scope="col"><span class="sr">Feature</span></th><th scope="col">pandas</th><th scope="col">Polars</th><th scope="col" class="us">FrankenPandas</th></tr></thead><tbody>${matrixRows.map(([f, a, b, c]) => `<tr><th scope="row">${f}</th><td>${a}</td><td>${b}</td><td class="us">${c}</td></tr>`).join("")}</tbody></table></div>`;

// The five categories with the highest geometric mean.
const topCats = Object.entries(bench.categories)
  .filter(([, v]) => v.geomean !== null)
  .sort((a, b) => b[1].geomean! - a[1].geomean!)
  .slice(0, 5);
const catBars = topCats.map(([k, v]) => `<li><span>${label(k)}</span><i style="--w:${(Math.log(v.geomean!) / Math.log(8)).toFixed(3)}"></i><b>${fmtRatio(v.geomean!)}</b></li>`).join("");
const leaders = topCats
  .slice(0, 3)
  .map(([k], i) => (i ? label(k) : label(k).replace(/^./, (c) => c.toUpperCase())))
  .join(", ")
  .replace(/, ([^,]+)$/, " and $1");
/* The same pipeline three ways, and the answer FrankenPandas gave for it when the page was built. */
export const sameCode = `penguins.groupby("species").agg(mean_mass=("body_mass_g", "mean"))`;
const pyLines = (imp: string) => [
  [imp, true],
  ["", false],
  [`penguins = pd.read_csv("penguins.csv")`, false],
  [`penguins.groupby("species").agg(`, false],
  [`    mean_mass=("body_mass_g", "mean"),`, false],
  [`)`, false],
] as [string, boolean][];
const rustLines: [string, boolean][] = [
  ["use frankenpandas::prelude::*;", true],
  ["use std::path::Path;", false],
  ["", false],
  [`let penguins = read_csv(Path::new("penguins.csv"))?;`, false],
  ["penguins", false],
  [`    .groupby(&["species"])?`, false],
  [`    .agg_named(&[("mean_mass", "body_mass_g", "mean")])?`, false],
];
const pane = (title: string, sub: string, lines: [string, boolean][], cls: string) =>
  `<article class="same-pane ${cls}"><p class="same-h"><b>${title}</b><span>${sub}</span></p><pre tabindex="0" role="region" aria-label="${title}, ${sub}"><code>${lines.map(([t, hot]) => `<span class="${hot ? "hot" : ""}">${escape(t) || " "}</span>`).join("\n")}</code></pre></article>`;
function sameSection(out: string) {
  return beat(
    "same",
    "Drop-in",
    `Change one import, <em class="g">get the same answer</em>.`,
    "Your pandas code, unchanged, on the FrankenPandas engine. Or the same pipeline from Rust.",
    `<div class="same reveal"><div class="same-panes">${pane("pandas", "Python", pyLines("import pandas as pd"), "pd")}${pane("FrankenPandas", "Python", pyLines("import frankenpandas as pd"), "fp")}${pane("FrankenPandas", "Rust", rustLines, "rs")}</div><div class="same-out"><div class="same-badge">${icon("check")}<b>The same answer</b><span>Computed by the FrankenPandas engine on the real penguins table when this page was built.</span></div><div class="same-table">${out}</div></div></div>`,
  );
}

/* Where FrankenPandas sits among the data-frame libraries before it. */
const lineage: [string, string, string][] = [
  ["1993", "R", "The data frame as a built-in type of a language, inherited from S."],
  ["2008", "pandas", "Labeled axes and alignment by label, for Python. The API this site is about."],
  ["2016", "Apache Arrow", "One columnar memory format, shared across languages."],
  ["2019", "DuckDB", "Columnar SQL analytics, running inside your process."],
  ["2020", "Polars", "A query engine in Rust, with an API of its own."],
  ["2026", "FrankenPandas", "pandas' API and pandas' answers, on an engine in safe Rust."],
];
const timeline = beat(
  "lineage",
  "Lineage",
  `Three decades of data frames, <em class="g">and the next step</em>.`,
  "R built the data frame into a language, and pandas brought it to Python. Arrow, DuckDB and Polars brought columnar engines, each with an API of its own. FrankenPandas puts a Rust engine under pandas' API.",
  `<ol class="lineage reveal">${lineage.map(([y, name, d], i) => `<li${i === lineage.length - 1 ? ` class="us"` : ""}><span class="ln-y">${y}</span><i aria-hidden="true"></i><b>${name}</b><span class="ln-d">${d}</span></li>`).join("")}</ol>`,
);

function why(sameOut: string) {
  const compare = beat("compare", "Side by side", `Where it fits, <em class="g">feature by feature</em>.`, "pandas, Polars and FrankenPandas, row by row.", `<div class="why-grid">${matrix}${uses}</div>`);
  return `<section class="why" id="why" aria-labelledby="why-h" data-tone="lime"><div class="wrap"><header class="ch-head reveal"><p class="kick" data-tone="lime"><span class="dot" aria-hidden="true"></span>Why it exists</p><h2 id="why-h" class="d2">pandas' rules, <em class="g">without pandas' runtime</em>.</h2><p class="lede">pandas code depends on pandas' rules: rows align by label, missing values propagate, dtypes promote in fixed ways. Faster libraries change those rules, so moving to them means rewriting code and checking every result again. FrankenPandas keeps every rule and replaces the Python and C underneath with safe Rust.</p></header>
${sameSection(sameOut)}${timeline}${compare}</div></section>`;
}
const uses = `<div class="uses reveal"><article class="card art" data-tone="lime"><div class="art-box wasm" aria-hidden="true"><span>frankenpandas</span><i></i><span>wasm32-wasip1</span><i></i><span class="on">this tab</span></div><h3>pandas semantics, anywhere Rust runs</h3><p>Services, command-line tools and WebAssembly builds, with no Python interpreter. Every figure on this page runs the same crates.</p></article><article class="card art" data-tone="pink"><div class="art-box same" aria-hidden="true"><div class="mini"><span>pandas ${facts.pandas}</span><i>30.0</i><i>20.0</i><i class="na">NaN</i><i>31.0</i></div><b>=</b><div class="mini fp"><span>FrankenPandas</span><i>30.0</i><i>20.0</i><i class="na">NaN</i><i>31.0</i></div></div><h3>The same answers as pandas</h3><p>Checked case by case against pandas ${facts.pandas} itself: ${n(facts.packets)} conformance packets and ${n(coverage.liveTests)} live differential tests.</p></article><article class="card art" data-tone="gold"><ul class="art-box bars" aria-label="Geometric-mean speedup by category">${catBars}</ul><h3>${leaders} gain most</h3><p>Geometric-mean speedups over pandas across the certified lanes in each category.</p></article></div>`;

/* ---------- What's in the box ---------- */
// The capability surface, as the README states it, one tile per area.
const chip = (t: string) => `<code>${escape(t)}</code>`;
const venn = (fill: string) =>
  `<svg viewBox="0 0 44 28" aria-hidden="true"><circle cx="16" cy="14" r="11" class="v-a${fill.includes("l") ? " on" : ""}"/><circle cx="28" cy="14" r="11" class="v-b${fill.includes("r") ? " on" : ""}"/>${fill.includes("i") ? `<path class="on" d="M22 4.9a11 11 0 0 1 0 18.2a11 11 0 0 1 0-18.2z"/>` : ""}</svg>`;
const box = `<section class="box" id="box" aria-labelledby="box-h"><div class="wrap"><header class="ch-head reveal"><p class="kick" data-tone="sky"><span class="dot" aria-hidden="true"></span>What's in the box</p><h2 id="box-h" class="d2">The whole of pandas, <em class="g">in one Rust crate</em>.</h2><p class="lede">DataFrame and Series, every index type, groupby, windows, joins, expressions, accessors and more than fourteen file formats, with pandas' names and pandas' answers.</p></header>
<div class="bento reveal">
<article class="bt w6" data-tone="lime"><div class="bt-art methods" aria-hidden="true">${["loc", "iloc", "query", "eval", "assign", "merge", "join", "concat", "groupby", "agg", "transform", "pivot_table", "melt", "stack", "unstack", "explode", "crosstab", "get_dummies", "rolling", "expanding", "ewm", "resample", "shift", "diff", "pct_change", "rank", "nlargest", "describe", "corr", "cov", "fillna", "dropna", "interpolate", "combine_first", "sort_values", "drop_duplicates", "value_counts", "apply", "pipe", "to_parquet", "to_json", "to_excel"].map(chip).join("")}</div><h3><b>960+</b> DataFrame methods, <b>800+</b> on Series</h3><p>Selection, reshaping, aggregation, statistics, missing data, arithmetic, windows, time series and IO, under the names and signatures pandas uses.</p></article>
<article class="bt w3" data-tone="sky"><div class="bt-art idx" aria-hidden="true">${["RangeIndex", "DatetimeIndex", "TimedeltaIndex", "PeriodIndex", "CategoricalIndex", "IntervalIndex", "MultiIndex"].map(chip).join("")}</div><h3>Every kind of index</h3><p>Typed indexes with their own methods, and a MultiIndex on rows and columns.</p></article>
<article class="bt w3" data-tone="pink"><div class="bt-art joins" aria-hidden="true"><span>${venn("i")}inner</span><span>${venn("li")}left</span><span>${venn("ri")}right</span><span>${venn("lri")}outer</span><span class="txt">× cross</span><span class="txt">≈ asof</span></div><h3>Six ways to join</h3><p><code>merge_asof</code> with tolerance and <code>by</code>, validation modes, indicators and suffixes.</p></article>
<article class="bt w4" data-tone="gold"><div class="bt-art paths" aria-hidden="true"><span>dense int keys</span><span>arena-backed</span><span>hash map</span><b>→ one answer</b></div><h3>GroupBy, three ways</h3><p>Three execution paths with property tests proving identical results, plus transform, filter, apply, rank, ohlc and more.</p></article>
<article class="bt w4" data-tone="sky"><div class="bt-art spk" aria-hidden="true">${sparkline()}</div><h3>Windows and time series</h3><p><code>rolling</code>, <code>expanding</code>, <code>ewm</code> and <code>resample</code>, on frames and on groups.</p></article>
<article class="bt w4" data-tone="violet"><div class="bt-art expr" aria-hidden="true"><code>df.query("\`unit price\` &gt; @floor and region != 'west'")</code></div><h3>eval() and query()</h3><p>Its own expression engine: <code>@local</code> variables, backtick columns, chained comparisons.</p></article>
<article class="bt w4" data-tone="lime"><div class="bt-art acc" aria-hidden="true"><span><b>.str</b>50+</span><span><b>.dt</b>25+</span><span><b>.cat</b></span><span><b>.sparse</b></span><span><b>.list</b></span><span><b>.struct</b></span></div><h3>Accessors</h3><p>String, datetime, timedelta, categorical, sparse, list and struct methods, as in pandas.</p></article>
<article class="bt w4" data-tone="gold"><div class="bt-art types" aria-hidden="true">${["Timestamp", "Timedelta", "Period", "Interval", "Int64", "Float64", "boolean", "category"].map(chip).join("")}</div><h3>Real value types</h3><p>Timestamps, periods and intervals as proper types, nullable dtypes and categoricals, with pandas' promotion rules.</p></article>
<article class="bt w4" data-tone="pink"><div class="bt-art fmts" aria-hidden="true">${["CSV", "JSON", "Parquet", "Feather", "Arrow", "Excel", "SQL", "HTML", "XML", "Stata", "pickle", "LaTeX", "Markdown", "HDF5", "SAS", "FWF"].map((f) => `<span>${f}</span>`).join("")}</div><h3>14+ file formats</h3><p>Read and written in Rust, with no Python anywhere in the path.</p></article>
<article class="bt w6" data-tone="violet"><div class="bt-art led" aria-hidden="true"><span><b>decision</b>repair</span><span><b>posterior</b>0.917</span><span><b>mode</b>hardened</span><span><b>record</b>EvidenceLedger</span></div><h3>A runtime with a memory</h3><p>Strict or hardened modes, a Bayesian rule for unknown input, an evidence ledger for every decision, and RaptorQ repair symbols for durable artifacts.</p></article>
<article class="bt w6" data-tone="sky"><div class="bt-art py" aria-hidden="true"><code>&gt;&gt;&gt; import frankenpandas as pd</code><code>&gt;&gt;&gt; pd.read_parquet("trips.parquet").groupby("zone")["fare"].mean()</code></div><h3>A Python package too</h3><p>A PyO3 binding with pandas' top-level names, type stubs and prebuilt wheels, checked by ${n(facts.pytest.tests)} differential tests against pandas.</p></article>
</div></div></section>`;

/* ---------- 01 Try it ---------- */
const run = chapter(
  "run",
  `Two real datasets are loaded into the FrankenPandas engine running on this page: 344 penguins measured in Antarctica, and FrankenPandas' own benchmark results. Pick an analysis to run it, then write your own line of pandas below.`,
  `${beat(
    "lab",
    "Data lab",
    `Press play, <em class="g">or pick an analysis</em>.`,
    `${labCount} one-line analyses, from body mass by species to FrankenPandas' biggest speedups, each computed here when you choose it.`,
    `<div class="fig lab reveal" data-figure="lab">${figHead(`The data lab: two real tables, ${labCount} analyses`, "Live")}${needsJs("The data lab")}</div>`,
  )}
${beat(
  "write",
  "Playground",
  `Your own line of pandas, <em class="g">on four tables</em>.`,
  `<code>penguins</code>, <code>lanes</code>, <code>df</code> (twelve orders) and <code>regions</code> are loaded. Every call goes to the FrankenPandas Rust API, and <code>query</code> and <code>eval</code> strings go to fp-expr, its own parser.`,
  `<div class="fig play" id="play" data-figure="play">${figHead("Write a line, run it on the engine", "Interactive")}${needsJs("The playground")}</div><ul class="facts-row reveal"><li><b>2</b><span>real datasets, analyzed by the real engine</span></li><li><b>8</b><span>plot kinds, drawn as SVG by FrankenPandas itself</span></li><li><b>0</b><span>rows sent anywhere: everything runs in this tab</span></li></ul>`,
)}`,
  [["lab", "The data lab"], ["write", "Write your own line"]],
);

/* ---------- 02 Align ---------- */
const align = chapter(
  "align",
  `In pandas, <code>a + b</code> pairs rows by index label, not by position: a label on one side only gives NaN, and a repeated label pairs with every match. FrankenPandas plans that pairing before it touches any data.`,
  `${beat(
    "plan",
    "The alignment plan",
    `A plan first, <em class="g">then the arithmetic</em>.`,
    "Edit either Series and watch labels pair up, fall out as NaN, or repeat once for every match.",
    `${flow("How FrankenPandas runs a + b", [
      ["Read both indexes", "labels, positions, duplicates"],
      ["Plan the alignment", "each output label gets a position on each side, or none"],
      ["Run the kernel", "over the planned positions; a missing side gives NaN"],
      ["Record the witness", "with a ledger attached: what ran, on which indexes"],
    ])}<div class="fig align reveal" data-figure="align">${figHead("Two Series, aligned by label", "Interactive")}${needsJs("The alignment figure")}</div>`,
  )}
${beat("witness", "Fidelity", `Faithful to the dtype, <em class="g">with a receipt</em>.`, "", `<div class="cards two reveal"><article class="card art" data-tone="sky"><div class="art-box gap" aria-hidden="true"><div><code>Int64</code><span>a b c</span><b>×</b><code>int64</code><span>a b <s>·</s></span><em>→</em><code class="hl">Float64</code></div><div><code>Int64</code><span>a b <s>·</s></span><b>×</b><code>int64</code><span>a b c</span><em>→</em><code class="hl">Int64</code></div></div><h3>Faithful down to the dtype</h3><p>Measured on live pandas ${facts.pandas}: a nullable <code>Int64</code> Series times a numpy <code>int64</code> one gives <code>Float64</code> when the numpy side lacks a label, and <code>Int64</code> when the other side does. FrankenPandas reproduces both.</p></article><article class="card art" data-tone="sky"><dl class="art-box receipt" aria-hidden="true"><div><dt>operation</dt><dd>series.add</dd></div><div><dt>alignment</dt><dd>outer, by label</dd></div><div><dt>left index</dt><dd>sha256 9f2c…</dd></div><div><dt>right index</dt><dd>sha256 41ab…</dd></div><div><dt>duplicates</dt><dd>none</dd></div></dl><h3>A receipt for every operation</h3><p>With a ledger attached, each operation leaves a witness: the operation, the alignment mode, fingerprints of both indexes, whether either had duplicates, and the order the output follows. The figure above shows the witness from each run.</p></article></div>`)}`,
  [["plan", "Align two Series"], ["witness", "Dtypes and the ledger"]],
);

/* ---------- 03 Missing ---------- */
const penguinGaps = missingness(penguins);
const kinds: [string, string, string][] = [
  ["float64", "NaN", "NullKind::NaN"],
  ["Float64, Int64, boolean", "&lt;NA&gt;", "NullKind::Null"],
  ["datetime64, timedelta64", "NaT", "NaT"],
  ["string, category", "&lt;NA&gt;, NaN", "NullKind::Null"],
];
const missing = chapter(
  "missing",
  `pandas has several markers for a missing value, and its nullable dtypes use three-valued logic: <code>True | NA</code> is <code>True</code>, <code>False &amp; NA</code> is <code>False</code>. FrankenPandas keeps the markers apart and stores missingness as a validity bitmap, 64 rows to a machine word, so counting present values is one popcount per word.`,
  `${beat(
    "gaps",
    "Real gaps",
    `Every cell of a <em class="g">real table</em>.`,
    `The ${n(penguinGaps.rows)} penguins from the data lab, one thin column per bird and one band per field, with all ${penguinGaps.total} missing cells lit. FrankenPandas reads each one as missing, exactly where pandas does.`,
    `<div class="fig mm-fig reveal">${figHead(`${n(penguinGaps.rows)} penguins × ${penguinGaps.cells / penguinGaps.rows} fields`, "From the data")}<div class="mm-wrap" tabindex="0" role="region" aria-label="The missing cells of the penguins table">${penguinGaps.svg}</div><p class="legend mm-legend"><span class="lg mm-on">present</span><span class="lg mm-na">missing</span><span class="mm-note">2 birds never measured · 11 with no recorded sex</span></p></div>`,
  )}
${beat(
  "bitmap",
  "Three-valued logic",
  `NA where pandas says NA, <em class="g">one bit per row</em>.`,
  "Kleene logic for the nullable dtypes, computed by the engine, and a column whose values you can toggle missing: its validity bits, sum and mean update as you click.",
  `<div class="fig missing reveal" data-figure="nulls">${figHead("Toggle a value missing", "Interactive")}${needsJs("The missing-data figure")}</div>`,
)}
${beat(
  "kinds",
  "Markers",
  `NaN, NaT and NA, <em class="g">kept apart</em>.`,
  `What pandas ${facts.pandas} shows for a missing value, and what FrankenPandas stores.`,
  `<div class="kinds reveal">${kinds.map(([d, p, f]) => `<div class="kind"><code class="k-d">${d}</code><b class="k-p">${p}</b><code class="k-f">${f}</code></div>`).join("")}</div><p class="aside">Faithful to the edge cases: in a nullable <code>Float64</code> column pandas stores even an explicit NaN as <code>&lt;NA&gt;</code>, while numpy's <code>float64</code> keeps the NaN. FrankenPandas makes the same distinction.</p>`,
)}`,
  [["gaps", "Real gaps"], ["bitmap", "Logic and the bitmap"], ["kinds", "Which marker, for which dtype"]],
);

/* ---------- 04 Proof ---------- */
const better = ["DISC-019", "DISC-027", "DISC-031"]
  .map((id) => facts.disc.active.find((d) => d.id === id))
  .filter((d): d is { id: string; title: string } => Boolean(d));
const proof = chapter(
  "proof",
  `The reference is pandas ${facts.pandas} itself. CI replays all ${n(facts.packets)} conformance packets against a pinned, live pandas every day and on every pull request, and this page replays them in your browser.`,
  `<ul class="stats small reveal" aria-label="Conformance in numbers"><li data-tone="pink"><b>${n(facts.packets)}</b><strong>packet files</strong><span>${n(facts.packetIds)} packet ids, strict and hardened</span></li><li data-tone="pink"><b>${n(facts.operations)}</b><strong>operations</strong><span>distinct operations the packets cover</span></li><li data-tone="gold"><b>${n(coverage.liveTests)}</b><strong>live differential tests</strong><span>each runs FrankenPandas and pandas side by side</span></li><li data-tone="sky"><b>${n(facts.pytest.tests)}</b><strong>Python tests</strong><span>that diff the binding against pandas</span></li></ul>
${beat(
  "replay",
  "Replay",
  `${offered} packets, <em class="g">replayed in this tab</em>.`,
  "Each packet holds inputs, an operation and the answer pandas gave. The engine on this page runs the operation and compares the two, cell by cell.",
  `${flow("How a packet is replayed", [
    ["A packet", "inputs, an operation, a mode, and what pandas returned"],
    ["Replay", "FrankenPandas runs the same operation"],
    ["Compare", "values, dtypes, index and names, by the harness' rule"],
    ["Verdict", "the same answer as pandas, checked cell by cell"],
  ])}<div class="fig proof reveal" data-figure="proof">${figHead("Replay the conformance packets", "Live")}${needsJs("The replay")}</div>`,
)}
${beat("further", "Beyond pandas", `Where it goes <em class="g">further than pandas</em>.`, "", `<div class="cards two reveal"><article class="card" data-tone="pink"><h3>Numbered, explained, tested</h3><p>Every deliberate difference from pandas is numbered, explained and tested. Several are places where FrankenPandas does better:</p><ul class="disc">${better.map((d) => `<li><a href="${blob("crates/fp-conformance/DISCREPANCIES.md")}"><b>${d.id}</b> ${md(d.title)}</a></li>`).join("")}</ul></article><article class="card" data-tone="pink"><h3>Random inputs, every night</h3><p>Hand-written packets cover the cases someone thought of. <code>fuzz_differential_vs_pandas</code> builds random frames and operations, runs both libraries and compares every answer; it is one of ${facts.fuzzTargets} fuzz targets.</p><ul class="proofs"><li><a href="${blob("docs/CLAIMS.md")}"><b>CLAIMS.md</b><span>each claim in the README, mapped to the test behind it</span></a></li><li><a href="${blob("artifacts/api_coverage_ledger.json")}"><b>api_coverage_ledger.json</b><span>the source of the API map: every pandas name and its tests</span></a></li><li><a href="${blob("crates/fp-conformance/DISCREPANCIES.md")}"><b>DISCREPANCIES.md</b><span>every deliberate difference, with its root cause and test</span></a></li></ul></article></div>`)}`,
  [["replay", "Replay the packets"], ["further", "Where it goes further"]],
);

/* ---------- 05 Speed ---------- */
// The best certified lane in each category, fastest first.
const bestByCat = Object.keys(bench.categories)
  .map((c) => bench.lanes.filter((l) => l.category === c).sort((a, b) => b.ratio - a.ratio)[0])
  .filter((l): l is NonNullable<typeof l> => Boolean(l))
  .sort((a, b) => b.ratio - a.ratio);
const bestRows = bestByCat
  .map((l) => `<tr><td>${label(l.category)}</td><td><code>${escape(l.workload)}</code></td><td>${l.size}</td><td class="n win">${fmtRatio(l.ratio)}</td></tr>`)
  .join("");
const host = bench.hosts[0]!;
const spreadInfo = spread(bench.lanes.map((l) => l.ratio));
const speed = chapter(
  "speed",
  `Every number here survived a statistical gate: a lane is certified only when the confidence interval for its speedup clears an A/A null control. Geometric mean over the certified lanes: ${gm}. With both libraries on one thread: ${fmtRatio(bench.single_thread.geomean)}.`,
  `${beat(
    "million",
    "Live in this tab",
    `A million rows, <em class="g">in your browser</em>.`,
    "The engine builds a million orders inside WebAssembly, then groups, sorts, filters, joins and summarizes them, in a worker so the page stays responsive.",
    `<div class="fig scale" data-figure="scale">${figHead("A million orders, built and processed in a worker", "Live")}${needsJs("The million-row figure")}</div>`,
  )}
${beat(
  "race",
  "Head to head",
  `pandas and FrankenPandas, <em class="g">on one clock</em>.`,
  "Real medians from the certified scorecard. pandas' time is stretched to a few seconds, and FrankenPandas runs at the same scale.",
  `<div class="fig race" data-figure="race">${figHead("Pick a race", "Real timings")}${needsJs("The race")}</div>`,
)}
${beat(
  "method",
  "Method",
  `Every number <em class="g">passed a statistical gate</em>.`,
  `${bench.method.warmup_iterations} warmups, then ${bench.method.paired_rounds} paired rounds in a balanced order, a bootstrap of the ratio (${n(bench.method.bootstrap_resamples)} resamples), and a gate against a null run.`,
  `<div class="method reveal">${funnel(bench as never)}<div class="method-side">${abba(bench.method.order, bench.method.paired_rounds)}<p class="muted">Alternating the order spreads clock drift and background load evenly over both libraries.</p></div></div>`,
  more(blob("artifacts/perf/SCORECARD.md"), "SCORECARD.md"),
)}
${beat(
  "lanes",
  "Scorecard",
  `${bench.certified_lanes} certified lanes, <em class="g">on one chart</em>.`,
  "One dot per lane, placed by its speedup over pandas. Select a dot, or focus the chart and use the arrow keys, for its timings and confidence interval.",
  `<div class="fig speed reveal" data-figure="speed">${figHead("Every certified lane", "Interactive")}<div class="chart-wrap" data-chart>${chart(bench, false)}</div><div class="lane-detail" data-detail aria-live="polite"><p class="muted">Select a dot to see a lane's timings and confidence interval.</p></div></div>`,
)}
${beat("wins", "Biggest wins", `Faster in every category, <em class="g">up to ${fmtRatio(bestByCat[0]!.ratio)}</em>.`, `The median lane in each of the ${bestByCat.length} categories beats pandas.`, `<div class="cards two reveal"><article class="card" data-tone="lime"><h3>Half the lanes run ${spreadInfo.q1} to ${spreadInfo.q3} faster</h3>${spreadInfo.html}<p>The median certified lane is ${spreadInfo.med} faster than pandas. At the top, a lazy transpose reads one column without building the rest, 533× faster.</p><p class="muted">Measured on an ${escape(host.cpu.replace(/ \d+-Cores$/, ""))} (${host.physical_cores} cores, Linux ${escape(host.kernel.replace(/-generic$/, ""))}); the newest row is dated ${bench.newest_row}.</p></article><article class="card" data-tone="lime"><h3>The best lane in every category</h3><div class="tbl" tabindex="0" role="region" aria-label="The fastest certified lane in each category"><table class="best"><thead><tr><th scope="col">category</th><th scope="col">workload</th><th scope="col">size</th><th scope="col">speedup</th></tr></thead><tbody>${bestRows}</tbody></table></div></article></div>`)}`,
  [["million", "A million rows, live"], ["race", "Head to head"], ["method", "How a lane earns a number"], ["lanes", "Every certified lane"], ["wins", "The biggest wins"]],
);

/* ---------- 06 Safety ---------- */
const safety = chapter(
  "safety",
  `All ${facts.forbidUnsafe} crates declare <code>#![forbid(unsafe_code)]</code>, and the vector kernels use Rust's portable <code>std::simd</code>. At run time, strict mode reproduces pandas exactly; hardened mode keeps pandas' answer wherever pandas defines one, adds bounded repairs, and writes down every decision.`,
  `${beat(
    "decide",
    "Runtime policy",
    `Evidence in, <em class="g">a decision out</em>.`,
    "Change what the runtime knows about a request and watch it price allow, repair and reject, with the constants fp-runtime ships.",
    `${flow("How the runtime decides", [
      ["A request", "an operation, perhaps with an option it does not recognize"],
      ["Weigh the evidence", "log-likelihood terms from what the request shows"],
      ["Price each action", "the expected loss of allow, repair and reject"],
      ["Act, and record it", "the cheapest action, written to the ledger"],
    ])}<div class="fig safety reveal" data-figure="safety">${figHead("Change the evidence, watch the decision", "Interactive")}${needsJs("The decision figure")}</div>`,
  )}
${beat("guarantees", "Guarantees", `Fails closed, <em class="g">keeps pipelines running</em>.`, "", `<div class="cards three reveal"><article class="card ico" data-tone="violet">${icon("shield")}<h3>Unknown input fails closed</h3><p>Strict mode rejects a request it does not recognize. Hardened mode runs the expected-loss calculation, and with the shipped constants rejects it too: the posterior that the request is safe is about 0.18%.</p></article><article class="card ico" data-tone="violet">${icon("check")}<h3>Pipelines keep running</h3><p><code>allow</code> and <code>repair</code> both let an operation run; <code>repair</code> is recorded as a deviation. A hardened join over its row cap runs as a repair and is logged, so a cap bounds what you review instead of stopping the pipeline.</p></article><article class="card ico" data-tone="violet">${icon("grid")}<h3>A short, checked dependency tree</h3><p>PostgreSQL support speaks the wire protocol directly, without an async runtime, and a supply-chain test fails the build if tokio ever enters <code>Cargo.lock</code>.</p></article></div>`)}`,
  [["decide", "The decision rule"], ["guarantees", "What it guarantees"]],
);

/* ---------- 07 Formats ---------- */
const formatRows: [string, string, string, string][] = [
  ["CSV, TSV", "read · write", "round-trips here", "read_csv's option matrix: usecols, dtype, parse_dates, on_bad_lines…"],
  ["Fixed-width", "read", "", "read_fwf, with column spans inferred"],
  ["JSON, JSON Lines", "read · write", "round-trips here", "five orients and Table Schema"],
  ["Parquet", "read · write", "round-trips here", "Arrow record batches"],
  ["Feather, Arrow IPC", "read · write", "round-trips here", "file and stream"],
  ["Excel", "read · write", "round-trips here", "reads .xlsx, .xls, .xlsb and .ods"],
  ["SQL", "read · write", "", "SQLite built in; MySQL and PostgreSQL as features"],
  ["HTML, XML", "read · write", "round-trips here", ""],
  ["pickle, Stata", "read · write", "round-trips here", "pickle as an exact, typed snapshot"],
  ["LaTeX, Markdown", "write", "written here", "Markdown in five table styles"],
  ["HDF5", "read · write", "", "as the hdf5 cargo feature"],
  ["SAS", "read", "", "sas7bdat and XPORT"],
];
const formats = chapter(
  "formats",
  `Every format here is read and written in Rust, with no Python involved. Press the button to round-trip one frame through each of them, in your browser.`,
  `${beat(
    "roundtrip",
    "Round trip",
    `Write it, read it back, <em class="g">compare every cell</em>.`,
    "One press loads the IO engine and sends a frame through each writer and reader, here in your browser.",
    `${flow("How the figure round-trips a format", [
      ["The frame", "twelve orders, five columns, one missing value"],
      ["Write", "with FrankenPandas' writer for the format"],
      ["Read back", "with FrankenPandas' own reader"],
      ["Compare", "every value and every dtype, column by column"],
    ])}<div class="fig formats reveal" data-figure="formats">${figHead("Round-trip one frame through every format", "On request")}${needsJs("The formats figure")}</div>`,
  )}
${beat("format-list", "Coverage", `What pandas reads, <em class="g">read in Rust</em>.`, "What the library reads and writes, and what this page round-trips.", `<div class="formats-list reveal" role="table" aria-label="File formats"><div class="fl-row fl-head" role="row"><span role="columnheader">format</span><span role="columnheader">library</span><span role="columnheader">on this page</span><span role="columnheader">notes</span></div>${formatRows.map(([f, rw, here, note]) => `<div class="fl-row" role="row"><b role="cell">${f}</b><span role="cell" class="rw">${rw}</span><span role="cell" class="here">${here || "–"}</span><span role="cell" class="note">${note}</span></div>`).join("")}</div>`)}`,
  [["roundtrip", "Round-trip every format"], ["format-list", "The full list"]],
);

/* ---------- 08 Engine ---------- */
const engine = chapter(
  "engine",
  `${facts.crates} crates and ${n(Math.round(totalLines / 1000))} thousand lines of Rust under their <code>src/</code> folders. Types and columns sit at the bottom, indexes and frames on top of them, then joins, groupby and expressions, with IO, the runtime policy and the Python binding at the edges.`,
  `${beat(
    "crates",
    "The crate map",
    `Every crate, <em class="g">drawn to scale</em>.`,
    `Each block's area is its lines of Rust under <code>src/</code>, ${n(totalLines)} in all, coloured by the layer it belongs to.`,
    `<div class="fig engine-fig reveal">${figHead(`${facts.crates} crates by lines of Rust`, "From the source")}<div class="crate-wrap">${crateMap()}</div>${crateList()}<p class="legend crate-legend"><span class="lg l-store">types and storage</span><span class="lg l-core">frames, indexes, operations</span><span class="lg l-edge">IO, binding, facade</span><span class="lg l-proof">tests, benchmarks, policy</span></p></div>`,
  )}
${beat("inside", "Inside the engine", `Fast from <em class="g">the column up</em>.`, "", `<div class="cards three reveal"><article class="card ico" data-tone="gold">${icon("grid")}<h3>Columns with a validity bitmap</h3><p>Numeric columns keep their values in one contiguous typed buffer, and every column keeps its missingness in a separate bitmap, so arithmetic runs over plain values and nulls are a mask.</p></article><article class="card ico" data-tone="gold">${icon("bolt")}<h3>Three groupby paths, one answer</h3><p>Dense integer keys, an arena-backed path and a hash-map fallback, each chosen for the data in front of it. Property tests check that all three return identical results.</p></article><article class="card ico" data-tone="gold">${icon("shield")}<h3>SIMD where it pays</h3><p><code>fp-dot-kernel</code> is compiled with AVX2 and FMA for the f64 dot product and element-wise kernels, chosen at run time; everything else stays portable, down to WebAssembly.</p></article></div>`)}`,
  [["crates", "The crate map"], ["inside", "Inside the engine"]],
);

/* ---------- 09 Start ---------- */
const rustSnippet = `use frankenpandas::prelude::*;

let df = read_csv_str("city,age\\nNYC,30\\nLA,25\\nNYC,35")?;
let adults = df.query("age > 28")?;
let summary = adults
    .groupby(&["city"])?
    .agg_named(&[("avg_age", "age", "mean"), ("count", "age", "count")])?;
println!("{summary}");`;
const pySnippet = `import frankenpandas as pd

df = pd.read_csv("orders.csv")
df.groupby("region")["units"].sum()`;
const built: [string, string, string][] = [
  ["bolt", "Rust services with pandas semantics", "Label alignment, missing-value rules, groupby and merge exactly as pandas defines them, with no Python runtime to deploy."],
  ["grid", "Data tools in the browser", "The whole engine compiles to WebAssembly. Every figure on this page is the proof."],
  ["shield", "A second opinion for pandas pipelines", "Replay a pipeline on an independent implementation that is checked against pandas case by case."],
  ["check", `Pipelines heavy on ${leaders.replace(/^./, (c) => c.toLowerCase())}`, `Where the measured speedups are largest: ${topCats.slice(0, 3).map(([k, v]) => `${label(k)} ${fmtRatio(v.geomean!)}`).join(", ")}.`],
];
const start = chapter(
  "start",
  `Add the crate to a Rust project, or install the Python package and keep the pandas code you already have.`,
  `${beat("install", "Install", `Two ways in, <em class="g">one engine</em>.`, "", `<div class="install reveal"><article class="card" data-tone="lime"><h3>Rust <span class="pill">v${facts.version}</span></h3>${code("cargo add frankenpandas", "the cargo command")}<p>Built on the nightly toolchain the repository pins (<code>nightly-2026-08-31</code>) for portable SIMD. SQLite and the lazy transpose view are on by default; PostgreSQL, MySQL, HDF5 and tracing are a feature flag away.</p>${code(rustSnippet, "the Rust example")}<p class="links"><a href="https://crates.io/crates/frankenpandas">crates.io</a><a href="https://docs.rs/frankenpandas">docs.rs</a></p></article><article class="card" data-tone="pink"><h3>Python <span class="pill py">v${facts.version}</span></h3>${code("pip install frankenpandas", "the pip command")}<p>pandas' top-level names and the DataFrame, Series and Index methods, from Rust, checked by ${n(facts.pytest.tests)} differential tests against pandas. Prebuilt wheels for CPython 3.13 on Linux x86-64 and aarch64, and a source distribution for everything else.</p>${code(pySnippet, "the Python example")}<p class="links"><a href="https://pypi.org/project/frankenpandas/">PyPI</a><a href="${blob("README.md")}">README</a></p></article></div>`)}
${beat("built", "Built for", `What it is <em class="g">built for</em>.`, "", `<div class="built reveal">${built.map(([ic, t, d]) => `<article class="card ico" data-tone="lime">${icon(ic)}<h3>${t}</h3><p>${d}</p></article>`).join("")}</div>`)}
<nav class="docs reveal" aria-label="Project documents"><a href="${repo}"><b>GitHub</b><span>source, issues, releases</span></a><a href="${blob("README.md")}"><b>README</b><span>the full tour, from architecture to the migration guide</span></a><a href="https://docs.rs/frankenpandas"><b>docs.rs</b><span>the API reference, crate by crate</span></a><a href="${blob("artifacts/perf/SCORECARD.md")}"><b>SCORECARD.md</b><span>every certified benchmark lane</span></a></nav>`,
  [["install", "Install"], ["built", "What it is built for"]],
);

/** `sameOut` is the table the engine returned for `sameCode` at build time. */
export function home(sameOut: string) {
  return hero() + why(sameOut) + box + run + align + missing + proof + speed + safety + formats + engine + start;
}
