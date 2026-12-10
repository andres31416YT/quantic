#!/usr/bin/env python3
"""Genera la sección `quema_por_bloque` de spec/vectors/base_fee.json (C10, L2-4).

Implementación independiente de la de Rust (fees::split_block_fees):
  Σtarifa ≥ base · Σvsize sobre las tx no coinbase; quemado = base · Σvsize; propinas = resto.
  Cualquier tx con tarifa negativa (salidas > entradas) invalida el bloque (BadAmounts) antes.
Uso: python3 spec/vectors/generadores/quema_por_bloque.py  (reescribe el archivo en su lugar)
"""
import json, os, random

U64 = 2**64 - 1

def cobro(txs, base):
    for e, s, _ in txs:
        if s > e:
            return "BadAmounts"
    fee = sum(e - s for e, s, _ in txs)
    vs = sum(v for _, _, v in txs)
    if fee > U64 or vs > U64 or base * vs > U64:
        return "Desborde"
    quema = base * vs
    if fee < quema:
        return "FeeBelowBase"
    return {"quemado": quema, "propinas": fee - quema}

def caso(nombre, base, txs):
    return {"nombre": nombre, "base": base,
            "txs": [{"entradas": e, "salidas": s, "vsize": v} for e, s, v in txs],
            "esperado": cobro(txs, base)}

casos = [
    caso("bloque vacío", 7, []),
    caso("una tx que paga justo su base", 10, [(1_000 + 20_000, 1_000, 2_000)]),
    caso("una tx con propina", 10, [(50_000, 20_000, 2_000)]),
    caso("una tx por debajo de la base, sola", 10, [(20_000, 1, 2_000)]),
    caso("padre en cero + hijo que paga los dos", 10,
         [(100_000_000, 100_000_000, 1_965), (100_000_000, 99_950_000, 1_965)]),
    caso("padre en cero + hijo que se queda corto 1 quanta", 10,
         [(100_000_000, 100_000_000, 1_965), (100_000_000, 99_960_701, 1_965)]),
    caso("padre en cero + hijo que paga exacto", 10,
         [(100_000_000, 100_000_000, 1_965), (100_000_000, 99_960_700, 1_965)]),
    caso("otra tx del bloque cubre a la que no paga", 3,
         [(5_000, 5_000, 1_000), (90_000, 10_000, 1_000)]),
    caso("tarifa negativa aunque el total alcanzaría", 1,
         [(1_000, 1_001, 100), (1_000_000, 0, 100)]),
    caso("base mínima, tx de 1 vbyte", 1, [(1, 0, 1)]),
]
rng = random.Random(0x4C322D34)
for i in range(20):
    base = rng.randint(1, 200)
    txs = []
    for _ in range(rng.randint(1, 6)):
        vs = rng.randint(100, 20_000)
        e = rng.randint(10**6, 10**9)
        pago = base * vs + rng.randint(-base * vs // 2, base * vs)
        txs.append((e, e - pago, vs))
    casos.append(caso(f"aleatorio {i}", base, txs))

ruta = os.path.join(os.path.dirname(__file__), "..", "base_fee.json")
d = json.load(open(ruta, encoding="utf-8"))
d["quema_por_bloque"] = {
    "regla": "C10 (L2-4): sobre las tx no coinbase, Σtarifa ≥ base · Σvsize; quemado = base · Σvsize; propinas = Σtarifa − quemado. Una tx con salidas > entradas invalida el bloque (BadAmounts), aunque el total alcance",
    "generado_por": "spec/vectors/generadores/quema_por_bloque.py (implementación independiente de la de Rust)",
    "casos": casos,
}
with open(ruta, "w", encoding="utf-8") as f:
    json.dump(d, f, ensure_ascii=False, indent=1)
    f.write("\n")
