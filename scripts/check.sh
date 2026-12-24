#!/usr/bin/env bash
# Lo mismo que corre CI, en local.
set -euo pipefail
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
# Los arneses de fuzzing de la L2 (feature `fuzzing`, que nada más activa) compilan y pasan su prueba.
cargo clippy -p quantic-l2-servicio --features fuzzing --all-targets -- -D warnings
cargo test -p quantic-l2-servicio --features fuzzing --lib fuzz::
# Particiones y reorganizaciones en una red regtest de 4 nodos (127.0.0.1), marcadas lentas.
cargo test -p quantic-node --test reorg_red -- --ignored
# Versión corta de la carga y el spam contra esa red.
cargo test -p quantic-node --test carga_red -- --ignored
# El exportador de monitoreo, contra el quanticd que dejó compilado el paso anterior.
python3 -m unittest discover -s monitoreo/pruebas
# La prueba de trabajo del faucet que corre en el navegador.
node --test faucet/pruebas/pow.test.mjs
# docs/audit-scope.md coincide con el código (archivos, vectores, fuzzers, etiquetas).
python3 scripts/verificar-alcance-auditoria.py
