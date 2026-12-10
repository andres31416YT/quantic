#!/usr/bin/env python3
"""Genera spec/vectors/hashes.json (C2, C3). Implementación independiente de la de Rust
(`crates/quantic-testkit/examples/generar_vectores.rs` calcula lo mismo).

Uso: python3 spec/vectors/generadores/hashes.py [--etiquetas-viejas]
"""
import hashlib, json, os, sys

if "--etiquetas-viejas" in sys.argv:
    TXID, MERKLE = "Quantic/txid", "Quantic/merkle"
else:
    TXID, MERKLE = "QTC-TXID-v1", "QTC-MERKLE-v1"

def tagged(tag, *parts):
    t = tag.encode()
    return hashlib.sha3_384(bytes([len(t)]) + t + b"".join(parts)).digest()

def merkle_root(leaves):
    """Sin duplicar el último nodo: un número impar se promociona tal cual."""
    level = list(leaves)
    while len(level) > 1:
        level = [tagged(MERKLE, level[i], level[i + 1]) if i + 1 < len(level) else level[i]
                 for i in range(0, len(level), 2)]
    return level[0]

out = {
    "sha3_384_empty": hashlib.sha3_384(b"").hexdigest(),
    "tagged_txid_abc": tagged(TXID, b"abc").hex(),
    "merkle_abc": merkle_root([hashlib.sha3_384(x).digest() for x in (b"a", b"b", b"c")]).hex(),
}
if "--etiquetas-viejas" in sys.argv:
    json.dump(out, sys.stdout, indent=2)
else:
    with open(os.path.join(os.path.dirname(__file__), "..", "hashes.json"), "w") as f:
        json.dump(out, f, indent=2)
        f.write("\n")
