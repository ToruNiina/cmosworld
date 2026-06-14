#!/usr/bin/env bash
#
# requirements:
# - rustup target add wasm32-unknown-unknown
# - cargo install wasm-bindgen-cli --version 0.2.123 # wasm-bindgen in Cargo.lock
#

set -euo pipefail
cd "$(dirname "$0")"

cargo build --release --target wasm32-unknown-unknown

wasm-bindgen --target web --no-typescript \
  --out-dir docs --out-name cmosworld \
  target/wasm32-unknown-unknown/release/cmosworld.wasm

if command -v wasm-opt >/dev/null 2>&1; then
  wasm-opt -O2 docs/cmosworld_bg.wasm -o docs/cmosworld_bg.wasm
fi

echo "ok: docs/index.html + docs/cmosworld.js + docs/cmosworld_bg.wasm"
echo "local: python3 -m http.server 8080 --directory docs  ->  http://localhost:8080/"
