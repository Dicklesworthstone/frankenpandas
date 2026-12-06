// The playground: one editable line of pandas, split into calls by _parse.ts and run by the engine
// (engine/src/run.rs), with the type each call returns and the result as pandas would print it.
import { call } from "../client/engine";
import { playExamples, tables } from "../samples";
import { parse, ParseError, type Parsed, type Value } from "./_parse";
import { tableHtml, type Out } from "./_table";
import { fitPlot, h, highlight, latest, ms, status, takeHandoff, userTables } from "./lib";

interface Reply {
  /** The calls that ran; on an error, the last is the one that raised, with `to: null`. */
  trace?: { m: string; from: string; to: string | null }[];
}

/** The page's tables, then any the reader brought (which take a name the page does not use). */
const names = () => [...Object.keys(tables), ...userTables.keys()];
const methodLabel = (m: string) => (m === "__getitem__" ? "[ ]" : m === "__call__" ? "( )" : m);
const helpText = () =>
  `Enter runs the line. The tables are named penguins, lanes, df and regions${userTables.size ? `, and ${[...userTables.keys()].join(", ")} holds your file` : ""}.`;

/** The tables a line names (the one it starts from, and any passed as an argument), and no others. */
function used(p: Parsed): Record<string, string> {
  const found = new Set([p.start]);
  const visit = (v: Value) => {
    if (Array.isArray(v)) v.forEach(visit);
    else if (v && typeof v === "object") {
      if (typeof v.$name === "string") found.add(v.$name);
      else Object.values(v).forEach(visit);
    }
  };
  for (const s of p.steps) [...s.a, ...Object.values(s.k)].forEach(visit);
  return Object.fromEntries(
    [...found].flatMap((t) => (t in tables ? [[t, tables[t as keyof typeof tables]]] : userTables.has(t) ? [[t, userTables.get(t)!]] : [])),
  );
}

export default function play(el: HTMLElement) {
  // A line handed over from the API map ("Run an example") before this mounted.
  const first = takeHandoff() ?? playExamples[0]!.code;
  const input = h("textarea", { class: "ed-in", spellcheck: "false", autocapitalize: "off", autocomplete: "off", rows: 1, "aria-label": "A line of pandas to run", "aria-describedby": "play-help" }) as HTMLTextAreaElement;
  input.value = first;
  const shade = h("pre", { class: "ed-hl", "aria-hidden": "true" });
  const runBtn = h("button", { type: "button", class: "btn go sm run" }, "Run");
  const editor = h("div", { class: "editor" }, h("span", { class: "prompt" }, ">>>"), h("div", { class: "ed" }, shade, input), runBtn);
  const help = h("p", { class: "help", id: "play-help" }, helpText());
  document.addEventListener("fp:tables", () => (help.textContent = helpText()));
  const chips = h("div", { class: "chips", role: "group", "aria-label": "Example lines" });
  for (const e of playExamples) chips.append(h("button", { type: "button", class: "chip", onclick: () => load(e.code) }, e.label));

  const trace = h("ol", { class: "trace", "aria-label": "Calls, and the type each returned" });
  // The status line below announces each run; the output itself is not a live region.
  const out = h("div", { class: "play-out" });
  const line = h("p", { class: "status", role: "status" });

  // The input tables, for reference: the first rows of each, loaded when the reader opens the list.
  const data = h("details", { class: "data" }, h("summary", {}, "Show the input tables"));
  let shown = false;
  data.addEventListener("toggle", async () => {
    if (!data.open || shown) return;
    shown = true;
    // The page's own tables; a reader's file is already on show in the data lab.
    for (const name of Object.keys(tables)) {
      const t = tables[name as keyof typeof tables];
      const reply = await call<Out & { ok: boolean }>("core", { op: "run", tables: { [name]: t }, start: name, steps: [] }).catch(() => null);
      if (reply?.ok) data.append(h("div", { class: "data-t" }, h("p", { class: "data-name" }, h("code", {}, name)), h("div", { html: tableHtml(reply.data, { caption: name, label: `Input table ${name}`, maxRows: 8 }) })));
    }
  });

  el.append(editor, help, chips, h("div", { class: "play-res" }, trace, line, out), data);

  const paint = () => {
    shade.innerHTML = highlight(input.value) + "\n";
    input.style.height = "auto";
    input.style.height = `${input.scrollHeight}px`;
  };
  input.addEventListener("input", paint);
  input.addEventListener("keydown", (e) => {
    // Enter that confirms an input method's composition is not a request to run.
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void run();
    }
  });
  runBtn.addEventListener("click", () => void run());
  document.addEventListener("fp:play", () => {
    const code = takeHandoff();
    if (code) load(code);
  });

  function load(code: string) {
    input.value = code;
    paint();
    void run();
  }

  const run = latest(async () => {
    const src = input.value;
    trace.replaceChildren();
    if (!src.trim()) {
      out.replaceChildren();
      status(line, "Type a line of pandas first, such as df.head().", "err");
      return;
    }
    let parsed;
    try {
      parsed = parse(src, names());
    } catch (e) {
      if (!(e instanceof ParseError)) {
        out.replaceChildren();
        status(line, `The page could not read this line: ${e instanceof Error ? e.message : e}`, "err");
        return;
      }
      // The line of the text that holds the problem, with a caret under it.
      const from = src.lastIndexOf("\n", e.at - 1) + 1;
      const to = src.indexOf("\n", e.at);
      const text = src.slice(from, to < 0 ? src.length : to).replaceAll("\t", " ");
      out.replaceChildren(
        h("div", { class: "out-error" }, e.message),
        h("pre", { class: "caret", tabindex: 0, role: "region", "aria-label": "The line, marked where reading stopped" }, `${text}\n${" ".repeat(Math.max(0, e.at - from))}^`),
      );
      status(line, "The page could not read this line; nothing was sent to the engine.", "err");
      return;
    }
    status(line, "Running…", "wait");
    el.classList.add("busy");
    try {
      const given = used(parsed);
      // A reader's file can be large: it waits in the worker for long requests, not ahead of the
      // other figures' requests.
      const large = Object.keys(given).some((t) => userTables.has(t));
      const reply = await call<Out & Reply & { ok: boolean; error?: string }>("core", { op: "run", large, tables: given, ...parsed }, { long: large });
      trace.replaceChildren(
        h("li", { class: "t-start" }, h("code", {}, parsed.start), h("span", {}, "DataFrame")),
        ...(reply.data.trace ?? []).map((t) =>
          h("li", t.to ? {} : { class: "t-err" }, h("code", {}, methodLabel(t.m)), h("span", {}, t.to ?? "raised")),
        ),
      );
      if (reply.ok) {
        out.innerHTML = tableHtml(reply.data, { label: "Playground output" });
        fitPlot(out.querySelector("svg"), "A plot drawn by FrankenPandas");
        status(line, `${parsed.steps.length} call${parsed.steps.length === 1 ? "" : "s"} in ${ms(reply.ms)}, in this tab.`, "ok");
      } else {
        const error = reply.error ?? "error";
        out.innerHTML = tableHtml({ kind: "error", text: error });
        // The page's own limits (what it wires, sizes, an unfinished line) read differently from
        // an error FrankenPandas raised.
        const page = /this page|this demo|\bhere\b|the line (ends on|already has)/.test(error);
        status(line, page ? "This page does not run that line as written; the message below says why." : `FrankenPandas raised an error after ${ms(reply.ms)}.`, "err");
      }
    } catch (e) {
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    } finally {
      el.classList.remove("busy");
    }
  });

  paint();
  void run();
}
