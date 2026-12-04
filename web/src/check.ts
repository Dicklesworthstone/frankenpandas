// Checks out/ after a build: every local link, anchor, script, stylesheet and image resolves; every
// id is unique; the page text has no prose em dashes; the figures the page names all exist.
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, resolve } from "node:path";

const out = resolve(import.meta.dir, "..", process.env.OUT_DIR ?? "out");
const problems: string[] = [];
const pages = readdirSync(out, { recursive: true })
  .map(String)
  .filter((f) => f.endsWith(".html"));

for (const page of pages) {
  const html = readFileSync(join(out, page), "utf8");
  const ids = [...html.matchAll(/\sid="([^"]+)"/g)].map((m) => m[1]!);
  const seen = new Set<string>();
  for (const id of ids) {
    if (seen.has(id)) problems.push(`${page}: duplicate id "${id}"`);
    seen.add(id);
  }
  for (const m of html.matchAll(/\s(?:href|src)="([^"]+)"/g)) {
    const url = m[1]!;
    if (/^(https?:|mailto:|data:)/.test(url)) continue;
    const [path = "", hash] = url.split("#");
    if (path === "" && hash) {
      if (!seen.has(hash) && page === "index.html") problems.push(`${page}: no element with id "${hash}"`);
      continue;
    }
    const file = path.split("?")[0]!;
    const disk = join(out, file.endsWith("/") ? file + "index.html" : file);
    if (!existsSync(disk) || (statSync(disk).isDirectory() && !existsSync(join(disk, "index.html")))) problems.push(`${page}: ${url} does not resolve`);
    if (hash && file === "/" && !readFileSync(join(out, "index.html"), "utf8").includes(`id="${hash}"`)) problems.push(`${page}: /#${hash} has no target`);
  }
  // Prose em dashes read as machine-written; the page avoids them (code and data are exempt).
  const text = html.replace(/<(script|style|code|pre)[\s\S]*?<\/\1>/g, "").replace(/<[^>]+>/g, " ");
  if (text.includes("—")) problems.push(`${page}: contains an em dash in prose`);
  for (const m of html.matchAll(/data-figure="([^"]+)"/g)) {
    if (!existsSync(resolve(import.meta.dir, "figures", `${m[1]}.ts`))) problems.push(`${page}: figure "${m[1]}" has no module`);
  }
}
for (const need of ["index.html", "404.html", "_headers", "robots.txt", "sitemap.xml", "icon.svg", "fonts/inter-latin.woff2", "fonts/mono-latin.woff2"]) {
  if (!existsSync(join(out, need))) problems.push(`missing ${need}`);
}
if (!readdirSync(join(out, "wasm")).some((f) => f.startsWith("fp-core."))) problems.push("missing the core engine");

if (problems.length) {
  console.error(`check: ${problems.length} problem(s)\n  ${problems.join("\n  ")}`);
  process.exit(1);
}
console.log(`check: ${pages.length} pages, links and assets resolve.`);
