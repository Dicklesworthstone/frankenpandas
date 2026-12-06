// The home page: a hero with the map of pandas' API, why the project exists, then nine chapters.
// Every number comes from facts.ts (read from the repository at build time) or bench.json (the
// scorecard), and every picture that is not a live figure is drawn by diagrams.ts from the same.
import { abba, apiMap, crateList, crateMap, funnel, missingness, sparkline, spread } from "./diagrams";
import { formatGrid, frameAnatomy, groupbyArt, jobBrowser, jobDeps, jobLedger, jobService, jobSpeed, jobVerify, lineageArt, queryTree, readmeCount, surfaceBars, surfaceCount, valueTypes, type Milestone, type Stream } from "./diagrams";
import { coverage, crateLines, facts, n } from "./facts";
import { fmtRatio, raceHtml, speedHtml, type Bench } from "./figures/_speedchart";
import { blob, repo } from "./layout";
import { escape, icon, md } from "./parts";
import { selectPackets } from "./packets";
import { labDatasets, penguins } from "./samples";
// Chapters 01–05.
import { bestLanes, claimsGraph, discCards, dtypeArt, fuzzLoop, receiptArt } from "./diagrams";
import { alignHtml, type AlignReply } from "./figures/_arcs";
// Chapters 06–09.
import { bitmapArt, crateDeps, crateGraph, formatHub, groupPathsArt, ioRun, policyFlow, quickExample, runtimeOdds, simdArt, supplyChain, toolchain, type HubFormat } from "./diagrams";
import { orders } from "./samples";
// The live figures' first states, drawn with the figures' own markup functions.
import { labHtml, playHtml, type LabReply, type PlayReply } from "./figures/_lab";
import { nullsHtml, type Logic } from "./figures/_nulls";
import { boardHtml, proofHtml, type Packet, type Replay } from "./figures/_proof";
import { safetyHtml } from "./figures/_safety";
import { scaleHtml, type Scale } from "./figures/_scale";
import type { Out } from "./figures/_table";

/**
 * The engine's answers to each live figure's first request, computed by the build (build.ts) with
 * the same engine the page runs, so each figure is drawn in its first state from the first paint.
 */
