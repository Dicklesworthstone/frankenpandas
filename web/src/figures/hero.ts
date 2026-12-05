// The map of pandas' API in the hero. The build drew one tile per public pandas name (diagrams.ts);
// this names a tile under the pointer, looks names up, lights the matches, and for a method the
// playground runs, offers an example line there.
import { callInWorker } from "../client/engine";
import { playExamples } from "../samples";
import { h, handToPlayground, ms } from "./lib";

declare const FP_API: string;
declare const FP_API_DATE: string;
declare const FP_PANDAS: string;

type Member = [name: string, status: "l" | "p" | "a" | "n", tests: number, first: number];
interface Api {
  map: { pitch: number; tile: number; cols: number };
  tests: string[];
  surfaces: { name: string; x: number; y: number; members: Member[] }[];
}
interface Entry {
  surface: string;
  name: string;
  full: string;
  status: Member[1];
  tests: number;
  first: number;
  x: number;
  y: number;
}

const repo = "https://github.com/Dicklesworthstone/frankenpandas/blob/main/";
const prefix = (s: string) => (s === "pandas_top_level" ? "pd" : s);
const said = { l: "checked against live pandas", p: "checked by conformance packets", a: "in FrankenPandas' API", n: "not in the API yet" } as const;

export default async function hero(el: HTMLElement) {
  const data: Api = await fetch(FP_API).then((r) => {
    if (!r.ok) throw Error(`could not fetch the API map (${r.status})`);
    return r.json();
  });
  const { pitch, tile, cols } = data.map;
  const root = el.closest(".hero") ?? document;
  const svg = el.querySelector<SVGSVGElement>("svg.api-map")!;
  const hi = svg.querySelector<SVGGElement>("[data-hi]")!;
  const tip = el.querySelector<HTMLElement>("[data-tip]")!;
  const input = root.querySelector<HTMLInputElement>("[data-look]")!;
  const found = root.querySelector<HTMLElement>("[data-found]")!;
  const tries = [...root.querySelectorAll<HTMLButtonElement>("[data-q]")];

  const entries: Entry[] = data.surfaces.flatMap((s) =>
    s.members.map(([name, status, tests, first], j) => ({
      surface: s.name,
      name,
      full: `${prefix(s.name)}.${name}`,
      status,
      tests,
      first,
      x: s.x + (j % cols) * pitch,
      y: s.y + Math.floor(j / cols) * pitch,
    })),
  );
  const blocks = data.surfaces.map((s) => ({ s, rows: Math.ceil(s.members.length / cols), start: entries.findIndex((e) => e.surface === s.name) }));

  /** The entry under a point in the map's own coordinates. */
  function at(px: number, py: number): Entry | null {
    for (const b of blocks) {
      const c = Math.floor((px - b.s.x) / pitch);
      const r = Math.floor((py - b.s.y) / pitch);
      if (c < 0 || c >= cols || r < 0 || r >= b.rows) continue;
      const j = r * cols + c;
      return j < b.s.members.length ? entries[b.start + j]! : null;
    }
    return null;
  }
  function local(e: PointerEvent) {
    const m = svg.getScreenCTM();
    if (!m) return null;
    const p = new DOMPoint(e.clientX, e.clientY).matrixTransform(m.inverse());
    return at(p.x, p.y);
  }

  const NS = "http://www.w3.org/2000/svg";
  const mark = (e: Entry, cls: string) => {
    const r = document.createElementNS(NS, "rect");
    r.setAttribute("x", String(e.x - 1.5));
    r.setAttribute("y", String(e.y - 1.5));
    r.setAttribute("width", String(tile + 3));
    r.setAttribute("height", String(tile + 3));
    r.setAttribute("rx", "2.5");
    r.setAttribute("class", `${cls} s-${e.status}`);
    return r;
  };
  let hits: Entry[] = [];
  let picked: Entry | null = null;
  function drawMarks(hover: Entry | null = null) {
    hi.replaceChildren(...hits.map((e) => mark(e, "hit")), ...(picked ? [mark(picked, "pick")] : []), ...(hover && hover !== picked ? [mark(hover, "hover")] : []));
    svg.classList.toggle("searching", hits.length > 0);
  }

  /* Hover: a tooltip naming the tile. */
  const stage = tip.parentElement!;
  function showTip(e: Entry | null) {
    drawMarks(e);
    if (!e) {
      tip.hidden = true;
      return;
    }
    tip.replaceChildren(h("b", {}, e.full), h("span", { class: `st s-${e.status}` }, said[e.status]));
    tip.hidden = false;
    // Place it above the tile, kept inside the stage.
    const m = svg.getScreenCTM()!;
    const p = new DOMPoint(e.x + tile / 2, e.y).matrixTransform(m);
    const box = stage.getBoundingClientRect();
    const w = tip.offsetWidth;
    tip.style.left = `${Math.min(Math.max(p.x - box.left - w / 2, 0), box.width - w)}px`;
    tip.style.top = `${p.y - box.top - tip.offsetHeight - 10}px`;
  }
  svg.addEventListener("pointermove", (ev) => {
    if (ev.pointerType === "touch") return;
    showTip(local(ev));
  });
  svg.addEventListener("pointerleave", () => showTip(null));
  svg.addEventListener("click", (ev) => {
    const e = local(ev);
    if (e) select(e, false);
  });

  /* Details for one name. */
  function detail(e: Entry) {
    const test = e.first >= 0 ? data.tests[e.first]! : "";
    const [file, fn] = test.includes("::") ? test.split("::") : ["", test];
    const count = e.status === "l" ? `${e.tests} test${e.tests === 1 ? "" : "s"}` : e.status === "p" ? `${e.tests} packet${e.tests === 1 ? "" : "s"}` : "";
    const example = playExamples.find((x) => new RegExp(`\\.${e.name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\(`).test(x.code) || x.code.includes(`.${e.name}.`));
    return h(
      "div",
      { class: "pick-detail" },
      h("p", { class: "pd-name" }, h("code", {}, e.full), h("span", { class: `st s-${e.status}` }, said[e.status])),
      test
        ? h(
            "p",
            { class: "pd-test" },
            `${count}${e.tests > 1 ? ", the first:" : ":"} `,
            file ? h("a", { href: repo + file }, h("code", {}, fn!)) : h("code", {}, fn!),
          )
        : h("p", { class: "pd-test" }, e.status === "a" ? "Part of FrankenPandas' API, with the same name as in pandas." : "Not in FrankenPandas' API yet."),
      example ? h("a", { class: "pd-run", href: "#write", onclick: () => handToPlayground(example.code) }, `Run “${example.label}” in the playground ↓`) : "",
    );
  }
  // The match list from the last lookup, kept under the details when one of its names is chosen.
  let list: Node[] = [];
  function select(e: Entry, fromSearch: boolean) {
    picked = e;
    if (!fromSearch) {
      hits = [];
      list = [];
    }
    drawMarks();
    found.replaceChildren(detail(e), ...list);
  }

  /* Lookup. */
  function search(q: string) {
    // "DataFrame.merge()" and "merge(" find the same thing as "merge".
    const t = q.trim().toLowerCase().replace(/\(\)?$/, "");
    picked = null;
    list = [];
    if (!t) {
      hits = [];
      drawMarks();
      found.replaceChildren(h("p", { class: "muted" }, `${entries.length.toLocaleString("en-US")} public names in pandas ${FP_PANDAS}, from the project's coverage ledger (${FP_API_DATE}). Point at a tile, or type a name.`));
      return;
    }
    const score = (e: Entry) => {
      const n = e.name.toLowerCase();
      const f = e.full.toLowerCase();
      return n === t || f === t ? 0 : f.endsWith(`.${t}`) ? 1 : n.startsWith(t) ? 2 : f.includes(t) ? 3 : 9;
    };
    hits = entries
      .map((e) => [e, score(e)] as const)
      .filter(([, s]) => s < 9)
      .sort((a, b) => a[1] - b[1] || a[0].full.length - b[0].full.length)
      .map(([e]) => e);
    drawMarks();
    if (!hits.length) {
      found.replaceChildren(h("p", { class: "muted" }, `No public pandas name contains “${q.trim()}”.`));
      return;
    }
    list = [
      h(
        "ul",
        { class: "hits", "aria-label": "Matches" },
        ...hits.slice(0, 6).map((e) => h("li", {}, h("button", { type: "button", class: `hit-b s-${e.status}`, onclick: () => select(e, true) }, h("i", { "aria-hidden": "true" }), e.full))),
      ),
    ];
    if (hits.length > 6) list.push(h("p", { class: "muted" }, `and ${hits.length - 6} more, lit on the map`));
    select(hits[0]!, true);
  }
  // Once the page is idle, the engine builds a million rows and groups them, in a worker, and the
  // hero says how long that took in this tab.
  const live = root.querySelector<HTMLElement>("[data-live]");
  if (live) {
    const rows = innerWidth < 700 ? 500_000 : 1_000_000;
    const go = () =>
      callInWorker<{ build_ms: number; steps: { ms: number }[] }>("core", { op: "scale", rows, steps: 1 })
        .then((r) => {
          if (!r.ok || !r.data.steps[0]) return;
          live.querySelector("[data-live-text]")!.textContent = `Just now, in this tab: ${rows.toLocaleString("en-US")} rows built in ${ms(r.data.build_ms)} and grouped in ${ms(r.data.steps[0].ms)}.`;
          live.hidden = false;
        })
        .catch(() => {});
    if ("requestIdleCallback" in window) requestIdleCallback(go, { timeout: 4000 });
    else setTimeout(go, 1500);
  }

  input.disabled = false;
  for (const b of tries) b.disabled = false;
  input.addEventListener("input", () => search(input.value));
  for (const b of tries) {
    b.addEventListener("click", () => {
      input.value = b.dataset.q!;
      search(input.value);
    });
  }
  el.classList.add("ready");
}
