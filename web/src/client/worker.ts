// Runs engine requests off the main thread, so the page keeps scrolling and answering input while
// the engine runs. The page compiles the module once and posts it here with each request; engine.ts
// keeps two of these workers, one for short requests and one for long ones.
import { runCommand } from "./wasi";

addEventListener("message", async (e: MessageEvent<{ id: number; module: WebAssembly.Module; stdin: string }>) => {
  const { id, module, stdin } = e.data;
  try {
    postMessage({ id, run: await runCommand(module, stdin) });
  } catch (err) {
    postMessage({ id, error: err instanceof Error ? err.message : String(err) });
  }
});
