// Shared by the figures: a small element builder, a timing format, a highlighter for one line of
// pandas, a segmented control, a status line, a one-at-a-time runner, and the hero's handoff.

type Child = Node | string | number | null | undefined | false;
type Attrs = Record<string, string | number | boolean | null | undefined | ((e: Event) => void)>;

export function h<K extends keyof HTMLElementTagNameMap>(tag: K, attrs: Attrs = {}, ...children: Child[]): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === null || v === undefined || v === false) continue;
    if (typeof v === "function") el.addEventListener(k.replace(/^on/, ""), v);
    else if (k === "class") el.className = String(v);
    else if (k === "html") el.innerHTML = String(v);
    else el.setAttribute(k, v === true ? "" : String(v));
  }
  for (const c of children) if (c !== null && c !== undefined && c !== false) el.append(c instanceof Node ? c : String(c));
  return el;
}

const svgNS = "http://www.w3.org/2000/svg";
export function s<K extends keyof SVGElementTagNameMap>(tag: K, attrs: Record<string, string | number> = {}, ...children: (Node | string)[]): SVGElementTagNameMap[K] {
  const el = document.createElementNS(svgNS, tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, String(v));
  for (const c of children) el.append(c);
  return el;
}

// Browsers coarsen their clocks: to 5 to 20 µs on a cross-origin-isolated page (this site sends the
// headers for it), to 100 µs otherwise. A reading below one tick is reported as such, not as a number.
const tick = typeof crossOriginIsolated !== "undefined" && !crossOriginIsolated ? 0.1 : 0.02;
export function ms(x: number) {
  if (x < tick) return `under ${tick >= 0.1 ? "0.1 ms" : "20 µs"}`;
  // Rounded before the unit is chosen, so 0.9996 reads 1.0 ms, not 1000 µs.
  const us = Math.round(x * 1000);
  if (us < 1000) return `${us} µs`;
  return x < 9.95 ? `${x.toFixed(1)} ms` : `${Math.round(x)} ms`;
}

/**
 * FrankenPandas' plot SVGs keep tick labels inside a fixed left margin, which a long number can
 * overrun. This widens the drawing's view to the left so every label shows, and lets it scale.
 */
let plots = 0;
export function fitPlot(svg: SVGSVGElement | null, label: string) {
  if (!svg) return;
  const [, , w, hgt] = (svg.getAttribute("viewBox") ?? "0 0 640 400").split(/\s+/).map(Number);
  svg.setAttribute("viewBox", `-46 0 ${w! + 46} ${hgt}`);
  svg.removeAttribute("width");
  svg.removeAttribute("height");
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", label);
  // The first series' bars, filled with the page's lime-to-sky gradient (each plot its own, so
  // two plots on one page never share an id).
  const id = `fp-grad-${++plots}`;
  svg.insertAdjacentHTML("afterbegin", `<defs><linearGradient id="${id}" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#c6f75a"/><stop offset="1" stop-color="#6cc8ff"/></linearGradient></defs>`);
  for (const r of svg.querySelectorAll('rect[fill="#4e79a7"][width]:not([width="10"])')) r.setAttribute("fill", `url(#${id})`);
}

// A line the API map hands to the playground. Kept until the playground takes it, since the
// playground mounts only when it nears the viewport.
let handoff: string | null = null;
export function handToPlayground(code: string) {
  handoff = code;
  document.dispatchEvent(new CustomEvent("fp:play"));
}
export function takeHandoff() {
  const code = handoff;
  handoff = null;
  return code;
}

/** Tables the reader brought (a CSV dropped on the data lab), by name, as CSV text. The playground
 * can use them too; "fp:tables" announces a change. They never leave the tab. */
export const userTables = new Map<string, string>();

/** One line of pandas, highlighted: strings, numbers, keywords, keyword arguments, method names. */
export function highlight(code: string): string {
  const esc = (x: string) => x.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
  const re = /("(?:[^"\\]|\\.)*"?|'(?:[^'\\]|\\.)*'?)|(\b\d+(?:\.\d+)?\b)|(\b(?:True|False|None)\b)|(\.)([A-Za-z_]\w*)|([A-Za-z_]\w*)(?=\s*=(?!=))|([A-Za-z_]\w*)|([^\w\s"'])/g;
  let out = "";
  let last = 0;
  for (const m of code.matchAll(re)) {
    out += esc(code.slice(last, m.index));
    last = m.index! + m[0].length;
    if (m[1]) out += `<span class="s">${esc(m[1])}</span>`;
    else if (m[2]) out += `<span class="nu">${m[2]}</span>`;
    else if (m[3]) out += `<span class="k">${m[3]}</span>`;
    else if (m[4]) out += `<span class="p">.</span><span class="m">${esc(m[5]!)}</span>`;
    else if (m[6]) out += `<span class="kw">${esc(m[6])}</span>`;
    else if (m[7]) out += `<span class="v">${esc(m[7])}</span>`;
    else out += `<span class="p">${esc(m[8]!)}</span>`;
  }
  return out + esc(code.slice(last));
}

/** A segmented control (radio group with arrow-key movement). */
export function segmented<T extends string>(label: string, options: { value: T; label: string }[], value: T, onChange: (v: T) => void) {
  const group = h("div", { class: "seg", role: "radiogroup", "aria-label": label });
  const buttons = options.map((o) =>
    h("button", { type: "button", role: "radio", "aria-checked": String(o.value === value), tabindex: o.value === value ? 0 : -1, onclick: () => pick(o.value) }, o.label),
  );
  function pick(v: T, focus = false) {
    buttons.forEach((b, i) => {
      const on = options[i]!.value === v;
      b.setAttribute("aria-checked", String(on));
      b.tabIndex = on ? 0 : -1;
      if (on && focus) b.focus();
    });
    onChange(v);
  }
  group.addEventListener("keydown", (e) => {
    const i = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (i < 0) return;
    const d = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!d) return;
    e.preventDefault();
    pick(options[(i + d + options.length) % options.length]!.value, true);
  });
  group.append(...buttons);
  return group;
}

/** A status line for anything that waits on an engine. */
export function status(el: HTMLElement, text: string, kind: "wait" | "ok" | "err" | "" = "") {
  el.textContent = text;
  el.dataset.kind = kind;
}

/**
 * Runs `f`, keeping at most one call in flight; a call made meanwhile replaces any queued one, so
 * the last request always runs and replies arrive in order. `f` reports its own errors; one it
 * lets through is logged here rather than left as an unhandled rejection.
 */
export function latest<A extends unknown[]>(f: (...a: A) => Promise<void>) {
  let running = false;
  let queued: A | null = null;
  const run = async (...a: A): Promise<void> => {
    if (running) {
      queued = a;
      return;
    }
    running = true;
    try {
      await f(...a);
    } catch (e) {
      console.error(e);
    } finally {
      running = false;
      if (queued) {
        const next = queued;
        queued = null;
        void run(...next);
      }
    }
  };
  return run;
}
