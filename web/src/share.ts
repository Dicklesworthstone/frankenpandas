/**
 * Renders the share images: media/share/<id>.jpg (1200x630, Open Graph) and <id>-wide.jpg
 * (1200x600, X) for the overview and for each chapter. A card is the chapter's headline beside one
 * of its figures, photographed in Chrome from the built site after the figure has run, so every
 * image shows FrankenPandas' real output: the API map, the playground's answer, the replayed
 * packets, the benchmark chart. The crate map is drawn for the card's own shape instead.
 *
 *   bun run build && bun src/share.ts [ids...] && bun run build
 *
 * (The second build picks up the new images' hashes.) OUT_DIR picks the built site, SHARE_OUT the
 * folder to write (media/share by default), CHROME the browser binary.
 */
import { existsSync, mkdirSync, statSync } from "node:fs";
import { join, normalize, resolve } from "node:path";
import { chromium, type Page } from "playwright-core";
import { crateMap } from "./diagrams";
import { coverage, crateLines, facts, n } from "./facts";
import { fmtRatio, type Bench } from "./figures/_speedchart";
import { chapters } from "./home";
import { escape } from "./parts";

const root = resolve(import.meta.dir, "..");
const site = resolve(root, process.env.OUT_DIR ?? "out");
const into = resolve(root, process.env.SHARE_OUT ?? "media/share");
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const only = new Set(process.argv.slice(2));
if (!existsSync(join(site, "index.html"))) throw Error(`${site} has no build: run \`bun run build\` first.`);
mkdirSync(into, { recursive: true });

// The built site, served the way the Worker serves it.
const server = Bun.serve({
  port: 0,
  fetch(request) {
    const path = decodeURIComponent(new URL(request.url).pathname);
    let file = normalize(join(site, path));
    if (!file.startsWith(site)) return new Response("no", { status: 403 });
    if (existsSync(file) && statSync(file).isDirectory()) file = join(file, "index.html");
    if (!existsSync(file)) return new Response("not found", { status: 404 });
    // The card page is set from a string, so its fonts are cross-origin requests.
    const headers: Record<string, string> = { "access-control-allow-origin": "*" };
    if (file.endsWith(".wasm")) headers["content-type"] = "application/wasm";
    return new Response(Bun.file(file), { headers });
  },
});
const base = `http://localhost:${server.port}`;

const bench = facts.bench as unknown as Bench & { certified_lanes: number };
const totalLines = crateLines.reduce((a, c) => a + c.lines, 0);
const tones: Record<string, string> = { lime: "#b8f442", pink: "#ff5aa8", gold: "#ffd23f", sky: "#6cc8ff", violet: "#a993ff" };
const grads: Record<string, string> = {
  lime: "linear-gradient(100deg,#b8f442,#d9f77c 38%,#6cc8ff)",
  pink: "linear-gradient(100deg,#ff5aa8,#ffa3cf 55%,#ffd23f)",
  gold: "linear-gradient(100deg,#ffd23f,#fff0a8 50%,#b8f442)",
  sky: "linear-gradient(100deg,#6cc8ff,#bfe8ff 50%,#a993ff)",
  violet: "linear-gradient(100deg,#a993ff,#d8ccff 50%,#ff5aa8)",
};

/** The art: a figure photographed from the page at a given viewport width, or an SVG drawn here. */
/** `focus` is the part of a figure wider than the card's art that stays in the picture (CSS
 * object-position; the left edge by default). */
type Art = { selector: string; vw: number; focus?: string; prepare?: (page: Page) => Promise<void> } | { svg: string };
interface Card {
  id: string;
  tone: string;
  kicker: string;
  title: string;
  line?: string;
  facts: string[];
  art: Art;
}