export interface Firsts {
  lab: LabReply;
  play: Out & PlayReply;
  align: AlignReply;
  logic: Logic;
  replay: Replay;
  /** The million-row figure's two starts: a phone's, and everywhere else's. */
  scale: { phone: Scale; desk: Scale };
  /** fp-runtime's decision for the safety figure's first inputs, and the record it wrote. */
  decide: { action: string; ledger: { cards: string[] } };
}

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
  { id: "run", num: "01", label: "Try it", tone: "lime", kicker: "Real data, in your browser", title: `Real data, <em class="g">analyzed in this tab</em>.`, blurb: "Palmer Penguins, FrankenPandas' own benchmark results, or a CSV of your own, analyzed by the real engine compiled to WebAssembly, with tables and plots it draws itself." },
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
  return `<section class="hero" aria-labelledby="hero-h"><div class="hero-bg" aria-hidden="true"></div><div class="wrap hero-grid"><div class="hero-copy"><p class="eyebrow"><span>Open source</span><span>pandas ${facts.pandas} semantics</span><span>v${facts.version}</span></p><h1 id="hero-h" class="d1">pandas, rebuilt in <em class="g">safe&nbsp;Rust</em><span class="stop">.</span></h1><p class="lede">pandas' API and pandas' answers, rebuilt in Rust with zero <code>unsafe</code>, and faster than pandas on ${wins} of ${bench.certified_lanes} benchmark lanes. Use it from Rust, from Python, or in your browser, like this page.</p><div class="cta"><a class="btn go" href="#run">See it on real data${icon("down")}</a><a class="btn ghost" href="${repo}">${icon("star")}Star on GitHub</a></div><p class="live-run" data-live hidden><span class="pulse" aria-hidden="true"></span><span data-live-text></span></p></div>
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

// The four categories with the highest geometric mean.
const topCats = Object.entries(bench.categories)
  .filter(([, v]) => v.geomean !== null)
  .sort((a, b) => b[1].geomean! - a[1].geomean!)
  .slice(0, 4);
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
    `<div class="same-box reveal"><div class="same-panes">${pane("pandas", "Python", pyLines("import pandas as pd"), "pd")}${pane("FrankenPandas", "Python", pyLines("import frankenpandas as pd"), "fp")}${pane("FrankenPandas", "Rust", rustLines, "rs")}</div><div class="same-out"><div class="same-badge">${icon("check")}<b>The same answer</b><span>Computed by the FrankenPandas engine on the real penguins table when this page was built.</span></div><div class="same-table">${out}</div></div></div>`,
  );
}

/* Where FrankenPandas sits among the work before it: three lines of work, each a colour, whose
   threads run into one node. */
const lineage: Milestone[] = [
  { year: "1993", name: "R", gives: "Data frames as a built-in type", stream: "api" },
  { year: "2006", name: "NumPy", gives: "Typed arrays for Python", stream: "cols" },
  { year: "2008", name: "pandas", gives: "Labels, alignment, the API", stream: "api", key: true },
  { year: "2013", name: "Parquet", gives: "Columnar files on disk", stream: "cols" },
  { year: "2015", name: "Rust 1.0", gives: "Memory safety, no garbage collector", stream: "code" },
  { year: "2016", name: "Arrow", gives: "One columnar memory format", stream: "cols" },
  { year: "2017", name: "WebAssembly", gives: "Compiled code in every browser", stream: "code" },
  { year: "2019", name: "DuckDB", gives: "Columnar analytics in your process", stream: "cols" },
  { year: "2020", name: "Polars", gives: "A Rust engine, with its own API", stream: "cols" },
];
const streamName: Record<Stream, string> = { api: "the data-frame API", cols: "fast columnar data", code: "safe, portable code" };
const sink = { name: "FrankenPandas", note: "pandas' API · safe Rust" };
const timeline = beat(
  "lineage",
  "Lineage",
  `Three decades of data frames, <em class="g">and the next step</em>.`,
  "pandas' API, fast columnar engines, and safe, portable Rust grew up apart. FrankenPandas joins them.",
  `<div class="lin reveal"><p class="lin-key">${(Object.keys(streamName) as Stream[]).map((s) => `<span data-s="${s}">${streamName[s]}</span>`).join("")}</p><div class="lin-stage">${lineageArt(lineage, "wide", sink)}${lineageArt(lineage, "narrow", sink)}</div><ol class="lin-list">${lineage.map((m) => `<li data-s="${m.stream}"><span class="lin-y">${m.year}</span><b>${m.name}</b><span class="lin-d">${m.gives}</span></li>`).join("")}<li class="us"><span class="lin-y">today</span><b>FrankenPandas</b><span class="lin-d">All three, in one crate</span></li></ol></div>`,
);

/* Jobs: six cards, each led by a small picture of the job done the new way. */
const geo = (k: string) => fmtRatio(bench.categories[k]!.geomean!);
interface Job {
  kick: string;
  tone: string;
  art: string;
  title: string;
  now: string;
  proof: [string, string];
}
const jobs = (coreBytes: number): Job[] => [
  {
    kick: "Services",
    tone: "lime",
    art: jobService(),
    title: "pandas logic inside a Rust service",
    now: "The same method names and answers, compiled into your binary. No interpreter to ship.",
    proof: [n(checked), "pandas names checked against live pandas"],
  },
  {
    kick: "Browser",
    tone: "sky",
    art: jobBrowser(),
    title: "Analysis in the browser",
    now: "The engine runs in the tab as WebAssembly. Your CSV never leaves the page.",
    proof: [`${(coreBytes / 1e6).toFixed(1)} MB`, "the core engine, as your browser downloads it"],
  },
  {
    kick: "Speed",
    tone: "gold",
    art: jobSpeed(topCats.map(([k, v]) => [label(k), v.geomean!])),
    title: "String and join-heavy pipelines",
    now: `Change the import. ${leaders} gain the most.`,
    proof: [`${wins} of ${bench.certified_lanes}`, "certified lanes faster than pandas"],
  },
  {
    kick: "Verification",
    tone: "pink",
    art: jobVerify(),
    title: "A second opinion on a pipeline",
    now: "Replay it on an independent engine, checked case by case against pandas.",
    proof: [n(facts.packets), "conformance packets behind the answers"],
  },
  {
    kick: "Audit",
    tone: "violet",
    art: jobLedger(),
    title: "A record of what a pipeline decided",
    now: "Hardened mode writes each decision, its evidence and its action to a ledger.",
    proof: ["3", "actions priced for every decision"],
  },
  {
    kick: "Supply chain",
    tone: "lime",
    art: jobDeps(),
    title: "A short, safe dependency tree",
    now: "One Rust dependency, no async runtime, and no <code>unsafe</code> in any crate behind it.",
    proof: ["0", "lines of unsafe code"],
  },
];
function jobsBeat(coreBytes: number) {
  const cards = jobs(coreBytes)
    .map(
      (j, i) =>
        `<article class="jb" data-tone="${j.tone}"><div class="jb-art">${j.art}</div><div class="jb-body"><p class="jb-kick"><span>${String(i + 1).padStart(2, "0")}</span>${j.kick}</p><h4>${j.title}</h4><p>${j.now}</p><p class="jb-proof"><b>${j.proof[0]}</b><span>${j.proof[1]}</span></p></div></article>`,
    )
    .join("");
  return beat("jobs", "Built for", `Six jobs, <em class="g">done a new way</em>.`, "", `<div class="jb-grid reveal">${cards}</div>`);
}

function why(sameOut: string, coreBytes: number) {
  const compare = beat("compare", "Side by side", `Where it fits, <em class="g">feature by feature</em>.`, "", `<div class="why-grid">${matrix}</div>`);
  return `<section class="why" id="why" aria-labelledby="why-h" data-tone="lime"><div class="wrap"><header class="ch-head reveal"><p class="kick" data-tone="lime"><span class="dot" aria-hidden="true"></span>Why it exists</p><h2 id="why-h" class="d2">pandas' rules, <em class="g">without pandas' runtime</em>.</h2><p class="lede">Faster libraries change pandas' rules for alignment, missing values and dtypes, so moving to one means rewriting. FrankenPandas keeps every rule and swaps the engine for safe Rust.</p></header>
