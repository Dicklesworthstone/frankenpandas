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
