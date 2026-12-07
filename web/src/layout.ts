import { escape, icon } from "./parts";

export const origin = "https://frankenpandas.com";
/** Where this build is served. Link previews are fetched from here; the canonical address is always `origin`. */
export const host = process.env.SITE_ORIGIN?.replace(/\/$/, "") || origin;
export const repo = "https://github.com/Dicklesworthstone/frankenpandas";
export const blob = (path: string) => `${repo}/blob/main/${path}`;

/**
 * The mark: a small DataFrame (header row, index column, two data columns) with a suture down
 * the middle. site.js fills the six cells as the page scrolls; the last one is a missing value.
 */
export const mark = `<svg class="mark" viewBox="0 0 36 32" aria-hidden="true"><rect class="frame" x="1.5" y="2.5" width="33" height="27" rx="5.5"/><path class="rule" d="M1.5 10h33M11 2.5v27"/><path class="seam" d="M22.75 3.5v25"/><path class="stitch" d="M20.75 8h4M20.75 14h4M20.75 20h4M20.75 26h4"/><g class="cells"><rect data-cell="0" x="13.5" y="12.75" width="6.25" height="3.5" rx="1.2"/><rect data-cell="1" x="25.75" y="12.75" width="6.25" height="3.5" rx="1.2"/><rect data-cell="2" x="13.5" y="18.25" width="6.25" height="3.5" rx="1.2"/><rect data-cell="3" x="25.75" y="18.25" width="6.25" height="3.5" rx="1.2"/><rect data-cell="4" x="13.5" y="23.75" width="6.25" height="3.5" rx="1.2"/><rect data-cell="5" class="na" x="25.75" y="23.75" width="6.25" height="3.5" rx="1.2"/></g><path class="idx" d="M4.5 14.5h3.5M4.5 20h3.5M4.5 25.5h3.5"/></svg>`;

export interface Shell {
  title: string;
  path: string;
  body: string;
  description?: string;
  nav?: string;
  head?: string;
  solid?: boolean;
  share: { src: string; wide?: string; alt: string };
  version: (file: string) => string;
  /** A chapter page: the same document, opened at this chapter. */
  start?: string;
  /** The chapter list for the footer. */
  chapters?: { id: string; label: string }[];
}

/**
 * A chapter page is the whole document opened at one chapter, and a browser draws a document as it
 * parses it: the top of the page first (on a phone, for about two seconds), then a jump to the
 * chapter once the page's script runs. So the page's body stays hidden (the header shows) until the
 * parser is past the end of the chapter: a script right after the chapter's section (`parsed`) says
 * so. Then, with a screen's worth of page below the chapter's top (else at DOMContentLoaded) and the
 * web fonts in (or after 1 s), the chapter is scrolled into place and shown, and the blocks on screen
 * there are shown at once, as the hero is on the home page, instead of fading in. A font arriving
 * after that would rewrap the text in view (a layout shift of 0.26 at 1440 px) and above it (moving
 * the chapter by up to 46 px), hence the wait. Until the page has loaded and both fonts are in, each
 * frame first checks the chapter's place (requestAnimationFrame: before the frame is laid out and
 * scored; the pin in client/home.ts re-aims only after Chrome has scored it) and aims again if it
 * moved; client/home.ts then holds the chapter while figures mount. Neither happens once the reader
 * has scrolled, tapped or pressed a key (data-moved on <html>). Not for an address with a #fragment,
 * which the browser places itself, nor for a reload or a step through history (below). Runs in the
 * page as written, through toString().
 */