${sameSection(sameOut)}${jobsBeat(coreBytes)}${timeline}${compare}</div></section>`;
}

/* ---------- What's in the box ---------- */
// The capability surface, as the README states it, one tile per area.
const venn = (fill: string) =>
  `<svg viewBox="0 0 44 28" aria-hidden="true"><circle cx="16" cy="14" r="11" class="v-a${fill.includes("l") ? " on" : ""}"/><circle cx="28" cy="14" r="11" class="v-b${fill.includes("r") ? " on" : ""}"/>${fill.includes("i") ? `<path class="on" d="M22 4.9a11 11 0 0 1 0 18.2a11 11 0 0 1 0-18.2z"/>` : ""}</svg>`;
const idxSurfaces = ["Index", "RangeIndex", "MultiIndex", "CategoricalIndex", "DatetimeIndex", "TimedeltaIndex", "PeriodIndex", "IntervalIndex"];
const accSurfaces = ["Series.str", "Series.dt", "Series.cat", "Series.sparse", "Series.struct", "Series.list"];
const winSurfaces = ["Rolling", "Expanding", "ExponentialMovingWindow", "Resampler"];
const fmtList: [string, "rw" | "r" | "w"][] = [
  ["CSV", "rw"], ["JSON", "rw"], ["Parquet", "rw"], ["Feather", "rw"], ["Arrow IPC", "rw"], ["Excel", "rw"], ["SQL", "rw"], ["HTML", "rw"],
  ["XML", "rw"], ["Stata", "rw"], ["pickle", "rw"], ["HDF5", "rw"], ["FWF", "r"], ["SAS", "r"], ["LaTeX", "w"], ["Markdown", "w"],
];
const dfCount = readmeCount("DataFrame");
const srCount = readmeCount("Series");
const box = `<section class="box" id="box" aria-labelledby="box-h"><div class="wrap"><header class="ch-head reveal"><p class="kick" data-tone="sky"><span class="dot" aria-hidden="true"></span>What's in the box</p><h2 id="box-h" class="d2">The whole of pandas, <em class="g">in one Rust crate</em>.</h2><p class="lede">Frames, indexes, groupby, windows, joins, expressions, accessors and file formats, with pandas' names and pandas' answers.</p></header>
<div class="bento reveal">
<article class="bt w6" data-tone="lime"><div class="bt-art wide"><div class="bx-anat">${frameAnatomy(penguins, ["species", "body_mass_g", "sex"], "body_mass_g")}<ul class="bx-legend" aria-hidden="true"><li class="c-ix"><b>Index</b>labels to align on</li><li class="c-col"><b>Typed columns</b>one buffer each</li><li class="c-bit"><b>Validity bits</b>one per row, 0 if missing</li></ul></div></div><h3>${dfCount ? `<b>${dfCount}</b> DataFrame methods, <b>${srCount}</b> on Series` : "DataFrame and Series"}</h3><p>pandas' names and signatures, over typed columns and validity bitmaps.</p></article>
<article class="bt w3" data-tone="sky"><div class="bt-art">${surfaceBars(idxSurfaces, (s) => s.replace(/Index$/, "") || "Index")}</div><h3>Every kind of index</h3><p>${n(surfaceCount(idxSurfaces))} pandas names over eight index types.</p></article>
<article class="bt w3" data-tone="pink"><div class="bt-art joins" aria-hidden="true"><span>${venn("i")}inner</span><span>${venn("li")}left</span><span>${venn("ri")}right</span><span>${venn("lri")}outer</span><span class="txt"><b>×</b>cross</span><span class="txt"><b>≈</b>asof</span></div><h3>Six ways to join</h3><p><code>merge_asof</code> with tolerance and <code>by</code>, plus validation and indicators.</p></article>
<article class="bt w4" data-tone="gold"><div class="bt-art">${groupbyArt()}</div><h3>GroupBy, three ways</h3><p>Three execution paths, each picked for the data, all giving one answer.</p></article>
<article class="bt w4" data-tone="sky"><div class="bt-art spk">${sparkline()}<p class="spk-key" aria-hidden="true"><span class="raw">values</span><span class="roll">rolling mean</span></p></div><h3>Windows and time series</h3><p><code>rolling</code>, <code>expanding</code>, <code>ewm</code> and <code>resample</code>: ${surfaceCount(winSurfaces)} pandas names.</p></article>
<article class="bt w4" data-tone="violet"><div class="bt-art">${queryTree()}</div><h3>eval() and query()</h3><p>Its own parser: <code>@local</code> variables, backtick columns, chained comparisons.</p></article>
<article class="bt w4" data-tone="lime"><div class="bt-art">${surfaceBars(accSurfaces, (s) => s.replace("Series", ""))}</div><h3>Accessors</h3><p>String, datetime, categorical, sparse, list and struct: ${surfaceCount(accSurfaces)} names.</p></article>
<article class="bt w4" data-tone="gold"><div class="bt-art">${valueTypes()}</div><h3>Real value types</h3><p>Timestamps, periods and intervals as types, with nullable dtypes and pandas' promotion rules.</p></article>
<article class="bt w4" data-tone="pink"><div class="bt-art">${formatGrid(fmtList)}<p class="fmt-key" aria-hidden="true"><span>⇄ read and write</span><span>← read</span><span>→ write</span></p></div><h3>14+ file formats</h3><p>Read and written in Rust, with no Python in the path.</p></article>
<article class="bt w6" data-tone="violet"><div class="bt-art led" aria-hidden="true"><span><b>decision</b>repair</span><span><b>posterior</b>0.917</span><span><b>mode</b>hardened</span><span><b>record</b>EvidenceLedger</span></div><h3>A runtime with a memory</h3><p>Strict or hardened modes, a Bayesian rule for unknown input, and an evidence ledger for every decision.</p></article>
<article class="bt w6" data-tone="sky"><div class="bt-art py" aria-hidden="true"><p class="py-bar"><i></i><i></i><i></i><span>python</span></p><code><span class="pr">&gt;&gt;&gt;</span> import frankenpandas as pd</code><code><span class="pr">&gt;&gt;&gt;</span> pd.read_parquet("trips.parquet").groupby("zone")["fare"].mean()</code></div><h3>A Python package too</h3><p>A PyO3 binding with pandas' top-level names, type stubs and wheels, checked by ${n(facts.pytest.tests)} differential tests.</p></article>
</div></div></section>`;

/* ---------- 01 Try it ---------- */
const run = (first: Firsts) => chapter(
  "run",
  `The FrankenPandas engine, compiled to WebAssembly, analyzes real tables in this tab: Antarctic penguins, its own benchmark results, or a CSV you drop in, which never leaves your machine.`,
  `${beat(
    "lab",
    "Data lab",
    `Press play, <em class="g">or bring your own CSV</em>.`,
    "",
    `<div class="fig lab reveal" data-figure="lab">${figHead(`The data lab: ${labCount} analyses, or your own file`, "Live")}${needsJs("The data lab")}${labHtml(first.lab)}</div>`,
  )}
