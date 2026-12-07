// Builds the site into out/: the page, the two engines and the packet corpus (content-hashed), the
// client bundle with one lazily loaded chunk per figure, fonts, and the files Cloudflare reads.
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { brotliCompressSync, constants } from "node:zlib";
import { runCommand } from "./client/wasi";
import { apiData } from "./diagrams";
import { coverage, facts } from "./facts";
import { parse } from "./figures/_parse";
import { alignRequest } from "./figures/_arcs";
import { builtIn, labRequest, playRequest, tableNames } from "./figures/_lab";
import { logicRequest, START } from "./figures/_nulls";
import { replayRequest, startIndex, type Packet } from "./figures/_proof";
import { decideRequest, START as SAFETY_START } from "./figures/_safety";
import { scaleRequest, startSize } from "./figures/_scale";
import { tableHtml } from "./figures/_table";
import { chapters, home, homeNav, sameCode, type Firsts } from "./home";
import { origin, shell, type Shell } from "./layout";
import { selectPackets } from "./packets";
import { icon } from "./parts";
import { alignPresets, penguins, playExamples } from "./samples";

const root = resolve(import.meta.dir, "..");
const out = resolve(root, process.env.OUT_DIR ?? "out");
rmSync(out, { recursive: true, force: true });

function emit(path: string, data: string | Uint8Array) {
  const dest = join(out, path);
  mkdirSync(dirname(dest), { recursive: true });
  writeFileSync(dest, data);
}
const hash = (data: string | Uint8Array) => Bun.hash(data).toString(16).padStart(16, "0").slice(0, 10);

/* ---------- The engines ---------- */
const dist = resolve(root, "engine/dist");
const engines: Record<string, { url: string; bytes: number; compressed: number }> = {};
let core: WebAssembly.Module | undefined;
for (const [name, file] of [
  ["core", "fp-core.wasm"],
  ["io", "fp-io.wasm"],
] as const) {
  const path = join(dist, file);
  if (!existsSync(path)) throw Error(`${path} is missing: run \`bun run wasm\` first.`);
  const bytes = readFileSync(path);
  const url = `/wasm/${file.replace(".wasm", "")}.${hash(bytes)}.wasm`;
  emit(url, bytes);
  // What a browser downloads: Cloudflare serves the module brotli-compressed.
  const compressed = brotliCompressSync(bytes, { params: { [constants.BROTLI_PARAM_QUALITY]: 9 } }).length;
  engines[name] = { url, bytes: bytes.length, compressed };
  if (name === "core") core = await WebAssembly.compile(bytes);
}

/* ---------- "Change one import": the answer, computed now by the same engine ---------- */
const sameRun = await runCommand(core!, JSON.stringify({ op: "run", tables: { penguins }, ...parse(sameCode, ["penguins"]) }));
const sameReply = JSON.parse(sameRun.stdout);
if (!sameReply.ok) throw Error(`the "change one import" pipeline failed: ${sameReply.error}`);
const sameOut = tableHtml(sameReply, { label: "The answer to the pipeline" });

/* ---------- The live figures' first answers, from the same engine ---------- */
// Each figure is drawn into the page in its first state, from the engine's own answer to its first
// request; in the browser the figure asks again (for the timing it prints) and finds the same.
async function answer<T>(request: Record<string, unknown>): Promise<T> {
  const r = await runCommand(core!, JSON.stringify(request));
  const reply = r.stdout.trim() ? JSON.parse(r.stdout) : null;
  if (r.code !== 0 || !reply?.ok) throw Error(`the engine could not answer ${String(request.op)}: ${reply?.error ?? (r.stderr.trim() || `exit ${r.code}`)}`);
  return reply as T;
}
const firstLine = parse(playExamples[0]!.code, tableNames(new Map()));
const replayable = selectPackets() as Packet[];
const first: Firsts = {
  lab: await answer(labRequest(builtIn[0]!, builtIn[0]!.recipes[0]!.code)),
  play: await answer(playRequest(firstLine, new Map())),
  align: await answer(alignRequest("add", alignPresets[0]!.left, alignPresets[0]!.right)),
  logic: await answer(logicRequest(START)),
  replay: await answer(replayRequest(replayable[startIndex(replayable)]!)),
  scale: { phone: await answer(scaleRequest(+startSize(true))), desk: await answer(scaleRequest(+startSize(false))) },
  decide: await answer(decideRequest(SAFETY_START)),
};

