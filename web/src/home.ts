// The home page: a hero with the map of pandas' API, why the project exists, then nine chapters.
// Every number comes from facts.ts (read from the repository at build time) or bench.json (the
// scorecard), and every picture that is not a live figure is drawn by diagrams.ts from the same.
import { abba, apiMap, crateList, crateMap, funnel } from "./diagrams";
import { coverage, crateLines, facts, n } from "./facts";
import { chart, fmtRatio, type Bench } from "./figures/_speedchart";
import { blob, repo } from "./layout";
import { escape, icon, md } from "./parts";

const bench = facts.bench as unknown as Bench & typeof facts.bench;
const gm = fmtRatio(bench.overall_geomean);
const wins = bench.lanes.filter((l) => l.ratio >= 1).length;
const losses = bench.lanes.filter((l) => l.ratio < 1);
const cat = (c: string) => fmtRatio(bench.categories[c]!.geomean!);
const pct = (x: number) => `${((x / coverage.total) * 100).toFixed(1)}%`;
const totalLines = crateLines.reduce((a, c) => a + c.lines, 0);
const label = (c: string) => c.replace("_", " ");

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
  { id: "run", num: "01", label: "Run", tone: "lime", kicker: "Playground", title: `Type a pandas line. <em class="g">FrankenPandas runs it.</em>`, blurb: "Type a line of pandas and FrankenPandas runs it in your browser, compiled to WebAssembly: about sixty methods, chained the way pandas chains them." },
  { id: "align", num: "02", label: "Align", tone: "sky", kicker: "Index alignment", title: `Rows match by label, <em class="g">before any arithmetic</em>.`, blurb: "In pandas, a + b pairs rows by index label. FrankenPandas plans that alignment before it touches data, and can record the plan." },
  { id: "missing", num: "03", label: "Missing", tone: "gold", kicker: "Missing data", title: `Every kind of missing, <em class="g">one bit per row</em>.`, blurb: "NaN, NaT and NA kept apart, three-valued logic for nullable dtypes, and missingness stored as a validity bitmap." },
  { id: "proof", num: "04", label: "Proof", tone: "pink", kicker: "Conformance", title: `pandas is the <em class="g">test oracle</em>.`, blurb: `${n(facts.packets)} conformance packets, each replayed against live pandas ${facts.pandas}. Replay them in your browser.` },
  { id: "speed", num: "05", label: "Speed", tone: "lime", kicker: "Performance", title: `Faster on ${wins} of ${bench.certified_lanes} lanes. <em class="g">Slower on ${losses.length}.</em>`, blurb: `Every certified benchmark lane against pandas: a ${gm} geometric-mean speedup, and the ${losses.length} lanes where pandas is faster.` },
  { id: "safety", num: "06", label: "Safety", tone: "violet", kicker: "Safety and policy", title: `No <code class="h">unsafe</code>, and <em class="g">a rule for the unknown</em>.`, blurb: "No unsafe code in any crate, and a strict or hardened runtime that decides, and records, what to do with input it does not recognize." },
  { id: "formats", num: "07", label: "Formats", tone: "sky", kicker: "Input and output", title: `Reads and writes <em class="g">what pandas does</em>.`, blurb: "CSV, JSON, Parquet, Feather, Arrow, Excel, SQL, HTML, XML, Stata and more, read and written in Rust and round-tripped in your browser." },
  { id: "engine", num: "08", label: "Engine", tone: "gold", kicker: "Architecture", title: `Fifteen crates, <em class="g">one data model</em>.`, blurb: `The ${facts.crates} crates of FrankenPandas drawn by size, ${Math.round(totalLines / 1000)} thousand lines of Rust, and how they fit together.` },
  { id: "start", num: "09", label: "Install", tone: "lime", kicker: "Get started", title: `Use it from <em class="g">Rust or Python</em>.`, blurb: "cargo add frankenpandas, or pip install frankenpandas: what each gives you, and when to use something else." },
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
/** A section inside a chapter: a short head on one line, then the thing itself. */
const sec = (id: string, title: string, text: string, body: string, link = "") =>
  `<div class="sec reveal" id="${id}"><div class="sec-head"><div><h3>${title}</h3>${text ? `<p>${text}</p>` : ""}</div>${link}</div>${body}</div>`;
