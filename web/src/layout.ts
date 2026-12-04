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
}

export const tagline =
  "FrankenPandas reimplements the pandas API in safe Rust: DataFrame, Series, indexes, groupby, merge, windows and a dozen file formats, each behavior checked against pandas 2.2.3 running live, and faster than pandas on 136 of 146 certified benchmark lanes. Use it as a Rust crate or from Python.";

export function shell(o: Shell) {
  const description = o.description ?? tagline;
  const full = o.path === "/" ? o.title : `${o.title} · FrankenPandas`;
  const menuNav = o.nav ?? `<a href="/">Overview</a>`;
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover"><meta name="theme-color" content="#07061a"><meta name="color-scheme" content="dark"><title>${escape(full)}</title><meta name="description" content="${escape(description)}">${o.path === "/404/" ? '<meta name="robots" content="noindex">' : `<link rel="canonical" href="${origin + o.path}">`}<meta property="og:type" content="website"><meta property="og:site_name" content="FrankenPandas"><meta property="og:title" content="${escape(full)}"><meta property="og:description" content="${escape(description)}"><meta property="og:url" content="${host + o.path}"><meta property="og:image" content="${host + o.share.src}"><meta property="og:image:type" content="image/jpeg"><meta property="og:image:width" content="1200"><meta property="og:image:height" content="630"><meta property="og:image:alt" content="${escape(o.share.alt)}"><meta name="twitter:card" content="summary_large_image"><meta name="twitter:title" content="${escape(full)}"><meta name="twitter:description" content="${escape(description)}"><meta name="twitter:image" content="${host + (o.share.wide ?? o.share.src)}"><meta name="twitter:image:alt" content="${escape(o.share.alt)}"><link rel="icon" href="/icon.svg" type="image/svg+xml"><link rel="preload" href="/fonts/inter-latin.woff2" as="font" type="font/woff2" crossorigin><link rel="stylesheet" href="${o.version("/site.css")}">${o.head ?? ""}<script type="module" src="${o.version("/site.js")}"></script></head>
<body class="${o.solid ? "solid" : ""}"><a class="skip" href="#main">Skip to content</a><header class="top"><div class="bar"><a href="/" class="brand" aria-label="FrankenPandas home">${mark}<span>FrankenPandas</span></a><nav class="chapters" aria-label="Chapters">${o.nav ?? ""}</nav><div class="tools"><a class="btn sm ghost install" href="/#start">Install</a><a class="btn go sm" href="${repo}" aria-label="GitHub">${icon("github")}<span>GitHub</span></a><details class="menu"><summary aria-label="Menu">${icon("menu")}</summary><nav aria-label="Menu">${menuNav}<a class="btn go" href="${repo}">${icon("github")}GitHub</a></nav></details></div></div><span class="progress" aria-hidden="true"><i></i></span></header>
<main id="main">${o.body}</main><footer class="end"><div class="wrap"><a href="/" class="brand">${mark}<span>FrankenPandas</span></a><p>Open source, pre-1.0, developed in public. MIT License with an OpenAI/Anthropic rider. Not affiliated with the pandas project, whose library is the reference it is tested against.</p><nav aria-label="Project"><a href="${repo}">GitHub</a><a href="https://crates.io/crates/frankenpandas">crates.io</a><a href="https://pypi.org/project/frankenpandas/">PyPI</a><a href="https://docs.rs/frankenpandas">docs.rs</a><a href="${blob("LICENSE")}">License</a></nav></div></footer></body></html>`;
}
