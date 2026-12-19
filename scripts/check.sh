#!/usr/bin/env bash
# Lo mismo que corre CI, en local.
set -euo pipefail
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
# El exportador de monitoreo, contra el quanticd que dejó compilado el paso anterior.
python3 -m unittest discover -s monitoreo/pruebas
# La prueba de trabajo del faucet que corre en el navegador.
node --test faucet/pruebas/pow.test.mjs