function landAt(id: string) {
  // A reload or a step back or forward is left to the browser, which may put the reader back where
  // they were (Chrome does, on a reload), and to client/home.ts, as before.
  const nav = performance.getEntriesByType("navigation")[0] as PerformanceNavigationTiming | undefined;
  if (location.hash || nav?.type === "reload" || nav?.type === "back_forward") return;
  const root = document.documentElement;
  const fontsIn = () => [...document.fonts].every((f) => f.status === "loaded" || f.status === "error");
  let landed = false;
  let waited = false;
  let waiting = false;
  let loaded = false;
  addEventListener("load", () => (loaded = true), { once: true });
  const land = (event: Event) => {
    if (landed || waiting) return;
    const s = document.getElementById(id);
    const early = event.type !== "DOMContentLoaded";
    if (s && early && root.scrollHeight - s.getBoundingClientRect().top - scrollY < innerHeight) return;
    if (s && !waited && !fontsIn()) {
      waiting = true;
      const fonts = Promise.all([...document.fonts].map((f) => f.load().catch(() => f)));
      void Promise.race([fonts, new Promise((go) => setTimeout(go, 1000))]).then(() => {
        waiting = false;
        waited = true;
        land(event);
      });
      return;
    }
    landed = true;
    try {
      if (!s) return;
      const aim = () => s.scrollIntoView({ block: "start", behavior: "instant" });
      aim();
      for (const b of s.querySelectorAll(".reveal")) {
        const r = b.getBoundingClientRect();
        if (r.top < innerHeight * 0.92 && r.bottom > 0) b.classList.add("seen", "from-above");
      }
      const at = s.getBoundingClientRect().top;
      const t0 = performance.now();
      const hold = () => {
        if ("moved" in root.dataset) return;
        if (Math.abs(s.getBoundingClientRect().top - at) > 0.5) aim();
        if ((!loaded || !fontsIn()) && performance.now() - t0 < 15000) requestAnimationFrame(hold);
      };
      requestAnimationFrame(hold);
      for (const type of ["wheel", "touchstart", "pointerdown", "keydown"]) {
        addEventListener(type, () => (root.dataset.moved = ""), { capture: true, passive: true, once: true });
      }
    } finally {
      root.classList.remove("landing");
    }
  };
  root.classList.add("landing");
  // Whatever happens above (an old browser, a script error), the page is never left hidden.
  setTimeout(() => root.classList.remove("landing"), 8000);
  addEventListener("chapterparsed", land, { once: true });
  addEventListener("DOMContentLoaded", land, { once: true });
}
const landing = (id: string) => `<script>(${landAt.toString()})(${JSON.stringify(id)})</script>`;
const parsed = `<script>dispatchEvent(new Event("chapterparsed"))</script>`;
/** `body` with `parsed` placed right after the <section> whose id is `id` (nested sections counted). */
function afterChapter(body: string, id: string) {
  const at = body.indexOf(` id="${id}"`);
  const open = body.lastIndexOf("<section", at);
  if (at < 0 || open < 0) throw Error(`no <section id="${id}"> in the page`);
  let depth = 0;
  for (const m of body.slice(open).matchAll(/<section\b|<\/section>/g)) {
    depth += m[0] === "</section>" ? -1 : 1;
    if (!depth) {
      const end = open + m.index + m[0].length;
      return body.slice(0, end) + parsed + body.slice(end);
    }
  }
  throw Error(`<section id="${id}"> is not closed`);
}

export const tagline =
  "FrankenPandas reimplements the pandas API in safe Rust: DataFrame, Series, indexes, groupby, merge, windows and more than a dozen file formats, checked against pandas 2.2.3 running live, and faster than pandas on 136 of 146 certified benchmark lanes. Use it as a Rust crate or from Python.";