const click = (sel: string, wait: number) => async (page: Page) => {
  await page.locator(sel).first().click();
  await page.waitForTimeout(wait);
};
const waitFor = (sel: string) => async (page: Page) => {
  await page.locator(sel).first().waitFor({ timeout: 30_000 });
  await page.waitForTimeout(1200);
};
const ART_W = 700;
const cards: Card[] = [
  {
    id: "home",
    tone: "lime",
    kicker: `Open source · pandas ${facts.pandas} semantics`,
    title: `pandas, rebuilt in <em>safe Rust</em><i>.</i>`,
    line: "All 1,940 public names in pandas' API, one tile each, lit where a test checks FrankenPandas against live pandas.",
    facts: [`${n(coverage.live + coverage.packet)} names verified`, `${fmtRatio(bench.overall_geomean)} faster`, "0 unsafe"],
    art: { selector: ".hero-map", vw: 1440 },
  },
  {
    id: "run",
    tone: "lime",
    kicker: "01 · Real data",
    title: chapters[0]!.title,
    facts: ["344 penguins, real data", "plots drawn by FrankenPandas"],
    art: { selector: ".fig.lab", vw: 1100 },
  },
  {
    id: "align",
    tone: "sky",
    kicker: "02 · Index alignment",
    title: chapters[1]!.title,
    facts: ["a + b pairs rows by label", "an explicit alignment plan"],
    art: { selector: ".fig.align", vw: 900 },
  },
  {
    id: "missing",
    tone: "gold",
    kicker: "03 · Missing data",
    title: chapters[2]!.title,
    facts: ["NaN, NaT and NA kept apart", "a validity bitmap"],
    art: { selector: ".fig.missing", vw: 760 },
  },
  {
    id: "proof",
    tone: "pink",
    kicker: "04 · Conformance",
    title: chapters[3]!.title,
    facts: [`${n(facts.packets)} packets`, `pandas ${facts.pandas}, running live`],
    art: { selector: ".fig.proof", vw: 900 },
  },
  {
    id: "speed",
    tone: "lime",
    kicker: "05 · Performance",
    title: chapters[4]!.title,
    facts: [`${fmtRatio(bench.overall_geomean)} faster, geometric mean`, "1M rows in your browser"],
    art: { selector: ".fig.scale", vw: 1000, prepare: waitFor(".fig.scale .status[data-kind='ok']") },
  },
  {
    id: "safety",
    tone: "violet",
    kicker: "06 · Safety and policy",
    title: chapters[5]!.title,
    facts: [`no unsafe in ${facts.forbidUnsafe} crates`, "strict or hardened"],
    art: { selector: ".fig.ug", vw: 1100 },
  },
  {
    id: "formats",
    tone: "sky",
    kicker: "07 · Input and output",
    title: chapters[6]!.title,
    facts: ["14+ formats", "no Python involved"],
    art: { selector: ".fig.fh", vw: 1100, focus: "62% top" },
  },
  {
    id: "engine",
    tone: "gold",
    kicker: "08 · Architecture",
    title: chapters[7]!.title,
    facts: [`${facts.crates} crates`, `${Math.round(totalLines / 1000)}k lines of Rust`],
    art: { svg: crateMap(ART_W - 130, 600) },
  },
  {
    id: "start",
    tone: "lime",
    kicker: "09 · Get started",
    title: chapters[8]!.title,
    facts: ["cargo add frankenpandas", "pip install frankenpandas"],
    art: { selector: ".install .card", vw: 900 },
  },
];

const mark = `<svg width="42" height="36" viewBox="0 0 36 32" fill="none"><rect x="1.5" y="2.5" width="33" height="27" rx="5.5" fill="#b8f44214" stroke="#b8f442" stroke-width="1.6"/><path d="M1.5 10h33M11 2.5v27" stroke="#b8f442" stroke-opacity=".55" stroke-width="1.3"/><path d="M22.75 3.5v25" stroke="#ff5aa8" stroke-width="1.3" stroke-dasharray="2.2 2.2"/><path d="M20.75 8h4M20.75 14h4M20.75 20h4M20.75 26h4" stroke="#ff5aa8" stroke-width="1.5" stroke-linecap="round"/><rect x="13.5" y="12.75" width="6.25" height="3.5" rx="1.2" fill="#b8f442"/><rect x="25.75" y="12.75" width="6.25" height="3.5" rx="1.2" fill="#b8f442"/><rect x="13.5" y="18.25" width="6.25" height="3.5" rx="1.2" fill="#b8f442"/><rect x="25.75" y="18.25" width="6.25" height="3.5" rx="1.2" fill="#b8f442"/><rect x="13.5" y="23.75" width="6.25" height="3.5" rx="1.2" fill="#b8f442"/><rect x="25.75" y="23.75" width="6.25" height="3.5" rx="1.2" fill="#ffd23f"/><path d="M4.5 14.5h3.5M4.5 20h3.5M4.5 25.5h3.5" stroke="#efeef8" stroke-opacity=".45" stroke-width="1.5" stroke-linecap="round"/></svg>`;

