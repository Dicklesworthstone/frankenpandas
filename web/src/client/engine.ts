// The two engines (engine/build.sh): `core` runs the playground (SVG plots included), alignment,
// missing values, packet replay and runtime decisions; `io` adds every file format, and is fetched
// only when the formats figure asks for it. Each is compiled once, on the page; each request gets a
// fresh instance, in a Web Worker (worker.ts), so the page keeps scrolling while the engine runs.
import { runCommand, type Run } from "./wasi";

declare const FP_ENGINES: Record<Engine, { url: string; bytes: number; compressed: number }>;

export type Engine = "core" | "io";
export const engines = FP_ENGINES;

const modules = new Map<Engine, Promise<WebAssembly.Module>>();

export function load(name: Engine): Promise<WebAssembly.Module> {
  let m = modules.get(name);
  if (!m) {
    const url = engines[name].url;
    m = (async () => {
      const response = await fetch(url);
      if (!response.ok) throw Error(`could not fetch the engine (${response.status})`);
      if (WebAssembly.compileStreaming && response.headers.get("content-type")?.startsWith("application/wasm")) {
        return WebAssembly.compileStreaming(response);
      }
      return WebAssembly.compile(await response.arrayBuffer());
    })();
    m.catch(() => modules.delete(name));
    modules.set(name, m);
  }
  return m;
}

export const loaded = (name: Engine) => modules.has(name);

export interface Reply<T = Record<string, unknown>> {
  ok: boolean;
  error?: string;
  /** Time inside the engine's `_start`, in milliseconds: parse, compute, serialize. */
  ms: number;
  data: T;
}

/**
 * One request through a fresh instance of `name`, run in a worker. `long` is for a request that can
 * take seconds (a million rows, a reader's own file): those wait in their own worker, so a figure
 * that comes into view never waits behind one. Rejects only when the engine itself fails.
 */
export async function call<T = Record<string, unknown>>(name: Engine, request: Record<string, unknown>, { long = false } = {}): Promise<Reply<T>> {
  const queue = long ? longQueue : shortQueue;
  // The worker starts while the engine downloads, the first time.
  queue.start();
  const module = await load(name);
  const run = await queue.run(module, JSON.stringify(request));
  if (run.code !== 0 || !run.stdout.trim()) {
    throw Error(run.stderr.trim() || `the engine exited with code ${run.code}`);
  }
  const data = JSON.parse(run.stdout) as T & { ok: boolean; error?: string };
  return { ok: data.ok, error: data.error, ms: run.ms, data };
}

declare const FP_WORKER: string;
type Answer = { run?: Run; error?: string; lost?: boolean };

/**
 * One worker and the requests sent to it, each matched to its answer by id. (A figure that must
 * show only its latest answer waits for each before sending the next; see `latest` in lib.ts.) If
 * the worker cannot start, `onPage` decides what happens: the requests run on the page instead
 * (where every short request ran before workers), or they fail with the worker's error.
 */
function workerQueue(onPage: boolean) {
  let worker: Worker | null = null;
  let failed = false;
  let nextId = 0;
  const waiting = new Map<number, (a: Answer) => void>();
  function start() {
    if (worker || failed) return;
    try {
      worker = new Worker(FP_WORKER, { type: "module" });
    } catch (e) {
      if (!onPage) throw e;
      failed = true;
      return;
    }
    worker.addEventListener("message", (e: MessageEvent<{ id: number } & Answer>) => {
      waiting.get(e.data.id)?.(e.data);
      waiting.delete(e.data.id);
    });
    // A worker that cannot start (or dies) answers everything waiting with its error.
    worker.addEventListener("error", (e) => {
      for (const resolve of waiting.values()) resolve({ error: e.message || "the engine's worker could not start", lost: true });
      waiting.clear();
      worker = null;
      if (onPage) failed = true;
    });
  }
  async function run(module: WebAssembly.Module, stdin: string): Promise<Run> {
    start();
    const w = worker;
    if (!w) return runCommand(module, stdin);
    const id = nextId++;
    const answer = await new Promise<Answer>((resolve) => {
      waiting.set(id, resolve);
      w.postMessage({ id, module, stdin });
    });
    if (answer.run) return answer.run;
    if (answer.lost && onPage) return runCommand(module, stdin);
    throw Error(answer.error ?? "the engine's worker failed");
  }
  return { start, run };
}
const shortQueue = workerQueue(true);
const longQueue = workerQueue(false);

export const kb = (bytes: number) => (bytes >= 1e6 ? `${(bytes / 1e6).toFixed(1)} MB` : `${Math.round(bytes / 1e3)} KB`);