${beat(
  "write",
  "Playground",
  `Your own line of pandas, <em class="g">on four tables</em>.`,
  `<code>penguins</code>, <code>lanes</code>, <code>df</code> and <code>regions</code> are loaded, and a file you drop in the lab becomes <code>data</code>. Every call goes to the Rust API.`,
  `<div class="fig play" id="play" data-figure="play">${figHead("Write a line, run it on the engine", "Interactive")}${needsJs("The playground")}${playHtml(first.play)}</div><ul class="facts-row reveal"><li><b>2</b><span>real datasets, analyzed by the real engine</span></li><li><b>8</b><span>plot kinds, drawn as SVG by FrankenPandas itself</span></li><li><b>0</b><span>bytes uploaded: your file and every result stay in this tab</span></li></ul>`,
)}`,
  [["lab", "The data lab"], ["write", "Write your own line"]],
);

/* ---------- 02 Align ---------- */
const align = (first: Firsts) => chapter(
  "align",
  `In pandas, <code>a + b</code> pairs rows by label, not position. FrankenPandas plans that pairing before it touches any data.`,
  `${beat(
    "plan",
    "The alignment plan",
    `A plan first, <em class="g">then the arithmetic</em>.`,
    "Each arc is the engine's own alignment plan. A label with no partner gives NaN, and a repeated label meets every match. Edit either side.",
    `<div class="fig align reveal" data-figure="align">${figHead("a + b, aligned by FrankenPandas in this tab", "Interactive")}${alignHtml(first.align)}${needsJs("The alignment figure")}</div>`,
  )}
${beat("witness", "Fidelity", `Faithful to the dtype, <em class="g">with a receipt</em>.`, "", `<div class="cards two reveal"><article class="card art" data-tone="sky">${dtypeArt()}<h3>Down to the dtype</h3><p>On pandas ${facts.pandas}, <code>Int64</code> × <code>int64</code> gives <code>Float64</code> or <code>Int64</code>, depending on which side lacks the label. FrankenPandas matches both.</p></article><article class="card art" data-tone="sky">${receiptArt()}<h3>A receipt for every operation</h3><p>With a ledger attached, each operation leaves a witness: what ran, how it aligned, and a fingerprint of every index. The figure above writes one per edit.</p></article></div>`)}`,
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
const missing = (first: Firsts) => chapter(
  "missing",
  `NaN, NaT and NA keep their pandas meanings, nullable logic is three-valued, and missingness lives in a bitmap: 64 rows to a word, counted with one popcount.`,
  `${beat(
    "gaps",
    "Real gaps",
    `Every cell of a <em class="g">real table</em>.`,
    `One thin column per penguin, one band per field, and all ${penguinGaps.total} missing cells lit, exactly where pandas finds them.`,
    `<div class="fig mm-fig reveal">${figHead(`${n(penguinGaps.rows)} penguins × ${penguinGaps.cells / penguinGaps.rows} fields`, "From the data")}<div class="mm-wrap" tabindex="0" role="region" aria-label="The missing cells of the penguins table">${penguinGaps.svg}</div><p class="legend mm-legend"><span class="lg mm-on">present</span><span class="lg mm-na">missing</span><span class="mm-note">2 birds never measured · 11 with no recorded sex</span></p></div>`,
  )}
${beat(
  "bitmap",
  "Three-valued logic",
  `NA where pandas says NA, <em class="g">one bit per row</em>.`,
  "Kleene logic from the engine, and a column you can toggle: its validity bits, sum and mean update as you click.",
  `<div class="fig missing reveal" data-figure="nulls">${figHead("Toggle a value missing", "Interactive")}${needsJs("The missing-data figure")}${nullsHtml(first.logic)}</div>`,
)}
${beat(
  "kinds",
  "Markers",
  `NaN, NaT and NA, <em class="g">kept apart</em>.`,
  `What pandas ${facts.pandas} shows for a missing value, and what FrankenPandas stores.`,
  `<div class="kinds reveal">${kinds.map(([d, p, f]) => `<div class="kind"><code class="k-d">${d}</code><b class="k-p">${p}</b><code class="k-f">${f}</code></div>`).join("")}</div><p class="aside">Down to the edge cases: a nullable <code>Float64</code> column stores even an explicit NaN as <code>&lt;NA&gt;</code>, exactly as pandas does.</p>`,
)}`,
  [["gaps", "Real gaps"], ["bitmap", "Logic and the bitmap"], ["kinds", "Which marker, for which dtype"]],
);

/* ---------- 04 Proof ---------- */
const discHref = blob("crates/fp-conformance/DISCREPANCIES.md");
const claims = claimsGraph();
const proof = (first: Firsts) => chapter(
  "proof",
  `The reference is pandas ${facts.pandas} itself: CI replays all ${n(facts.packets)} conformance packets against live pandas daily and on every pull request.`,
  `<ul class="stats small reveal" aria-label="Conformance in numbers"><li data-tone="pink"><b>${n(facts.packets)}</b><strong>packet files</strong><span>${n(facts.packetIds)} packet ids, strict and hardened</span></li><li data-tone="pink"><b>${n(facts.operations)}</b><strong>operations</strong><span>distinct operations the packets cover</span></li><li data-tone="gold"><b>${n(coverage.liveTests)}</b><strong>live differential tests</strong><span>each runs FrankenPandas and pandas side by side</span></li><li data-tone="sky"><b>${n(facts.pytest.tests)}</b><strong>Python tests</strong><span>that diff the binding against pandas</span></li></ul>