// What the crate map needs from the site's styles, for the card that draws it.
const crateCss = `.crate-map{display:block;width:100%;height:100%}.l-store{--c:#6cc8ff}.l-core{--c:#b8f442}.l-edge{--c:#a993ff}.l-proof{--c:#ff5aa8}
.crate rect{fill:var(--c);fill-opacity:.17;stroke:var(--c);stroke-opacity:.55;stroke-width:1}.crate .c-name{font:750 26px Inter;letter-spacing:-.03em;fill:#eef0fa}.crate .c-name.sm{font-size:17px}.crate .c-name.xs{font-size:12.5px;font-weight:650}
.crate .c-lines{font:600 16px Mono;fill:var(--c)}.crate .c-lines.sm{font-size:13px}.crate .c-role{margin:0;font:450 15px/1.35 Inter;color:#c9cce0}`;

function cardHtml(c: Card, art: string, height: number) {
  const tone = tones[c.tone]!;
  const home = c.id === "home";
  // The headline's coloured words: the site's <em class="g"> becomes this card's <em>.
  const title = c.title.replace(/<em class="g">/g, "<em>").replace(/<code class="h">/g, "<code>");
  return `<!doctype html><html><head><meta charset="utf-8"><style>
@font-face{font-family:Inter;src:url(${base}/fonts/inter-latin.woff2) format("woff2");font-weight:100 900}
@font-face{font-family:Mono;src:url(${base}/fonts/mono-latin.woff2) format("woff2");font-weight:100 800}
*{box-sizing:border-box;margin:0;padding:0}
html,body{width:1200px;height:${height}px;overflow:hidden;background:#05060d}
body{position:relative;font-family:Inter,system-ui,sans-serif;color:#eef0fa;-webkit-font-smoothing:antialiased}
.og-bg{position:absolute;inset:0;background:
  radial-gradient(720px 560px at 82% 46%, ${tone}30, transparent 70%),
  radial-gradient(520px 420px at -6% 110%, #ff5aa824, transparent 70%),
  radial-gradient(560px 380px at -4% -10%, #6cc8ff1a, transparent 70%)}
.og-grid{position:absolute;inset:0;background-image:linear-gradient(rgb(190 196 255 / .06) 1px,transparent 1px),linear-gradient(90deg,rgb(190 196 255 / .045) 1px,transparent 1px);background-size:100% 40px,40px 100%;-webkit-mask-image:radial-gradient(ellipse 85% 95% at 40% 50%,#000 25%,transparent 85%)}
/* The overview: the API map on a tilted panel. */
.og-stage{position:absolute;right:-36px;top:50%;width:640px;transform:translateY(-50%) perspective(1800px) rotateY(-9deg) rotateX(4deg) rotateZ(-1deg);transform-origin:20% 50%}
.og-panel{position:relative;border-radius:22px;overflow:hidden;padding:26px 26px 20px;border:1px solid rgb(255 255 255 / .14);background:linear-gradient(180deg,#10112a,#090a18);box-shadow:0 0 0 1px ${tone}66,0 60px 140px -30px #000,0 0 150px -24px ${tone}88}
.og-panel img{display:block;width:100%}
.og-panel::after{content:"";position:absolute;inset:0;background:linear-gradient(112deg,rgb(255 255 255 / .07),transparent 30%,transparent 62%,rgb(5 6 13 / .4))}
.og-scrim{position:absolute;inset:0;background:linear-gradient(90deg,#05060d 0%,rgb(5 6 13 / .94) 38%,rgb(5 6 13 / .5) 52%,transparent 64%)}
/* A chapter: its figure, full bleed down the right side. */
.og-art{position:absolute;top:0;right:0;bottom:0;width:${ART_W}px;overflow:hidden;background:#090a18}
.og-art img{display:block;width:100%;height:100%;object-fit:cover;object-position:left top}
.og-art .crate-map{position:absolute;top:16px;right:16px;bottom:16px;width:${ART_W - 130}px;height:auto}
.og-art::before{content:"";position:absolute;inset:0;z-index:1;background:linear-gradient(90deg,#05060d 0%,rgb(5 6 13 / .7) 12%,transparent 34%),linear-gradient(0deg,rgb(5 6 13 / .85),transparent 26%),radial-gradient(90% 70% at 70% 40%,transparent 40%,rgb(5 6 13 / .35))}
.og-art::after{content:"";position:absolute;inset:0;z-index:2;box-shadow:inset 0 0 120px -30px ${tone}66;pointer-events:none}
${crateCss}
.og-copy{position:absolute;left:60px;top:48px;bottom:58px;width:${home ? 560 : 520}px;display:flex;flex-direction:column;z-index:3}
.og-brand{display:flex;align-items:center;gap:13px;font-weight:760;font-size:26px;letter-spacing:-.03em}
.og-mid{margin-block:auto;padding-block:20px 18px}
.og-kick{display:flex;align-items:center;gap:11px;font:600 15px/1 Mono;letter-spacing:.18em;text-transform:uppercase;color:${tone}}
.og-kick::before{content:"";width:12px;height:12px;border-radius:50%;border:2px solid ${tone};background:radial-gradient(circle,${tone} 0 2.5px,transparent 3px);box-shadow:0 0 14px ${tone}}
h1{margin-top:20px;font-weight:800;font-size:${home ? 86 : 74}px;line-height:.95;letter-spacing:-.055em;text-wrap:balance}
h1 em{font-style:normal;background:${grads[c.tone]};-webkit-background-clip:text;background-clip:text;color:transparent;padding-bottom:.06em}
h1 i{font-style:normal;color:#ff5aa8}
h1 code{font:inherit;font-family:Mono;font-size:.78em;letter-spacing:-.04em}
.og-line{margin-top:20px;font-size:20px;line-height:1.45;color:#b6b9d2;max-width:30ch}
.og-facts{display:flex;gap:8px;flex-wrap:wrap}
.og-facts span{display:inline-flex;align-items:center;gap:9px;font:500 14.5px/1 Mono;padding:10px 13px;border-radius:999px;border:1px solid rgb(255 255 255 / .14);background:rgb(5 6 13 / .82);color:#dfe1f2}
.og-facts span::before{content:"";width:7px;height:7px;border-radius:50%;background:${tone};box-shadow:0 0 10px ${tone}}
.og-url{position:absolute;right:26px;bottom:28px;z-index:3;font:500 15px/1 Mono;color:rgb(223 225 242 / .9);background:rgb(5 6 13 / .85);border:1px solid rgb(255 255 255 / .12);padding:9px 12px;border-radius:10px}
.og-bar{position:absolute;left:0;right:0;bottom:0;height:6px;z-index:3;background:linear-gradient(90deg,#b8f442,#6cc8ff 50%,#ff5aa8)}
</style></head><body><div class="og-bg"></div><div class="og-grid"></div>
${home ? `<div class="og-stage"><div class="og-panel">${art}</div></div><div class="og-scrim"></div>` : `<div class="og-art">${art}</div>`}
<div class="og-copy"><div class="og-brand">${mark}FrankenPandas</div>
<div class="og-mid"><p class="og-kick">${escape(c.kicker)}</p><h1>${title}</h1>${c.line ? `<p class="og-line">${escape(c.line)}</p>` : ""}</div>
<div class="og-facts">${c.facts.map((f) => `<span>${escape(f)}</span>`).join("")}</div></div>
<div class="og-url">frankenpandas.com${home ? "" : `/${c.id}/`}</div><div class="og-bar"></div>
</body></html>`;
}

