#!/usr/bin/env python3
"""Cuánto cuesta que el límite de bloque pase de 4 MB en una red recién creada.

Aplica las reglas de crates/quantic-consensus/src/blocksize.rs (mediana de 720 bloques, límite
1,25 x mediana entre 4 y 8 MB) y fees.rs (tarifa base +-1/8 alrededor de medio límite) a una cadena
de 102 bloques vacíos seguida de carga. Ver docs/pruebas-red.md.
"""
VACIO = 300  # bytes de un bloque sin tx
MARGEN = 64 * 1024  # lo que generatetoaddress deja libre


def limite(tamanos):
    v = sorted(tamanos[-720:])
    return min(max(v[len(v) // 2] * 5 // 4, 4_000_000), 8_000_000)


def siguiente_base(base, usados, objetivo):
    d = int(base * (usados - objetivo) / objetivo / 8)
    d = max(d, 1) if usados > objetivo else min(d, -1) if usados < objetivo else d
    return max(base + d, 1)


def correr(base_maxima, vbytes_por_byte):
    """Llena cada bloque mientras la base no pase de `base_maxima`; si no, lo deja vacío."""
    tamanos, base, quanta, total, hitos = [VACIO] * 102, 1, 0, 0, {}
    for n in range(1, 10_000):
        duro = limite(tamanos)
        for mb in (4.5, 5, 8):
            if duro >= mb * 1e6 and mb not in hitos:
                hitos[mb] = (n - 1, total / 1e9, quanta / 1e8)
        if 8 in hitos:
            return hitos
        usados = duro - MARGEN if base <= base_maxima else VACIO
        if usados > VACIO:
            quanta += int(usados * vbytes_por_byte) * (base + 1)  # base + propina mínima
            total += usados
        tamanos.append(usados)
        base = siguiente_base(base, usados, duro // 2)


if __name__ == "__main__":
    # 0,27 vB por byte: tx con firmas ML-DSA-87, como las de la prueba.
    for nombre, tope in (("bloques siempre llenos", 10**40), ("solo con base <= 10", 10)):
        for mb, (bloques, gb, qtic) in correr(tope, 0.27).items():
            print(f"{nombre}: límite {mb} MB tras {bloques} bloques, {gb:.1f} GB por nodo, "
                  f"{qtic:.3g} QTIC en tarifas; minados hasta ahí: {(102 + bloques) * 6} QTIC")
