// The home page: a hero that runs FrankenPandas in the browser, then eight chapters. Every number
// comes from facts.ts (read from the repository at build time) or bench.json (the scorecard).
import { facts, n } from "./facts";
import { chart, fmtRatio, type Bench } from "./figures/_speedchart";
import { blob, repo } from "./layout";
import { escape, icon, md } from "./parts";
import { heroExamples } from "./samples";

const bench = facts.bench as unknown as Bench & typeof facts.bench;
const gm = fmtRatio(bench.overall_geomean);
const wins = bench.lanes.filter((l) => l.ratio >= 1).length;
const losses = bench.lanes.filter((l) => l.ratio < 1);
const cat = (c: string) => fmtRatio(bench.categories[c]!.geomean!);
// The two categories with the highest geometric mean, for the speed card's title.
const top2 = Object.entries(bench.categories)
  .filter(([, v]) => v.geomean !== null)
  .sort((a, b) => b[1].geomean! - a[1].geomean!)
  .slice(0, 2)
  .map(([k]) => k);

export interface Chapter {
  id: string;
  label: string;
  tone: string;
}
export const chapters: Chapter[] = [
  { id: "run", label: "Run", tone: "lime" },
  { id: "align", label: "Align", tone: "sky" },
  { id: "missing", label: "Missing", tone: "gold" },
  { id: "proof", label: "Proof", tone: "pink" },
  { id: "speed", label: "Speed", tone: "lime" },
  { id: "safety", label: "Safety", tone: "violet" },
  { id: "formats", label: "Formats", tone: "sky" },
  { id: "start", label: "Install", tone: "lime" },
];
export const homeNav = chapters
  .map((c) => `<a href="#${c.id}" data-spy="${c.id}" data-tone="${c.tone}"><span class="dot" aria-hidden="true"></span>${c.label}</a>`)
  .join("");

const kick = (num: string, text: string, tone: string) => `<p class="kick" data-tone="${tone}"><span class="dot" aria-hidden="true"></span>${num} · ${text}</p>`;

function chapter(o: { id: string; num: string; kicker: string; title: string; lede: string; body: string }) {
  const c = chapters.find((x) => x.id === o.id)!;
  return `<section class="chapter" id="${o.id}" data-chapter="${o.id}" data-tone="${c.tone}" aria-labelledby="${o.id}-h"><div class="wrap"><header class="ch-head reveal">${kick(o.num, o.kicker, c.tone)}<h2 id="${o.id}-h" class="d2">${o.title}</h2><p class="lede">${o.lede}</p></header>${o.body}</div></section>`;
}

const tag = (text: string) => `<p class="fig-tag"><span class="pulse" aria-hidden="true"></span>${text}</p>`;
const needsJs = (what: string) => `<noscript><p class="fig-note">${what} runs FrankenPandas in your browser and needs JavaScript.</p></noscript>`;
const code = (src: string, label: string) =>
  `<div class="code"><pre tabindex="0" role="region" aria-label="${escape(label.replace(/^the /, "").replace(/^./, (c) => c.toUpperCase()))}"><code>${escape(src)}</code></pre><button class="copy" type="button" data-copy="${escape(src)}" aria-label="Copy ${escape(label)}">${icon("copy")}<span>Copy</span></button></div>`;

