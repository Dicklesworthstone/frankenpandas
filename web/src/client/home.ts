// Mounts each figure when it comes near the viewport (or earlier, while the page is at rest),
// reveals blocks as they arrive, and marks the chapter being read in the header.
import { figures } from "virtual:figures";

type Mount = (el: HTMLElement) => void | Promise<void>;
const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;

/** Figures whose module or first step is still on its way. */
const starting = new Set<Promise<void>>();
function mount(el: HTMLElement) {
  const name = el.dataset.figure as keyof typeof figures | undefined;
  if (!name || el.dataset.mounted) return;
  el.dataset.mounted = "1";
  const load = figures[name];
  if (!load) return;
  const started = load()
    .then((m: { default: Mount }) => m.default(el))
    .then(() => {
      el.classList.add("live");
      watchLoops(el);
    })
    .catch((e: unknown) => {
      console.error(`figure ${name}`, e);
      el.classList.add("failed");
      const note = document.createElement("p");
      note.className = "fig-error";
      note.textContent = `This figure could not start: ${e instanceof Error ? e.message : String(e)}. The rest of the page still works.`;
      el.append(note);
    });
  starting.add(started);
  void started.then(() => starting.delete(started));
}

const near = new IntersectionObserver(
  (entries) => {
    for (const e of entries) {
      if (e.isIntersecting) {
        near.unobserve(e.target);
        mount(e.target as HTMLElement);
      }
    }
  },
  { rootMargin: "900px 0px" },
);
for (const el of document.querySelectorAll<HTMLElement>("[data-figure]")) near.observe(el);

// The live dots' rings and the hero map's light sweep loop for as long as the page is open. The
// compositor runs one while it is on screen, but one far from it is updated on the main thread, and
// has Chrome re-layerize the whole page, in every frame drawn for any other reason (a race, a count,
// a scroll): about 5 ms of each frame on a phone. So a loop more than two screens away is paused,
// and set going again at the time it would have reached (its start time is kept): on screen it is
// always where it would have been.
const LOOPS = new Set(["pulse", "scan"]);
/** Paused loops, and the start time each had. */
const held = new WeakMap<Animation, CSSNumberish>();
/** The watched elements now more than two screens away. */
const far = new WeakSet<Element>();
const loopsIn = (el: Element) => el.getAnimations({ subtree: true }).filter((a) => a instanceof CSSAnimation && LOOPS.has(a.animationName));
function hold(a: Animation, el: Element) {
  if (held.has(a) || a.playState !== "running") return;
  // A loop that has yet to start has no start time to keep (WebKit reports one just made so): it is
  // paused once it has started, if it is still far away.
  if (a.startTime === null) {
    a.ready.then(() => far.has(el) && hold(a, el), () => {});
    return;
  }
  held.set(a, a.startTime);
  a.pause();
}
function release(a: Animation) {
  const start = held.get(a);
  if (start === undefined) return;
  held.delete(a);
  a.startTime = start;
}
const loops = new IntersectionObserver(
  (entries) => {
    for (const e of entries) {
      if (e.isIntersecting) far.delete(e.target);
      else far.add(e.target);
      for (const a of loopsIn(e.target)) {
        if (e.isIntersecting) release(a);
        else hold(a, e.target);
      }
    }
  },
  { rootMargin: "200% 0px" },
);
/** What is watched for the loops in `el`: the hero's line and map themselves, a figure's live dot. */
const loopTargets = (el: Element) => (el.matches(".live-run, .api-map") ? [el] : el.querySelectorAll(".fig-badge .pulse"));
/** Set while a key's long jump runs (below); every loop runs and none is watched until it ends. */
let keyJump = 0;
/** Watches the loops in `el` (observing again reports where it is now, so a loop that started far
 * away is paused). */
function watchLoops(el: Element) {
  if (reduced || keyJump) return;
  for (const t of loopTargets(el)) {
    loops.unobserve(t);
    loops.observe(t);
  }
}
/** Before a jump: every loop runs at its own time again, and those still far away once the page
 * lands are paused again. A loop met on the way is then never a frame out of step. */
