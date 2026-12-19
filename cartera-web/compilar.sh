#!/usr/bin/env bash
# Compila la cartera web a cartera-web/dist. Necesita la herramienta wasm-bindgen de la MISMA
# versión que fija Cargo.toml: cargo install wasm-bindgen-cli --version 0.2.130 --locked
set -euo pipefail
cd "$(dirname "$0")/.."
version=0.2.130
destino=${CARGO_TARGET_DIR:-target}/wasm
[ "$(wasm-bindgen --version 2>/dev/null)" = "wasm-bindgen $version" ] || {
  echo "falta wasm-bindgen $version: cargo install wasm-bindgen-cli --version $version --locked" >&2
  exit 1
}
rustup target add wasm32-unknown-unknown
CARGO_TARGET_DIR=$destino cargo build --locked --release --lib -p quantic-cartera-nucleo \
  --target wasm32-unknown-unknown
rm -rf cartera-web/dist
mkdir cartera-web/dist
wasm-bindgen --target web --no-typescript --out-name nucleo --out-dir cartera-web/dist \
  "$destino/wasm32-unknown-unknown/release/quantic_cartera_nucleo.wasm"
cp cartera-web/web/* cartera-web/dist/
(cd cartera-web/dist && sha256sum -- *)