/* ---------- Hero ---------- */
function hero(prerendered: { html: string; ms: number }) {
  const first = heroExamples[0]!;
  return `<section class="hero" aria-labelledby="hero-h"><div class="wrap hero-grid"><div class="hero-copy"><p class="eyebrow"><span>Clean-room Rust</span><span>pandas ${facts.pandas} semantics</span><span>v${facts.version}</span></p><h1 id="hero-h" class="d1">pandas, rebuilt in <em class="g">safe&nbsp;Rust</em><span class="stop">.</span></h1><p class="lede">FrankenPandas is the pandas API rewritten from scratch in Rust: DataFrame, Series, the index types, groupby, merge, windows, <code>eval</code> and <code>query</code>, and more than a dozen file formats. Its behavior is checked against pandas ${facts.pandas} running live, and it is faster than pandas on ${wins} of ${bench.certified_lanes} certified benchmark lanes. Use it as a Rust crate, or from Python as <code>import frankenpandas as pd</code>.</p><div class="cta"><a class="btn go" href="#run">Run it in your browser${icon("down")}</a><a class="btn ghost" href="${repo}">${icon("star")}Star on GitHub</a></div></div>
<div class="hero-fig" data-figure="hero"><div class="nb" role="group" aria-label="A notebook cell run by FrankenPandas"><div class="nb-bar"><span class="nb-dots" aria-hidden="true"><i></i><i></i><i></i></span><span class="nb-title">orders.ipynb</span><span class="nb-engine" data-engine>FrankenPandas · wasm32</span></div><div class="nb-in"><span class="prompt">In&nbsp;[1]:</span><pre class="nb-code"><code data-code>${escape(first.code)}</code></pre></div><div class="nb-out"><span class="prompt out">Out[1]:</span><div class="nb-result" data-result>${prerendered.html}</div></div><p class="nb-foot" data-foot>The FrankenPandas crates, compiled to WebAssembly, produced this answer when the page was built. With JavaScript on, each example runs again in your browser.</p></div></div></div>
<div class="wrap"><div class="strip" data-strip><div class="seg-row" data-presets role="group" aria-label="Examples">${heroExamples.map((e, i) => `<button type="button" class="chip" data-preset="${i}"${i === 0 ? ' aria-pressed="true"' : ""}>${escape(e.label)}</button>`).join("")}</div><dl class="metrics"><div><dt>ran in</dt><dd data-metric="ms">${prerendered.ms ? `${prerendered.ms.toFixed(1)} ms` : "–"}</dd></div><div><dt>where</dt><dd data-metric="where">at build time</dd></div><div><dt>engine</dt><dd data-metric="engine">–</dd></div></dl></div></div>
<div class="wrap"><ul class="stats reveal" aria-label="FrankenPandas in numbers"><li><b>${gm}</b><span>geometric-mean speedup over pandas on ${bench.certified_lanes} certified lanes</span></li><li><b>${n(facts.packets)}</b><span>conformance packets replayed against live pandas ${facts.pandas}</span></li><li><b>0</b><span><code>unsafe</code> blocks: all ${facts.crates} crates declare <code>#![forbid(unsafe_code)]</code></span></li><li><b>${n(facts.testMarkers)}</b><span><code>#[test]</code> functions, plus ${facts.fuzzTargets} fuzz targets</span></li></ul></div></section>`;
}

/* ---------- Why ---------- */
const why = `<section class="why" aria-labelledby="why-h"><div class="wrap"><header class="ch-head reveal"><p class="kick" data-tone="lime"><span class="dot" aria-hidden="true"></span>Why it exists</p><h2 id="why-h" class="d2">pandas behavior, <em class="g">without pandas' runtime</em>.</h2><p class="lede">pandas code depends on pandas' rules: rows align by label, missing values propagate, dtypes promote in particular ways. Faster libraries change those rules. Polars has no index, and SQL engines have no row labels, so moving to them means rewriting code and re-checking every result. FrankenPandas keeps the rules and replaces the Python and C underneath with safe Rust.</p></header>
<div class="cards four reveal"><article class="card" data-tone="lime"><h3>Rust programs that need pandas semantics</h3><p>Services, command-line tools and WebAssembly builds get index alignment, nullable dtypes and pandas' method names with no Python interpreter. Every figure on this page runs on the same crates, compiled to <code>wasm32-wasip1</code>.</p></article><article class="card" data-tone="pink"><h3>A second implementation to check pandas code against</h3><p>Each of the ${n(facts.packets)} conformance packets records what pandas ${facts.pandas} returned. Where FrankenPandas departs from pandas on purpose, <a href="${blob("crates/fp-conformance/DISCREPANCIES.md")}">DISCREPANCIES.md</a> says so, with a test: ${facts.disc.active.length} active entries, ${facts.disc.resolved.length} resolved.</p></article><article class="card" data-tone="gold"><h3>Largest gains on ${top2.map(label).join(" and ")}</h3><p>Geometric means by category over the certified lanes: strings ${cat("strings")}, joins ${cat("joins")}, indexing ${cat("indexing")}, rolling windows ${cat("rolling")}, groupby ${cat("groupby")}. Ten lanes are slower than pandas, and the speed chapter lists every one.</p></article><article class="card" data-tone="violet"><h3>Memory safety you can audit</h3><p>No <code>unsafe</code> in any crate, no tokio anywhere in <code>Cargo.lock</code> (a test fails the build if it appears), and charts drawn as SVG by Rust code instead of matplotlib.</p></article></div></div></section>`;

