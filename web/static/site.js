// Header progress bar and mark, the small menu, and copy buttons. Runs on every page.
const root = document.documentElement;
const bar = document.querySelector(".progress i");
const cells = [...document.querySelectorAll(".top .mark [data-cell]")];
let ticking = false;
function onScroll() {
  ticking = false;
  const max = root.scrollHeight - innerHeight;
  const p = max > 0 ? Math.min(1, Math.max(0, scrollY / max)) : 0;
  bar?.style.setProperty("--p", p.toFixed(4));
  // The mark's six cells fill in as the page is read; the last is the missing value.
  cells.forEach((c, i) => c.classList.toggle("on", p >= i / cells.length));
}
addEventListener("scroll", () => {
  if (!ticking) {
    ticking = true;
    requestAnimationFrame(onScroll);
  }
}, { passive: true });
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

document.addEventListener("click", async (e) => {
  const button = e.target.closest("[data-copy]");
  if (!button) return;
  const label = button.querySelector("span");
  try {
    await navigator.clipboard.writeText(button.dataset.copy);
    button.classList.add("done");
    if (label) label.textContent = "Copied";
  } catch {
    if (label) label.textContent = "Select and copy";
  }
  setTimeout(() => {
    button.classList.remove("done");
    if (label) label.textContent = "Copy";
  }, 1800);
});
