#!/usr/bin/env python3
"""Convierte la lista de custodios de la ceremonia de génesis en código Rust.

Lee spec/lanzamiento/<red>/custodios.json (el mismo formato que acepta
`quantic-ckp verify --signers`: un arreglo de objetos {"mldsa_pk": hex, "slh_pk": hex}) y
escribe crates/quantic-consensus/src/lanzamiento/<red>/custodios.rs.

Exige exactamente 7 custodios, llaves en hex minúscula con el largo correcto (ML-DSA-87
2 592 B, SLH-DSA-SHA2-256s 64 B) y todas distintas. Escribe también CUSTODIOS_SHA3_384, el
SHA3-384 de los bytes del JSON: el que se lee en voz alta en la ceremonia (§3.3).

Solo se corre con autorización explícita del responsable del proyecto (spec/lanzamiento/README.md).

Uso: scripts/custodios-a-rust.py <mainnet|testnet> [--json RUTA] [--out RUTA]
"""
import argparse
import hashlib
import json
import os
import subprocess
import sys

REQUERIDOS = 7
MLDSA_PK = 2592
SLH_PK = 64
RAIZ = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MARCA_PRUEBA = "PRUEBA-NO-USAR"


class Error(Exception):
    pass


def llave(c, i, campo, largo):
    h = c.get(campo)
    if not isinstance(h, str):
        raise Error(f"custodio {i}: falta {campo}")
    if h != h.lower() or any(ch not in "0123456789abcdef" for ch in h):
        raise Error(f"custodio {i}: {campo} no es hex en minúscula")
    if len(h) != 2 * largo:
        raise Error(f"custodio {i}: {campo} mide {len(h) // 2} B, no {largo}")
    return h


def validar(datos):
    """Devuelve [(mldsa_hex, slh_hex)] o lanza Error."""
    if not isinstance(datos, list):
        raise Error("se esperaba un arreglo de custodios")
    if len(datos) != REQUERIDOS:
        raise Error(f"hay {len(datos)} custodios; se exigen exactamente {REQUERIDOS}")
    out = []
    for i, c in enumerate(datos):
        if not isinstance(c, dict):
            raise Error(f"custodio {i}: se esperaba un objeto")
        extra = set(c) - {"mldsa_pk", "slh_pk"}
        if extra:
            raise Error(f"custodio {i}: campos desconocidos {sorted(extra)}")
        out.append((llave(c, i, "mldsa_pk", MLDSA_PK), llave(c, i, "slh_pk", SLH_PK)))
    for campo, k in (("mldsa_pk", 0), ("slh_pk", 1)):
        vistos = [x[k] for x in out]
        if len(set(vistos)) != len(vistos):
            raise Error(f"hay llaves {campo} repetidas: cada custodio tiene las suyas")
    return out


def rust(red, custodios, sha):
    filas = "".join(f'    (\n        "{m}",\n        "{s}",\n    ),\n' for m, s in custodios)
    return (
        f"// Generado por scripts/custodios-a-rust.py desde spec/lanzamiento/{red}/custodios.json.\n"
        "// NO EDITAR A MANO.\n"
        "\n"
        f"/// Custodios de checkpoints de {red}: `(mldsa_pk hex, slh_pk hex)`, en el orden del JSON.\n"
        f"pub const CUSTODIOS: &[(&str, &str)] = &[\n{filas}];\n"
        "\n"
        f"/// SHA3-384 de `spec/lanzamiento/{red}/custodios.json` (se lee en voz alta en la ceremonia §3.3).\n"
        f'pub const CUSTODIOS_SHA3_384: &str = "{sha}";\n'
    )


def rustfmt(ruta):
    cfg = os.path.join(RAIZ, "rustfmt.toml")
    r = subprocess.run(["rustfmt", "--config-path", cfg, ruta], capture_output=True, text=True)
    if r.returncode != 0:
        raise Error(f"rustfmt falló: {r.stderr.strip()}")


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("red", choices=["mainnet", "testnet"])
    ap.add_argument("--json", help="por defecto spec/lanzamiento/<red>/custodios.json")
    ap.add_argument("--out", help="por defecto crates/quantic-consensus/src/lanzamiento/<red>/custodios.rs")
    a = ap.parse_args(argv)
    entrada = a.json or os.path.join(RAIZ, "spec", "lanzamiento", a.red, "custodios.json")
    real = os.path.join(RAIZ, "crates", "quantic-consensus", "src", "lanzamiento", a.red, "custodios.rs")
    salida = a.out or real
    try:
        if MARCA_PRUEBA in os.path.basename(entrada) and os.path.abspath(salida) == real:
            raise Error(f"{entrada} es de prueba ({MARCA_PRUEBA}): no se escribe en los datos de la red")
        with open(entrada, "rb") as f:
            crudo = f.read()
        try:
            datos = json.loads(crudo)
        except ValueError as e:
            raise Error(f"{entrada} no es JSON válido: {e}") from e
        custodios = validar(datos)
        sha = hashlib.sha3_384(crudo).hexdigest()
        tmp = salida + ".tmp"
        with open(tmp, "w", encoding="utf-8", newline="\n") as f:
            f.write(rust(a.red, custodios, sha))
        rustfmt(tmp)
        os.replace(tmp, salida)
    except (Error, OSError) as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    print(f"{len(custodios)} custodios escritos en {salida}")
    print(f"SHA3-384 de {entrada}: {sha}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