/* ---------- 01 Run ---------- */
const run = chapter({
  id: "run",
  num: "01",
  kicker: "Playground",
  title: `Type a pandas line. <em class="g">FrankenPandas runs it.</em>`,
  lede: `Two tables are loaded: <code>df</code>, twelve orders with one missing unit count, and <code>regions</code>, one row per sales region. Edit the line and press Run. The page splits the method chain into calls and sends each call to the FrankenPandas Rust API; the strings inside <code>query</code> and <code>eval</code> are parsed by fp-expr, the project's own expression engine.`,
  body: `<div class="fig play reveal" data-figure="play">${tag("Interactive · runs in this tab")}${needsJs("The playground")}</div><p class="aside reveal">This demo wires about sixty methods so that it can explain each step. The library has more than 960 on DataFrame and 800 on Series, five typed indexes, MultiIndex on both axes, and string, datetime and categorical accessors.</p>`,
});

/* ---------- 02 Align ---------- */
const align = chapter({
  id: "align",
  num: "02",
  kicker: "Index alignment",
  title: `Rows match by label, <em class="g">before any arithmetic</em>.`,
  lede: `In pandas, <code>a + b</code> pairs rows by index label, not by position. A label on one side only gives NaN; a repeated label pairs with every match. That rule makes pandas code short, and it is the first thing a port to another library loses. FrankenPandas builds an explicit alignment plan for every binary operation before it touches data (the README calls this Alignment-Aware Columnar Execution), and can record each plan in an evidence ledger.`,
  body: `<div class="fig align reveal" data-figure="align">${tag("Interactive · runs in this tab")}${needsJs("The alignment figure")}</div><div class="cards two reveal"><article class="card" data-tone="sky"><h3>The dtype depends on which side has the gap</h3><p>Measured on live pandas ${facts.pandas}: a nullable <code>Int64</code> Series with labels a, b, c times a numpy <code>int64</code> Series with labels a, b returns <code>Float64</code>. Swap which side is missing a label and the same two dtypes return <code>Int64</code>. FrankenPandas reproduces both, and the measurement sits in a comment next to the code that does it.</p></article><article class="card" data-tone="sky"><h3>The ledger records what happened</h3><p>With a ledger attached, each operation leaves a semantic witness: the operation, the alignment mode, SHA-256 fingerprints of the input and output indexes, whether either had duplicates, and the ordering contract the output follows. The figure shows the witness from each run.</p></article></div>`,
});

/* ---------- 03 Missing ---------- */
const missing = chapter({
  id: "missing",
  num: "03",
  kicker: "Missing data",
  title: `Every kind of missing, <em class="g">one bit per row</em>.`,
  lede: `pandas distinguishes <code>None</code>, <code>NaN</code> and <code>NaT</code>, and its nullable dtypes use three-valued logic: <code>True | NA</code> is <code>True</code>, <code>False &amp; NA</code> is <code>False</code>, and the other combinations stay NA. FrankenPandas keeps the distinctions and stores missingness as a validity bitmap, 64 rows to a machine word (with shorter encodings for columns that have no gaps or long runs of them), so counting the present values is a popcount.`,
  body: `<div class="fig missing reveal" data-figure="nulls">${tag("Interactive · runs in this tab")}${needsJs("The missing-data figure")}</div>`,
});

