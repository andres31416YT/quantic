#!/usr/bin/env python3
"""Lado Bitcoin del intercambio atómico de prueba (scripts/intercambio-btc-regtest.sh).

SOLO PARA REGTEST: llaves de un solo uso, ECDSA sin protección contra canales laterales y sin
dependencias (biblioteca estándar). No usar con fondos reales. El que decide si algo es válido
es bitcoind (testmempoolaccept / sendrawtransaction).

Script P2WSH del HTLC (docs/intercambio-btc.md):

    OP_IF
        OP_SIZE 32 OP_EQUALVERIFY OP_SHA256 <H> OP_EQUALVERIFY <llave del receptor>
    OP_ELSE
        <vence> OP_CHECKLOCKTIMEVERIFY OP_DROP <llave del emisor>
    OP_ENDIF
    OP_CHECKSIG

Subcomandos (todo en JSON por stdout):
    llave                                  -> {"priv", "pub"}
    crear H vence pub_receptor pub_emisor  -> {"script", "address", "spk"}
    crear-sin-size-control …               -> igual, SIN OP_SIZE 32 (solo control de la prueba)
    cobrar  script txid vout valor priv preimagen spk_destino tarifa -> {"hex"}
    reembolsar script txid vout valor priv spk_destino tarifa vence -> {"hex"}
"""

import hashlib
import json
import secrets
import sys

# --------------------------------------------------------------------------- secp256k1
P = 2**256 - 2**32 - 977
N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141
G = (
    0x79BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798,
    0x483ADA7726A3C4655DA4FBFC0E1108A8FD17B448A68554199C47D08FFB10D4B8,
)


def suma(a, b):
    if a is None:
        return b
    if b is None:
        return a
    if a[0] == b[0] and (a[1] + b[1]) % P == 0:
        return None
    if a == b:
        m = 3 * a[0] * a[0] * pow(2 * a[1], -1, P) % P
    else:
        m = (b[1] - a[1]) * pow(b[0] - a[0], -1, P) % P
    x = (m * m - a[0] - b[0]) % P
    return (x, (m * (a[0] - x) - a[1]) % P)


def por(k, pt=G):
    r = None
    while k:
        if k & 1:
            r = suma(r, pt)
        pt = suma(pt, pt)
        k >>= 1
    return r


def publica(priv):
    x, y = por(priv)
    return bytes([2 + (y & 1)]) + x.to_bytes(32, "big")


def der(r, s):
    def entero(v):
        b = v.to_bytes(32, "big").lstrip(b"\0")
        if b[0] & 0x80:
            b = b"\0" + b
        return b"\x02" + bytes([len(b)]) + b

    cuerpo = entero(r) + entero(s)
    return b"\x30" + bytes([len(cuerpo)]) + cuerpo


def firmar(priv, z):
    while True:
        k = secrets.randbelow(N - 1) + 1
        r = por(k)[0] % N
        s = pow(k, -1, N) * (z + r * priv) % N
        if r and s:
            # S baja (BIP-62/146): si no, la regla de política de bitcoind la rechaza.
            return der(r, min(s, N - s))


# --------------------------------------------------------------------------- codificación
def sha256(b):
    return hashlib.sha256(b).digest()


def dsha(b):
    return sha256(sha256(b))


def varint(n):
    if n < 0xFD:
        return bytes([n])
    if n <= 0xFFFF:
        return b"\xfd" + n.to_bytes(2, "little")
    return b"\xfe" + n.to_bytes(4, "little")


def empujar(b):
    assert len(b) < 0x4C
    return bytes([len(b)]) + b


