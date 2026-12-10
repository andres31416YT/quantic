#!/usr/bin/env python3
"""Genera spec/vectors/policy_leaf.json (hoja de política 0x03, L2-3).

Implementación independiente en Python (hashlib) de la codificación de la hoja, del hash de
llave y de la evaluación del testigo **hasta las firmas**. Las `firma_i` son de relleno (una
llave y una firma que no verifican), así que un caso que pasa forma, compromiso, hashes de
llave, hashlock y bloqueos termina en `BadSignature`. Los gastos con firmas reales están en
las pruebas de Rust (`quantic-script/src/tests_policy.rs`, `quantic-testkit/tests/hoja_politica.rs`).

Uso: python3 spec/vectors/generadores/policy_leaf.py > spec/vectors/policy_leaf.json
"""
import hashlib
import json
import struct

SCHNORR_PK, MLDSA_PK, SCHNORR_SIG, MLDSA_SIG = 32, 2592, 64, 4627
ITEM = SCHNORR_PK + MLDSA_PK + SCHNORR_SIG + MLDSA_SIG
THRESHOLD = 500_000_000


def tagged(tag, *parts):
    h = hashlib.sha3_384()
    t = tag.encode()
    h.update(bytes([len(t)]) + t)
    for p in parts:
        h.update(p)
    return h.digest()


def leaf_hash(leaf):
    return tagged("Quantic/leaf", leaf)


def branch(a, b):
    lo, hi = sorted([a, b])
    return tagged("Quantic/branch", lo, hi)


def key_hash(item):
    return tagged("QTC-POLICY-KEY-v1", item[: SCHNORR_PK + MLDSA_PK])


# Firmas de relleno: llave i y firma en ceros.
def firma(i):
    return bytes([i + 1]) * SCHNORR_PK + bytes([0x41 + i]) * MLDSA_PK + bytes(SCHNORR_SIG + MLDSA_SIG)


FIRMAS = [firma(i) for i in range(4)]
KH = [key_hash(f) for f in FIRMAS]


def enc(k, keys, after=None, older=None, hl=None, flags=None):
    f = (1 if after is not None else 0) | (2 if older is not None else 0) | (4 if hl else 0)
    out = bytes([0x03, f if flags is None else flags, k, len(keys)]) + b"".join(keys)
    if after is not None:
        out += struct.pack("<I", after)
    if older is not None:
        out += struct.pack("<I", older)
    if hl:
        out += bytes([hl[0]]) + hl[1]
    return out


def decode(b):
    """None si la hoja 0x03 no es canónica."""
    if len(b) < 4 or b[0] != 0x03:
        return None
    flags, k, n = b[1], b[2], b[3]
    if flags & ~0x07:
        return None
    want = 48 * n + (4 if flags & 1 else 0) + (4 if flags & 2 else 0) + (33 if flags & 4 else 0)
    rest = b[4:]
    if len(rest) != want:
        return None
    keys = [rest[i * 48 : (i + 1) * 48] for i in range(n)]
    rest = rest[48 * n :]
    after = older = hl = None
    if flags & 1:
        after = struct.unpack("<I", rest[:4])[0]
        rest = rest[4:]
    if flags & 2:
        older = struct.unpack("<I", rest[:4])[0]
        rest = rest[4:]
    if flags & 4:
        if rest[0] not in (1, 2):
            return None
        hl = (rest[0], rest[1:33])
    if not (1 <= k <= n and n <= 16 and k <= 12):
        return None
    if len(set(keys)) != n:
        return None
    if older is not None and (older & ~((1 << 31) | (1 << 22) | 0xFFFF) or older & (1 << 31)):
        return None
    return dict(k=k, keys=keys, after=after, older=older, hl=hl)


def digest(kind, pre):
    return hashlib.sha3_256(pre).digest() if kind == 1 else hashlib.sha256(pre).digest()


def evaluate(items, commitment, lock_time, sequence):
    """Resultado de consenso (y de política: es una hoja conocida) del testigo."""
    if len(items) > 16 or not items:
        return "BadWitness"
    p = decode(items[0])
    if p is None:
        return "BadWitness"
    path = items[1] if len(items) > 1 else b""
    extra = items[2:]
    if len(extra) < 2:
        return "BadWitness"
    pre, sel, sigs = extra[0], extra[1], extra[2:]
    if len(sigs) != p["k"] or any(len(s) != ITEM for s in sigs):
        return "BadWitness"
    if len(pre) != (32 if p["hl"] else 0):
        return "BadWitness"
    if len(sel) != 2:
        return "BadWitness"
    s = struct.unpack("<H", sel)[0]
    n = len(p["keys"])
    if bin(s).count("1") != p["k"] or (n < 16 and s >> n):
        return "BadWitness"
    if len(path) % 48:
        return "BadWitness"
    r = leaf_hash(items[0])
    hops = [path[i : i + 48] for i in range(0, len(path), 48)]
    if len(hops) > 8:
        return "CommitmentMismatch"
    for h in hops:
        r = branch(r, h)
    if r != commitment:
        return "CommitmentMismatch"
    chosen = [i for i in range(n) if s >> i & 1]
    for i, item in zip(chosen, sigs):
        if p["keys"][i] != key_hash(item):
            return "BadSignature"
    if p["hl"] and digest(p["hl"][0], pre) != p["hl"][1]:
        return "BadPreimage"
    if p["after"] is not None:
        a = p["after"]
        if sequence == 0xFFFFFFFF or (a < THRESHOLD) != (lock_time < THRESHOLD) or lock_time < a:
            return "LockNotMet"
    if p["older"] is not None:
        o = p["older"]
        if o >> 31 or sequence >> 31 or (o >> 22 & 1) != (sequence >> 22 & 1) or (sequence & 0xFFFF) < (o & 0xFFFF):
            return "LockNotMet"
    # Llegó a las firmas: las de relleno no verifican.
    return "BadSignature"