/* ---------- 04 Proof ---------- */
const discPick = ["DISC-019", "DISC-027", "DISC-031", "DISC-020"]
  .map((id) => facts.disc.active.find((d) => d.id === id))
  .filter((d): d is { id: string; title: string } => Boolean(d));
const proof = chapter({
  id: "proof",
  num: "04",
  kicker: "Conformance",
  title: `pandas is the <em class="g">test oracle</em>.`,
  lede: `A conformance packet holds inputs, an operation, a runtime mode, and the output pandas ${facts.pandas} produced for them. CI replays all ${n(facts.packets)} packets against a pinned, live pandas install every day and on every pull request. This figure replays the ones it can in your browser: every packet for fourteen operations that uses only options the page implements, compared with the rule the harness uses.`,
  body: `<ul class="stats small reveal" aria-label="Conformance in numbers"><li><b>${n(facts.packets)}</b><span>packet files, ${n(facts.packetIds)} packet ids</span></li><li><b>${n(facts.operations)}</b><span>distinct operations covered</span></li><li><b>${facts.disc.active.length + facts.disc.resolved.length}</b><span>documented divergences, ${facts.disc.active.length} active</span></li><li><b>${n(facts.pytest.tests)}</b><span>Python tests that diff the binding against pandas</span></li></ul>
<div class="fig proof reveal" data-figure="proof">${tag("Interactive · replays real packets in this tab")}${needsJs("The replay")}</div>
<div class="cards two reveal"><article class="card" data-tone="pink"><h3>Divergences are written down</h3><p>When FrankenPandas answers differently from pandas on purpose, the difference gets a number, a root cause, a status and a test. Four of the ${facts.disc.active.length} active entries:</p><ul class="disc">${discPick.map((d) => `<li><a href="${blob("crates/fp-conformance/DISCREPANCIES.md")}"><b>${d.id}</b> ${md(d.title)}</a></li>`).join("")}</ul></article><article class="card" data-tone="pink"><h3>Random inputs, compared with pandas nightly</h3><p>Hand-written packets cover the cases someone thought of. <code>fuzz_differential_vs_pandas</code> builds random frames and operations, runs them through both libraries, and fails on any difference; a nightly workflow provisions the pinned pandas oracle to run it. It is one of ${facts.fuzzTargets} fuzz targets. <a href="${blob("docs/CLAIMS.md")}">CLAIMS.md</a> maps each claim in the README to the test that backs it, and <a href="${blob("docs/NEGATIVE_EVIDENCE.md")}">NEGATIVE_EVIDENCE.md</a> keeps the optimizations that did not work.</p></article></div>`,
});

/* ---------- 05 Speed ---------- */
const lossRows = losses
  .map(
    (l) =>
      `<tr><td class="n">${fmtRatio(l.ratio)}</td><td><code>${escape(l.workload)}</code></td><td>${l.size}</td><td>${label(l.category)}</td><td>${l.stale ? `<span class="flag">stale binary</span>` : ""}</td></tr>`,
  )
  .join("");