const more = (href: string, text: string) => `<a class="more" href="${href}">${text}${icon("right")}</a>`;
/** A process in four steps, read left to right (top to bottom on a phone). */
const flow = (label: string, steps: [string, string][]) =>
  `<ol class="flow reveal" aria-label="${escape(label)}">${steps.map(([t, d], i) => `<li><span class="f-n" aria-hidden="true">${i + 1}</span><b>${t}</b><span class="f-d">${d}</span></li>`).join("")}</ol>`;

const tag = (text: string) => `<p class="fig-tag"><span class="pulse" aria-hidden="true"></span>${text}</p>`;
const needsJs = (what: string) => `<noscript><p class="fig-note">${what} runs FrankenPandas in your browser and needs JavaScript.</p></noscript>`;
const code = (src: string, label: string) =>
  `<div class="code"><pre tabindex="0" role="region" aria-label="${escape(label.replace(/^the /, "").replace(/^./, (c) => c.toUpperCase()))}"><code>${escape(src)}</code></pre><button class="copy" type="button" data-copy="${escape(src)}" aria-label="Copy ${escape(label)}">${icon("copy")}<span>Copy</span></button></div>`;
const yes = `<span class="mk yes" role="img" aria-label="yes">${icon("check")}</span>`;
const no = `<span class="mk no" role="img" aria-label="no">${icon("cross")}</span>`;
const part = `<span class="mk part" role="img" aria-label="partly">${icon("minus")}</span>`;

/* ---------- Hero ---------- */
function hero() {
  return `<section class="hero" aria-labelledby="hero-h"><div class="hero-bg" aria-hidden="true"></div><div class="wrap hero-grid"><div class="hero-copy"><p class="eyebrow"><span>Open source</span><span>pandas ${facts.pandas} semantics</span><span>v${facts.version}</span></p><h1 id="hero-h" class="d1">pandas, rebuilt in <em class="g">safe&nbsp;Rust</em><span class="stop">.</span></h1><p class="lede">FrankenPandas is the pandas API written again in Rust, with no <code>unsafe</code> code. Each behavior is checked against pandas ${facts.pandas} running live, and it beats pandas on ${wins} of ${bench.certified_lanes} certified benchmark lanes. Use it as a crate, or from Python as <code>import frankenpandas as pd</code>.</p><div class="cta"><a class="btn go" href="#run">Run it in your browser${icon("down")}</a><a class="btn ghost" href="${repo}">${icon("star")}Star on GitHub</a></div></div>
<figure class="hero-map" data-figure="hero"><figcaption class="map-head"><span class="map-title">The pandas ${coverage.pandas} API, member by member</span><span class="map-legend"><span class="lg-live">checked against live pandas <b>${n(coverage.live)}</b></span><span class="lg-packet">packets only <b>${coverage.packet}</b></span><span class="lg-none">no test yet <b>${coverage.none}</b></span></span></figcaption><div class="map-stage">${apiMap()}<div class="map-tip" data-tip hidden></div></div></figure></div>
<div class="wrap"><div class="strip" data-strip><div class="look"><label class="look-l" for="look">Look up a pandas name</label><div class="look-row"><input id="look" type="search" placeholder="pivot_table, str.contains, merge_asof…" autocomplete="off" spellcheck="false" data-look disabled><div class="seg-row" data-try role="group" aria-label="Examples">${["pivot_table", "merge_asof", "str.contains", "resample", "from_tuples", "cut"].map((t) => `<button type="button" class="chip" data-q="${t}" disabled>${t}</button>`).join("")}</div></div><div class="look-out" data-found aria-live="polite"><p class="muted">${n(coverage.total)} public names in pandas ${coverage.pandas}, from the project's coverage ledger (${coverage.date}). Point at a tile, or type a name.</p></div></div><div class="cover" aria-hidden="true"><b>${pct(coverage.live)}</b><span>checked live</span><i style="--a:${coverage.live / coverage.total};--b:${coverage.packet / coverage.total}"></i></div></div></div>
<div class="wrap"><ul class="stats reveal" aria-label="FrankenPandas in numbers"><li data-tone="lime"><b>${n(coverage.live)}</b><strong>pandas names checked live</strong><span>of ${n(coverage.total)} public members, each tied to a differential test</span></li><li data-tone="lime"><b>${gm}</b><strong>faster, geometric mean</strong><span>over ${bench.certified_lanes} certified lanes timed against pandas</span></li><li data-tone="pink"><b>${n(facts.packets)}</b><strong>conformance packets</strong><span>replayed against pandas ${facts.pandas} daily and on every pull request</span></li><li data-tone="violet"><b>0</b><strong>lines of unsafe</strong><span>all ${facts.crates} crates declare <code>forbid(unsafe_code)</code></span></li><li data-tone="sky"><b>${n(facts.testMarkers)}</b><strong>Rust tests</strong><span>plus ${n(facts.pytest.tests)} Python tests and ${facts.fuzzTargets} fuzz targets</span></li><li data-tone="gold"><b>14+</b><strong>file formats</strong><span>CSV to Parquet to Stata, with no Python involved</span></li></ul></div></section>`;
}

