#!/usr/bin/env python3
"""Genera spec/vectors/timelocks.json (C20, C21; L2-1). Implementación independiente de la de Rust.

Uso: python3 spec/vectors/generadores/timelocks.py           (reescribe el JSON)
     python3 spec/vectors/generadores/timelocks.py --stdout  (lo imprime)

Los casos son fronteras fijas más sorteos con `random.Random(20261207)`. El orden de los sorteos
es parte del vector: no se debe cambiar sin regenerar el archivo.
"""
import json, os, random, sys

UMBRAL = 500_000_000          # lock_time < UMBRAL es altura; si no, tiempo (MTP)
FINAL = 0xFFFFFFFF
DESACTIVADO = 1 << 31         # BIP-68: la entrada no tiene bloqueo relativo
POR_TIEMPO = 1 << 22          # BIP-68: el valor cuenta unidades de 512 s
MASCARA = 0xFFFF


def final_absoluto(lock_time, sequences, altura, mtp):
    """IsFinalTx con BIP-113: el tiempo se compara con el MTP, no con el del bloque."""
    if lock_time == 0:
        return True
    referencia = altura if lock_time < UMBRAL else mtp
    if lock_time < referencia:
        return True
    # Sin entradas, `all` es verdadero: igual que IsFinalTx.
    return all(s == FINAL for s in sequences)


def relativo_ok(sequences, alturas_moneda, altura, mtp, mtp_de):
    """BIP-68 para todas las versiones de tx. `mtp` es el del bloque que se valida (= MTP de su
    padre, altura − 1); `mtp_de[h]` es el MTP del bloque h de la cadena."""
    for s, h_moneda in zip(sequences, alturas_moneda):
        if s & DESACTIVADO:
            continue
        valor = s & MASCARA
        if s & POR_TIEMPO:
            anterior = h_moneda - 1 if h_moneda > 0 else 0
            # Si el bloque anterior a la moneda es el padre del que se valida, su MTP es `mtp`.
            base = mtp if anterior >= altura - 1 else mtp_de[anterior]
            if mtp - base < valor * 512:
                return False
        else:
            if altura - h_moneda < valor:
                return False
    return True


rnd = random.Random(20261207)

absolutos = []
def abs_caso(lt, seqs, h, m):
    absolutos.append(dict(lock_time=lt, sequences=seqs, height=h, mtp=m,
                          final=final_absoluto(lt, seqs, h, m)))

for lt, seqs, h, m in [
    (0, [0], 1, 0), (100, [0], 99, 0), (100, [0], 100, 0), (100, [0], 101, 0),
    (UMBRAL - 1, [0], UMBRAL - 1, 2**40), (UMBRAL - 1, [0], UMBRAL, 0),
    (UMBRAL, [0], 2**40, UMBRAL), (UMBRAL, [0], 0, UMBRAL + 1),
    (1_900_000_000, [0], 10, 1_899_999_999), (1_900_000_000, [0], 10, 1_900_000_000),
    (1_900_000_000, [0], 10, 1_900_000_001),
    (1_000, [FINAL, FINAL], 1, 0), (1_000, [FINAL, FINAL - 1], 1, 0), (1_000, [], 1, 0),
    (FINAL, [0], 2**40, 2**40), (FINAL, [FINAL], 0, 0),
]:
    abs_caso(lt, seqs, h, m)
# Sorteos (el orden de las llamadas a `rnd` fija los casos).
for _ in range(40):
    lt = rnd.choice([0, rnd.randrange(1, 2000), rnd.randrange(UMBRAL - 5, UMBRAL + 5),
                     rnd.randrange(1_800_000_000, 1_800_000_100)])
    seqs = [rnd.choice([FINAL, 0, FINAL - 1, rnd.randrange(2**32)]) for _ in range(rnd.randrange(1, 4))]
    h = rnd.choice([lt, lt + 1, max(lt - 1, 0), rnd.randrange(2000)])
    m = rnd.choice([lt, lt + 1, max(lt - 1, 0), 1_800_000_050])
    abs_caso(lt, seqs, h, m)

# Cadena de 200 bloques con MTP(h) = 1 800 000 000 + 300·h.
mtp_de = {h: 1_800_000_000 + 300 * h for h in range(200)}
relativos = []
def rel_caso(seqs, alturas, h):
    m = mtp_de[h - 1]
    relativos.append(dict(sequences=seqs, coin_heights=alturas, height=h, mtp=m,
                          ok=relativo_ok(seqs, alturas, h, m, mtp_de)))

T, D = POR_TIEMPO, DESACTIVADO
for s, hm, h in [(10, 100, 109), (10, 100, 110), (0, 150, 150), (1, 150, 150),
                 (D | 0xFFFF, 100, 100), (0x003F0000 | 0x7F800000 | 2, 100, 101),
                 (0x003F0000 | 0x7F800000 | 2, 100, 102), (FINAL, 199, 199),
                 (T | 0, 150, 150), (T | 1, 150, 150)]:
    rel_caso([s], [hm], h)
# Fronteras de tiempo: moneda en 100, base = MTP(99); v unidades de 512 s se cumplen cuando
# 300·(h − 1 − 99) ≥ 512·v.
for v in [1, 2, 3, 5, 7]:
    justo = 99 + (512 * v + 299) // 300 + 1
    for h in [justo - 1, justo, justo + 1]:
        rel_caso([T | v], [100], h)
rel_caso([5, T | 1, D], [10, 10, 10], 15)
rel_caso([5, T | 1, D], [10, 10, 10], 14)
rel_caso([0, 0], [0, 0], 1)
rel_caso([T | 1], [0], 3)
rel_caso([T | 1], [0], 4)
for _ in range(40):
    n = rnd.randrange(1, 4)
    seqs = [rnd.choice([rnd.randrange(0, 20), T | rnd.randrange(0, 12), D | rnd.randrange(2**16),
                        rnd.randrange(2**32)]) for _ in range(n)]
    h = rnd.randrange(30, 200)
    alturas = [rnd.randrange(max(h - 25, 0), h + 1) for _ in range(n)]
    rel_caso(seqs, alturas, h)

out = {
    "regla": "L2-1. Absoluto (IsFinalTx + BIP-113): final si lock_time == 0, o lock_time < (altura si lock_time < 500 000 000, si no MTP), o todas las sequence == 0xFFFFFFFF. Relativo (BIP-68, todas las versiones): por entrada con el bit 31 a 0, bit 22 = tiempo (unidades de 512 s) o bloques, bits 0-15 = valor; bloques: altura >= altura_moneda + valor; tiempo: MTP >= MTP(altura_moneda - 1) + valor*512, con el MTP del bloque que se valida si altura_moneda - 1 es su padre. 'mtp' es el MTP del bloque que se valida (el de su padre).",
    "generado_por": "Python, implementación independiente (semilla 20261207)",
    "absolutos": absolutos,
    "relativos": {"mtp_por_altura": "1800000000 + 300 * altura", "casos": relativos},
}
if "--stdout" in sys.argv:
    json.dump(out, sys.stdout, indent=1)
else:
    with open(os.path.join(os.path.dirname(__file__), "..", "timelocks.json"), "w") as f:
        json.dump(out, f, indent=1)