// Both fonts are preloaded. Every page sets text in the mono face in its first screen (the hero's
// tags and map heading, a chapter's number and link), and found only once the styles are applied
// it arrived after the first paint, when swapping it in moved the page by 3 to 5 px (a layout shift
// on chapter pages).
export function shell(o: Shell) {
  const description = o.description ?? tagline;
  const full = o.path === "/" ? o.title : `${o.title} · FrankenPandas`;
  const menuNav = o.nav ?? `<a href="/">Overview</a>`;
  const docs = "https://docs.rs/frankenpandas";
  const footChapters = (o.chapters ?? []).map((c) => `<a href="/${c.id}/">${escape(c.label)}</a>`).join("");
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover"><meta name="theme-color" content="#05060d"><meta name="color-scheme" content="dark"><title>${escape(full)}</title><meta name="description" content="${escape(description)}">${o.path === "/404/" ? '<meta name="robots" content="noindex">' : `<link rel="canonical" href="${origin + o.path}">`}<meta property="og:type" content="website"><meta property="og:site_name" content="FrankenPandas"><meta property="og:title" content="${escape(full)}"><meta property="og:description" content="${escape(description)}"><meta property="og:url" content="${host + o.path}"><meta property="og:image" content="${host + o.share.src}"><meta property="og:image:type" content="image/jpeg"><meta property="og:image:width" content="1200"><meta property="og:image:height" content="630"><meta property="og:image:alt" content="${escape(o.share.alt)}"><meta name="twitter:card" content="summary_large_image"><meta name="twitter:title" content="${escape(full)}"><meta name="twitter:description" content="${escape(description)}"><meta name="twitter:image" content="${host + (o.share.wide ?? o.share.src)}"><meta name="twitter:image:alt" content="${escape(o.share.alt)}"><link rel="icon" href="/icon.svg" type="image/svg+xml"><link rel="preload" href="/fonts/inter-latin.woff2" as="font" type="font/woff2" crossorigin><link rel="preload" href="/fonts/mono-latin.woff2" as="font" type="font/woff2" crossorigin><link rel="stylesheet" href="${o.version("/site.css")}">${o.head ?? ""}${o.start ? landing(o.start) : ""}<script type="module" src="${o.version("/site.js")}"></script></head>
<body class="${o.solid ? "solid" : ""}"${o.start ? ` data-start="${o.start}"` : ""}><a class="skip" href="#${o.start ?? "main"}">Skip to content</a><header class="top"><div class="bar"><a href="/" class="brand" aria-label="FrankenPandas home">${mark}<span>FrankenPandas</span></a><nav class="chapters" aria-label="Chapters">${o.nav ?? ""}</nav><div class="tools"><a class="search-btn" href="/#look" data-search title="Search pandas' API (press /)">${icon("search")}<span class="sr">Search pandas' API</span><kbd aria-hidden="true">/</kbd></a><a class="btn sm ghost docs-btn" href="${docs}">Docs</a><a class="btn go sm" href="${repo}" aria-label="FrankenPandas on GitHub">${icon("github")}<span>GitHub</span>${icon("out", "out")}</a><details class="menu"><summary aria-label="Menu">${icon("menu")}</summary><nav aria-label="Menu">${menuNav}<a class="btn ghost" href="${docs}">Docs on docs.rs</a><a class="btn go" href="${repo}">${icon("github")}GitHub</a></nav></details></div></div><span class="progress" aria-hidden="true"><i></i></span></header>
<main id="main">${o.start ? afterChapter(o.body, o.start) : o.body}</main><footer class="end"><div class="wrap end-grid"><div class="end-brand"><a href="/" class="brand">${mark}<span>FrankenPandas</span></a><p>pandas, rebuilt in safe Rust. Open source and developed in public. MIT License with an OpenAI/Anthropic rider. Not affiliated with the pandas project, whose library is the reference it is tested against.</p></div>${footChapters ? `<nav aria-label="Chapter pages"><h2>Chapters</h2>${footChapters}</nav>` : ""}<nav aria-label="Evidence"><h2>Evidence</h2><a href="${blob("artifacts/perf/SCORECARD.md")}">Benchmark scorecard</a><a href="${blob("crates/fp-conformance/DISCREPANCIES.md")}">Documented differences</a><a href="${blob("artifacts/api_coverage_ledger.json")}">API coverage ledger</a><a href="${blob("docs/CLAIMS.md")}">Claims and their tests</a></nav><nav aria-label="Project"><h2>Project</h2><a href="${repo}">GitHub</a><a href="https://crates.io/crates/frankenpandas">crates.io</a><a href="https://pypi.org/project/frankenpandas/">PyPI</a><a href="${docs}">docs.rs</a><a href="${blob("LICENSE")}">License</a></nav></div></footer></body></html>`;
}
