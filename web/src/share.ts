/**
 * Renders the share images: media/share/home.jpg (1200x630, Open Graph) and home-wide.jpg (1200x600,
 * X). The card is the headline beside a photograph of the hero's notebook cell, taken in Chrome from
 * the built site after the engine has run in the page, so the image shows FrankenPandas' real output.
 *
 *   bun run build && bun src/share.ts && bun run build
 *
 * (The second build picks up the new images' hashes.) OUT_DIR picks the built site, SHARE_OUT the
 * folder to write (media/share by default), CHROME the browser binary.
 */
import { existsSync, mkdirSync, statSync } from "node:fs";
import { join, normalize, resolve } from "node:path";
import { chromium } from "playwright-core";
import { facts, n } from "./facts";
import { fmtRatio, type Bench } from "./figures/_speedchart";
import { escape } from "./parts";

const root = resolve(import.meta.dir, "..");
const site = resolve(root, process.env.OUT_DIR ?? "out");
const into = resolve(root, process.env.SHARE_OUT ?? "media/share");
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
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

const bench = facts.bench as unknown as Bench;
const chips = [`${fmtRatio(bench.overall_geomean)} vs pandas, geomean`, `${n(facts.packets)} conformance packets`, `0 unsafe`];
const lime = "#b8f442";

const mark = `<svg width="40" height="34" viewBox="0 0 32 28" fill="none"><rect x="1" y="1.5" width="30" height="25" rx="5" fill="#b8f44214" stroke="${lime}" stroke-width="1.6"/><path d="M1 8.5h30M8.5 1.5v25" stroke="${lime}" stroke-opacity=".55" stroke-width="1.3"/><path d="M19.5 2.5v23" stroke="#ff5aa8" stroke-width="1.3" stroke-dasharray="2 2"/><path d="M17.8 7h3.4M17.8 13h3.4M17.8 19h3.4" stroke="#ff5aa8" stroke-width="1.4" stroke-linecap="round"/><rect x="10.6" y="11.5" width="6" height="3.4" rx="1" fill="${lime}"/><rect x="22.4" y="11.5" width="6" height="3.4" rx="1" fill="${lime}"/><rect x="10.6" y="18" width="6" height="3.4" rx="1" fill="${lime}"/><rect x="22.4" y="18" width="6" height="3.4" rx="1" fill="#ffd23f"/></svg>`;

