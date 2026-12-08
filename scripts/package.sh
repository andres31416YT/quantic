#!/usr/bin/env bash
# Empaqueta los binarios de un objetivo y escribe sus sumas SHA3-384.
# Uso: scripts/package.sh <target>   (ej. x86_64-unknown-linux-gnu)
# Las sumas van en SHA3-384SUMS-<target>, en el formato de `sha3sum -a 384 -c`,
# para que los trabajos de cada plataforma no se pisen al subirlas al release.
set -euo pipefail
T="$1"
mkdir -p dist
tar -C "target/$T/release" -czf "dist/quantic-$T.tar.gz" quanticd quantic-cli quantic-ckp
python3 - "dist/quantic-$T.tar.gz" > "dist/SHA3-384SUMS-$T" <<'PY'
import hashlib, os, sys
for path in sys.argv[1:]:
    with open(path, "rb") as f:
        print(f"{hashlib.sha3_384(f.read()).hexdigest()}  {os.path.basename(path)}")
PY
cat "dist/SHA3-384SUMS-$T"
