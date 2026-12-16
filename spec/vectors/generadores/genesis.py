#!/usr/bin/env python3
"""Genera spec/vectors/genesis.json: génesis armados desde cero, sin código Rust.

Implementación independiente de `crates/quantic-consensus/src/genesis.rs`, escrita a partir de
docs/consensus-rules.md (C1 codificación, C2 txid/wtxid, C3 Merkle, C5 PoW) y de las etiquetas
QTC-GENESIS-v1, QTC-TXID-v1, QTC-WTXID-v1, QTC-MERKLE-v1 y QTC-BLOCK-v1. Sirve para la
verificación independiente de la ceremonia (docs/ceremonia-genesis.md §4).

Casos:
  * regtest: el génesis real de la red local (hora 1796428800, mensaje "Quantic regtest");
  * dos casos PRUEBA-NO-USAR con el `pow_limit_bits` de testnet y de mainnet, hora y mensaje
    ficticios. NO son génesis de ninguna red: la hora se eligió para que el primer nonce válido
    sea chico y este generador lo encuentre en segundos.

Uso:
  python3 spec/vectors/generadores/genesis.py
      reescribe spec/vectors/genesis.json
  python3 spec/vectors/generadores/genesis.py --bits 1d00ffff --time T --note "texto"
      calcula un génesis cualquiera e imprime su JSON (verificación de la ceremonia; con la
      dificultad de mainnet puede tardar horas en Python)
"""
import hashlib
import json
import os
import sys

TAG_GENESIS = "QTC-GENESIS-v1"
TAG_TXID = "QTC-TXID-v1"
TAG_WTXID = "QTC-WTXID-v1"
TAG_MERKLE = "QTC-MERKLE-v1"
TAG_BLOCK = "QTC-BLOCK-v1"

COIN = 100_000_000
SUBSIDIO_0 = 6 * COIN  # S1: subsidio del bloque 0
CERO48 = bytes(48)


def tagged(tag, *parts):
    """SHA3-384(len(etiqueta) ‖ etiqueta ‖ partes)."""
    t = tag.encode()
    return hashlib.sha3_384(bytes([len(t)]) + t + b"".join(parts)).digest()


def varint(n):
    """CompactSize mínimo (C1)."""
    if n <= 0xFC:
        return bytes([n])
    if n <= 0xFFFF:
        return b"\xfd" + n.to_bytes(2, "little")
    if n <= 0xFFFFFFFF:
        return b"\xfe" + n.to_bytes(4, "little")
    return b"\xff" + n.to_bytes(8, "little")


def u32(n):
    return n.to_bytes(4, "little")


def u64(n):
    return n.to_bytes(8, "little")


def coinbase(note):
    """(bytes sin testigo, bytes completos) de la coinbase del génesis."""
    base = (
        u32(1)  # versión 1: sin extensiones
        + varint(1)
        + CERO48 + u32(0xFFFFFFFF)  # entrada nula
        + u32(0xFFFFFFFF)  # sequence
        + varint(1)
        + u64(SUBSIDIO_0)  # valor ≠ 0: sin `reveal`
        + tagged(TAG_GENESIS, note)  # compromiso sin preimagen conocida
        + u32(0)  # lock_time
    )
    testigo = varint(1) + varint(len(note)) + note
    return base, base + testigo


def merkle(hojas):
    """C3: con etiqueta y sin duplicar el último nodo (un impar sube tal cual)."""
    nivel = list(hojas)
    while len(nivel) > 1:
        nivel = [tagged(TAG_MERKLE, nivel[i], nivel[i + 1]) if i + 1 < len(nivel) else nivel[i]
                 for i in range(0, len(nivel), 2)]
    return nivel[0]


def objetivo(bits):
    """`nBits` compacto → objetivo (como Bitcoin; negativo o desbordado no vale)."""
    exp, mant = bits >> 24, bits & 0x7FFFFF
    if bits & 0x800000 and mant:
        raise ValueError("bits negativo")
    t = mant >> (8 * (3 - exp)) if exp <= 3 else mant << (8 * (exp - 3))
    if t >= 1 << 256:
        raise ValueError("bits desborda")
    return t


def sha256d(b):
    return hashlib.sha256(hashlib.sha256(b).digest()).digest()


def genesis(bits, time, note):
    if not 1 <= len(note) <= 80 or any(c < 0x20 or c > 0x7E for c in note):
        raise ValueError("mensaje: ASCII imprimible de 1 a 80 bytes")
    base, completa = coinbase(note)
    txid = tagged(TAG_TXID, base)
    wtxid = tagged(TAG_WTXID, completa)
    raiz = merkle([txid])
    # Raíz de testigos: el wtxid de la coinbase cuenta como cero (como BIP-141).
    raiz_testigos = merkle([CERO48])
    pre = u32(1) + CERO48 + raiz + raiz_testigos + u64(time) + u32(bits)
    t = objetivo(bits)
    for nonce in range(1 << 32):
        encabezado = pre + u32(nonce)
        if int.from_bytes(sha256d(encabezado), "little") <= t:
            break
    else:
        raise ValueError(f"ningún nonce de 32 bits cumple el objetivo con la hora {time}")
    return {
        "bits": f"{bits:08x}",
        "time": time,
        "note": note.decode("ascii"),
        "note_hex": note.hex(),
        "coinbase": completa.hex(),
        "coinbase_txid": txid.hex(),
        "coinbase_wtxid": wtxid.hex(),
        "merkle_root": raiz.hex(),
        "witness_root": raiz_testigos.hex(),
        "nonce": nonce,
        "header": encabezado.hex(),
        "id": tagged(TAG_BLOCK, encabezado).hex(),
    }


CASOS = [
    ("regtest", "regtest", 0x207FFFFF, 1_796_428_800, b"Quantic regtest"),
    ("PRUEBA-NO-USAR (bits de testnet)", "testnet", 0x1D00FFFF, 1_800_000_774, b"PRUEBA-NO-USAR testnet"),
    ("PRUEBA-NO-USAR (bits de mainnet)", "mainnet", 0x1D00FFFF, 1_801_655_361, b"PRUEBA-NO-USAR mainnet"),
]


def main():
    args = sys.argv[1:]
    if args:
        opts = dict(zip(args[::2], args[1::2]))
        g = genesis(int(opts["--bits"], 16), int(opts["--time"]), opts["--note"].encode("ascii"))
        json.dump(g, sys.stdout, indent=2)
        print()
        return
    out = {
        "_nota": "Los casos PRUEBA-NO-USAR tienen hora y mensaje ficticios: no son el génesis de ninguna red.",
        "casos": [],
    }
    for nombre, red, bits, time, note in CASOS:
        out["casos"].append({"nombre": nombre, "parametros": red, **genesis(bits, time, note)})
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "genesis.json"), "w") as f:
        json.dump(out, f, indent=2, ensure_ascii=False)
        f.write("\n")


if __name__ == "__main__":
    main()
