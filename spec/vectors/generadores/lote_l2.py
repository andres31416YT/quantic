#!/usr/bin/env python3
"""Genera spec/vectors/lote_l2.json (encabezado de lote L2, docs/l2/diseno-encabezado-lote.md).

Implementación independiente de la de Rust. No es consenso: para la cadena base, la raíz de la
extensión 0x0002 son 32 bytes opacos. Los datos son ficticios.
Uso: python3 spec/vectors/generadores/lote_l2.py
"""
import hashlib, json, os, struct

ETIQUETA = b"QTC-L2-BATCH-v1"
BASE = {
    "version": 1,
    "federacion": "11" * 48,
    "numero": 7,
    "raiz_estado": "22" * 48,
    "raiz_txs": "33" * 48,
    "anterior": "44" * 32,
}

def caso(nombre, **cambios):
    e = {**BASE, **cambios}
    b = (struct.pack("<I", e["version"]) + bytes.fromhex(e["federacion"])
         + struct.pack("<Q", e["numero"]) + bytes.fromhex(e["raiz_estado"])
         + bytes.fromhex(e["raiz_txs"]) + bytes.fromhex(e["anterior"]))
    assert len(b) == 188
    raiz = hashlib.sha3_256(bytes([len(ETIQUETA)]) + ETIQUETA + b).hexdigest()
    # El número va como texto: JSON no garantiza los u64 grandes.
    return {"nombre": nombre, **e, "numero": str(e["numero"]), "hex": b.hex(), "raiz": raiz}

base = caso("lote de prueba")
casos = [
    base,
    caso("lote 0: anterior en ceros", numero=0, anterior="00" * 32),
    caso("lote 8, encadenado al de prueba", numero=8, anterior=base["raiz"]),
    caso("otra versión", version=2),
    caso("otra federación", federacion="11" * 47 + "12"),
    caso("número máximo", numero=2**64 - 1),
    caso("otro estado", raiz_estado="23" + "22" * 47),
    caso("otras transacciones", raiz_txs="32" + "33" * 47),
]
assert len({c["raiz"] for c in casos}) == len(casos)
out = {
    "regla": "QIP-0003, diseño de L2 (no es consenso): raíz = SHA3-256(largo de la etiqueta en 1 byte ‖ QTC-L2-BATCH-v1 ‖ encabezado). Encabezado de 188 B: versión u32 LE ‖ federación 48 B ‖ número u64 LE ‖ raíz del estado 48 B ‖ raíz de las transacciones 48 B ‖ raíz del encabezado anterior 32 B",
    "generado_por": "spec/vectors/generadores/lote_l2.py (implementación independiente de la de Rust)",
    "casos": casos,
}
ruta = os.path.join(os.path.dirname(__file__), "..", "lote_l2.json")
with open(ruta, "w", encoding="utf-8") as f:
    json.dump(out, f, ensure_ascii=False, indent=1)
    f.write("\n")
