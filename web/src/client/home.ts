// Mounts each figure when it comes near the viewport, reveals blocks as they arrive, and marks the
// chapter being read in the header.
import { figures } from "virtual:figures";

type Mount = (el: HTMLElement) => void | Promise<void>;
const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;

function mount(el: HTMLElement) {
  const name = el.dataset.figure as keyof typeof figures | undefined;
  if (!name || el.dataset.mounted) return;
  el.dataset.mounted = "1";
  const load = figures[name];
  if (!load) return;
  load()
    .then((m: { default: Mount }) => m.default(el))
    .then(() => el.classList.add("live"))
    .catch((e: unknown) => {
      console.error(`figure ${name}`, e);
      el.classList.add("failed");
      const note = document.createElement("p");
      note.className = "fig-error";
      note.textContent = `This figure could not start: ${e instanceof Error ? e.message : String(e)}. The rest of the page still works.`;
      el.append(note);
    });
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

if (reduced) {
  for (const el of document.querySelectorAll(".reveal")) el.classList.add("seen");
} else {
  const seen = new IntersectionObserver(
    (entries) => {
      for (const e of entries) {
        if (e.isIntersecting) {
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
}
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
  const want = parseFloat(getComputedStyle(root).scrollPaddingTop) + parseFloat(getComputedStyle(pinned.el).scrollMarginTop) || 0;
  const top = pinned.el.getBoundingClientRect().top;
  const off = Math.abs(top - want);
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
  const blocked = top > want ? innerHeight + scrollY >= root.scrollHeight - 1 : scrollY <= 0;
  // By the distance measured, not with scrollIntoView: once its smooth scroll has been cut short,
  // WebKit can ignore further scrollIntoView calls on the same element.
  if (off > 2 && !blocked) scrollTo({ top: scrollY + top - want, behavior: "instant" });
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
// A chapter page (/speed/ and so on) is the same document, opened at its chapter.
const opening = document.body.dataset.start;
const startAt = opening && !location.hash ? document.getElementById(opening) : null;
if (startAt) {
  startAt.scrollIntoView({ block: "start", behavior: "instant" });
  pin(`#${opening}`, true);
} else if (location.hash) pin(location.hash, true);
new ResizeObserver(() => {
  if (!pinned) return;
  if (performance.now() > pinned.until) pinned = null;
  else pinned.el.scrollIntoView({ block: "start", behavior: pinned.instant ? "instant" : "auto" });
}).observe(document.body);

// The numbers in the stat strips count up the first time they come into view, and end on exactly
// the text the build wrote.
function countUp(el: HTMLElement) {
  const text = el.textContent ?? "";
  const m = /^([\d,]+(?:\.\d+)?)(.*)$/.exec(text);
  const target = m ? Number(m[1]!.replace(/,/g, "")) : 0;
  if (!m || !target) return;
  const decimals = (m[1]!.split(".")[1] ?? "").length;
  const t0 = performance.now();
  const step = (now: number) => {
    const p = Math.min(1, (now - t0) / 1100);
    const v = target * (1 - (1 - p) ** 3);
    el.textContent = p < 1 ? v.toLocaleString("en-US", { minimumFractionDigits: decimals, maximumFractionDigits: decimals }) + m[2] : text;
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

// Tab lists drawn by the build (the jobs): one panel shows at a time; arrow keys move between tabs.
for (const list of document.querySelectorAll<HTMLElement>("[data-tabs]")) {
  const tabs = [...list.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
  const select = (tab: HTMLButtonElement, focus = false) => {
    for (const t of tabs) {
      const on = t === tab;
      t.setAttribute("aria-selected", String(on));
      t.tabIndex = on ? 0 : -1;
      document.getElementById(t.getAttribute("aria-controls")!)?.classList.toggle("off", !on);
    }
    if (focus) tab.focus();
  };
  for (const t of tabs) t.addEventListener("click", () => select(t));
  list.addEventListener("keydown", (e) => {
    const i = tabs.indexOf(document.activeElement as HTMLButtonElement);
    const d = e.key === "ArrowDown" || e.key === "ArrowRight" ? 1 : e.key === "ArrowUp" || e.key === "ArrowLeft" ? -1 : 0;
    if (i < 0 || !d) return;
    e.preventDefault();
    select(tabs[(i + d + tabs.length) % tabs.length]!, true);
  });
}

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
