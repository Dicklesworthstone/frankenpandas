// Header progress bar and mark, the small menu, and copy buttons. Runs on every page.
const root = document.documentElement;
const bar = document.querySelector(".progress i");
const cells = [...document.querySelectorAll(".top .mark [data-cell]")];
// Where animations can follow the page's scroll (Chrome, Safari), the bar is a scroll-driven
// animation that the compositor runs (site.css, .progress.timed), and the mark reads the same
// progress from a scroll timeline, which the browser keeps without laying out the page. Elsewhere
// both come from scrollY, and reading it lays out the page first if anything in it has changed.
const timeline = bar && typeof ScrollTimeline === "function" && typeof CSSUnitValue === "function" && CSS.supports("animation-timeline: scroll(root)") ? new ScrollTimeline({ source: root }) : null;
if (timeline) bar.parentElement.classList.add("timed");
let ticking = false;
let drawn = "";
let lit = -1;
function onScroll() {
  ticking = false;
  let p;
  if (timeline) {
    // A percentage of the scroll range; none while the page cannot scroll. It can fall a rounding
    // error short of scrollY / range (2e-16 in Chrome, up to 1e-7 in Safari), which would leave a
    // cell off at the one scroll position where it turns on. The 2e-7 added is less than the step
    // between two device pixels of scroll on any page under 250,000 px.
    const t = timeline.currentTime;
    p = t ? Math.min(1, Math.max(0, t.value / 100 + 2e-7)) : 0;
  } else {
    const max = root.scrollHeight - innerHeight;
    p = max > 0 ? Math.min(1, Math.max(0, scrollY / max)) : 0;
    const v = p.toFixed(4);
    if (v !== drawn) bar?.style.setProperty("--p", (drawn = v));
  }
  // The mark's six cells fill in as the page is read; the last is the missing value. Cell i is on
  // from p = i/6, and the cells are touched only when the number lit changes.
  let n = 0;
  while (n < cells.length && p >= n / cells.length) n++;
  if (n === lit) return;
  lit = n;
  cells.forEach((c, i) => c.classList.toggle("on", i < n));
}
const schedule = () => {
  if (!ticking) {
    ticking = true;
    requestAnimationFrame(onScroll);
  }
};
addEventListener("scroll", schedule, { passive: true });
// The page's length and the window's size change the scroll range without a scroll: a figure or a
// reader's file grows the page, a window is resized. The timeline's bar follows by itself; the mark
// (and the bar where it is set from here) is brought along.
addEventListener("resize", schedule, { passive: true });
new ResizeObserver(schedule).observe(root);
onScroll();

// The menu closes after a choice, on Escape, and on a click elsewhere.
const menu = document.querySelector(".menu");
if (menu) {
  menu.addEventListener("click", (e) => {
    if (e.target.closest("a")) menu.open = false;
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && menu.open) {
      menu.open = false;
      menu.querySelector("summary")?.focus();
    }
  });
  document.addEventListener("click", (e) => {
    if (menu.open && !menu.contains(e.target)) menu.open = false;
  });
}

// Copy buttons. Each button's aria-label names what it copies, so the outcome is also announced
// through one shared status region; each button has its own timer for putting its label back.
const said = Object.assign(document.createElement("p"), { className: "sr" });
said.setAttribute("role", "status");
document.body.append(said);
const timers = new WeakMap();
document.addEventListener("click", async (e) => {
  const button = e.target.closest("[data-copy]");
  if (!button) return;
  const label = button.querySelector("span");
  let ok = true;
  try {
    await navigator.clipboard.writeText(button.dataset.copy);
  } catch {
    ok = false;
  }
  button.classList.toggle("done", ok);
  if (label) label.textContent = ok ? "Copied" : "Select and copy";
  said.textContent = ok ? "Copied to the clipboard." : "The browser blocked copying; select the text and copy it.";
  clearTimeout(timers.get(button));
  timers.set(button, setTimeout(() => {
    button.classList.remove("done");
    if (label) label.textContent = "Copy";
    said.textContent = "";
  }, 1800));
});
