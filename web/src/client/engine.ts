// The two engines (engine/build.sh): `core` runs the playground (SVG plots included), alignment,
// missing values, packet replay and runtime decisions; `io` adds every file format, and is fetched
// only when the formats figure asks for it. Each is compiled once; each request gets a fresh
// instance.
import { runCommand } from "./wasi";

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

/** One request through a fresh instance of `name`. Rejects only when the engine itself fails. */
export async function call<T = Record<string, unknown>>(name: Engine, request: Record<string, unknown>): Promise<Reply<T>> {
  const module = await load(name);
  const run = await runCommand(module, JSON.stringify(request));
  if (run.code !== 0 || !run.stdout.trim()) {
    throw Error(run.stderr.trim() || `the engine exited with code ${run.code}`);
  }
  const data = JSON.parse(run.stdout) as T & { ok: boolean; error?: string };
  return { ok: data.ok, error: data.error, ms: run.ms, data };
}

/**
 * Like `call`, but in a Web Worker, so a request that runs for seconds leaves the page responsive.
 * One worker serves every such request, one at a time.
 */
declare const FP_WORKER: string;
let worker: Worker | null = null;
let nextId = 0;
const waiting = new Map<number, { resolve: (r: { run?: Awaited<ReturnType<typeof runCommand>>; error?: string }) => void }>();
export async function callInWorker<T = Record<string, unknown>>(name: Engine, request: Record<string, unknown>): Promise<Reply<T>> {
  const module = await load(name);
  if (!worker) {
    worker = new Worker(FP_WORKER, { type: "module" });
    worker.addEventListener("message", (e: MessageEvent<{ id: number; run?: Awaited<ReturnType<typeof runCommand>>; error?: string }>) => {
      waiting.get(e.data.id)?.resolve(e.data);
      waiting.delete(e.data.id);
    });
    // A worker that cannot start (or dies) answers everything waiting with its error.
    worker.addEventListener("error", (e) => {
      for (const w of waiting.values()) w.resolve({ error: e.message || "the engine's worker could not start" });
      waiting.clear();
      worker = null;
    });
  }
  const id = nextId++;
  const answer = await new Promise<{ run?: Awaited<ReturnType<typeof runCommand>>; error?: string }>((resolve) => {
    waiting.set(id, { resolve });
    worker!.postMessage({ id, module, stdin: JSON.stringify(request) });
  });
  const run = answer.run;
  if (!run) throw Error(answer.error ?? "the engine's worker failed");
  if (run.code !== 0 || !run.stdout.trim()) throw Error(run.stderr.trim() || `the engine exited with code ${run.code}`);
  const data = JSON.parse(run.stdout) as T & { ok: boolean; error?: string };
  return { ok: data.ok, error: data.error, ms: run.ms, data };
}

export const kb = (bytes: number) => (bytes >= 1e6 ? `${(bytes / 1e6).toFixed(1)} MB` : `${Math.round(bytes / 1e3)} KB`);
