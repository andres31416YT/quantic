#!/usr/bin/env bash
# Empaqueta binarios con SHA3-384 para verificación.
set -euo pipefail
T="$1"; mkdir -p dist
tar -C "target/$T/release" -czf "dist/quantic-$T.tar.gz" quanticd quantic-cli
( cd dist && sha3sum -a 384 * > SHA3-384SUMS ) || ( cd dist && openssl dgst -sha3-384 * > SHA3-384SUMS )