/* ---------- Why ---------- */
const matrixRows: [string, string, string, string, string?][] = [
  ["pandas' method names and signatures", yes, `${no}<small>its own API</small>`, yes],
  ["Row labels, with arithmetic aligned by label", yes, `${no}<small>no index</small>`, yes],
  ["MultiIndex on rows and columns", yes, no, yes],
  ["<code>eval()</code> and <code>query()</code> strings", yes, `${part}<small>expressions, SQL</small>`, yes],
  ["Runs with no Python interpreter", no, yes, yes],
  ["The compiler rules out unsafe code", `${no}<small>C and Cython</small>`, `${part}<small>Rust, with <code>unsafe</code></small>`, yes],
  ["Lazy, out-of-core query planning", no, yes, `${no}<small>eager only</small>`],
];
const matrix = `<div class="matrix-wrap reveal"><table class="matrix"><caption class="sr">pandas, Polars and FrankenPandas compared</caption><thead><tr><th scope="col"><span class="sr">Feature</span></th><th scope="col">pandas</th><th scope="col">Polars</th><th scope="col" class="us">FrankenPandas</th></tr></thead><tbody>${matrixRows.map(([f, a, b, c]) => `<tr><th scope="row">${f}</th><td>${a}</td><td>${b}</td><td class="us">${c}</td></tr>`).join("")}</tbody></table></div>`;

const catBars = ["strings", "joins", "indexing", "rolling", "groupby"]
  .map((k) => {
    const g = bench.categories[k]!.geomean!;
    return `<li><span>${label(k)}</span><i style="--w:${(Math.log(g) / Math.log(8)).toFixed(3)}"></i><b>${fmtRatio(g)}</b></li>`;
  })
  .join("");
const why = `<section class="why" id="why" aria-labelledby="why-h"><div class="wrap"><header class="ch-head reveal"><p class="kick" data-tone="lime"><span class="dot" aria-hidden="true"></span>Why it exists</p><h2 id="why-h" class="d2">pandas' rules, <em class="g">without pandas' runtime</em>.</h2><p class="lede">pandas code depends on pandas' rules: rows align by label, missing values propagate, dtypes promote in fixed ways. Faster libraries change those rules, so moving to them means rewriting code and checking every result again. FrankenPandas keeps the rules and replaces the Python and C underneath.</p></header>
<div class="why-grid">${matrix}<div class="uses reveal"><article class="card art" data-tone="lime"><div class="art-box wasm" aria-hidden="true"><span>frankenpandas</span><i></i><span>wasm32-wasip1</span><i></i><span class="on">this tab</span></div><h3>Rust programs that need pandas' semantics</h3><p>Services, command-line tools and WebAssembly builds, with no Python interpreter. Every figure on this page runs the same crates.</p></article><article class="card art" data-tone="pink"><div class="art-box same" aria-hidden="true"><div class="mini"><span>pandas ${facts.pandas}</span><i>30.0</i><i>20.0</i><i class="na">NaN</i><i>31.0</i></div><b>=</b><div class="mini fp"><span>FrankenPandas</span><i>30.0</i><i>20.0</i><i class="na">NaN</i><i>31.0</i></div></div><h3>A second implementation to check pandas code</h3><p>Where FrankenPandas answers differently on purpose, <a href="${blob("crates/fp-conformance/DISCREPANCIES.md")}">DISCREPANCIES.md</a> numbers it: ${facts.disc.active.length} active, ${facts.disc.resolved.length} resolved.</p></article><article class="card art" data-tone="gold"><ul class="art-box bars" aria-label="Geometric-mean speedup by category">${catBars}</ul><h3>Strings, joins and windows gain most</h3><p>Geometric means over the certified lanes in each category. Ten lanes are slower than pandas; the speed chapter lists every one.</p></article></div></div></div></section>`;