/** Photographs the figure, cropped to the art's shape (a chapter's art is ${ART_W} by the card's height). */
async function photograph(page: Page, c: Card, art: Extract<Art, { selector: string }>) {
  await page.setViewportSize({ width: art.vw, height: 1000 });
  await page.goto(`${base}/${c.id === "home" ? "" : `${c.id}/`}`, { waitUntil: "networkidle" });
  // Figures mount as they near the viewport, and grow when they do. Mount them all first, so
  // nothing moves between measuring the target and photographing it.
  for (let y = 0; y < (await page.evaluate(() => document.documentElement.scrollHeight)); y += 800) {
    await page.evaluate((top) => scrollTo({ top, behavior: "instant" }), y);
    await page.waitForTimeout(120);
  }
  const target = page.locator(art.selector).first();
  await target.scrollIntoViewIfNeeded();
  // The figure runs the engine once mounted; wait for it to finish.
  await page.waitForTimeout(2500);
  await page.waitForLoadState("networkidle");
  if (art.prepare) await art.prepare(page);
  // Entrance animations finished, the pointer away from the figure, and the sticky header out of
  // the picture.
  await page.evaluate(() => document.querySelectorAll(".reveal").forEach((el) => el.classList.add("seen")));
  // The card has its own headline, so the figure's title bar is left out of the picture, and so are
  // the million-row figure's size chips and button, which would sit under the address.
  await page.addStyleTag({ content: "header.top { visibility: hidden !important; } .fig-tag, .sc-controls { display: none !important; }" });
  await page.mouse.move(0, 0);
  await target.scrollIntoViewIfNeeded();
  await page.waitForTimeout(700);
  // In page coordinates, so a figure taller than the viewport can still be cropped.
  const box = await target.evaluate((el) => {
    const r = el.getBoundingClientRect();
    return { x: r.left + scrollX, y: r.top + scrollY, width: r.width, height: r.height };
  });
  const wanted = c.id === "home" ? box.height : Math.min(box.height, box.width / (ART_W / 630));
  const png = await page.screenshot({ type: "png", fullPage: true, clip: { ...box, height: wanted } });
  return `<img src="data:image/png;base64,${Buffer.from(png).toString("base64")}" alt=""${art.focus ? ` style="object-position:${art.focus}"` : ""}>`;
}

