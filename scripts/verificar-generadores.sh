#!/usr/bin/env bash
# Comprueba que cada generador Python de spec/vectors/generadores/ reproduce, byte a byte, el
# vector que está en el repositorio. Los generadores son implementaciones independientes de las
# de Rust: si uno ya no reproduce su archivo, el vector o el generador quedaron desactualizados.
#
# Corre TODOS los generadores (uno nuevo queda cubierto sin tocar este script), sobre los
# archivos del repositorio, y falla si alguno falla, si cambió algún archivo de spec/vectors/ o si
# apareció uno nuevo. Solo usa la biblioteca estándar de Python.
#
# Uso: bash scripts/verificar-generadores.sh   (desde cualquier carpeta del repositorio)
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

# Generadores que escriben en la salida estándar en vez de reescribir su archivo.
declare -A A_STDOUT=([policy_leaf.py]=spec/vectors/policy_leaf.json)

if ! git diff --quiet -- spec/vectors || [ -n "$(git ls-files --others --exclude-standard -- spec/vectors)" ]; then
  echo "spec/vectors/ tiene cambios sin confirmar: este script necesita un árbol limpio" >&2
  exit 1
fi

n=0
for g in spec/vectors/generadores/*.py; do
  name=$(basename "$g")
  if [ -n "${A_STDOUT[$name]:-}" ]; then
    python3 -I "$g" > "${A_STDOUT[$name]}"
  else
    python3 -I "$g" > /dev/null
  fi
  echo "ok: $name"
  n=$((n + 1))
done
[ "$n" -gt 0 ] || { echo "no se encontró ningún generador" >&2; exit 1; }

nuevos=$(git ls-files --others --exclude-standard -- spec/vectors)
if ! git diff --exit-code --stat -- spec/vectors || [ -n "$nuevos" ]; then
  [ -z "$nuevos" ] || printf 'archivos nuevos:\n%s\n' "$nuevos"
  echo "ERROR: algún generador ya no reproduce su vector (diferencias arriba)" >&2
  exit 1
fi
echo "Los $n generadores reproducen sus vectores byte a byte."
