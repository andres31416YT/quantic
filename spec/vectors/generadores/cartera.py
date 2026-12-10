#!/usr/bin/env python3
"""Genera spec/vectors/cartera.json: ruta de la cartera m/44'/moneda'/cuenta'/cambio'/índice'.
Implementación independiente de la de Rust (`crates/quantic-crypto/src/kdf.rs`,
`crates/quantic-wallet/src/keys.rs`): Keccak, cSHAKE256 y KMAC256 (NIST SP 800-185) escritos
aquí, sin bibliotecas fuera de la estándar. Se comprueban contra la muestra 4 de KMAC256 del
NIST antes de generar nada.

Uso: python3 spec/vectors/generadores/cartera.py           (reescribe el JSON)
     python3 spec/vectors/generadores/cartera.py --stdout  (lo imprime)

Las frases son de prueba: NUNCA usarlas con fondos reales.
"""
import hashlib, json, os, sys

# --- Keccak-f[1600] ---------------------------------------------------------------------------
RC = [
    0x0000000000000001, 0x0000000000008082, 0x800000000000808A, 0x8000000080008000,
    0x000000000000808B, 0x0000000080000001, 0x8000000080008081, 0x8000000000008009,
    0x000000000000008A, 0x0000000000000088, 0x0000000080008009, 0x000000008000000A,
    0x000000008000808B, 0x800000000000008B, 0x8000000000008089, 0x8000000000008003,
    0x8000000000008002, 0x8000000000000080, 0x000000000000800A, 0x800000008000000A,
    0x8000000080008081, 0x8000000000008080, 0x0000000080000001, 0x8000000080008008,
]
ROT = [
    [0, 36, 3, 41, 18], [1, 44, 10, 45, 2], [62, 6, 43, 15, 61],
    [28, 55, 25, 21, 56], [27, 20, 39, 8, 14],
]
M64 = (1 << 64) - 1


def rol(x, n):
    return ((x << n) | (x >> (64 - n))) & M64 if n else x


def keccak_f(a):
    for rc in RC:
        c = [a[x][0] ^ a[x][1] ^ a[x][2] ^ a[x][3] ^ a[x][4] for x in range(5)]
        d = [c[(x - 1) % 5] ^ rol(c[(x + 1) % 5], 1) for x in range(5)]
        a = [[a[x][y] ^ d[x] for y in range(5)] for x in range(5)]
        b = [[0] * 5 for _ in range(5)]
        for x in range(5):
            for y in range(5):
                b[y][(2 * x + 3 * y) % 5] = rol(a[x][y], ROT[x][y])
        a = [[b[x][y] ^ ((~b[(x + 1) % 5][y]) & b[(x + 2) % 5][y]) for y in range(5)]
             for x in range(5)]
        a[0][0] ^= rc
    return a