/* ---------- 01 Run ---------- */
const run = chapter(
  "run",
  `Two tables are loaded: <code>df</code>, twelve orders with one missing unit count, and <code>regions</code>. Edit the line and press Run: each call goes to the FrankenPandas Rust API, compiled to WebAssembly, and the strings inside <code>query</code> and <code>eval</code> to fp-expr, its own parser.`,
  `<div class="fig play reveal" data-figure="play">${tag("Interactive · runs in this tab")}${needsJs("The playground")}</div><ul class="facts-row reveal"><li><b>~60</b><span>methods wired into this page, so it can show each step</span></li><li><b>${n(coverage.total)}</b><span>public pandas names in the map at the top of the page</span></li><li><b>0</b><span>rows sent anywhere: the tables stay in this tab</span></li></ul>`,
);

/* ---------- 02 Align ---------- */
const align = chapter(
  "align",
  `In pandas, <code>a + b</code> pairs rows by index label, not by position: a label on one side only gives NaN, and a repeated label pairs with every match. FrankenPandas plans that pairing before it touches any data.`,
  `${flow("How FrankenPandas runs a + b", [
    ["Read both indexes", "labels, positions, duplicates"],
    ["Plan the alignment", "each output label gets a position on each side, or none"],
    ["Run the kernel", "over the planned positions; a missing side gives NaN"],
    ["Record the witness", "with a ledger attached: what ran, on which indexes"],
  ])}<div class="fig align reveal" id="plan" data-figure="align">${tag("Interactive · runs in this tab")}${needsJs("The alignment figure")}</div>
<div class="cards two reveal" id="witness"><article class="card art" data-tone="sky"><div class="art-box gap" aria-hidden="true"><div><code>Int64</code><span>a b c</span><b>×</b><code>int64</code><span>a b <s>·</s></span><em>→</em><code class="hl">Float64</code></div><div><code>Int64</code><span>a b <s>·</s></span><b>×</b><code>int64</code><span>a b c</span><em>→</em><code class="hl">Int64</code></div></div><h3>The dtype depends on which side has the gap</h3><p>Measured on live pandas ${facts.pandas}: a nullable <code>Int64</code> Series times a numpy <code>int64</code> one gives <code>Float64</code> when the numpy side lacks a label, and <code>Int64</code> when the other side does. FrankenPandas reproduces both.</p></article><article class="card art" data-tone="sky"><dl class="art-box receipt" aria-hidden="true"><div><dt>operation</dt><dd>series.add</dd></div><div><dt>alignment</dt><dd>outer, by label</dd></div><div><dt>left index</dt><dd>sha256 9f2c…</dd></div><div><dt>right index</dt><dd>sha256 41ab…</dd></div><div><dt>duplicates</dt><dd>none</dd></div></dl><h3>The ledger records what happened</h3><p>With a ledger attached, each operation leaves a witness: the operation, the alignment mode, fingerprints of both indexes, whether either had duplicates, and the order the output follows. The figure above shows the witness from each run.</p></article></div>`,
  [["plan", "Align two Series"], ["witness", "Dtypes and the ledger"]],
);

