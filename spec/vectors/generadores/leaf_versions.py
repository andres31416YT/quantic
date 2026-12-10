#!/usr/bin/env python3
"""Genera spec/vectors/leaf_versions.json (C14, L2-2; 0x03 asignada en L2-3).

Implementación independiente de la de Rust. Hoja = SHA3-384 etiquetado `HOJA` de la hoja
codificada; rama = SHA3-384 etiquetado `RAMA` de los dos hijos ordenados (menor primero).
Hash etiquetado = SHA3-384(largo de la etiqueta en 1 byte ‖ etiqueta ‖ datos).

Uso: python3 spec/vectors/generadores/leaf_versions.py
     python3 spec/vectors/generadores/leaf_versions.py --etiquetas-viejas  (solo comprobación:
     con las etiquetas de antes de la unificación reproduce el archivo anterior)
"""
import hashlib, json, os, sys

if "--etiquetas-viejas" in sys.argv:
    HOJA, RAMA = "Quantic/leaf", "Quantic/branch"
else:
    HOJA, RAMA = "QTC-LEAF-v1", "QTC-BRANCH-v1"

def tagged(tag, *parts):
    t = tag.encode()
    return hashlib.sha3_384(bytes([len(t)]) + t + b"".join(parts)).digest()

def leaf_hash(enc):
    return tagged(HOJA, enc)

def branch(a, b):
    lo, hi = sorted([a, b])
    return tagged(RAMA, lo, hi)

def root(leaf_enc, proof):
    r = leaf_hash(leaf_enc)
    for i in range(0, len(proof), 48):
        r = branch(r, proof[i:i + 48])
    return r

# Hojas de referencia.
HIBRIDA = bytes([0x01]) + bytes(range(32)) + bytes(i % 251 for i in range(2592))  # 0x01
RECUPERACION = bytes([0x02, 0x02]) + bytes([0x5A]) * 64                          # 0x02
DESCONOCIDA_X = bytes([0x42, ord("x")])                                          # 0x42 'x'
# Raíz de dos hojas: la desconocida 'x' y la híbrida.
RAIZ_2 = branch(leaf_hash(DESCONOCIDA_X), leaf_hash(HIBRIDA))

def extras(n):
    """Elementos 3..n del testigo: el i-ésimo son i bytes de valor i."""
    return [bytes([i]) * i for i in range(2, n)]

casos = []
def caso(nombre, testigo, compromiso, consenso, politica=None):
    casos.append({
        "nombre": nombre,
        "testigo": [x.hex() for x in testigo],
        "compromiso": compromiso.hex(),
        "consenso": consenso,
        "politica": politica or consenso,
    })

# Versiones desconocidas (y la 0x03 mal formada) con 1, 2, 3, 5 y 16 elementos; prueba vacía.
for v, etiqueta in [(0x00, "desconocida 0x00"), (0x03, "0x03 mal formada (asignada en L2-3)"),
                    (0x04, "desconocida 0x04"), (0x42, "desconocida 0x42"),
                    (0xFE, "desconocida 0xfe"), (0xFF, "desconocida 0xff")]:
    hoja = bytes([v]) + b"QIP"
    for n in [1, 2, 3, 5, 16]:
        testigo = [hoja] + ([b""] if n >= 2 else []) + extras(n)
        if v == 0x03:
            caso(f"{etiqueta} con {n}", testigo, leaf_hash(hoja), "BadWitness")
        else:
            caso(f"{etiqueta} con {n}", testigo, leaf_hash(hoja), "ok", "NonStandardLeaf")

# Pruebas de inclusión.
prueba_buena = leaf_hash(HIBRIDA)
caso("desconocida con prueba de 1 nivel y 4 elementos",
     [DESCONOCIDA_X, prueba_buena, b"a", b"b"], RAIZ_2, "ok", "NonStandardLeaf")
caso("desconocida con prueba equivocada",
     [DESCONOCIDA_X, bytes([0xAA]) * 48, b"a"], RAIZ_2, "CommitmentMismatch")
caso("desconocida con prueba de 47 bytes",
     [DESCONOCIDA_X, bytes([0xAA]) * 47], RAIZ_2, "BadWitness")
caso("desconocida con prueba de 9 niveles",
     [DESCONOCIDA_X, bytes([0xAA]) * 48 * 9], RAIZ_2, "CommitmentMismatch")
caso("desconocida sin prueba y raíz de 2 hojas", [DESCONOCIDA_X], RAIZ_2, "CommitmentMismatch")
caso("vacía", [b""], RAIZ_2, "BadWitness")
caso("sin elementos", [], RAIZ_2, "BadWitness")

# 0x01 y 0x02 siguen exigiendo exactamente 3 elementos.
FIRMA_01 = bytes(4691)
FIRMA_02 = bytes(10)
for n in [1, 2, 4, 5]:
    for hoja, firma, nombre in [(HIBRIDA, FIRMA_01, "0x01"), (RECUPERACION, FIRMA_02, "0x02")]:
        testigo = [hoja, b"", firma, b"", b""][:n] if n >= 4 else [hoja, b""][:n]
        caso(f"{nombre} con {n}", testigo, leaf_hash(hoja), "BadWitness")
caso("0x01 de largo incorrecto", [HIBRIDA[:-1], b"", b""], leaf_hash(HIBRIDA[:-1]), "BadWitness")
raro = bytes([0x02, 0x09]) + bytes(64)
caso("0x02 con parámetros desconocidos", [raro, b"", b""], RAIZ_2, "BadWitness")

out = {
    "regla": "L2-2 (C14). El testigo es [hoja, prueba, ...]. La hoja se decodifica antes de exigir forma. 0x01 y 0x02 exigen exactamente 3 elementos. Una versión desconocida (desde L2-3, la 0x03 es la hoja de política: una 0x03 que no decodifica es inválida) es válida en consenso con cualquier número de elementos (<= 16; sin segundo elemento, la prueba es vacía) si la hoja está en el compromiso; la política la rechaza (NonStandardLeaf). Hoja = SHA3-384 etiquetado '%s'; rama = '%s' con hijos ordenados." % (HOJA, RAMA),
    "generado_por": "spec/vectors/generadores/leaf_versions.py (Python hashlib, implementación independiente)",
    "casos": casos,
}
if "--etiquetas-viejas" in sys.argv:
    json.dump(out, sys.stdout, ensure_ascii=True, indent=1)
else:
    ruta = os.path.join(os.path.dirname(__file__), "..", "leaf_versions.json")
    with open(ruta, "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=False, indent=1)
        f.write("\n")