def numero(n):
    """Empuje mínimo de un número de script (CScriptNum), positivo."""
    assert n > 0
    b = n.to_bytes((n.bit_length() + 8) // 8, "little")
    while len(b) > 1 and b[-1] == 0 and not (b[-2] & 0x80):
        b = b[:-1]
    return empujar(b)


OP_IF, OP_ELSE, OP_ENDIF = 0x63, 0x67, 0x68
OP_SIZE, OP_EQUALVERIFY, OP_SHA256 = 0x82, 0x88, 0xA8
OP_CLTV, OP_DROP, OP_CHECKSIG = 0xB1, 0x75, 0xAC


def script_htlc(h, vence, pub_receptor, pub_emisor, con_size=True):
    # con_size=False existe SOLO como control negativo de la prueba (muestra que sin OP_SIZE 32
    # Bitcoin aceptaría una preimagen de otro largo); nunca para fondos.
    tamano = bytes([OP_SIZE]) + numero(32) + bytes([OP_EQUALVERIFY]) if con_size else b""
    return (
        bytes([OP_IF])
        + tamano
        + bytes([OP_SHA256])
        + empujar(h)
        + bytes([OP_EQUALVERIFY])
        + empujar(pub_receptor)
        + bytes([OP_ELSE])
        + numero(vence)
        + bytes([OP_CLTV, OP_DROP])
        + empujar(pub_emisor)
        + bytes([OP_ENDIF, OP_CHECKSIG])
    )


CHARSET = "qpzry9x8gf2tvdw0s3jn54khce6mua7l"


def bech32(hrp, version, programa):
    """Bech32 (BIP-173): segwit v0."""

    def polymod(vals):
        gen = [0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3]
        chk = 1
        for v in vals:
            b = chk >> 25
            chk = (chk & 0x1FFFFFF) << 5 ^ v
            for i in range(5):
                chk ^= gen[i] if ((b >> i) & 1) else 0
        return chk

    datos, acc, bits = [version], 0, 0
    for b in programa:
        acc = (acc << 8) | b
        bits += 8
        while bits >= 5:
            bits -= 5
            datos.append((acc >> bits) & 31)
    if bits:
        datos.append((acc << (5 - bits)) & 31)
    exp = [ord(c) >> 5 for c in hrp] + [0] + [ord(c) & 31 for c in hrp]
    pm = polymod(exp + datos + [0] * 6) ^ 1
    chk = [(pm >> 5 * (5 - i)) & 31 for i in range(6)]
    return hrp + "1" + "".join(CHARSET[d] for d in datos + chk)


# --------------------------------------------------------------------------- tx
def gasto(script, txid, vout, valor, priv, spk_destino, tarifa, testigo, lock_time, sequence):
    """Tx de una entrada (el HTLC) y una salida, firmada con BIP-143 (SIGHASH_ALL)."""
    prevout = bytes.fromhex(txid)[::-1] + vout.to_bytes(4, "little")
    seq = sequence.to_bytes(4, "little")
    salida = (valor - tarifa).to_bytes(8, "little") + varint(len(spk_destino)) + spk_destino
    lt = lock_time.to_bytes(4, "little")
    pre = (
        (2).to_bytes(4, "little")
        + dsha(prevout)
        + dsha(seq)
        + prevout
        + varint(len(script))
        + script
        + valor.to_bytes(8, "little")
        + seq
        + dsha(salida)
        + lt
        + (1).to_bytes(4, "little")
    )
    z = int.from_bytes(dsha(pre), "big")
    items = [firmar(priv, z) + b"\x01"] + testigo + [script]
    wit = varint(len(items)) + b"".join(varint(len(i)) + i for i in items)
    tx = (
        (2).to_bytes(4, "little")
        + b"\x00\x01"
        + b"\x01"
        + prevout
        + b"\x00"
        + seq
        + b"\x01"
        + salida
        + wit
        + lt
    )
    return tx.hex()


def main(a):
    cmd = a[0]
    if cmd == "llave":
        priv = secrets.randbelow(N - 1) + 1
        out = {"priv": hex(priv)[2:], "pub": publica(priv).hex()}
    elif cmd in ("crear", "crear-sin-size-control"):
        h, vence, pr, pe = bytes.fromhex(a[1]), int(a[2]), bytes.fromhex(a[3]), bytes.fromhex(a[4])
        assert len(h) == 32
        s = script_htlc(h, vence, pr, pe, con_size=(cmd == "crear"))
        prog = sha256(s)
        out = {"script": s.hex(), "address": bech32("bcrt", 0, prog), "spk": "0020" + prog.hex()}
    elif cmd == "cobrar":
        s, txid, vout, valor, priv, pre, spk, tarifa = a[1:9]
        out = {
            "hex": gasto(
                bytes.fromhex(s), txid, int(vout), int(valor), int(priv, 16),
                bytes.fromhex(spk), int(tarifa), [bytes.fromhex(pre), b"\x01"], 0, 0xFFFFFFFF,
            )
        }
    elif cmd == "reembolsar":
        s, txid, vout, valor, priv, spk, tarifa, vence = a[1:9]
        out = {
            "hex": gasto(
                bytes.fromhex(s), txid, int(vout), int(valor), int(priv, 16),
                bytes.fromhex(spk), int(tarifa), [b""], int(vence), 0xFFFFFFFE,
            )
        }
    else:
        raise SystemExit(f"subcomando desconocido: {cmd}")
    print(json.dumps(out))


if __name__ == "__main__":
    main(sys.argv[1:])