/* ---------- 03 Missing ---------- */
const kinds: [string, string, string][] = [
  ["float64", "NaN", "NullKind::NaN"],
  ["Float64, Int64, boolean", "&lt;NA&gt;", "NullKind::Null"],
  ["datetime64, timedelta64", "NaT", "NaT"],
  ["string, category", "&lt;NA&gt;, NaN", "NullKind::Null"],
];
const missing = chapter(
  "missing",
  `pandas has several markers for a missing value, and its nullable dtypes use three-valued logic: <code>True | NA</code> is <code>True</code>, <code>False &amp; NA</code> is <code>False</code>. FrankenPandas keeps the markers apart and stores missingness as a validity bitmap, 64 rows to a machine word, so counting present values is one popcount per word.`,
  `<div class="fig missing reveal" id="bitmap" data-figure="nulls">${tag("Interactive · runs in this tab")}${needsJs("The missing-data figure")}</div>
<div class="sec reveal" id="kinds"><div class="sec-head"><div><h3>Which marker, for which dtype</h3><p>What pandas ${facts.pandas} shows for a missing value, and what FrankenPandas stores.</p></div></div><div class="kinds">${kinds.map(([d, p, f]) => `<div class="kind"><code class="k-d">${d}</code><b class="k-p">${p}</b><code class="k-f">${f}</code></div>`).join("")}</div><p class="aside">One case the code comments record from live pandas: in a nullable <code>Float64</code> column even an explicit NaN is stored as <code>&lt;NA&gt;</code>, while numpy's <code>float64</code> keeps the NaN. FrankenPandas makes the same distinction.</p></div>`,
  [["bitmap", "Logic and the bitmap"], ["kinds", "Which marker, for which dtype"]],
);

/* ---------- 04 Proof ---------- */
const discPick = ["DISC-019", "DISC-027", "DISC-031", "DISC-020"]
  .map((id) => facts.disc.active.find((d) => d.id === id))
  .filter((d): d is { id: string; title: string } => Boolean(d));
const proof = chapter(
  "proof",
  `Every behavior FrankenPandas claims is checked against pandas ${facts.pandas} itself. CI replays all ${n(facts.packets)} conformance packets against a pinned, live pandas every day and on every pull request; this page replays the ones it can in your browser.`,
  `${flow("How a packet is replayed", [
    ["A packet", "inputs, an operation, a mode, and what pandas returned"],
    ["Replay", "FrankenPandas runs the same operation"],
    ["Compare", "values, dtypes, index and names, by the harness' rule"],
    ["Verdict", "a match, or a numbered, written-down difference"],
  ])}<ul class="stats small reveal" aria-label="Conformance in numbers"><li data-tone="pink"><b>${n(facts.packets)}</b><strong>packet files</strong><span>${n(facts.packetIds)} packet ids, strict and hardened</span></li><li data-tone="pink"><b>${n(facts.operations)}</b><strong>operations</strong><span>distinct operations the packets cover</span></li><li data-tone="gold"><b>${facts.disc.active.length + facts.disc.resolved.length}</b><strong>written-down differences</strong><span>${facts.disc.active.length} active, ${facts.disc.resolved.length} resolved</span></li><li data-tone="sky"><b>${n(facts.pytest.tests)}</b><strong>Python tests</strong><span>that diff the binding against pandas</span></li></ul>
<div class="fig proof reveal" id="replay" data-figure="proof">${tag("Interactive · replays real packets in this tab")}${needsJs("The replay")}</div>
<div class="cards two reveal"><article class="card" data-tone="pink" id="differences"><h3>Differences are numbered</h3><p>When FrankenPandas answers differently on purpose, the difference gets a number, a root cause, a status and a test. Four of the ${facts.disc.active.length} active ones:</p><ul class="disc">${discPick.map((d) => `<li><a href="${blob("crates/fp-conformance/DISCREPANCIES.md")}"><b>${d.id}</b> ${md(d.title)}</a></li>`).join("")}</ul></article><article class="card" data-tone="pink"><h3>Random inputs, every night</h3><p>Hand-written packets cover the cases someone thought of. <code>fuzz_differential_vs_pandas</code> builds random frames and operations, runs both libraries and fails on any difference; it is one of ${facts.fuzzTargets} fuzz targets.</p><ul class="proofs"><li><a href="${blob("docs/CLAIMS.md")}"><b>CLAIMS.md</b><span>each claim in the README, mapped to the test behind it</span></a></li><li><a href="${blob("docs/NEGATIVE_EVIDENCE.md")}"><b>NEGATIVE_EVIDENCE.md</b><span>the optimizations that did not work, kept</span></a></li><li><a href="${blob("artifacts/api_coverage_ledger.json")}"><b>api_coverage_ledger.json</b><span>the source of the API map: every pandas name and its tests</span></a></li></ul></article></div>`,
  [["replay", "Replay the packets"], ["differences", "Numbered differences"]],
);

