// Runs one engine request off the main thread, for the requests big enough to freeze a page (the
// million-row figure, and anything on a reader's own file). The page compiles the module once and
// posts it here with the request.
import { runCommand } from "./wasi";

addEventListener("message", async (e: MessageEvent<{ id: number; module: WebAssembly.Module; stdin: string }>) => {
  const { id, module, stdin } = e.data;
  try {
    postMessage({ id, run: await runCommand(module, stdin) });
  } catch (err) {
    postMessage({ id, error: err instanceof Error ? err.message : String(err) });
  }
});
