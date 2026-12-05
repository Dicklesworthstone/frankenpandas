# frankenpandas.com

The project's website: one long page whose figures run the FrankenPandas crates in the browser,
compiled to WebAssembly. It is a static site, built with Bun and served from a Cloudflare Worker.

## Commands

```sh
bun install
bun run wasm     # build engine/dist/fp-core.wasm and fp-io.wasm (needs the pinned nightly and wasm-opt)
bun run bench    # refresh src/data/bench.json from artifacts/perf (optional; the file is committed)
bun run build    # write out/ and check every link and asset
bun run test     # tsc, then the parser and engine tests (the engine tests need engine/dist)
bun run serve    # serve out/ on http://localhost:8787
bun run share    # redraw media/share/*.jpg from a build, then build again to pick them up
bun run deploy   # build, then wrangler deploy
```

## Layout

- `engine/` is a small Rust crate, `fp-web`, that depends on `frankenpandas` and builds as a WASI
  command: it reads one JSON request on stdin and writes one JSON reply on stdout. `fp-core.wasm`
  serves the playground (SVG plots included), alignment, missing-data, replay and decision figures;
  `fp-io.wasm` adds the format writers and readers, and downloads only when the formats figure asks
  for it.
- `src/client/wasi.ts` is the WASI shim that runs those modules in the browser, and under Bun for
  the tests and for the hero answer the build computes ahead of time.
- `src/figures/` holds one module per figure, each loaded when its figure nears the viewport.
  `_parse.ts` turns a line of pandas into the method calls the engine runs.
- `src/facts.ts` reads the repository at build time (crate count, packets, tests, discrepancies), so
  the page's numbers come from the code, not from copy. `src/data/bench.json` is the certified
  benchmark census, produced by `tools/bench.py` from `artifacts/perf`.
- `src/packets.ts` chooses the conformance packets the proof figure can replay; the build publishes
  them as one hashed JSON file.
- `static/` holds the stylesheets, the small script every page loads, and the icon.

## Deploying

`wrangler.jsonc` binds `frankenpandas.com` and `www.frankenpandas.com` (which redirects to the apex)
to the Worker in `worker.js`, which serves `out/`. The `_headers` file the build writes makes
hashed assets immutable and sets cross-origin isolation, which gives the figures a finer clock for
the timings they print.