function wakeLoops() {
  if (reduced) return;
  for (const el of document.querySelectorAll(".fig.live, .live-run, .api-map")) {
    for (const a of loopsIn(el)) release(a);
    watchLoops(el);
  }
}
for (const el of document.querySelectorAll(".live-run, .api-map")) watchLoops(el);
// Home and End (and ⌘↑, ⌘↓) carry the page many screens in a few frames, further per frame than the
// two screens of warning a paused loop gets, so a loop where the page lands was drawn for a frame or
// two at the time it was paused at. For such a key every loop runs, unwatched, until the page has
// stopped (the same place three times over 300 ms: a busy page can stall a smooth scroll for a
// moment); then each is watched again, which pauses the far ones.
function settleLoops(lastY: number, still = 0) {
  keyJump = window.setTimeout(() => {
    const y = scrollY;
    if (y !== lastY || still < 1) return settleLoops(y, y === lastY ? still + 1 : 0);
    keyJump = 0;
    for (const el of document.querySelectorAll(".fig.live, .live-run, .api-map")) watchLoops(el);
  }, 150);
}
addEventListener(
  "keydown",
  (e: KeyboardEvent) => {
    const long = e.key === "Home" || e.key === "End" || (e.metaKey && (e.key === "ArrowUp" || e.key === "ArrowDown"));
    if (reduced || !long || e.defaultPrevented) return;
    if ((e.target as HTMLElement).closest?.("input, textarea, select, [contenteditable]")) return;
    clearTimeout(keyJump);
    for (const el of document.querySelectorAll(".fig.live, .live-run, .api-map")) {
      for (const t of loopTargets(el)) {
        loops.unobserve(t);
        far.delete(t);
      }
      for (const a of loopsIn(el)) release(a);
    }
    settleLoops(-1);
  },
  { capture: true, passive: true },
);

if (reduced) {
  for (const el of document.querySelectorAll(".reveal")) el.classList.add("seen");
} else {
  const seen = new IntersectionObserver(
    (entries) => {
      for (const e of entries) {
        if (e.isIntersecting) {
          // A block that arrives from above (the reader scrolling up from a chapter page or a jump)
          // is shown at once. Mid-transition it would be the browser's scroll anchor, and an anchor
          // whose transform is changing turns anchoring off, so figures mounting above would push
          // the page down.
          if (e.boundingClientRect.top < 0) e.target.classList.add("from-above");
          e.target.classList.add("seen");
          seen.unobserve(e.target);
        }
      }
    },
    { rootMargin: "0px 0px -8% 0px" },
  );
  for (const el of document.querySelectorAll(".reveal")) seen.observe(el);
}

// In-page links. Figures mount, and grow, as a jump scrolls past them, which moves every chapter
// below; a smooth scroll aims at where its target was when it began. So after a jump (or a page
// opened at a #chapter), the target is aimed at again whenever the page's height changes, for a
// few seconds or until the reader scrolls, taps or presses a key.
let pinned: { el: HTMLElement; until: number; instant?: boolean } | null = null;
let settling = 0;
/** `instant`: re-aim without a smooth scroll, as for a page opened at a place, which has nothing
 * to animate from. */