function label(c: string) {
  return c.replace("_", " ");
}
const host = bench.hosts[0]!;
const speed = chapter({
  id: "speed",
  num: "05",
  kicker: "Performance",
  title: `Faster on ${wins} of ${bench.certified_lanes} lanes. <em class="g">Slower on ${losses.length}.</em>`,
  lede: `A lane is one workload at one size and dtype, timed against pandas in the same harness run. The harness alternates the two in an ${bench.method.order} pattern over ${bench.method.paired_rounds} paired rounds after ${bench.method.warmup_iterations} warmups, bootstraps a confidence interval for the ratio (${n(bench.method.bootstrap_resamples)} resamples), and certifies the lane only if that interval clears an A/A null control run alongside it. Lanes that fail the gate are counted and kept out of the averages. Over the ${bench.certified_lanes} certified lanes the geometric mean is ${gm}; over the ${bench.single_thread.lanes} where both libraries ran on one thread, ${fmtRatio(bench.single_thread.geomean)}.`,
  body: `<div class="fig speed reveal" data-figure="speed">${tag("Every certified lane · select a dot for details")}<div class="chart-wrap" data-chart>${chart(bench, false)}</div><div class="lane-detail" data-detail aria-live="polite"><p class="muted">Select a dot, or focus the chart and use the arrow keys, to see a lane's timings and confidence interval.</p></div></div>
<div class="cards two reveal"><article class="card" data-tone="lime"><h3>Read the extremes with care</h3><p>The fastest lane, <code>df_transpose_materialize</code> at 533×, reads one column of a lazy transpose; materializing the whole transpose is the slowest lane on the board, at 0.004×. <code>floor</code> on 100 rows (151×) mostly measures pandas' per-call overhead. The middle of the distribution is the better guide.</p><p>All rows come from one machine (${escape(host.cpu.replace(/ \d+-Cores$/, ""))}, ${host.physical_cores} cores, Linux ${escape(host.kernel.replace(/-generic$/, ""))}); the newest is dated ${bench.newest_row}. The full method and every row are in <a href="${blob("artifacts/perf/SCORECARD.md")}">SCORECARD.md</a>.</p></article><article class="card" data-tone="pink"><h3>The ${losses.length} certified losses</h3><div class="tbl" tabindex="0" role="region" aria-label="The ${losses.length} certified losses"><table class="losses"><thead><tr><th scope="col">ratio</th><th scope="col">workload</th><th scope="col">size</th><th scope="col">category</th><th scope="col"><span class="sr">note</span></th></tr></thead><tbody>${lossRows}</tbody></table></div><p class="muted">“Stale binary” means the lane has since run on a newer build and should be measured again before anyone acts on it. The scorecard names three structural floors: 2-D block storage for transpose, string-key groupby factorization, and the matrix-multiply microkernel.</p></article></div>`,
});

/* ---------- 06 Safety ---------- */
const safety = chapter({
  id: "safety",
  num: "06",
  kicker: "Safety and policy",
  title: `No <code class="h">unsafe</code>, and <em class="g">a rule for the unknown</em>.`,
  lede: `All ${facts.forbidUnsafe} crates declare <code>#![forbid(unsafe_code)]</code>, so the compiler refuses <code>unsafe</code> anywhere in the library; the vector kernels use Rust's portable <code>std::simd</code>, which is why the crate needs a nightly toolchain. At run time FrankenPandas works in one of two modes. Strict reproduces pandas, including behavior you may not want, such as the silent int64 wraparound in timedelta arithmetic. Hardened keeps pandas' answers wherever pandas defines one, adds bounded repairs, and writes down every decision.`,
  body: `<div class="fig safety reveal" data-figure="safety">${tag("Interactive · the constants from fp-runtime")}${needsJs("The decision figure")}</div><div class="cards three reveal"><article class="card" data-tone="violet"><h3>Unknown input fails closed</h3><p>When a caller asks for something the runtime does not recognize, strict mode rejects it outright. Hardened mode runs the same expected-loss calculation, and with the shipped constants it also rejects: the posterior that the request is safe comes out at about 0.18%.</p></article><article class="card" data-tone="violet"><h3>Only reject stops an operation</h3><p>An action of <code>allow</code> or <code>repair</code> lets the operation continue; <code>repair</code> is recorded as a deviation. A hardened join over its row cap is always admitted as <code>repair</code> and logged, so a cap bounds what you have to review rather than failing the pipeline.</p></article><article class="card" data-tone="violet"><h3>A short, checked dependency tree</h3><p>PostgreSQL support speaks the wire protocol without tokio, and <code>ci_supply_chain_policy.rs</code> fails if tokio, tokio-util or tokio-postgres enters <code>Cargo.lock</code>. ORC files are refused with an error until there is a reader that does not need it.</p></article></div>`,
});

