"""Benchmark de verificación de firmas (medición propia, un núcleo).
Requiere: pip install pqcrypto coincurve
"""
import time, os, json, hashlib, sys
from pqcrypto.sign import ml_dsa_44, ml_dsa_65, slh_dsa_sha2_192s, slh_dsa_sha2_128s
from coincurve import PrivateKey

def bench(fn, min_t=1.0):
    n, t0 = 0, time.perf_counter()
    while True:
        for _ in range(20): fn()
        n += 20
        dt = time.perf_counter() - t0
        if dt > min_t: return dt / n * 1e6  # µs

msg = hashlib.sha256(b"QB-HYB-v1 tx").digest()
res = {}
sk = PrivateKey(os.urandom(32)); xonly = sk.public_key_xonly
sig = sk.sign_schnorr(msg)
res["Schnorr secp256k1"] = dict(pk=32, sig=64, verify_us=bench(lambda: xonly.verify(sig, msg)))
for name, m in [("ML-DSA-44", ml_dsa_44), ("ML-DSA-65", ml_dsa_65),
                ("SLH-DSA-SHA2-128s", slh_dsa_sha2_128s), ("SLH-DSA-SHA2-192s", slh_dsa_sha2_192s)]:
    pk, s = m.keygen(); sg = m.sign(s, msg)
    res[name] = dict(pk=len(pk), sig=len(sg), verify_us=bench(lambda: m.verify(pk, msg, sg)))
res["SHA-256 (1 hash 32 B)"] = dict(pk=0, sig=0, verify_us=bench(lambda: hashlib.sha256(msg).digest()))
for k, v in res.items():
    print(f"{k:24s} pk={v['pk']:6d} B  firma={v['sig']:6d} B  verificar={v['verify_us']:9.1f} µs")
json.dump(res, open(sys.argv[1] if len(sys.argv) > 1 else "bench.json", "w"), indent=2)
