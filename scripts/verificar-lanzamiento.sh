#!/usr/bin/env bash
# Compila quanticd y lista lo que falta para lanzar una red (✓ / ✗). Sale con 0 si está lista
# y con 1 si falta algo. No arranca ningún nodo: `--verificar-lanzamiento` no abre la base, no
# escucha en ningún puerto, no se conecta a nadie y no escribe en disco.
#
# Compila sin `production` (no necesita clang): las comprobaciones son las mismas, y son las
# que un binario de producción exige para arrancar testnet o mainnet.
#
# Uso: scripts/verificar-lanzamiento.sh <mainnet|testnet|regtest>
set -euo pipefail
cd "$(dirname "$0")/.."
red=${1:?uso: $0 <mainnet|testnet|regtest>}
case $red in mainnet | testnet | regtest) ;; *) echo "red desconocida: $red" >&2; exit 2 ;; esac
cargo build -q -p quantic-node --bin quanticd
exec target/debug/quanticd --network "$red" --verificar-lanzamiento
