// Serves out/ locally the way the worker does: index files for directories, the wasm content type,
// and 404.html for anything missing. PORT picks the port (default 8787).
import { existsSync, statSync } from "node:fs";
import { join, resolve } from "node:path";

const out = resolve(import.meta.dir, "..", process.env.OUT_DIR ?? "out");
const port = Number(process.env.PORT ?? 8787);

Bun.serve({
  port,
  fetch(request) {
    const url = new URL(request.url);
    let decoded: string;
    try {
      decoded = decodeURIComponent(url.pathname);
    } catch {
      return new Response("bad path", { status: 400 });
    }
    let path = join(out, decoded);
    if (!path.startsWith(out)) return new Response("no", { status: 400 });
    if (existsSync(path) && statSync(path).isDirectory()) path = join(path, "index.html");
    if (!existsSync(path)) return new Response(Bun.file(join(out, "404.html")), { status: 404, headers: { "Content-Type": "text/html; charset=utf-8" } });
    const headers: Record<string, string> = { "Cache-Control": "no-store", "Cross-Origin-Opener-Policy": "same-origin", "Cross-Origin-Embedder-Policy": "require-corp" };
    if (path.endsWith(".wasm")) headers["Content-Type"] = "application/wasm";
    return new Response(Bun.file(path), { headers });
  },
});
console.log(`Serving ${out} at http://localhost:${port}/`);
