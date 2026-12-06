// The playground: one editable line of pandas, split into calls by _parse.ts and run by the engine
// (engine/src/run.rs), with the type each call returns and the result as pandas would print it.
// The build drew it with its first line answered (_lab.ts); this wires it, and asks the engine
// again for the timing.
import { call } from "../client/engine";
import { playExamples, tables } from "../samples";
import { playHelp, playLine, playOutHtml, playRequest, tableNames, traceHtml, type PlayReply } from "./_lab";
import { parse, ParseError } from "./_parse";
import { tableHtml, type Out } from "./_table";
import { h, highlight, latest, ms, part, status, takeHandoff, userTables, wake } from "./lib";

export default function play(el: HTMLElement) {
  const input = part<HTMLTextAreaElement>(el, ".ed-in");
  const shade = part(el, ".ed-hl");
  const runBtn = part(el, ".editor .run");
  const help = part(el, ".help");
  const chips = part(el, ".chips");
  const trace = part(el, ".trace");
  const out = part(el, ".play-out");
  const line = part(el, ".play-res > .status");
  const data = part<HTMLDetailsElement>(el, "details.data");
  // The line whose answer is on show, with the reader's tables as they were: the build's, until
  // another is drawn. Running it again only updates the status line.
  let tablesSeen = 0;
  const key = (src: string) => `${tablesSeen}\u0000${src}`;
  let drawn = key(playExamples[0]!.code);
  // A line handed over from the API map or the lab ("Run an example") before this mounted.
  const handed = takeHandoff();
  if (handed !== null) input.value = handed;

  document.addEventListener("fp:tables", () => {
    tablesSeen++;
    help.textContent = playHelp(userTables);
  });
  chips.addEventListener("click", (e) => {
    const b = (e.target as Element).closest<HTMLElement>(".chip");
    if (b) load(playExamples[Number(b.dataset.i)]!.code);
  });

  // The input tables, for reference: the first rows of each, loaded when the reader opens the list.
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
    const fresh = key(src) === drawn;
    if (!fresh) trace.replaceChildren();
    if (!src.trim()) {
      out.replaceChildren();
      drawn = "";
      status(line, "Type a line of pandas first, such as df.head().", "err");
      return;
    }
    let parsed;
    try {
      parsed = parse(src, tableNames(userTables));
    } catch (e) {
      drawn = "";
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
    if (!fresh) el.classList.add("busy");
    try {
      // A reader's file can be large: it waits in the worker for long requests, not ahead of the
      // other figures' requests.
      const request = playRequest(parsed, userTables);
      const reply = await call<Out & PlayReply>("core", request, { long: request.large });
      if (!fresh) {
        trace.innerHTML = traceHtml(parsed.start, reply.data.trace);
        out.innerHTML = reply.ok ? playOutHtml(reply.data) : tableHtml({ kind: "error", text: reply.error ?? "error" });
      }
      drawn = key(src);
      if (reply.ok) {
        status(line, playLine(parsed.steps.length, ms(reply.ms)), "ok");
      } else {
        const error = reply.error ?? "error";
        // The page's own limits (what it wires, sizes, an unfinished line) read differently from
        // an error FrankenPandas raised.
        const page = /this page|this demo|\bhere\b|the line (ends on|already has)/.test(error);
        status(line, page ? "This page does not run that line as written; the message below says why." : `FrankenPandas raised an error after ${ms(reply.ms)}.`, "err");
      }
    } catch (e) {
      drawn = "";
      status(line, `The engine could not run: ${e instanceof Error ? e.message : e}`, "err");
    } finally {
      el.classList.remove("busy");
    }
  });

  paint();
  wake(el);
  void run();
}