/* ---------- The packets the proof figure replays, and the API map's names ---------- */
const packets = JSON.stringify(selectPackets());
const packetsUrl = `/data/packets.${hash(packets)}.json`;
emit(packetsUrl, packets);
const api = JSON.stringify(apiData());
const apiUrl = `/data/api.${hash(api)}.json`;
emit(apiUrl, api);

/* ---------- Styles ---------- */
const css = readFileSync(join(root, "static/home.css"), "utf8");
const homeCss = `/home.${hash(css)}.css`;
emit(homeCss, css);
const versions = new Map<string, string>();
function asset(file: string) {
  if (!versions.has(file)) versions.set(file, `${file}?v=${hash(readFileSync(join(root, "static", file)))}`);
  return versions.get(file)!;
}

/* ---------- Scripts ---------- */
// Each module in src/figures/ draws the figure of the same name, except lib.ts, tests and files
// whose names start with an underscore.
const figureDir = join(root, "src/figures");
const figureNames = readdirSync(figureDir)
  .filter((f) => f.endsWith(".ts") && !f.startsWith("_") && f !== "lib.ts" && !f.endsWith(".test.ts"))
  .map((f) => f.slice(0, -3))
  .sort();
const figuresModule = `export const figures = {\n${figureNames.map((n) => `  ${JSON.stringify(n)}: () => import(${JSON.stringify(join(figureDir, `${n}.ts`))}),`).join("\n")}\n};\n`;
// The worker that runs long engine requests off the main thread: built first, so the page's
// bundle can be told its address.
const workerBuild = await Bun.build({ entrypoints: [join(root, "src/client/worker.ts")], target: "browser", format: "esm", minify: true, naming: "[name]-[hash].[ext]" });
if (!workerBuild.success) throw new AggregateError(workerBuild.logs, "The worker did not bundle");
const workerUrl = `/assets/${workerBuild.outputs[0]!.path.replace(/^\.?\//, "")}`;
emit(workerUrl, new Uint8Array(await workerBuild.outputs[0]!.arrayBuffer()));
const bundle = await Bun.build({
  plugins: [
    {
      name: "figures",
      setup(b) {
        b.onResolve({ filter: /^virtual:figures$/ }, () => ({ path: "virtual:figures", namespace: "figures" }));
        b.onLoad({ filter: /.*/, namespace: "figures" }, () => ({ contents: figuresModule, loader: "js" }));
      },
    },
  ],
  entrypoints: [join(root, "src/client/home.ts")],
  target: "browser",
  format: "esm",
  splitting: true,
  minify: true,
  naming: { entry: "[name]-[hash].[ext]", chunk: "[name]-[hash].[ext]" },
  define: {
    FP_ENGINES: JSON.stringify(engines),
    FP_PACKETS: JSON.stringify(packetsUrl),
    FP_API: JSON.stringify(apiUrl),
    FP_WORKER: JSON.stringify(workerUrl),
    FP_API_DATE: JSON.stringify(coverage.date),
    FP_PANDAS: JSON.stringify(facts.pandas),
  },
});
if (!bundle.success) throw new AggregateError(bundle.logs, "The figures did not bundle");
let client = "";
for (const file of bundle.outputs) {
  const path = `/assets/${file.path.replace(/^\.?\//, "")}`;
  if (file.kind === "entry-point") client = path;
  emit(path, new Uint8Array(await file.arrayBuffer()));
}