${beat(
  "replay",
  "Replay",
  `${offered} packets, <em class="g">replayed in this tab</em>.`,
  "Each packet holds inputs, an operation and the answer pandas gave. The engine reruns it here and compares every cell.",
  // The replay board (one square per packet, lit as each replays), then the first packet, replayed.
  `<div class="fig proof reveal" data-figure="proof">${figHead("Replay the conformance packets", "Live")}${boardHtml(offered)}${needsJs("The replay")}${proofHtml(selectPackets() as Packet[], first.replay, facts.pandas)}</div>`,
)}
${beat("further", "Beyond pandas", `Where it goes <em class="g">further than pandas</em>.`, "Where pandas' own answer is off, FrankenPandas gives the right one and writes the difference down.", `<div class="reveal">${discCards(facts.pandas, discHref)}</div>`)}
${beat(
  "checked",
  "Every night, every claim",
  `Random frames nightly, <em class="g">a test behind every claim</em>.`,
  "",
  `<div class="checked reveal"><article class="card art fz-card" data-tone="pink">${fuzzLoop(facts.fuzzTargets, facts.pandas)}<h3>Random frames, both engines, every cell</h3><p><code>fuzz_differential_vs_pandas</code> turns random bytes into a frame and an operation, runs pandas and FrankenPandas, and compares the answers.</p></article><article class="card art cg-card" data-tone="pink"><div class="art-box cg-box">${claims.svg}${claims.list}</div><h3>${claims.count} README claims, each wired to a test</h3><p><a href="${blob("docs/CLAIMS.md")}">CLAIMS.md</a> maps every capability the README names to a Rust test and the CI job that runs it. A policy test fails the build if one goes missing or is ignored.</p></article></div>`,
)}`,
  [["replay", "Replay the packets"], ["further", "Where it goes further"], ["checked", "Fuzzing and claims"]],
);

/* ---------- 05 Speed ---------- */
// The best certified lane in each category, fastest first.
const bestByCat = Object.keys(bench.categories)
  .map((c) => bench.lanes.filter((l) => l.category === c).sort((a, b) => b.ratio - a.ratio)[0])
  .filter((l): l is NonNullable<typeof l> => Boolean(l))
  .sort((a, b) => b.ratio - a.ratio);
const catGeo = Object.fromEntries(Object.entries(bench.categories).map(([k, v]) => [k, v.geomean]));
const host = bench.hosts[0]!;
const spreadInfo = spread(bench.lanes.map((l) => l.ratio));
const speed = (first: Firsts) => chapter(
  "speed",
  `A ${gm} geometric-mean speedup over pandas across ${bench.certified_lanes} certified lanes, and ${fmtRatio(bench.single_thread.geomean)} with both libraries on one thread.`,
  `${beat(
    "million",
    "Live in this tab",
    `A million rows, <em class="g">in your browser</em>.`,
    "A million orders built inside WebAssembly, then grouped, sorted, filtered, joined and summarized, in a worker.",
    `<div class="fig scale" data-figure="scale">${figHead("A million orders, built and processed in a worker", "Live")}${needsJs("The million-row figure")}${scaleHtml(first.scale.phone, first.scale.desk)}</div>`,
  )}