/* ---------- 07 Formats ---------- */
const formats = chapter({
  id: "formats",
  num: "07",
  kicker: "Input and output",
  title: `Reads and writes <em class="g">what pandas does</em>.`,
  lede: `CSV and TSV, fixed-width, JSON in five orients, JSON Lines, Parquet, Feather, Arrow IPC, Excel, SQL, HTML, XML, pickle, Stata, LaTeX and Markdown, with no Python involved. (One exception to compatibility: pickle output is FrankenPandas' own typed snapshot, not a pandas object, so it round-trips through FrankenPandas only.) The figure writes one frame in each format and reads it back with FrankenPandas' own readers. It needs a second, larger engine with the Arrow, Parquet and Excel code, so that engine downloads only when you ask for it.`,
  body: `<div class="fig formats reveal" data-figure="formats">${tag("Interactive · loads a second engine on request")}${needsJs("The formats figure")}</div><p class="aside reveal">SQL runs against SQLite by default, with MySQL and PostgreSQL behind cargo features; HDF5 is a feature too. ORC, SPSS and BigQuery are not implemented.</p>`,
});

/* ---------- 08 Start ---------- */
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
const start = chapter({
  id: "start",
  num: "08",
  kicker: "Get started",
  title: `Use it from <em class="g">Rust or Python</em>.`,
  lede: `FrankenPandas is pre-1.0 and changes quickly. The Rust crate is the complete library; the Python package is an alpha binding over it.`,
  body: `<div class="install reveal"><article class="card" data-tone="lime"><h3>Rust</h3>${code("cargo add frankenpandas", "the cargo command")}<p>Needs the nightly toolchain the repository pins (<code>nightly-2026-08-31</code>) for <code>std::simd</code>. Default features: SQLite and the lazy transpose view; PostgreSQL, MySQL, HDF5 and tracing are opt-in.</p>${code(rustSnippet, "the Rust example")}<p class="links"><a href="https://crates.io/crates/frankenpandas">crates.io</a><a href="https://docs.rs/frankenpandas">docs.rs</a></p></article><article class="card" data-tone="pink"><h3>Python <span class="pill">alpha</span></h3>${code("pip install frankenpandas", "the pip command")}<p>Prebuilt wheels for CPython 3.13 on Linux x86-64 and aarch64; other platforms build from the source distribution with the pinned nightly. The binding exposes pandas' top-level names and the DataFrame, Series and Index methods, checked by ${n(facts.pytest.tests)} differential tests. It is not yet a drop-in replacement, so test the operations you rely on before swapping an import.</p>${code(pySnippet, "the Python example")}<p class="links"><a href="https://pypi.org/project/frankenpandas/">PyPI</a><a href="${blob("README.md#limitations")}">Limitations</a></p></article></div>
<div class="fit reveal"><article class="card"><h3>${icon("check")}A good fit</h3><ul><li>Rust code that needs pandas' semantics: label alignment, missing-value rules, groupby and merge as pandas defines them.</li><li>Checking a pandas pipeline against an independent implementation.</li><li>Workloads heavy on strings, joins, indexing and rolling windows, where the measured gains are largest.</li><li>Running pandas-style code in a browser or another WebAssembly host, as this page does.</li></ul></article><article class="card"><h3>${icon("cross")}Look elsewhere if</h3><ul><li>You need a stable API today; FrankenPandas is pre-1.0.</li><li>You need Python wheels for macOS or Windows without building from source.</li><li>Your data does not fit in memory, or you want a lazy query planner: Polars and DuckDB are built for that, and FrankenPandas is not.</li><li>Your code depends on pandas behavior the binding has not covered yet; the limitations table in the README lists what is missing.</li></ul></article></div>
<nav class="docs reveal" aria-label="Project documents"><a href="${repo}"><b>GitHub</b><span>source, issues, releases</span></a><a href="${blob("README.md")}"><b>README</b><span>the full tour, from architecture to the migration guide</span></a><a href="${blob("crates/fp-conformance/DISCREPANCIES.md")}"><b>DISCREPANCIES.md</b><span>every known difference from pandas</span></a><a href="${blob("artifacts/perf/SCORECARD.md")}"><b>SCORECARD.md</b><span>every certified benchmark lane</span></a></nav>`,
});

export function home(prerendered: { html: string; ms: number }) {
  return hero(prerendered) + why + run + align + missing + proof + speed + safety + formats + start;
}