/* ---------- Pages ---------- */
// The overview, and one page per chapter: the same document opened at that chapter, with its own
// title, description and share image (media/share/<id>.jpg and <id>-wide.jpg, from src/share.ts).
function share(name: string, alt: string): Shell["share"] {
  const file = (n: string) => {
    const path = `/media/share/${n}.jpg`;
    const disk = join(root, path);
    return existsSync(disk) ? `${path}?v=${hash(readFileSync(disk))}` : undefined;
  };
  return { src: file(name) ?? file("home") ?? "/media/share/home.jpg", wide: file(`${name}-wide`) ?? file("home-wide"), alt };
}
const shareAlt: Record<string, string> = {
  home: `pandas, rebuilt in safe Rust: a map of the ${coverage.total.toLocaleString("en-US")} public names in pandas ${coverage.pandas}, one tile each, lit where a test checks FrankenPandas against live pandas.`,
};
const plain = (s: string) => s.replace(/<[^>]+>/g, "").replace(/&nbsp;/g, " ");
const js = `<script>document.documentElement.classList.add("js")</script>`;
const head = `${js}<link rel="stylesheet" href="${homeCss}"><link rel="modulepreload" href="${client}"><script type="module" src="${client}" onerror="document.documentElement.classList.remove('js')"></script>`;
const body = home(sameOut, engines.core!.compressed, first);
const footer = chapters.map((c) => ({ id: c.id, label: c.label }));
emit(
  "index.html",
  shell({ path: "/", title: "FrankenPandas · pandas, rebuilt in safe Rust", body, nav: homeNav, head, share: share("home", shareAlt.home!), version: asset, chapters: footer }),
);
for (const c of chapters) {
  emit(
    `${c.id}/index.html`,
    shell({
      path: `/${c.id}/`,
      title: `${c.label}: ${plain(c.title)}`,
      description: c.blurb,
      body,
      nav: homeNav,
      head,
      share: share(c.id, `FrankenPandas, chapter ${c.num}, ${c.label}: ${plain(c.title)}`),
      version: asset,
      start: c.id,
      chapters: footer,
    }),
  );
}
emit(
  "404.html",
  shell({
    path: "/404/",
    title: "Page not found",
    share: share("home", shareAlt.home!),
    chapters: footer,
    body: `<section class="missing-page"><div class="wrap"><p class="kick" data-tone="gold"><span class="dot" aria-hidden="true"></span>KeyError</p><h1 class="d2">This label is <em class="g">not in the index</em>.</h1><p class="lede">The address you followed does not match a page here. Nothing aligned with it, so you got NaN.</p><div class="cta"><a class="btn go" href="/">Go to the overview${icon("right")}</a></div></div></section>`,
    nav: chapters.map((c) => `<a href="/#${c.id}" data-tone="${c.tone}"><span class="dot" aria-hidden="true"></span>${c.label}</a>`).join(""),
    head: `${js}<link rel="stylesheet" href="${homeCss}">`,
    solid: true,
    version: asset,
  }),
);

/* ---------- Files ---------- */
cpSync(join(root, "static"), out, { recursive: true, filter: (from) => !from.endsWith("home.css") });
if (existsSync(join(root, "media"))) cpSync(join(root, "media"), join(out, "media"), { recursive: true });
for (const [font, pkg, file] of [
  ["inter-latin", "inter", "inter-latin-opsz-normal"],
  ["mono-latin", "jetbrains-mono", "jetbrains-mono-latin-wght-normal"],
] as const) {
  const dir = join(root, "node_modules/@fontsource-variable", pkg);
  emit(`fonts/${font}.woff2`, readFileSync(join(dir, "files", `${file}.woff2`)));
  if (!existsSync(join(out, `fonts/${pkg}-license.txt`))) emit(`fonts/${pkg}-license.txt`, readFileSync(join(dir, "LICENSE")));
}
emit(
  "sitemap.xml",
  `<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">${["/", ...chapters.map((c) => `/${c.id}/`)].map((p) => `<url><loc>${origin}${p}</loc></url>`).join("")}</urlset>`,
);
emit("robots.txt", `User-agent: *\nAllow: /\nSitemap: ${origin}/sitemap.xml\n`);
emit(
  "_headers",
  // Content-hashed names, and site.css and site.js, which every page asks for with ?v=<hash> (asset
  // above). Left to the default (max-age=0, must-revalidate), a returning reader's browser asked the
  // server about the render-blocking site.css before it could draw anything.
  ["/assets/*", "/fonts/*", "/wasm/*", "/data/*", "/home.*", "/site.css", "/site.js"].map((p) => `${p}\n  Cache-Control: public, max-age=31536000, immutable\n`).join("") +
    // Cross-origin isolation gives the figures a finer clock (5 µs instead of 100 µs) for the timings
    // they print. Everything the page loads is same-origin, so nothing is blocked by it.
    `/*\n  X-Content-Type-Options: nosniff\n  Referrer-Policy: strict-origin-when-cross-origin\n  Cross-Origin-Opener-Policy: same-origin\n  Cross-Origin-Embedder-Policy: require-corp\n`,
);
const kb = (n: number) => `${(n / 1e6).toFixed(2)} MB`;
console.log(
  `Built ${out}\n  engines: core ${kb(engines.core!.bytes)} (${kb(engines.core!.compressed)} br), io ${kb(engines.io!.bytes)} (${kb(engines.io!.compressed)} br)\n  packets: ${packetsUrl} (${(packets.length / 1e3).toFixed(0)} KB); api map: ${apiUrl} (${(api.length / 1e3).toFixed(0)} KB)\n  client: ${client}; ${chapters.length} chapter pages`,
);
