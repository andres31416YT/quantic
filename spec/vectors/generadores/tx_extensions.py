#!/usr/bin/env python3
"""Genera spec/vectors/tx_extensions.json (C24, L2-5).

Implementación independiente de la de Rust: codificación de la tx (con extensiones si
versión ≥ 2), txid, wtxid, vsize, y validez del decodificador:
  ≤ 8 extensiones, kind ≠ 0 y estrictamente creciente, ≤ 4096 B de datos en total.
Uso: python3 spec/vectors/generadores/tx_extensions.py
"""
import hashlib, json, os, struct

def varint(n):
    if n <= 0xFC: return bytes([n])
    if n <= 0xFFFF: return b"\xfd" + struct.pack("<H", n)
    if n <= 0xFFFFFFFF: return b"\xfe" + struct.pack("<I", n)
    return b"\xff" + struct.pack("<Q", n)

def tagged(tag, data):
    t = tag.encode()
    return hashlib.sha3_384(bytes([len(t)]) + t + data).hexdigest()

PREVOUT = bytes([0x11] * 48) + struct.pack("<I", 2)
COMMIT = bytes([0x22] * 48)

def base(version, exts, raw_ext=None):
    b = struct.pack("<I", version) + varint(1) + PREVOUT + struct.pack("<I", 0xFFFFFFFE)
    b += varint(1) + struct.pack("<Q", 50_000) + COMMIT
    b += struct.pack("<I", 0)
    if raw_ext is not None:
        b += raw_ext
    elif version >= 2:
        b += varint(len(exts))
        for k, d in exts:
            b += struct.pack("<H", k) + varint(len(d)) + d
    return b

WIT = varint(2) + varint(3) + b"abc" + varint(0)

def ok(exts):
    if len(exts) > 8: return False
    prev = 0
    for k, d in exts:
        if k <= prev: return False
        prev = k
    return sum(len(d) for _, d in exts) <= 4096

def caso(nombre, version, exts, raw_ext=None, forzar_error=None):
    b = base(version, exts, raw_ext)
    full = b + WIT
    valido = forzar_error is None and (version < 2 or ok(exts))
    c = {"nombre": nombre, "hex": full.hex()}
    if valido:
        c["esperado"] = {
            "txid": tagged("Quantic/txid", b),
            "wtxid": tagged("Quantic/wtxid", full),
            "vsize": len(b) + (len(WIT) + 3) // 4,
            "extensiones": len(exts) if version >= 2 else 0,
        }
    else:
        c["esperado"] = "error"
    return c

d = lambda n, v=0xAB: bytes([v]) * n
casos = [
    caso("versión 1, como siempre", 1, []),
    caso("versión 2 sin extensiones", 2, []),
    caso("versión 2, activos nativos (0x0001) vacía", 2, [(1, b"")]),
    caso("versión 2, tres clases desconocidas", 2, [(1, d(10)), (0x0100, d(3, 0)), (0xFFFF, d(1))]),
    caso("versión 3 con una extensión", 3, [(7, d(5))]),
    caso("8 extensiones de 512 B (4096 justos)", 2, [(k, d(512)) for k in range(1, 9)]),
    caso("una de 4096 B", 2, [(42, d(4096))]),
    caso("9 extensiones", 2, [(k, b"") for k in range(1, 10)]),
    caso("kind 0", 2, [(0, d(1))]),
    caso("kind repetido", 2, [(4, d(1)), (4, d(1))]),
    caso("kind decreciente", 2, [(5, d(1)), (4, d(1))]),
    caso("4097 B en dos", 2, [(1, d(4000)), (2, d(97))]),
    caso("4097 B en una", 2, [(1, d(4097))]),
    caso("versión 1 con bytes de extensión (sobran)", 1, [], raw_ext=varint(1) + struct.pack("<H", 1) + varint(0), forzar_error=True),
    caso("contador no canónico", 2, [], raw_ext=b"\xfd\x01\x00", forzar_error=True),
    caso("datos cortados", 2, [], raw_ext=varint(1) + struct.pack("<H", 1) + varint(5) + b"ab", forzar_error=True),
]
out = {
    "regla": "C24 (L2-5): con versión ≥ 2, después de lock_time y antes de los testigos: varint n (≤ 8), y por extensión kind u16 LE (≠ 0, estrictamente creciente) y datos con prefijo varint; ≤ 4096 B de datos en total. Van en el txid y pesan completas en vsize. Versión 1: sin cambios",
    "generado_por": "spec/vectors/generadores/tx_extensions.py (implementación independiente de la de Rust)",
    "casos": casos,
}
ruta = os.path.join(os.path.dirname(__file__), "..", "tx_extensions.json")
with open(ruta, "w", encoding="utf-8") as f:
    json.dump(out, f, ensure_ascii=False, indent=1)
    f.write("\n")
