#!/usr/bin/env python3
"""Genera spec/vectors/asert.json: dificultad ASERT con ancla por red y fase de arranque
(docs/dificultad-inicial.md). Implementación independiente de la de Rust (`pow::next_bits`).

Uso: python3 spec/vectors/generadores/asert.py           (reescribe el JSON)
     python3 spec/vectors/generadores/asert.py --stdout  (lo imprime)

Cada caso es una cadena entera: los intervalos entre bloques (enteros, en segundos) y los `bits`
que tiene que llevar cada bloque desde el 1. Solo enteros: nada depende de coma flotante.
"""
import json, os, sys

SPACING = 120
HALF = 12 * 3600          # vida media normal (S7)
LAUNCH_HALF = 3600        # vida media de la fase de arranque
LAUNCH_HEIGHT = 2160      # último bloque de la fase de arranque
LIMIT_BITS = 0x1D00FFFF   # pow_limit de mainnet y testnet
ANCHOR = {"mainnet": 0x1A0099B9, "testnet": None}
GENESIS_TIME = 1_900_000_000  # ficticia: no es la hora de ningún génesis
MAX_FUTURE = 600          # adelanto máximo de la hora de un bloque (S11)
MAX_FUTURE_LAUNCH = 120   # adelanto máximo en la fase de arranque (bloques 1 a LAUNCH_HEIGHT)


def target_from_bits(bits):
    exp, mant = bits >> 24, bits & 0x7FFFFF
    if bits & 0x800000 and mant:
        raise ValueError("bits negativos")
    if exp <= 3:
        return mant >> (8 * (3 - exp))
    shift = 8 * (exp - 3)
    if shift >= 256 or (mant and mant.bit_length() + shift > 256):
        raise ValueError("bits desbordan")
    return mant << shift


def bits_from_target(t):
    size = (t.bit_length() + 7) // 8
    compact = (t << (8 * (3 - size))) if size <= 3 else (t >> (8 * (size - 3)))
    compact &= 0xFFFFFFFF
    if compact & 0x800000:
        compact >>= 8
        size += 1
    return compact | (size << 24)


def div_trunc(a, b):
    """División entera que trunca hacia cero, como `/` en i64 de Rust."""
    q = abs(a) // abs(b)
    return q if (a >= 0) == (b > 0) else -q


def asert(anchor, time_delta, height_delta, half, limit):
    """aserti3-2d (Bitcoin Cash), polinomio cúbico en punto fijo 16.16."""
    exponent = div_trunc((time_delta - SPACING * (height_delta + 1)) * 65536, half)
    shifts = exponent >> 16
    frac = exponent & 0xFFFF
    factor = 65536 + ((195_766_423_245_049 * frac + 971_821_376 * frac**2
                       + 5_127 * frac**3 + (1 << 47)) >> 48)
    nxt = anchor * factor
    if shifts > 0 and nxt.bit_length() + shifts > 256:
        return limit
    nxt = nxt << shifts if shifts >= 0 else nxt >> -shifts
    nxt >>= 16
    if nxt == 0:
        return 1
    return min(nxt, limit)


def next_bits(red, times, bits, parent_height):
    """`times[h]`, `bits[h]`: hora y bits del bloque h (0 = génesis)."""
    limit = target_from_bits(LIMIT_BITS)
    if parent_height < LAUNCH_HEIGHT:
        anchor_bits = ANCHOR[red] if ANCHOR[red] is not None else bits[0]
        t = asert(target_from_bits(anchor_bits), times[parent_height] - (times[0] - SPACING),
                  parent_height, LAUNCH_HALF, limit)
    else:
        t = asert(target_from_bits(bits[LAUNCH_HEIGHT]),
                  times[parent_height] - times[LAUNCH_HEIGHT - 1],
                  parent_height - LAUNCH_HEIGHT, HALF, limit)
    return bits_from_target(t)


def adelanto_maximo(red, altura):
    """Segundos que la hora de un bloque puede ir por delante del reloj del nodo."""
    if red == "regtest":
        return MAX_FUTURE
    return MAX_FUTURE_LAUNCH if altura <= LAUNCH_HEIGHT else MAX_FUTURE


def hora_futura():
    """Bloques con su altura y su adelanto respecto del reloj: ¿los acepta un nodo?"""
    casos = []
    for red in ("mainnet", "testnet", "regtest"):
        for altura in (1, 2, LAUNCH_HEIGHT - 1, LAUNCH_HEIGHT, LAUNCH_HEIGHT + 1, 10_000):
            limite = adelanto_maximo(red, altura)
            for adelanto in sorted({0, limite - 1, limite, limite + 1, 300, 600, 601}):
                casos.append({"red": red, "altura": altura, "adelanto": adelanto,
                              "acepta": adelanto <= limite})
    return casos


def cadena(red, tramos):
    """`tramos`: lista de [cantidad de bloques, segundos entre bloques]."""
    times, bits = [GENESIS_TIME], [LIMIT_BITS]
    for n, dt in tramos:
        for _ in range(n):
            h = len(times)
            bits.append(next_bits(red, times, bits, h - 1))
            times.append(times[-1] + dt)
    return {"red": red, "tramos": tramos, "bits": [f"{b:08x}" for b in bits[1:]]}


CASOS = [
    ("mainnet en horario: el ancla se mantiene en las dos fases",
     cadena("mainnet", [[LAUNCH_HEIGHT + 50, 120]])),
    ("mainnet con 1 s entre bloques (mucho más hashrate que el ancla) y después en horario",
     cadena("mainnet", [[600, 1], [LAUNCH_HEIGHT - 600 + 100, 120]])),
    ("testnet desde pow_limit con 1 s entre bloques hasta pasar la transición",
     cadena("testnet", [[LAUNCH_HEIGHT + 40, 1]])),
    ("mainnet lento (2 h entre bloques): baja hasta pow_limit y no más",
     cadena("mainnet", [[40, 7200], [60, 120]])),
    ("transición: en horario hasta H − 1, el bloque H llega 3 000 s tarde, después 30 s",
     cadena("mainnet", [[LAUNCH_HEIGHT - 1, 120], [1, 3120], [60, 30]])),
]


def main():
    out = {
        "descripcion": "ASERT con ancla por red y fase de arranque (docs/dificultad-inicial.md). "
                       "Horas ficticias: no es ningún génesis real.",
        "parametros": {
            "target_spacing": SPACING,
            "asert_half_life": HALF,
            "asert_launch_half_life": LAUNCH_HALF,
            "asert_launch_height": LAUNCH_HEIGHT,
            "pow_limit_bits": f"{LIMIT_BITS:08x}",
            "asert_anchor_bits": {k: (f"{v:08x}" if v else None) for k, v in ANCHOR.items()},
            "genesis_time": GENESIS_TIME,
        },
        "casos": [dict(nombre=n, **c) for n, c in CASOS],
        "hora_futura": {
            "descripcion": "Un nodo acepta un bloque de esa altura si su hora va como mucho "
                           "`adelanto` segundos por delante de su reloj (120 s en la fase de "
                           "arranque, 600 s después; regtest siempre 600 s).",
            "casos": hora_futura(),
        },
    }
    text = json.dumps(out, indent=1, ensure_ascii=False) + "\n"
    if "--stdout" in sys.argv:
        sys.stdout.write(text)
        return
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "asert.json")
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)


if __name__ == "__main__":
    main()