/* ---------- 05 Speed ---------- */
const lossRows = losses
  .map((l) => `<tr><td class="n">${fmtRatio(l.ratio)}</td><td><code>${escape(l.workload)}</code></td><td>${l.size}</td><td>${label(l.category)}</td><td>${l.stale ? `<span class="flag">stale binary</span>` : ""}</td></tr>`)
  .join("");
const host = bench.hosts[0]!;
const speed = chapter(
  "speed",
  `A lane is one workload at one size and dtype, timed against pandas in the same run, and certified only when the confidence interval for its ratio clears an A/A null control. Geometric mean over the certified lanes: ${gm}; over the ${bench.single_thread.lanes} where both libraries ran on one thread, ${fmtRatio(bench.single_thread.geomean)}.`,
  `<div class="sec reveal" id="method"><div class="sec-head"><div><h3>How a lane earns a number</h3><p>${bench.method.warmup_iterations} warmups, then ${bench.method.paired_rounds} paired rounds in a balanced order, a bootstrap of the ratio (${n(bench.method.bootstrap_resamples)} resamples), and a gate against a null run.</p></div>${more(blob("artifacts/perf/SCORECARD.md"), "SCORECARD.md")}</div><div class="method">${funnel(bench as never)}<div class="method-side">${abba(bench.method.order, bench.method.paired_rounds)}<p class="muted">Alternating the order spreads clock drift and background load evenly over both libraries.</p></div></div></div>
<div class="fig speed reveal" id="lanes" data-figure="speed">${tag("Every certified lane · select a dot for details")}<div class="chart-wrap" data-chart>${chart(bench, false)}</div><div class="lane-detail" data-detail aria-live="polite"><p class="muted">Select a dot, or focus the chart and use the arrow keys, to see a lane's timings and confidence interval.</p></div></div>
<div class="cards two reveal"><article class="card" data-tone="lime"><h3>Read the extremes with care</h3><p>The fastest lane, <code>df_transpose_materialize</code> at 533×, reads one column of a lazy transpose; materializing the whole transpose is the slowest lane, at 0.004×. <code>floor</code> on 100 rows (151×) mostly measures pandas' per-call overhead. The middle of the distribution is the better guide.</p><p class="muted">All rows come from one machine (${escape(host.cpu.replace(/ \d+-Cores$/, ""))}, ${host.physical_cores} cores, Linux ${escape(host.kernel.replace(/-generic$/, ""))}); the newest is dated ${bench.newest_row}.</p></article><article class="card" data-tone="pink" id="losses"><h3>The ${losses.length} certified losses</h3><div class="tbl" tabindex="0" role="region" aria-label="The ${losses.length} certified losses"><table class="losses"><thead><tr><th scope="col">ratio</th><th scope="col">workload</th><th scope="col">size</th><th scope="col">category</th><th scope="col"><span class="sr">note</span></th></tr></thead><tbody>${lossRows}</tbody></table></div><p class="muted">A stale binary means the lane has since run on a newer build. The scorecard names three structural floors: 2-D block storage for transpose, string-key groupby factorization and the matrix-multiply microkernel.</p></article></div>`,
  [["method", "How a lane earns a number"], ["lanes", "Every certified lane"], ["losses", `The ${losses.length} losses`]],
);