PRE = bytes([0x5A]) * 32
casos = []


def caso(nombre, leaf, rest, lock_time=0, sequence=0xFFFFFFFF, commitment=None, path=b""):
    items = [leaf, path] + rest
    c = commitment if commitment is not None else (
        branch(leaf_hash(leaf), path) if len(path) == 48 else leaf_hash(leaf)
    )
    testigo = []
    for it in items:
        if isinstance(it, int):
            testigo.append({"firma": it})
        else:
            testigo.append(it.hex())
    real = [FIRMAS[it] if isinstance(it, int) else it for it in items]
    casos.append(
        {
            "nombre": nombre,
            "testigo": testigo,
            "compromiso": c.hex(),
            "lock_time": lock_time,
            "sequence": sequence,
            "consenso": evaluate(real, c, lock_time, sequence),
        }
    )


sel = lambda *ix: struct.pack("<H", sum(1 << i for i in ix))
L = enc(2, KH[:3])  # 2-de-3

# Forma, compromiso y llaves.
caso("2-de-3 [0,1] llega a las firmas", L, [b"", sel(0, 1), 0, 1])
caso("2-de-3 [0,2] llega a las firmas", L, [b"", sel(0, 2), 0, 2])
caso("2-de-3 [1,2] llega a las firmas", L, [b"", sel(1, 2), 1, 2])
caso("1-de-1 con prueba de un nivel", enc(1, KH[:1]), [b"", sel(0), 0], path=bytes([9]) * 48)
caso("compromiso equivocado", L, [b"", sel(0, 1), 0, 1], commitment=bytes(48))
caso("prueba que no es múltiplo de 48", L, [b"", sel(0, 1), 0, 1], path=bytes(47))
caso("llave equivocada en la posición 1", L, [b"", sel(0, 1), 0, 3])
caso("llaves en orden distinto al selector", L, [b"", sel(0, 1), 1, 0])
caso("selector con 1 bit", L, [b"", sel(0), 0, 1])
caso("selector con 3 bits", L, [b"", sel(0, 1, 2), 0, 1])
caso("selector con bit >= n", L, [b"", sel(0, 3), 0, 1])
caso("selector de 1 byte", L, [b"", b"\x03", 0, 1])
caso("selector de 3 bytes", L, [b"", b"\x03\x00\x00", 0, 1])
caso("una firma de menos", L, [b"", sel(0, 1), 0])
caso("una firma de más", L, [b"", sel(0, 1), 0, 1, 2])
caso("sin preimagen ni selector", L, [])
caso("firma de un byte menos", L, [b"", sel(0, 1), 0, FIRMAS[1][:-1]])
caso("firma de un byte más", L, [b"", sel(0, 1), 0, FIRMAS[1] + b"\x00"])
caso("preimagen sin hashlock", L, [PRE, sel(0, 1), 0, 1])
caso("17 elementos", enc(1, KH[:1]), [b"", sel(0), 0] + [b""] * 14)

# Codificación de la hoja.
for nombre, leaf in [
    ("bandera desconocida 0x08", enc(1, KH[:1], flags=0x08)),
    ("bandera desconocida 0x80", enc(1, KH[:1], flags=0x80)),
    ("after anunciado y ausente", enc(1, KH[:1], flags=0x01)),
    ("k = 0", enc(0, KH[:1])),
    ("k > n", enc(3, KH[:2])),
    ("n = 0", bytes([3, 0, 0, 0])),
    ("llaves repetidas", enc(1, [KH[0], KH[0]])),
    ("hoja con un byte de más", enc(1, KH[:1]) + b"\x00"),
    ("hoja con un byte de menos", enc(1, KH[:1])[:-1]),
    ("older con bit 31", enc(1, KH[:1], older=(1 << 31) | 5)),
    ("older con bit 16", enc(1, KH[:1], older=(1 << 16) | 5)),
    ("hash_kind 0", enc(1, KH[:1], hl=(0, bytes(32)))),
    ("hash_kind 3", enc(1, KH[:1], hl=(3, bytes(32)))),
]:
    caso("hoja inválida: " + nombre, leaf, [b"", sel(0), 0])