def keccak(rate, msg, pad, out_len):
    """Esponja Keccak[c] con el byte de relleno `pad` (0x04 para cSHAKE, 0x1F para SHAKE)."""
    p = bytearray(msg) + bytes([pad])
    while len(p) % rate:
        p.append(0)
    p[-1] |= 0x80
    a = [[0] * 5 for _ in range(5)]
    for off in range(0, len(p), rate):
        blk = p[off:off + rate]
        for i in range(rate // 8):
            x, y = i % 5, i // 5
            a[x][y] ^= int.from_bytes(blk[8 * i:8 * i + 8], "little")
        a = keccak_f(a)
    out = bytearray()
    while True:
        for i in range(rate // 8):
            x, y = i % 5, i // 5
            out += a[x][y].to_bytes(8, "little")
        if len(out) >= out_len:
            return bytes(out[:out_len])
        a = keccak_f(a)


# --- SP 800-185 -------------------------------------------------------------------------------
RATE = 136  # cSHAKE256 / KMAC256


def left_encode(x):
    n = max(1, (x.bit_length() + 7) // 8)
    return bytes([n]) + x.to_bytes(n, "big")


def right_encode(x):
    n = max(1, (x.bit_length() + 7) // 8)
    return x.to_bytes(n, "big") + bytes([n])


def encode_string(s):
    return left_encode(8 * len(s)) + s


def bytepad(x, w):
    z = left_encode(w) + x
    return z + b"\x00" * (-len(z) % w)


def cshake256(x, out_len, n, s):
    assert n or s
    return keccak(RATE, bytepad(encode_string(n) + encode_string(s), RATE) + x, 0x04, out_len)


def kmac256(key, data, out_len, custom):
    x = bytepad(encode_string(key), RATE) + data + right_encode(8 * out_len)
    return cshake256(x, out_len, b"KMAC", custom)


def autoprueba():
    """Muestra 4 de KMAC256 del NIST (KMAC_samples.pdf)."""
    k = bytes(range(0x40, 0x60))
    got = kmac256(k, bytes([0, 1, 2, 3]), 64, b"My Tagged Application")
    want = bytes.fromhex(
        "20C570C31346F703C9AC36C61C03CB64C3970D0CFC787E9B79599D273A68D2F7"
        "F69D4CC3DE9D104A351689F27CF6F5951F0103F33F4F24871024D9C27773A8DD")
    assert got == want, "KMAC256 no reproduce la muestra del NIST"
    assert keccak(RATE, b"", 0x1F, 32) == hashlib.shake_256(b"").digest(32), "Keccak/SHAKE256"


# --- Cartera ----------------------------------------------------------------------------------
MASTER, CKD, KEY = b"QTC-WALLET-MASTER-v1", b"QTC-WALLET-CKD-v1", b"QTC-WALLET-KEY-v1"
HARD = 0x80000000


def semilla_bip39(frase, clave):
    return hashlib.pbkdf2_hmac("sha512", frase.encode(), ("mnemonic" + clave).encode(), 2048)


def niveles(ruta):
    partes = ruta.split("/")
    assert partes[0] == "m" and len(partes) == 6
    v = []
    for p in partes[1:]:
        assert p.endswith("'")
        v.append(int(p[:-1]) | HARD)
    assert v[0] == 44 | HARD
    return v


def caso(raiz, ruta, con_nodos):
    nodo, nodos = raiz, []
    for nivel in niveles(ruta):
        nodo = kmac256(nodo, nivel.to_bytes(4, "big"), 64, CKD)
        nodos.append(nodo.hex())
    c = {"ruta": ruta}
    if con_nodos:
        c["nodos"] = nodos
    c["schnorr"] = kmac256(nodo, b"schnorr", 32, KEY).hex()
    c["mldsa"] = kmac256(nodo, b"mldsa", 32, KEY).hex()
    c["slhdsa"] = kmac256(nodo, b"slhdsa", 96, KEY).hex()
    return c


FRASE = " ".join(["abandon"] * 23 + ["art"])
RUTAS = [
    "m/44'/9733'/0'/0'/0'",   # mainnet: primera dirección de recepción
    "m/44'/9733'/0'/0'/1'",
    "m/44'/9733'/0'/1'/0'",   # primera dirección de cambio
    "m/44'/9733'/1'/0'/0'",   # segunda cuenta
    "m/44'/9733'/2147483647'/1'/2147483647'",  # máximos
    "m/44'/1'/0'/0'/0'",      # testnet y regtest
]


def main():
    autoprueba()
    semillas = []
    for clave in ["", "QTC"]:
        seed = semilla_bip39(FRASE, clave)
        raiz = kmac256(seed, b"", 64, MASTER)
        semillas.append({
            "frase": FRASE,
            "contrasena": clave,
            "semilla_bip39": seed.hex(),
            "raiz": raiz.hex(),
            "casos": [caso(raiz, r, i == 0) for i, r in enumerate(RUTAS)],
        })
    out = {
        "descripcion": "Ruta de la cartera m/44'/moneda'/cuenta'/cambio'/índice', todo "
                       "endurecido, con KMAC256 (docs/cartera.md). Frases de prueba: no usar "
                       "con fondos reales.",
        "etiquetas": {"raiz": MASTER.decode(), "hijo": CKD.decode(), "llave": KEY.decode()},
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