${beat(
  "race",
  "Head to head",
  `pandas and FrankenPandas, <em class="g">on one clock</em>.`,
  "Real medians from the scorecard, with pandas' time stretched to a few seconds and FrankenPandas on the same scale.",
  `<div class="fig race" data-figure="race">${figHead("Pick a race", "Real timings")}${needsJs("The race")}${raceHtml(bench)}</div>`,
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
  "One dot per lane, placed by its speedup. Select one for its timings and confidence interval.",
  `<div class="fig speed reveal" data-figure="speed">${figHead("Every certified lane", "Interactive")}${speedHtml(bench)}</div>`,
)}
${beat("wins", "Biggest wins", `Faster in every category, <em class="g">up to ${fmtRatio(bestByCat[0]!.ratio)}</em>.`, `All ${bestByCat.length} categories beat pandas on their geometric mean. Here is the fastest lane in each, on a log scale.`, `<div class="wins reveal"><article class="card bl-card" data-tone="lime"><h3>The best lane in every category</h3>${bestLanes(bestByCat, catGeo)}</article><article class="card sp-card" data-tone="lime"><div class="sp-pic"><h3>Half the lanes run <b>${spreadInfo.q1} to ${spreadInfo.q3}</b> faster</h3>${spreadInfo.html}</div><div class="sp-txt"><p>The median certified lane is ${spreadInfo.med} faster than pandas. At the top, ${bestByCat[0]!.workload.startsWith("df_transpose") ? "a lazy transpose reads one column without building the rest" : `<code>${escape(bestByCat[0]!.workload)}</code> runs`}, ${fmtRatio(bestByCat[0]!.ratio)} faster.</p><p class="muted">Measured on an ${escape(host.cpu.replace(/ \d+-Cores$/, ""))} (${host.physical_cores} cores, Linux ${escape(host.kernel.replace(/-generic$/, ""))}); the newest row is dated ${bench.newest_row}.</p></div></article></div>`)}`,
  [["million", "A million rows, live"], ["race", "Head to head"], ["method", "How a lane earns a number"], ["lanes", "Every certified lane"], ["wins", "The biggest wins"]],
);

/* ---------- 06 Safety ---------- */
// The crate graph beside three numbers, then the test that keeps the dependency tree short.
const ugShield = `<svg class="ug-ico" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 2.4l7.6 3v6.1c0 4.6-3.2 8.6-7.6 10.1-4.4-1.5-7.6-5.5-7.6-10.1V5.4z"/><path d="M8.7 12.3l2.3 2.3 4.4-4.6"/></svg>`;
const ugStats = `<dl class="ug-stats"><div><dt>crates with <code>#![forbid(unsafe_code)]</code></dt><dd><b>${crateDeps.stamp.size}</b><span>of ${crateDeps.names.length}</span></dd></div><div><dt>dependency edges, read from each <code>Cargo.toml</code></dt><dd><b>${crateDeps.edges.length}</b></dd></div><div><dt>Tokio crates in <code>Cargo.lock</code></dt><dd><b>${supplyChain.inLock}</b></dd></div></dl>`;
const ugGate = `<div class="ug-gate"><div class="ug-gate-h">${ugShield}<div><p class="ug-gate-t">The supply-chain gate</p><p class="ug-gate-d">A test fails the build if any of these enters <code>Cargo.lock</code>, and checks that CI audits every dependency. <a href="${blob(supplyChain.file)}#L${supplyChain.line}">Read the test</a></p></div></div><ul class="ug-ban" aria-label="Crates the test keeps out of Cargo.lock">${supplyChain.banned.map((b) => `<li><s>${escape(b)}</s></li>`).join("")}</ul><ul class="ug-scan" aria-label="What CI runs">${supplyChain.scans.map((c) => `<li><code>${escape(c)}</code></li>`).join("")}</ul></div>`;
const policy = policyFlow();
const safety = (first: Firsts) => chapter(
  "safety",
  `Every one of the ${facts.forbidUnsafe} crates forbids unsafe code. Strict mode reproduces pandas exactly; hardened mode adds bounded repairs and records every decision.`,
  `${beat(
    "unsafe",
    "Memory safety",
    `Every crate <em class="g">forbids unsafe code</em>.`,
    `The compiler refuses an <code>unsafe</code> block in any of them. Point at a crate to trace what it builds on, or open it to read the line.`,
    `<div class="fig ug reveal">${figHead(`${crateDeps.names.length} crates, each stamped at the top of its source`, "From the source")}<div class="ug-body"><div class="ug-graph">${crateGraph()}</div>${ugStats}</div>${ugGate}</div>`,
  )}
${beat(
  "guarantees",
  "The rule for the unknown",
  `Fails closed, <em class="g">keeps pipelines running</em>.`,
  "Two inputs the runtime will not take on trust, and what each mode does with them, priced with fp-runtime's own constants.",
  `<div class="fig pf reveal">${figHead("Two inputs, two modes, one ledger", "From fp-runtime")}<div class="pf-art" role="img" aria-label="${escape(policy.label)}">${policy.svg}</div></div>`,
)}
${beat(
  "decide",
  "Try the rule",
  `Evidence in, <em class="g">a decision out</em>.`,
  "Change what the runtime knows and watch it price allow, repair and reject.",
  `<div class="fig safety reveal" data-figure="safety">${figHead("Change the evidence, watch the decision", "Interactive")}${needsJs("The decision figure")}${safetyHtml(first.decide.ledger.cards[0] ?? "", first.decide.action)}</div>`,
)}`,
  [["unsafe", "No unsafe code"], ["guarantees", "The rule for the unknown"], ["decide", "Try the rule"]],
);

/* ---------- 07 Formats ---------- */
// What the library reads and writes; `ids` names the formats the IO engine on this page runs.
const formatList: HubFormat[] = [
  { name: "CSV · TSV", rw: "rw", ids: ["csv"], note: "read_csv's options: usecols, dtype, parse_dates, on_bad_lines" },
  { name: "Fixed-width", rw: "r", ids: [], note: "read_fwf, with column spans inferred" },
  { name: "JSON · JSONL", rw: "rw", ids: ["json", "jsonl"], note: "five orients and Table Schema" },
  { name: "Parquet", rw: "rw", ids: ["parquet"], note: "as Arrow record batches" },
  { name: "Feather · Arrow", rw: "rw", ids: ["feather", "arrow"], note: "Arrow IPC, file and stream" },
  { name: "Excel", rw: "rw", ids: ["excel"], note: "reads .xlsx, .xls, .xlsb and .ods" },
  { name: "SQL", rw: "rw", ids: [], note: "SQLite built in; MySQL and PostgreSQL as features" },
  { name: "HTML · XML", rw: "rw", ids: ["html", "xml"], note: "tables in and out" },
  { name: "pickle", rw: "rw", ids: ["pickle"], note: "an exact, typed snapshot" },
  { name: "Stata", rw: "rw", ids: ["stata"], note: "read_stata and to_stata, .dta" },
  { name: "LaTeX · Markdown", rw: "w", ids: ["latex", "markdown"], note: "Markdown in five table styles" },
  { name: "HDF5", rw: "rw", ids: [], note: "as the hdf5 cargo feature" },
  { name: "SAS", rw: "r", ids: [], note: "sas7bdat and XPORT" },
];
const hub = formatHub(formatList);
const readsBack = ioRun.filter((f) => f.read).length;
// The round-trip figure, drawn here and filled in by figures/formats.ts, so it holds its size
// from the first paint: a button, four counters, a tile per format and a pane for the one chosen.
const frExt: Record<string, string> = { csv: "csv", json: "json", jsonl: "jsonl", html: "html", xml: "xml", markdown: "md", latex: "tex", parquet: "parquet", feather: "feather", arrow: "arrows", excel: "xlsx", pickle: "pkl", stata: "dta" };
const frTiles = ioRun
  .map((f) => `<button type="button" class="fr-tile idle" data-id="${f.id}" disabled><span class="fr-top"><span class="fr-ext">.${frExt[f.id] ?? f.id}</span><span class="fr-st">${f.read ? "round trip" : "write only"}</span></span><b class="fr-name">${escape(f.label.replace(/\s*\(.*\)$/, ""))}</b><span class="fr-bar"><i></i></span><span class="fr-bytes">${f.binary ? "binary" : "text"}</span></button>`)
  .join("");
