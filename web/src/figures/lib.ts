// Shared by the figures: a small element builder, a timing format, a highlighter for one line of
// pandas, a segmented control, a status line, a one-at-a-time runner, and the hero's handoff. The
// markup helpers (esc, segmentedHtml, statusHtml, fitPlot) are plain string functions, so the build
// can draw a figure's first state with the same code the figure draws it with.

/** Text for markup built as a string, attribute values included. */
export const esc = (s: string) => s.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");

/**
 * A build-drawn figure's controls are inert until its script has wired them, so nothing on the page
 * offers a press that does nothing; this hands them to the reader.
 */
export function wake(el: HTMLElement) {
  for (const x of el.querySelectorAll("[inert]")) x.removeAttribute("inert");
}

/** The figure's part `sel`, which the build drew. */
export function part<T extends Element = HTMLElement>(el: HTMLElement, sel: string): T {
  const x = el.querySelector<T>(sel);
  if (!x) throw Error(`the figure is missing ${sel}`);
  return x;
}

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
 * `id` names the plot's gradient; each plot has its own, so two plots on one page never share one
 * (the build passes its own, which the figures' count never reaches).
 */
let plots = 0;
export function fitPlot(svg: string, label: string, id = `fp-grad-${++plots}`) {
  return (
    svg
      .replace(/<svg\b[^>]*>/, (open) => {
        const [, , w = 640, hgt = 400] = (/\sviewBox="([^"]*)"/.exec(open)?.[1] ?? "0 0 640 400").split(/\s+/).map(Number);
        const rest = open.slice(4, -1).replace(/\s(?:width|height|viewBox|role|aria-label)="[^"]*"/g, "");
        return `<svg${rest} viewBox="-46 0 ${w + 46} ${hgt}" role="img" aria-label="${esc(label)}"><defs><linearGradient id="${id}" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#c6f75a"/><stop offset="1" stop-color="#6cc8ff"/></linearGradient></defs>`;
      })
      // The first series' bars, filled with the page's lime-to-sky gradient; the legend's swatch
      // (10 wide) keeps its colour.
      .replace(/<rect\b[^>]*>/g, (r) => (/\sfill="#4e79a7"/.test(r) && /\swidth="/.test(r) && !/\swidth="10"/.test(r) ? r.replace(/\sfill="#4e79a7"/, ` fill="url(#${id})"`) : r))
  );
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

/** A segmented control's markup: a radio group, with arrow-key movement once `adoptSegmented` has
 * wired it. `cls` adds classes; `inert` leaves it inert until the figure wakes. */
export function segmentedHtml(label: string, options: { value: string; label: string }[], value: string, o: { cls?: string; inert?: boolean } = {}) {
  const buttons = options.map((x) => `<button type="button" role="radio" aria-checked="${x.value === value}" tabindex="${x.value === value ? 0 : -1}" data-v="${esc(x.value)}">${esc(x.label)}</button>`);
  return `<div class="seg${o.cls ? ` ${o.cls}` : ""}" role="radiogroup" aria-label="${esc(label)}"${o.inert ? " inert" : ""}>${buttons.join("")}</div>`;
}

/** Makes a segmented control drawn by `segmentedHtml` (by the build, say) work. */
export function adoptSegmented<T extends string>(group: HTMLElement, onChange: (v: T) => void) {
  const buttons = [...group.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
  function pick(v: T, focus = false) {
    for (const b of buttons) {
      const on = b.dataset.v === v;
      b.setAttribute("aria-checked", String(on));
      b.tabIndex = on ? 0 : -1;
      if (on && focus) b.focus();
    }
    onChange(v);
  }
  for (const b of buttons) b.addEventListener("click", () => pick(b.dataset.v as T));
  group.addEventListener("keydown", (e) => {
    const i = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (i < 0) return;
    const d = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!d) return;
    e.preventDefault();
    pick(buttons[(i + d + buttons.length) % buttons.length]!.dataset.v as T, true);
  });
  return group;
}

/**
 * The widest a timing from `ms` reads for a run under a second ("999 ms"; every reading from 20 µs
 * up has at most as many characters) and under ten seconds ("9999 ms"). The status lines are set in
 * a monospace font, so a line written with one of these wraps at least as soon as the real one.
 */
export const ROOM_MS = ms(999);
export const ROOM_S = ms(9999);

/**
 * A status line's markup. `room` is the line its first answer will write, with the timing at its
 * widest (ROOM_MS or ROOM_S): it sits under the line, invisible (home.css, [data-room]), so the line
 * has that answer's height from the first paint and the answer moves nothing.
 */
export const statusHtml = (room = "", cls = "status") => `<p class="${cls}" role="status"${room ? ` data-room="${esc(room)}"` : ""}></p>`;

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