const browser = await chromium.launch({ executablePath: chrome });
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 1000 }, deviceScaleFactor: 2 });
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  const card = await browser.newPage({ deviceScaleFactor: 1 });
  for (const c of cards) {
    if (only.size && !only.has(c.id)) continue;
    const art = "svg" in c.art ? c.art.svg : await photograph(page, c, c.art);
    for (const [file, height] of [[`${c.id}.jpg`, 630], [`${c.id}-wide.jpg`, 600]] as const) {
      await card.setViewportSize({ width: 1200, height });
      await card.setContent(cardHtml(c, art, height), { waitUntil: "networkidle" });
      await card.evaluate(async () => {
        await document.fonts.load("800 72px Inter");
        await document.fonts.load("600 15px Mono");
        await document.fonts.ready;
        // Shrink the headline until the copy fits between the brand and the facts.
        const h1 = document.querySelector("h1") as HTMLElement;
        const copy = document.querySelector(".og-copy") as HTMLElement;
        let size = parseFloat(getComputedStyle(h1).fontSize);
        while (copy.scrollHeight > copy.clientHeight + 1 && size > 44) {
          size -= 2;
          h1.style.fontSize = `${size}px`;
        }
      });
      await card.screenshot({ path: join(into, file), type: "jpeg", quality: 88 });
      console.log(`${file}: ${(statSync(join(into, file)).size / 1024).toFixed(0)} KB`);
    }
  }
  if (errors.length) console.error(`page errors:\n  ${errors.join("\n  ")}`);
} finally {
  await browser.close();
  server.stop(true);
}