# n = 17 y k = 13 (fuera de rango).
many = [tagged("x", bytes([i])) for i in range(17)]
caso("hoja inválida: n = 17", enc(1, many), [b"", sel(0), 0])
caso("hoja inválida: k = 13", enc(13, many[:13]), [b"", sel(0), 0])

# Hashlock.
for kind, nom in [(1, "SHA3-256"), (2, "SHA-256")]:
    hl = enc(1, KH[:1], hl=(kind, digest(kind, PRE)))
    caso(f"hashlock {nom} correcto llega a las firmas", hl, [PRE, sel(0), 0])
    caso(f"hashlock {nom} preimagen equivocada", hl, [bytes([0x5B]) * 32, sel(0), 0])
    caso(f"hashlock {nom} preimagen de 31 B", hl, [PRE[:31], sel(0), 0])
    caso(f"hashlock {nom} preimagen de 33 B", hl, [PRE + b"\x00", sel(0), 0])
    caso(f"hashlock {nom} preimagen vacía", hl, [b"", sel(0), 0])
caso("SHA-256 simple, no doble", enc(1, KH[:1], hl=(2, hashlib.sha256(hashlib.sha256(PRE).digest()).digest())), [PRE, sel(0), 0])

# after (CLTV).
A = enc(1, KH[:1], after=1000)
caso("after 1000, lock_time 1000", A, [b"", sel(0), 0], lock_time=1000, sequence=0)
caso("after 1000, lock_time 999", A, [b"", sel(0), 0], lock_time=999, sequence=0)
caso("after 1000, sequence final", A, [b"", sel(0), 0], lock_time=1000)
caso("after 1000, lock_time de tiempo", A, [b"", sel(0), 0], lock_time=THRESHOLD, sequence=0)
T = enc(1, KH[:1], after=1_800_000_000)
caso("after tiempo, lock_time igual", T, [b"", sel(0), 0], lock_time=1_800_000_000, sequence=0)
caso("after tiempo, lock_time -1 s", T, [b"", sel(0), 0], lock_time=1_799_999_999, sequence=0)
caso("after tiempo, lock_time de altura", T, [b"", sel(0), 0], lock_time=THRESHOLD - 1, sequence=0)
caso("after 499999999 con lock_time 500000000", enc(1, KH[:1], after=THRESHOLD - 1), [b"", sel(0), 0], lock_time=THRESHOLD, sequence=0)

# older (CSV).
O = enc(1, KH[:1], older=144)
caso("older 144, sequence 144", O, [b"", sel(0), 0], sequence=144)
caso("older 144, sequence 143", O, [b"", sel(0), 0], sequence=143)
caso("older 144, sequence con bit 22", O, [b"", sel(0), 0], sequence=(1 << 22) | 144)
caso("older 144, sequence con bit 31", O, [b"", sel(0), 0], sequence=(1 << 31) | 144)
caso("older 144, sequence con bit 20 (ignorado)", O, [b"", sel(0), 0], sequence=(1 << 20) | 144)
OT = enc(1, KH[:1], older=(1 << 22) | 10)
caso("older 10x512 s, sequence igual", OT, [b"", sel(0), 0], sequence=(1 << 22) | 10)
caso("older 10x512 s, sequence -512 s", OT, [b"", sel(0), 0], sequence=(1 << 22) | 9)
caso("older 10x512 s, sequence por bloques", OT, [b"", sel(0), 0], sequence=10)

# Orden: hashes de llave, luego hashlock, luego bloqueos.
ALL = enc(1, KH[:1], after=50, older=6, hl=(1, digest(1, PRE)))
caso("todo junto llega a las firmas", ALL, [PRE, sel(0), 0], lock_time=50, sequence=6)
caso("llave mala gana a preimagen mala", ALL, [bytes(32), sel(0), 1], lock_time=0, sequence=0)
caso("preimagen mala gana a bloqueo", ALL, [bytes(32), sel(0), 0], lock_time=0, sequence=0)

print(
    json.dumps(
        {
            "regla": "L2-3 (C22). Hoja 0x03 = 0x03 ‖ flags ‖ k ‖ n ‖ n×key_hash(48) ‖ [after u32 LE] ‖ "
            "[older u32 LE] ‖ [hash_kind ‖ hash(32)]; key_hash = SHA3-384 etiquetado 'QTC-POLICY-KEY-v1' "
            "de schnorr_pk ‖ mldsa_pk. Testigo exacto [hoja, prueba, preimagen_o_vacío, selector u16 LE, "
            "firma_1..firma_k]. Orden: forma → compromiso → hashes de llave → hashlock → after → older → "
            "firmas. Las firmas de este archivo son de relleno: un caso que llega a ellas da BadSignature. "
            "La política da el mismo resultado que el consenso (es una hoja conocida).",
            "generado_por": "spec/vectors/generadores/policy_leaf.py (Python hashlib, implementación independiente)",
            "firmas": [f.hex() for f in FIRMAS],
            "casos": casos,
        },
        indent=1,
    )
)