function cardHtml(shot: string) {
  return `<!doctype html><html><head><meta charset="utf-8"><style>
@font-face{font-family:Inter;src:url(${base}/fonts/inter-latin.woff2) format("woff2");font-weight:100 900}
@font-face{font-family:Mono;src:url(${base}/fonts/mono-latin.woff2) format("woff2");font-weight:100 800}
*{box-sizing:border-box;margin:0;padding:0}
html,body{width:1200px;height:100%;overflow:hidden;background:#07061a}
body{position:relative;font-family:Inter,system-ui,sans-serif;color:#efeef8;-webkit-font-smoothing:antialiased}
.bg{position:absolute;inset:0;background:
  radial-gradient(760px 560px at 86% 50%, rgb(184 244 66 / .2), transparent 70%),
  radial-gradient(560px 420px at 0% 112%, rgb(255 90 168 / .16), transparent 70%),
  radial-gradient(620px 380px at -4% -8%, rgb(114 205 255 / .1), transparent 70%)}
.grid{position:absolute;inset:0;background-image:linear-gradient(rgb(178 170 255 / .06) 1px,transparent 1px),linear-gradient(90deg,rgb(178 170 255 / .045) 1px,transparent 1px);background-size:100% 32px,120px 100%;-webkit-mask-image:radial-gradient(ellipse 80% 90% at 35% 50%,#000 25%,transparent 85%)}
.stage{position:absolute;right:-70px;top:50%;width:640px;transform:translateY(-50%) perspective(1700px) rotateY(-16deg) rotateX(6deg) rotateZ(-1.5deg);transform-origin:20% 50%}
.shot{position:relative;border-radius:22px;overflow:hidden;border:1px solid rgb(255 255 255 / .16);background:#120f2e;box-shadow:0 0 0 1px rgb(184 244 66 / .4),0 60px 140px -30px #000,0 0 140px -20px rgb(184 244 66 / .45)}
.shot img{display:block;width:100%;max-height:560px;object-fit:cover;object-position:left top}
.shot::after{content:"";position:absolute;inset:0;background:linear-gradient(112deg,rgb(255 255 255 / .1),transparent 30%,transparent 62%,rgb(7 6 26 / .5))}
.scrim{position:absolute;inset:0;background:linear-gradient(90deg,#07061a 0%,rgb(7 6 26 / .93) 36%,rgb(7 6 26 / .5) 50%,transparent 62%)}
.copy{position:absolute;left:64px;top:50px;bottom:46px;width:540px;display:flex;flex-direction:column}
.brand{display:flex;align-items:center;gap:12px;font-weight:750;font-size:25px;letter-spacing:-.025em}
.mid{margin-top:auto;margin-bottom:auto;padding-block:24px 20px}
.kick{font:600 15px/1 Mono;letter-spacing:.16em;text-transform:uppercase;color:${lime}}
h1{margin-top:18px;font-weight:780;font-size:84px;line-height:.95;letter-spacing:-.05em}
h1 em{font-style:normal;background:linear-gradient(100deg,${lime},#d9f77c 40%,#72cdff);-webkit-background-clip:text;background-clip:text;color:transparent}
h1 i{font-style:normal;color:#ff5aa8}
.line{margin-top:20px;font-size:21px;line-height:1.42;color:#b9b7d6;max-width:31ch}
.facts{display:flex;gap:7px;flex-wrap:wrap;width:610px}
.facts span{font:500 13px/1 Mono;padding:9px 11px;border-radius:999px;border:1px solid rgb(255 255 255 / .14);background:rgb(7 6 26 / .75);color:#dcdaf0}
.facts span::before{content:"";display:inline-block;width:7px;height:7px;border-radius:50%;background:${lime};margin-right:8px;vertical-align:1px;box-shadow:0 0 10px ${lime}}
.url{position:absolute;right:30px;bottom:22px;font:500 14px/1 Mono;color:rgb(220 218 240 / .8);background:rgb(7 6 26 / .8);padding:7px 10px;border-radius:8px}
</style></head><body><div class="bg"></div><div class="grid"></div>
<div class="stage"><div class="shot"><img src="${shot}" alt=""></div></div><div class="scrim"></div>
<div class="copy"><div class="brand">${mark}FrankenPandas</div>
<div class="mid"><p class="kick">Open source · pandas ${escape(facts.pandas)} semantics</p><h1>pandas, rebuilt in <em>safe Rust</em><i>.</i></h1><p class="line">The pandas API in Rust, checked against live pandas. Every figure on the site runs the real crates in your browser.</p></div>
<div class="facts">${chips.map((c) => `<span>${escape(c)}</span>`).join("")}</div></div>
<div class="url">frankenpandas.com</div>
</body></html>`;
}

const browser = await chromium.launch({ executablePath: chrome });
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 1000 }, deviceScaleFactor: 2 });
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(`${base}/`, { waitUntil: "networkidle" });
  // The hero reruns its first example in the page; wait until the engine's answer has replaced the built one.
  await page.waitForFunction(() => document.querySelector("[data-metric=where]")?.textContent === "in this tab", undefined, { timeout: 30_000 });
  await page.waitForTimeout(600);
  const png = await page.locator(".hero .nb").first().screenshot({ type: "png" });
  const shot = `data:image/png;base64,${Buffer.from(png).toString("base64")}`;
  const card = await browser.newPage({ deviceScaleFactor: 1 });
  for (const [file, height] of [["home.jpg", 630], ["home-wide.jpg", 600]] as const) {
    await card.setViewportSize({ width: 1200, height });
    await card.setContent(cardHtml(shot), { waitUntil: "networkidle" });
    await card.evaluate(async () => {
      await document.fonts.load("780 84px Inter");
      await document.fonts.ready;
    });
    await card.screenshot({ path: join(into, file), type: "jpeg", quality: 90 });
    console.log(`${file}: ${(statSync(join(into, file)).size / 1024).toFixed(0)} KB`);
  }
  if (errors.length) console.error(`page errors:\n  ${errors.join("\n  ")}`);
} finally {
  await browser.close();
  server.stop(true);
}
