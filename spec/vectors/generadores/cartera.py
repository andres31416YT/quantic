#!/usr/bin/env python3
"""Genera spec/vectors/cartera.json: derivación de la cartera con SLIP-0021 + SLIP-0027.
Implementación independiente de la de Rust (`crates/quantic-crypto/src/slip21.rs`,
`crates/quantic-wallet/src/keys.rs`), solo con la biblioteca estándar (`hmac`, `hashlib`).
Antes de generar nada comprueba el ejemplo del documento SLIP-0021.

Uso: python3 spec/vectors/generadores/cartera.py           (reescribe el JSON)
     python3 spec/vectors/generadores/cartera.py --stdout  (lo imprime)

Las frases son de prueba: NUNCA usarlas con fondos reales.
"""
import hashlib, hmac, json, os, sys

# --- SLIP-0021 --------------------------------------------------------------------------------


def master(seed):
    return hmac.new(b"Symmetric key seed", seed, hashlib.sha512).digest()


def child(node, label):
    return hmac.new(node[:32], b"\x00" + label, hashlib.sha512).digest()


def key(node):
    return node[32:]


def path(node, labels):
    for l in labels:
        node = child(node, l.encode())
    return node


def autoprueba():
    """Ejemplo del documento SLIP-0021 (semilla BIP-39 de "all all … all", sin contraseña)."""
    s = hashlib.pbkdf2_hmac("sha512", " ".join(["all"] * 12).encode(), b"mnemonic", 2048)
    assert s.hex() == ("c76c4ac4f4e4a00d6b274d5c39c700bb4a7ddc04fbc6f78e85ca75007b5b495f"
                       "74a9043eeb77bdd53aa6fc3a0e31462270316fa04b8c19114c8798706cd02ac8")
    m = master(s)
    esperado = {
        (): "dbf12b44133eaab506a740f6565cc117228cbf1dd70635cfa8ddfdc9af734756",
        ("SLIP-0021",): "1d065e3ac1bbe5c7fad32cf2305f7d709dc070d672044a19e610c77cdf33de0d",
        ("SLIP-0021", "Master encryption key"):
            "ea163130e35bbafdf5ddee97a17b39cef2be4b4f390180d65b54cf05c6a82fde",
        ("SLIP-0021", "Authentication key"):
            "47194e938ab24cc82bfa25f6486ed54bebe79c40ae2a5a32ea6db294d81861a6",
    }
    for p, k in esperado.items():
        assert key(path(m, p)).hex() == k, f"SLIP-0021 no reproduce {p}"


# --- Cartera de Quantic -------------------------------------------------------------------------
APP = "QTC-WALLET-v1"
TIPO = "qt-v1"
# Orden del grupo de secp256k1 (BIP-340).
N_SECP = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141


def etiquetas(moneda, cuenta, cambio, indice, esquema):
    assert cambio in (0, 1) and all(0 <= v < 2**31 for v in (moneda, cuenta, indice))
    return [APP, str(moneda), str(cuenta), TIPO, esquema, str(cambio), str(indice)]


def caso(raiz, ruta, con_nodos):
    moneda, cuenta, cambio, indice = ruta
    c = {
        "ruta": f'm/"{APP}"/"{moneda}"/"{cuenta}"/"{TIPO}"/…/"{cambio}"/"{indice}"',
        "moneda": moneda, "cuenta": cuenta, "cambio": cambio, "indice": indice,
    }
    ml = path(raiz, etiquetas(*ruta, "ML-DSA-87"))
    if con_nodos:
        # Nodos de la ruta de ML-DSA-87, nivel por nivel, hasta el insumo "seed".
        n, nodos = raiz, []
        for l in etiquetas(*ruta, "ML-DSA-87") + ["seed"]:
            n = child(n, l.encode())
            nodos.append({"etiqueta": l, "nodo": n.hex()})
        c["nodos_ml_dsa_87"] = nodos
    c["ML-DSA-87"] = {"seed": key(child(ml, b"seed")).hex()}
    slh = path(raiz, etiquetas(*ruta, "SLH-DSA-SHA2-256s"))
    c["SLH-DSA-SHA2-256s"] = {l: key(child(slh, l.encode())).hex()
                              for l in ("SK.seed", "SK.prf", "PK.seed")}
    sk = child(path(raiz, etiquetas(*ruta, "BIP-340")), b"sk")
    for intento in range(256):
        k = key(child(sk, str(intento).encode()))
        if 0 < int.from_bytes(k, "big") < N_SECP:
            break
    else:
        raise SystemExit("ningún candidato Schnorr válido")
    c["BIP-340"] = {"intento": intento, "sk": k.hex()}
    return c


FRASE = " ".join(["abandon"] * 23 + ["art"])
RUTAS = [
    (1364478275, 0, 0, 0),                    # mainnet: primera dirección de recepción
    (1364478275, 0, 0, 1),
    (1364478275, 0, 1, 0),                    # primera dirección de cambio
    (1364478275, 1, 0, 0),                    # segunda cuenta
    (1364478275, 2**31 - 1, 1, 2**31 - 1),    # máximos
    (1, 0, 0, 0),                             # testnet y regtest
]


def main():
    autoprueba()
    semillas = []
    for clave in ["", "QTC"]:
        seed = hashlib.pbkdf2_hmac("sha512", FRASE.encode(), ("mnemonic" + clave).encode(), 2048)
        raiz = master(seed)
        semillas.append({
            "frase": FRASE,
            "contrasena": clave,
            "semilla_bip39": seed.hex(),
            "m": raiz.hex(),
            "casos": [caso(raiz, r, i == 0) for i, r in enumerate(RUTAS)],
        })
    out = {
        "descripcion": "Cartera de Quantic: SLIP-0021 + SLIP-0027, rutas "
                       "m/\"QTC-WALLET-v1\"/moneda/cuenta/\"qt-v1\"/esquema/cambio/índice/insumo "
                       "(docs/cartera.md). BIP-340 es una extensión de Quantic. Frases de prueba: "
                       "no usar con fondos reales.",
        "aplicacion": APP,
        "tipo_de_direccion": TIPO,
        "semillas": semillas,
    }
    texto = json.dumps(out, indent=2, ensure_ascii=False) + "\n"
    if "--stdout" in sys.argv:
        sys.stdout.write(texto)
    else:
        with open(os.path.join(os.path.dirname(__file__), "..", "cartera.json"), "w") as f:
            f.write(texto)


if __name__ == "__main__":
    main()
