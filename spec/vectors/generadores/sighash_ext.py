#!/usr/bin/env python3
"""Genera la sección `sighash` de spec/vectors/sighash_ext.json (C24, L2-5).

Implementación independiente de la de Rust (quantic_script::sighash):
  versión 1   → tagged("Quantic/sighash", común)
  versión ≥ 2 → tagged("QTC-SH-EXT-v1", común ‖ n ‖ (kind u16 ‖ varint len ‖ datos)*)
  común = versión u32 ‖ H(sh-prevouts) ‖ H(sh-sequences) ‖ H(sh-spent) ‖ H(sh-outputs)
          ‖ lock_time u32 ‖ índice u32 ‖ hash de la hoja (48 B)
La sección `firmas` (firmas híbridas reales) la escribe la prueba Rust
`genera_vectores_sighash_ext` (quantic-testkit, ignorada; QTC_GENERAR=1) y este script la conserva.
Uso: python3 spec/vectors/generadores/sighash_ext.py
"""
import hashlib, json, os, struct

def varint(n):
    if n <= 0xFC: return bytes([n])
    if n <= 0xFFFF: return b"\xfd" + struct.pack("<H", n)
    if n <= 0xFFFFFFFF: return b"\xfe" + struct.pack("<I", n)
    return b"\xff" + struct.pack("<Q", n)

def tagged(tag, *parts):
    t = tag.encode()
    return hashlib.sha3_384(bytes([len(t)]) + t + b"".join(parts)).digest()

def txout(value, commitment, reveal=None):
    b = struct.pack("<Q", value) + commitment
    if value == 0:
        b += reveal
    return b

def sighash(c):
    prevouts = b"".join(bytes.fromhex(i["txid"]) + struct.pack("<I", i["vout"]) for i in c["entradas"])
    seqs = b"".join(struct.pack("<I", i["secuencia"]) for i in c["entradas"])
    spent = b"".join(txout(s["valor"], bytes.fromhex(s["compromiso"])) for s in c["gastadas"])
    outs = varint(len(c["salidas"])) + b"".join(txout(o["valor"], bytes.fromhex(o["compromiso"])) for o in c["salidas"])
    common = [
        struct.pack("<I", c["version"]),
        tagged("Quantic/sh-prevouts", prevouts),
        tagged("Quantic/sh-sequences", seqs),
        tagged("Quantic/sh-spent", spent),
        tagged("Quantic/sh-outputs", outs),
        struct.pack("<I", c["lock_time"]),
        struct.pack("<I", c["indice"]),
        bytes.fromhex(c["hoja"]),
    ]
    if c["version"] < 2:
        return tagged("Quantic/sighash", *common).hex()
    ext = varint(len(c["extensiones"])) + b"".join(
        struct.pack("<H", e["kind"]) + varint(len(bytes.fromhex(e["datos"]))) + bytes.fromhex(e["datos"])
        for e in c["extensiones"])
    return tagged("QTC-SH-EXT-v1", *common, ext).hex()

h = lambda b: (bytes([b]) * 48).hex()
base = {
    "entradas": [{"txid": h(0x11), "vout": 0, "secuencia": 0xFFFFFFFF},
                 {"txid": h(0x12), "vout": 7, "secuencia": 5}],
    "gastadas": [{"valor": 100_000, "compromiso": h(0x21)}, {"valor": 250_000, "compromiso": h(0x22)}],
    "salidas": [{"valor": 300_000, "compromiso": h(0x31)}],
    "lock_time": 1234,
    "indice": 1,
    "hoja": h(0x41),
}
def caso(nombre, version, extensiones=()):
    c = dict(base, nombre=nombre, version=version,
             extensiones=[{"kind": k, "datos": d.hex()} for k, d in extensiones])
    c["sighash"] = sighash(c)
    return c

casos = [
    caso("versión 1 (Quantic/sighash, sin cambios)", 1),
    caso("versión 2 sin extensiones (QTC-SH-EXT-v1)", 2),
    caso("versión 2 con una extensión vacía", 2, [(1, b"")]),
    caso("versión 2 con dos extensiones", 2, [(1, b"\x00\x01"), (0x7777, b"datos")]),
    caso("versión 3 con una extensión", 3, [(1, b"\x00\x01")]),
]
assert len({c["sighash"] for c in casos}) == len(casos), "cada caso tiene que dar otro sighash"

ruta = os.path.join(os.path.dirname(__file__), "..", "sighash_ext.json")
previo = json.load(open(ruta, encoding="utf-8")) if os.path.exists(ruta) else {}
out = {
    "regla": "C24 (L2-5): con versión ≥ 2 el sighash usa la etiqueta QTC-SH-EXT-v1 y agrega las extensiones al final; con versión 1, Quantic/sighash y el mensaje de siempre. Una firma de un dominio nunca vale en el otro",
    "generado_por": "spec/vectors/generadores/sighash_ext.py (sighash, independiente de Rust); la sección firmas, quantic-testkit genera_vectores_sighash_ext",
    "sighash": casos,
    "firmas": previo.get("firmas", []),
}
with open(ruta, "w", encoding="utf-8") as f:
    json.dump(out, f, ensure_ascii=False, indent=1)
    f.write("\n")
