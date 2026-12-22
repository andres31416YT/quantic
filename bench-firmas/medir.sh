#!/usr/bin/env bash
# Benchmark de firmas para la Tesis 1: compila, mide y deja en resultados/ el CSV y el entorno.
# Uso: bash bench-firmas/medir.sh [muestras]   (51 por omisión; cada muestra dura ≥ 20 ms)
# Escribe resultados/firmas.csv, resultados/entorno.txt e INFORME.md (con informe.py).
#
# No usa la red salvo para bajar crates si faltan. Corre en un solo núcleo (taskset, si está)
# y conviene dejar la máquina sin otra carga mientras mide.
set -euo pipefail
cd "$(dirname "$0")"
muestras=${1:-51}
mkdir -p resultados
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target}
cargo build --release --locked -q
cargo build --release --locked -q --features doble --target-dir "$CARGO_TARGET_DIR/doble"
fijar=()
command -v taskset > /dev/null && fijar=(taskset -c 2)
"${fijar[@]}" "$CARGO_TARGET_DIR/release/bench-firmas" "$muestras" resultados/firmas.csv
"${fijar[@]}" "$CARGO_TARGET_DIR/doble/release/bench-firmas" "$muestras" resultados/firmas.csv
{
  echo "fecha: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "commit: $(git rev-parse HEAD 2>/dev/null || echo desconocido)"
  echo "rustc: $(rustc --version)"
  echo "perfil: release, codegen-units=1, lto=thin, sin target-cpu=native"
  echo "núcleo fijado: ${fijar[*]:-no}"
  echo "muestras por operación: $muestras"
  echo "cpu: $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2- | sed 's/^ //')"
  echo "núcleos lógicos: $(nproc)"
  echo "sistema: $(uname -srm)"
  grep -qi microsoft /proc/version && echo "virtualización: WSL2"
  echo "crates medidos (de Cargo.lock):"
  for c in k256 ml-dsa slh-dsa fn-dsa libcrux-ml-dsa; do
    awk -v c="$c" '$0=="name = \""c"\""{getline; print "  "c" "$3}' Cargo.lock | tr -d '"'
  done
} > resultados/entorno.txt
cat resultados/entorno.txt
python3 informe.py
echo "Listo: resultados/firmas.csv e INFORME.md"