const frFig = `<div class="fr-top-row"><button class="btn go" type="button" disabled>Write and read back every format</button><p class="fr-note">Downloads the IO engine once, with the Arrow, Parquet and Excel code. Nothing leaves this tab.<span class="fr-size"></span></p></div><dl class="fr-sum"><div><dt>formats written</dt><dd data-k="written">0<small>/${ioRun.length}</small></dd></div><div><dt>read back, every value equal</dt><dd data-k="equal">0<small>/${readsBack}</small></dd></div><div><dt>bytes written</dt><dd data-k="bytes">0</dd></div><div><dt>time in this tab</dt><dd data-k="time">–</dd></div></dl><div class="fr-tiles" role="group" aria-label="The ${ioRun.length} formats">${frTiles}<p class="fr-key" aria-hidden="true"><span class="ok">read back equal</span><span class="write">written only</span></p></div><div class="fr-pane"><div class="fr-in"><div class="fr-info"><p class="fr-h"><b>The frame going in</b><span class="fmt-meta">${hub.frame.cells.length} rows × ${hub.frame.cols.length} columns</span></p><p class="trip">Press the button, or any format, to write this table in all ${ioRun.length} and read each file back with FrankenPandas' own reader, comparing every value and dtype.</p></div><pre class="preview" tabindex="0" role="region" aria-label="The input, as CSV">${escape(orders)}</pre></div></div><p class="status fr-status" role="status"></p>`;
const formats = chapter(
  "formats",
  `Every reader and writer is Rust, with no Python involved, and ${ioRun.length} of them run right here in your browser.`,
  `${beat(
    "roundtrip",
    "Round trip",
    `Write it, read it back, <em class="g">compare every cell</em>.`,
    `One press loads the IO engine, writes a frame in ${ioRun.length} formats and reads ${readsBack} of them back.`,
    `<div class="fig formats reveal" data-figure="formats">${figHead(`One frame, through ${ioRun.length} formats and back`, "On request")}${needsJs("The formats figure")}${frFig}</div>`,
  )}
${beat("format-list", "Coverage", `What pandas reads, <em class="g">read in Rust</em>.`, "Every format the library reads and writes, around the frame they load into. The ones marked here run in this tab.", `<div class="fig fh reveal">${figHead(`${formatList.length} formats, one DataFrame`, "From the source")}<div class="fh-wrap">${hub.svg}</div>${hub.tiles}<p class="fh-legend" aria-hidden="true"><span class="fh-lg r">read into the frame</span><span class="fh-lg w">written from it</span><span class="fh-lg here">runs in this tab</span></p></div>`)}`,
  [["roundtrip", "Round-trip every format"], ["format-list", "The full list"]],
);

/* ---------- 08 Engine ---------- */
// Three drawings of the engine's insides, each from the crate it shows.
const ieBitmap = bitmapArt();
const iePaths = groupPathsArt();
const ieSimd = simdArt();
const engine = chapter(
  "engine",
  `Types and columns at the bottom, indexes and frames above them, then joins, groupby and expressions, with IO and the Python binding at the edges.`,
  `${beat(
    "crates",
    "The crate map",
    `Every crate, <em class="g">drawn to scale</em>.`,
    `Each block's area is its lines of Rust under <code>src/</code>, ${n(totalLines)} in all, coloured by the layer it belongs to.`,
    `<div class="fig engine-fig reveal">${figHead(`${facts.crates} crates by lines of Rust`, "From the source")}<div class="crate-wrap">${crateMap()}</div>${crateList()}<p class="legend crate-legend"><span class="lg l-store">types and storage</span><span class="lg l-core">frames, indexes, operations</span><span class="lg l-edge">IO, binding, facade</span><span class="lg l-proof">tests, benchmarks, policy</span></p></div>`,
  )}
${beat("inside", "Inside the engine", `Fast from <em class="g">the column up</em>.`, "", `<div class="cards three ie reveal"><article class="card art" data-tone="gold"><div class="art-box ie-box">${ieBitmap.svg}</div><h3>A buffer and a bitmap</h3><p>Values sit in one typed buffer and gaps in a bitmap beside it, so arithmetic runs over plain numbers. Counting the valid masses of all ${ieBitmap.rows} penguins takes ${ieBitmap.words} popcounts.</p></article><article class="card art" data-tone="gold"><div class="art-box ie-box">${iePaths.svg}</div><h3>Three groupby paths, one answer</h3><p>Compact integer keys index a flat array, bounded work runs in an arena, and anything else goes to a hash map. Tests hold all three to the same result.</p></article><article class="card art" data-tone="gold"><div class="art-box ie-box">${ieSimd.svg}</div><h3>${ieSimd.lanes} lanes in one instruction</h3><p><code>fp-dot-kernel</code> is the one crate built with AVX2 and FMA, and runs only when the CPU reports both. The baseline path covers every other machine, down to WebAssembly.</p></article></div>`)}`,
  [["crates", "The crate map"], ["inside", "Inside the engine"]],
);

/* ---------- 09 Start ---------- */
// The README's own quick example, with the output the README prints for it.
const readmeExample = Boolean(quickExample.csv && quickExample.out.length);
const rustSnippet = readmeExample
  ? `use frankenpandas::prelude::*;

