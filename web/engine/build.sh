#!/usr/bin/env bash
# Builds the two engine modules the site loads:
#   dist/fp-core.wasm  the playground (SVG plots included), alignment, missing values, packet replay, runtime decisions
#   dist/fp-io.wasm    the same plus every file-format writer and reader (--features io)
#
# The crates need the pinned nightly (portable_simd). Cargo goes through rch,
# as AGENTS.md asks; rch is run from outside the repository so it builds here
# rather than syncing the live checkout to a worker that lacks the wasm target.
# wasm-opt (binaryen) is optional; without it the modules ship as cargo wrote them.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
toolchain="nightly-2026-08-31"
target="$here/target"
out="$here/dist"
mkdir -p "$out"

if ! rustup target list --installed --toolchain "$toolchain" | grep -q '^wasm32-wasip1$'; then
  echo "missing target: rustup target add wasm32-wasip1 --toolchain $toolchain" >&2
  exit 1
fi

cargo_build() {
  local neutral
  neutral="$(mktemp -d)"
  local status=0
  (cd "$neutral" && RUSTUP_TOOLCHAIN="$toolchain" rch exec -- cargo build \
    --manifest-path "$here/Cargo.toml" --target-dir "$target" \
    --release --target wasm32-wasip1 "$@") || status=$?
  rmdir "$neutral"
  return "$status"
}

finish() {
  local name="$1"
  local built="$target/wasm32-wasip1/release/fp-web.wasm"
  if command -v wasm-opt >/dev/null; then
    wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
      --enable-mutable-globals --strip-debug --strip-producers "$built" -o "$out/$name"
  else
    cp "$built" "$out/$name"
  fi
  printf '%-14s %8s bytes, %8s gzip\n' "$name" "$(wc -c <"$out/$name" | tr -d ' ')" "$(gzip -9 -c "$out/$name" | wc -c | tr -d ' ')"
}

cargo_build
finish fp-core.wasm
cargo_build --features io
finish fp-io.wasm
