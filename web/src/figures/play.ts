// The playground: one editable line of pandas, split into calls by _parse.ts and run by the engine
// (engine/src/run.rs), with the type each call returns and the result as pandas would print it.
import { call } from "../client/engine";
import { playExamples, tables } from "../samples";
import { parse, ParseError } from "./_parse";
import { tableHtml, type Out } from "./_table";
import { h, highlight, latest, ms, status } from "./lib";

interface Reply {
  trace?: { m: string; from: string; to: string }[];
}

const names = Object.keys(tables);
const methodLabel = (m: string) => (m === "__getitem__" ? "[ ]" : m === "__call__" ? "( )" : m);

export default function play(el: HTMLElement) {
  const first = playExamples[0]!.code;
  const input = h("textarea", { class: "ed-in", spellcheck: "false", autocapitalize: "off", autocomplete: "off", rows: 1, "aria-label": "A line of pandas to run", "aria-describedby": "play-help" }) as HTMLTextAreaElement;
  input.value = first;
  const shade = h("pre", { class: "ed-hl", "aria-hidden": "true" });
  const runBtn = h("button", { type: "button", class: "btn go sm run" }, "Run");
  const editor = h("div", { class: "editor" }, h("span", { class: "prompt" }, ">>>"), h("div", { class: "ed" }, shade, input), runBtn);
  const help = h("p", { class: "help", id: "play-help" }, "Enter runs the line. The tables are named df and regions.");
  const chips = h("div", { class: "chips", role: "group", "aria-label": "Example lines" });
  for (const e of playExamples) chips.append(h("button", { type: "button", class: "chip", onclick: () => load(e.code) }, e.label));

  const trace = h("ol", { class: "trace", "aria-label": "Calls, and the type each returned" });
  const out = h("div", { class: "play-out", "aria-live": "polite" });
  const line = h("p", { class: "status", role: "status" });

  // The input tables, for reference.
  const data = h("details", { class: "data" }, h("summary", {}, "Show the input tables"));
  void (async () => {
    for (const name of names) {
      const reply = await call<Out & { ok: boolean }>("core", { op: "run", tables, start: name, steps: [] }).catch(() => null);
      if (reply?.ok) data.append(h("div", { class: "data-t" }, h("p", { class: "data-name" }, h("code", {}, name)), h("div", { html: tableHtml(reply.data, { caption: name, label: `Input table ${name}` }) })));
    }
  })();

  el.append(editor, help, chips, h("div", { class: "play-res" }, trace, line, out), data);

  const paint = () => {
    shade.innerHTML = highlight(input.value) + "\n";
    input.style.height = "auto";
    input.style.height = `${input.scrollHeight}px`;
  };
  input.addEventListener("input", paint);
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void run();
    }
  });
  runBtn.addEventListener("click", () => void run());
  document.addEventListener("fp:play", (e) => {
    const code = (e as CustomEvent<string>).detail;
    if (code) load(code);
  });

  function load(code: string) {
    input.value = code;
    paint();
    void run();
  }

  const run = latest(async () => {
    const src = input.value.trim();
    trace.replaceChildren();
    let parsed;
    try {
      parsed = parse(src, names);
    } catch (e) {
      if (e instanceof ParseError) {
        out.innerHTML = tableHtml({ kind: "error", text: `${e.message}\n${src}\n${" ".repeat(Math.max(0, e.at))}^` });
        status(line, "The page could not read this line; nothing was sent to the engine.", "err");
        return;
      }
      throw e;
    }
    status(line, "Running…", "wait");
    el.classList.add("busy");
    try {
      const reply = await call<Out & Reply & { ok: boolean; error?: string }>("core", { op: "run", tables, ...parsed });
      trace.replaceChildren(
        h("li", { class: "t-start" }, h("code", {}, parsed.start), h("span", {}, "DataFrame")),
        ...(reply.data.trace ?? parsed.steps.map((s) => ({ m: s.m, to: "" }))).map((t) => h("li", {}, h("code", {}, methodLabel(t.m)), t.to ? h("span", {}, t.to) : null)),
      );
      if (reply.ok) {
        out.innerHTML = tableHtml(reply.data, { label: "Playground output" });
        status(line, `${parsed.steps.length} call${parsed.steps.length === 1 ? "" : "s"} in ${ms(reply.ms)}, in this tab.`, "ok");
      } else {
        out.innerHTML = tableHtml({ kind: "error", text: reply.error ?? "error" });
        const notWired = /not wired|this page wires/.test(reply.error ?? "");
        status(line, notWired ? "This page does not wire that call; the message above lists what it does." : `FrankenPandas raised an error after ${ms(reply.ms)}.`, "err");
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