function pin(hash: string, instant = false) {
  let id = "";
  try {
    id = decodeURIComponent(hash.slice(1));
  } catch {
    return; // A malformed escape in the URL; the browser will not have found a target either.
  }
  const el = id ? document.getElementById(id) : null;
  // Long enough for a jump the length of a phone-sized page, with every figure on the way mounting.
  pinned = el ? { el, until: performance.now() + 6000, instant } : null;
  if (pinned && !settling) settling = window.setInterval(settle, 250);
  if (pinned) changes.observe(document.body, { childList: true, subtree: true, characterData: true, attributes: true });
}
/** How far the target is below the place its scroll margin puts it, in px (negative: above). */
function drift(el: HTMLElement) {
  const want = parseFloat(getComputedStyle(document.documentElement).scrollPaddingTop) + parseFloat(getComputedStyle(el).scrollMarginTop) || 0;
  return el.getBoundingClientRect().top - want;
}
// A change above the target while it is held re-aims at it at once, before the browser lays out the
// next frame. The ResizeObserver below re-aims too, but only after Chrome has measured that frame's
// layout shift: a figure growing above a chapter page's chapter counted as a shift of up to 0.93,
// though the page never moved on screen. (Only for a jump made at once: re-aiming here would stop a
// smooth one.)
const changes = new MutationObserver((records) => {
  if (!pinned || performance.now() > pinned.until) return changes.disconnect();
  const el = pinned.el;
  // Only a change earlier in the page than the target (an ancestor's included) can move it.
  if (!pinned.instant || !records.some((r) => el.compareDocumentPosition(r.target) & Node.DOCUMENT_POSITION_PRECEDING)) return;
  const d = drift(el);
  if (Math.abs(d) > 1) scrollTo({ top: scrollY + d, behavior: "instant" });
});
// WebKit can cut a smooth scroll short when the page grows under it, and then no resize follows to
// aim again. So once the scrolling has stopped, a target that is not where its scroll margin puts
// it is aimed at once more.
let lastY = -1;
let lastOff = 0;
function settle() {
  if (pinned && performance.now() > pinned.until) pinned = null;
  if (!pinned) {
    clearInterval(settling);
    settling = 0;
    lastY = -1;
    return;
  }
  const root = document.documentElement;
  const d = drift(pinned.el);
  const off = Math.abs(d);
  if (scrollY !== lastY) {
    // Dragging the scrollbar fires no pointer event; a scroll that carries the page well away from
    // the target (further than figures mounting could move it) is the reader taking over.
    const away = lastY >= 0 && off - lastOff > 1.5 * innerHeight;
    lastY = scrollY;
    lastOff = off;
    if (away) pinned = null;
    return;
  }
  lastOff = off;
  // A target the page cannot scroll any further toward (near its top or its end) stays put.
  const blocked = d > 0 ? innerHeight + scrollY >= root.scrollHeight - 1 : scrollY <= 0;
  // By the distance measured, not with scrollIntoView: once its smooth scroll has been cut short,
  // WebKit can ignore further scrollIntoView calls on the same element.
  if (off > 2 && !blocked) scrollTo({ top: scrollY + d, behavior: "instant" });
}
// The reader taking over ends the pin. A link's own pointerdown or keydown comes before its
// click, so the click below pins again.
for (const type of ["wheel", "touchstart", "pointerdown", "keydown"]) {
  addEventListener(type, () => (pinned = null), { capture: true, passive: true });
}
// Any link to a place on this page counts, "#start" or "/#start".
document.addEventListener("click", (e) => {
  const a = (e.target as Element).closest?.<HTMLAnchorElement>("a[href*='#']");
  const here = a && a.origin === location.origin && a.pathname === location.pathname && a.search === location.search;
  if (!here || !a.hash || e.defaultPrevented || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  wakeLoops();
  pin(a.hash);
  // A smooth scroll past figures that have yet to mount restarts each time one of them grows the
  // page, and a long jump crawls. Such a jump is made at once instead: the browser still follows
  // the link (history, focus, :target), only without the animation.
  if (pinned && !reduced && passesUnmounted(pinned.el)) {
    pinned.instant = true;
    const root = document.documentElement;
    root.style.scrollBehavior = "auto";
    requestAnimationFrame(() => requestAnimationFrame(() => root.style.removeProperty("scroll-behavior")));
  }
});
function passesUnmounted(target: HTMLElement) {
  const to = target.getBoundingClientRect().top;
  return [...document.querySelectorAll<HTMLElement>("[data-figure]:not([data-mounted])")].some((f) => {
    const y = f.getBoundingClientRect().top;
    return to > 0 ? y > 0 && y < to : y < 0 && y > to;
  });
}
// A chapter page (/speed/ and so on) is the same document, opened at its chapter. The page was put
// there as it parsed (layout.ts, landing); it is aimed again here, unless the reader has scrolled,
// tapped or pressed a key since, which makes the place theirs. A reload or a step back or forward
// is left to the browser, which puts the reader back where they were (figures hold their heights
// from the first paint, so that place does not move under them).
const nav = performance.getEntriesByType("navigation")[0] as PerformanceNavigationTiming | undefined;
const returning = nav?.type === "reload" || nav?.type === "back_forward";
const opening = document.body.dataset.start;
const moved = "moved" in document.documentElement.dataset;
const startAt = opening && !location.hash && !moved && !returning ? document.getElementById(opening) : null;
if (startAt) {
  startAt.scrollIntoView({ block: "start", behavior: "instant" });
  pin(`#${opening}`, true);
} else if (location.hash && !returning) pin(location.hash, true);
new ResizeObserver(() => {
  if (!pinned) return;
  if (performance.now() > pinned.until) pinned = null;
  else pinned.el.scrollIntoView({ block: "start", behavior: pinned.instant ? "instant" : "auto" });
}).observe(document.body);

// Figures also mount ahead of the reader, one at a time while the page is at rest, nearest first.
// Building a figure, and the growth when its first answer arrives (up to 1,400 px on a phone), then
// happen between scrolls instead of in the middle of one, and a figure no longer grows as it comes
// into view. While the page is held at a place (a chapter page, a link just followed), the figures
// above it go first: the pin re-aims at that place as each one grows. Not with Save-Data on, since
// a figure can fetch the 1.4 MB engine, and not while the tab is hidden.
let stirred = 0;
for (const type of ["wheel", "touchstart", "pointerdown", "keydown"]) {
  addEventListener(type, () => (stirred = performance.now()), { capture: true, passive: true });
}
// While a place is held without a smooth scroll (a chapter page, a long jump), the page scrolls
// only to re-aim at it, which is not the reader.
addEventListener("scroll", () => pinned?.instant || (stirred = performance.now()), { capture: true, passive: true });
/** At the browser's next idle moment; WebKit has no requestIdleCallback. */
const whenIdle = (f: (deadline?: IdleDeadline) => void) => ("requestIdleCallback" in window ? requestIdleCallback(f) : setTimeout(f, 200));
function nextFigure() {
  let next: HTMLElement | null = null;
  let best = Infinity;
  for (const el of document.querySelectorAll<HTMLElement>("[data-figure]:not([data-mounted])")) {
    const r = el.getBoundingClientRect();
    const above = r.bottom <= 0;
    const away = (above ? -r.bottom : Math.max(0, r.top - innerHeight)) + (pinned && !above ? 1e7 : 0);
    if (away < best) [next, best] = [el, away];
  }
  return next;
}
const fetched = new WeakSet<HTMLElement>();
function ahead(deadline?: IdleDeadline) {
  if (document.hidden) {
    addEventListener("visibilitychange", () => whenIdle(ahead), { once: true });
    return;
  }
  // A figure still starting (the ones in view go first), one at a time.
  if (starting.size) {
    void Promise.all(starting).then(() => whenIdle(ahead));
    return;
  }
  // Not at rest: the reader scrolled, tapped or typed in the last 300 ms, or a frame is due within
  // 20 ms (an animation running, say).
  if (performance.now() - stirred < 300 || (deadline && deadline.timeRemaining() < 20)) {
    whenIdle(ahead);
    return;
  }
  const el = nextFigure();
  if (!el) return;
  // The figure's code first; the figure itself at a later idle moment, so that building it does
  // not wait on the network and then run whenever the code arrives.
  const load = figures[el.dataset.figure as keyof typeof figures];
  if (load && !fetched.has(el)) {
    fetched.add(el);
    const next = () => whenIdle(ahead);
    load().then(next, next);
    return;
  }
  near.unobserve(el);
  mount(el);
  whenIdle(ahead);
}
if (!(navigator as Navigator & { connection?: { saveData?: boolean } }).connection?.saveData) {
  if (document.readyState === "complete") whenIdle(ahead);
  else addEventListener("load", () => whenIdle(ahead), { once: true });
}

// The numbers in the stat strips count up the first time they come into view, and end on exactly
// the text the build wrote.
function countUp(el: HTMLElement) {
  const text = el.textContent ?? "";
  const m = /^([\d,]+(?:\.\d+)?)(.*)$/.exec(text);
  const target = m ? Number(m[1]!.replace(/,/g, "")) : 0;
  if (!m || !target) return;
  const decimals = (m[1]!.split(".")[1] ?? "").length;
  // One formatter for the whole count: toLocaleString with these options builds a new one on every
  // call (the strings are the same), and that was half the count's script time on a phone.
  const format = new Intl.NumberFormat("en-US", { minimumFractionDigits: decimals, maximumFractionDigits: decimals });
  // The number is written into its text in place: setting textContent would make a new text node
  // each frame, with a style and layout of its own.
  const node = el.firstChild instanceof Text && !el.firstChild.nextSibling ? el.firstChild : null;
  const t0 = performance.now();
  const step = (now: number) => {
    const p = Math.min(1, (now - t0) / 1100);
    const v = target * (1 - (1 - p) ** 3);
    const shown = p < 1 ? format.format(v) + m[2] : text;
    if (!node) el.textContent = shown;
    else if (node.data !== shown) node.data = shown;
    if (p < 1) requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
}
if (!reduced) {
  const counters = new IntersectionObserver(
    (entries) => {
      for (const e of entries) {
        if (e.isIntersecting) {
          counters.unobserve(e.target);
          countUp(e.target as HTMLElement);
        }
      }
    },
    { threshold: 0.6 },
  );
  for (const b of document.querySelectorAll<HTMLElement>(".stats b")) counters.observe(b);
}

// The chapter in the middle of the viewport is the current one.
const links = new Map<string, HTMLAnchorElement>();
for (const a of document.querySelectorAll<HTMLAnchorElement>("[data-spy]")) links.set(a.dataset.spy!, a);
const spy = new IntersectionObserver(
  (entries) => {
    for (const e of entries) {
      const id = (e.target as HTMLElement).dataset.chapter!;
      const link = links.get(id);
      if (!link) continue;
      if (e.isIntersecting) {
        for (const l of links.values()) l.removeAttribute("aria-current");
        link.setAttribute("aria-current", "true");
      } else if (link.getAttribute("aria-current")) {
        link.removeAttribute("aria-current");
      }
    }
  },
  { rootMargin: "-45% 0px -50% 0px" },
);
for (const el of document.querySelectorAll<HTMLElement>("[data-chapter]")) spy.observe(el);

// "/" or the header's search button goes to the API lookup in the hero, as on most sites with a
// search box. On a chapter page the hero may not have started yet; the box takes the focus as soon
// as the map's data arrives and it is enabled.
function lookUp() {
  const look = document.querySelector<HTMLInputElement>("[data-look]");
  if (!look) return false;
  look.scrollIntoView({ block: "center", behavior: reduced ? "auto" : "smooth" });
  const ready = () => {
    look.focus({ preventScroll: true });
    look.select();
  };
  if (!look.disabled) ready();
  else
    new MutationObserver((_, watch) => {
      if (look.disabled) return;
      watch.disconnect();
      ready();
    }).observe(look, { attributes: true, attributeFilter: ["disabled"] });
  return true;
}
document.addEventListener("keydown", (e) => {
  if (e.key !== "/" || e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented) return;
  if ((e.target as HTMLElement).closest?.("input, textarea, select, [contenteditable]")) return;
  if (lookUp()) e.preventDefault();
});
document.querySelector("[data-search]")?.addEventListener("click", (e) => {
  if (lookUp()) e.preventDefault();
});