let df = read_csv_str("${quickExample.csv}")?;
let adults = df.query("age > 28")?;
let summary = adults.groupby(&["city"])?.agg_named(&[
    ("avg_age", "age", "mean"),
    ("count", "age", "count"),
])?;
println!("{}", summary);`
  : `use frankenpandas::prelude::*;

let df = read_csv_str("city,age\\nNYC,30\\nLA,25\\nNYC,35")?;
let adults = df.query("age > 28")?;
println!("{}", adults);`;
const pySnippet = `import frankenpandas as pd

df = pd.read_csv("orders.csv")
df.groupby("region")["units"].sum()`;
/** Colours a snippet for the install cards: strings, numbers, keywords and calls. */
function insHl(src: string, keywords: string[]) {
  return src.replace(/("(?:[^"\\]|\\.)*")|(\b\d+(?:\.\d+)?\b)|([A-Za-z_]\w*)(?=\s*[(!])|([A-Za-z_]\w*)|([^"\w]+)/g, (_, str, num, call, word, rest) =>
    str ? `<span class="s">${escape(str)}</span>`
    : num ? `<span class="nu">${num}</span>`
    : call ? (keywords.includes(call) ? `<span class="kw">${call}</span>` : `<span class="m">${call}</span>`)
    : word ? (keywords.includes(word) ? `<span class="kw">${word}</span>` : escape(word))
    : escape(rest),
  );
}
const insCode = (src: string, html: string, label: string, cls = "") =>
  `<div class="code ins-code${cls}"><pre tabindex="0" role="region" aria-label="${escape(label)}"><code>${html}</code></pre><button class="copy" type="button" data-copy="${escape(src)}" aria-label="Copy the ${escape(label.toLowerCase())}">${icon("copy")}<span>Copy</span></button></div>`;
const insCmd = (cmd: string, label: string) => insCode(cmd, `<span class="ins-ps" aria-hidden="true">$ </span>${escape(cmd)}`, label, " ins-cmd");
const insHead = (name: string, pill: string, where: string) =>
  `<div class="ins-head"><span class="ins-dots" aria-hidden="true"><i></i><i></i><i></i></span><h3>${name} <span class="pill${pill}">v${facts.version}</span></h3><span class="ins-where">${where}</span></div>`;
const start = chapter(
  "start",
  `Add the crate to a Rust project, or install the Python package and keep the pandas code you already have.`,
  `${beat(
    "install",
    "Install",
    `Two ways in, <em class="g">one engine</em>.`,
    "",
    `<div class="install reveal"><article class="card ins-card" data-tone="lime">${insHead("Rust", "", "crates.io")}${insCmd("cargo add frankenpandas", "Cargo command")}${insCode(rustSnippet, insHl(rustSnippet, ["use", "let", "fn", "mut"]), "Rust example")}${readmeExample ? `<div class="ins-out"><span class="ins-out-l">prints</span><pre tabindex="0" role="region" aria-label="What the Rust example prints">${escape(quickExample.out.join("\n"))}</pre></div>` : ""}<ul class="ins-chips" aria-label="Build notes">${toolchain ? `<li>pinned <code>${escape(toolchain)}</code>, for portable SIMD</li>` : ""}<li>SQLite built in</li><li>PostgreSQL, MySQL, HDF5 as features</li></ul><p class="links"><a href="https://crates.io/crates/frankenpandas">crates.io</a><a href="https://docs.rs/frankenpandas">docs.rs</a></p></article><article class="card ins-card" data-tone="pink">${insHead("Python", " py", "PyPI")}${insCmd("pip install frankenpandas", "pip command")}${insCode(pySnippet, insHl(pySnippet, ["import", "as", "from"]), "Python example")}<p class="ins-p">pandas' top-level names and its DataFrame, Series and Index methods, so the code you have keeps working.</p><div class="ins-meter"><p><b>${n(checked)}</b> of ${n(coverage.total)} pandas API names checked against pandas ${coverage.pandas}</p><div class="ins-bar" aria-hidden="true"><i style="--w:${(coverage.live / coverage.total).toFixed(4)}"></i><i class="pk" style="--w:${(coverage.packet / coverage.total).toFixed(4)}"></i></div></div><ul class="ins-chips" aria-label="Package notes"><li><b>${n(facts.pytest.tests)}</b> differential tests against pandas</li><li>CPython 3.13 wheels</li><li>Linux x86-64 and aarch64</li></ul><p class="links"><a href="https://pypi.org/project/frankenpandas/">PyPI</a><a href="${blob("README.md")}">README</a></p></article></div><div class="ins-cta reveal"><a class="btn go" href="${repo}">${icon("star")}Star on GitHub</a><a class="btn ghost" href="${blob("README.md")}">Read the README${icon("right")}</a><a class="btn ghost" href="https://docs.rs/frankenpandas">API reference${icon("right")}</a><a class="btn ghost" href="${blob("artifacts/perf/SCORECARD.md")}">Benchmark scorecard${icon("right")}</a></div>`,
  )}`,
);

/**
 * `sameOut` is the table the engine returned for `sameCode` at build time, `coreBytes` the size of
 * the core engine as a browser downloads it (brotli), and `first` the engine's answers to the live
 * figures' first requests.
 */
export function home(sameOut: string, coreBytes: number, first: Firsts) {
  return hero() + why(sameOut, coreBytes) + box + run(first) + align(first) + missing(first) + proof(first) + speed(first) + safety(first) + formats + engine + start;
}