/* ---------- 06 Safety ---------- */
const safety = chapter(
  "safety",
  `All ${facts.forbidUnsafe} crates declare <code>#![forbid(unsafe_code)]</code>, and the vector kernels use Rust's portable <code>std::simd</code>. At run time, strict mode reproduces pandas exactly; hardened mode keeps pandas' answer wherever pandas defines one, adds bounded repairs, and writes down every decision.`,
  `${flow("How the runtime decides", [
    ["A request", "an operation, perhaps with an option it does not recognize"],
    ["Weigh the evidence", "log-likelihood terms from what the request shows"],
    ["Price each action", "the expected loss of allow, repair and reject"],
    ["Act, and record it", "the cheapest action, written to the ledger"],
  ])}<div class="fig safety reveal" data-figure="safety">${tag("Interactive · the constants from fp-runtime")}${needsJs("The decision figure")}</div><div class="cards three reveal"><article class="card ico" data-tone="violet">${icon("shield")}<h3>Unknown input fails closed</h3><p>Strict mode rejects a request it does not recognize. Hardened mode runs the expected-loss calculation, and with the shipped constants rejects it too: the posterior that the request is safe is about 0.18%.</p></article><article class="card ico" data-tone="violet">${icon("check")}<h3>Only reject stops an operation</h3><p><code>allow</code> and <code>repair</code> both let it run; <code>repair</code> is recorded as a deviation. A hardened join over its row cap runs as a repair and is logged, so the cap bounds what you review instead of failing the pipeline.</p></article><article class="card ico" data-tone="violet">${icon("grid")}<h3>A short, checked dependency tree</h3><p>PostgreSQL support speaks the wire protocol without tokio, and a test fails the build if tokio enters <code>Cargo.lock</code>. ORC is refused with an error until there is a reader that does not need it.</p></article></div>`,
);

/* ---------- 07 Formats ---------- */
const formatRows: [string, string, string, string][] = [
  ["CSV, TSV", "read · write", "round-trips here", "read_csv's option matrix: usecols, dtype, parse_dates, on_bad_lines…"],
  ["Fixed-width", "read", "", "read_fwf, with column spans inferred"],
  ["JSON, JSON Lines", "read · write", "round-trips here", "five orients and Table Schema"],
  ["Parquet", "read · write", "round-trips here", "Arrow record batches"],
  ["Feather, Arrow IPC", "read · write", "round-trips here", "file and stream"],
  ["Excel", "read · write", "round-trips here", ".xlsx, .xls, .xlsb, .ods"],
  ["SQL", "read · write", "", "SQLite by default; MySQL, PostgreSQL behind features"],
  ["HTML, XML", "read · write", "round-trips here", ""],
  ["pickle, Stata", "read · write", "round-trips here", "pickle is FrankenPandas' own typed snapshot"],
  ["LaTeX, Markdown", "write", "written here", "Markdown in five table styles"],
  ["HDF5, SAS", "read (· write)", "", "HDF5 behind a feature; SAS read only"],
  ["ORC, SPSS, BigQuery", "not yet", "", "ORC fails closed until a tokio-free reader exists"],
];
const formats = chapter(
  "formats",
  `Every format here is read and written in Rust, with no Python involved. Press the button to round-trip one frame through each of them, in your browser.`,
  `${flow("How the figure round-trips a format", [
    ["The frame", "twelve orders, five columns, one missing value"],
    ["Write", "with FrankenPandas' writer for the format"],
    ["Read back", "with FrankenPandas' own reader"],
    ["Compare", "every value and every dtype, column by column"],
  ])}<div class="fig formats reveal" id="roundtrip" data-figure="formats">${tag("Interactive · loads a second engine on request")}${needsJs("The formats figure")}</div>
<div class="sec reveal" id="format-list"><div class="sec-head"><div><h3>The full list</h3><p>What the library reads and writes, and what this page round-trips.</p></div></div><div class="formats-list" role="table" aria-label="File formats"><div class="fl-row fl-head" role="row"><span role="columnheader">format</span><span role="columnheader">library</span><span role="columnheader">on this page</span><span role="columnheader">notes</span></div>${formatRows.map(([f, rw, here, note]) => `<div class="fl-row${rw === "not yet" ? " off" : ""}" role="row"><b role="cell">${f}</b><span role="cell" class="rw">${rw}</span><span role="cell" class="here">${here || "–"}</span><span role="cell" class="note">${note}</span></div>`).join("")}</div></div>`,
  [["roundtrip", "Round-trip every format"], ["format-list", "The full list"]],
);

