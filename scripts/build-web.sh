#!/bin/sh
# Builds the web interface, which the next build of slm then includes.
# Needs the browser target and wasm-bindgen in the version of Cargo.lock:
#   rustup target add wasm32-unknown-unknown
#   cargo install --locked wasm-bindgen-cli --version VERSION
set -eu
cd "$(dirname "$0")/.."
version=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')
if ! wasm-bindgen --version 2>/dev/null | grep -qF " $version"; then
    echo "wasm-bindgen $version is missing. Install it with:" >&2
    echo "  cargo install --locked wasm-bindgen-cli --version $version" >&2
    exit 1
fi
cargo build --locked --profile web -p slm-ui --bin slm-web --target wasm32-unknown-unknown
wasm-bindgen --target web --no-typescript --out-dir crates/slm/web \
    "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/web/slm-web.wasm"
gzip -9 -n -f crates/slm/web/slm-web_bg.wasm
echo "Done. Now build or install slm."
