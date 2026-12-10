#!/usr/bin/env python3
"""Genera spec/vectors/commit_reveal.json (C13). Implementación independiente de la de Rust.

Uso: python3 spec/vectors/generadores/commit_reveal.py
     python3 spec/vectors/generadores/commit_reveal.py --etiquetas-viejas  (comprobación: con las
     etiquetas de antes de la unificación reproduce el archivo anterior, por stdout)
"""
import hashlib, json, os, struct, sys

if "--etiquetas-viejas" in sys.argv:
    CLAVE, COMMIT = "Quantic/commit-key", "Quantic/commit"
else:
    CLAVE, COMMIT = "QTC-COMMIT-KEY-v1", "QTC-COMMIT-v1"

def tagged(tag, *parts):
    t = tag.encode()
    return hashlib.sha3_384(bytes([len(t)]) + t + b"".join(parts)).digest()

hash_hoja = bytes(range(48))
txid_reveal = bytes([0xAB]) * 48
clave = tagged(CLAVE, hash_hoja)
c = tagged(COMMIT, txid_reveal, hash_hoja)
out = {
    "regla": f'C13: commit = salida de valor 0 con clave = H("{CLAVE}" ‖ hash_hoja) y C = H("{COMMIT}" ‖ txid_reveal ‖ hash_hoja); H = SHA3-384 etiquetado (largo de la etiqueta en 1 byte ‖ etiqueta ‖ datos). Codificación de la salida: valor (8 B LE) ‖ commitment (48 B) ‖ C (48 B, solo si el valor es 0)',
    "generado_por": "spec/vectors/generadores/commit_reveal.py (Python hashlib, implementación independiente)",
    "hash_hoja": hash_hoja.hex(),
    "txid_reveal": txid_reveal.hex(),
    "clave": clave.hex(),
    "c": c.hex(),
    "salida_commit_hex": (struct.pack("<Q", 0) + clave + c).hex(),
    "salida_pago_valor_5_hex": (struct.pack("<Q", 5) + bytes([0x11]) * 48).hex(),
}
if "--etiquetas-viejas" in sys.argv:
    json.dump(out, sys.stdout, ensure_ascii=False, indent=1)
else:
    with open(os.path.join(os.path.dirname(__file__), "..", "commit_reveal.json"), "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=False, indent=1)
        f.write("\n")