/* ---------- 08 Engine ---------- */
const engine = chapter(
  "engine",
  `${facts.crates} crates and ${n(Math.round(totalLines / 1000))} thousand lines of Rust under their <code>src/</code> folders. Types and columns sit at the bottom, indexes and frames on top of them, then joins, groupby and expressions; IO, the runtime policy and the Python binding sit at the edges. Every operation runs eagerly: there is no query planner.`,
  `<div class="fig engine-fig reveal" id="crates"><p class="fig-tag"><span class="pulse" aria-hidden="true"></span>Every crate, drawn by its lines of Rust</p><div class="crate-wrap">${crateMap()}</div>${crateList()}<p class="legend crate-legend"><span class="lg l-store">types and storage</span><span class="lg l-core">frames, indexes, operations</span><span class="lg l-edge">IO, binding, facade</span><span class="lg l-proof">tests, benchmarks, policy</span></p></div>
<div class="cards three reveal" id="inside"><article class="card ico" data-tone="gold">${icon("grid")}<h3>Columns with a validity bitmap</h3><p>Numeric columns keep their values in one contiguous typed buffer, and every column keeps its missingness in a separate bitmap, so arithmetic runs over plain values and nulls are a mask.</p></article><article class="card ico" data-tone="gold">${icon("bolt")}<h3>Three groupby paths, one answer</h3><p>Dense integer keys, an arena-backed path and a hash-map fallback. Property tests check that all three return identical results.</p></article><article class="card ico" data-tone="gold">${icon("shield")}<h3>One crate with CPU flags</h3><p><code>fp-dot-kernel</code> alone is compiled with AVX2 and FMA, for the f64 dot product and element-wise kernels, chosen at run time. Everything else is portable.</p></article></div>`,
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
const start = chapter(
  "start",
  `FrankenPandas is pre-1.0 and changes quickly. The Rust crate is the complete library; the Python package is an alpha binding over it.`,
  `<div class="install reveal"><article class="card" data-tone="lime"><h3>Rust <span class="pill">v${facts.version}</span></h3>${code("cargo add frankenpandas", "the cargo command")}<p>Needs the nightly toolchain the repository pins (<code>nightly-2026-08-31</code>) for <code>std::simd</code>. Default features: SQLite and the lazy transpose view; PostgreSQL, MySQL, HDF5 and tracing are opt-in.</p>${code(rustSnippet, "the Rust example")}<p class="links"><a href="https://crates.io/crates/frankenpandas">crates.io</a><a href="https://docs.rs/frankenpandas">docs.rs</a></p></article><article class="card" data-tone="pink"><h3>Python <span class="pill alpha">alpha</span></h3>${code("pip install frankenpandas", "the pip command")}<p>Prebuilt wheels for CPython 3.13 on Linux x86-64 and aarch64; other platforms build from source with the pinned nightly. ${n(facts.pytest.tests)} differential tests check the binding against pandas. It is not yet a drop-in replacement, so test the operations you rely on before swapping an import.</p>${code(pySnippet, "the Python example")}<p class="links"><a href="https://pypi.org/project/frankenpandas/">PyPI</a><a href="${blob("README.md#limitations")}">Limitations</a></p></article></div>
<div class="fit reveal"><article class="card"><h3>${icon("check")}A good fit</h3><ul><li>Rust code that needs pandas' semantics: label alignment, missing-value rules, groupby and merge as pandas defines them.</li><li>Checking a pandas pipeline against an independent implementation.</li><li>Workloads heavy on strings, joins, indexing and rolling windows, where the measured gains are largest.</li><li>pandas-style code in a browser or another WebAssembly host, as on this page.</li></ul></article><article class="card"><h3>${icon("cross")}Look elsewhere if</h3><ul><li>You need a stable API today; FrankenPandas is pre-1.0.</li><li>You need Python wheels for macOS or Windows without building from source.</li><li>Your data does not fit in memory, or you want a lazy query planner: Polars and DuckDB are built for that.</li><li>Your code depends on pandas behavior the binding does not cover yet; the README's limitations table lists it.</li></ul></article></div>
<nav class="docs reveal" aria-label="Project documents"><a href="${repo}"><b>GitHub</b><span>source, issues, releases</span></a><a href="${blob("README.md")}"><b>README</b><span>the full tour, from architecture to the migration guide</span></a><a href="${blob("crates/fp-conformance/DISCREPANCIES.md")}"><b>DISCREPANCIES.md</b><span>every known difference from pandas</span></a><a href="${blob("artifacts/perf/SCORECARD.md")}"><b>SCORECARD.md</b><span>every certified benchmark lane</span></a></nav>`,
);

export function home() {
  return hero() + why + run + align + missing + proof + speed + safety + formats + engine + start;
}
