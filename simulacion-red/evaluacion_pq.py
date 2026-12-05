"""Evaluación de medidas post-cuánticas adicionales: costo (medido) frente a reducción de riesgo.
Uso: python3 evaluacion_pq.py [carpeta_salida]
Requiere: numpy, matplotlib, pqcrypto, coincurve
"""
import sys, os, json, time, hashlib, math
import numpy as np
import matplotlib; matplotlib.use("Agg")
import matplotlib.pyplot as plt
from pqcrypto.sign import ml_dsa_65, ml_dsa_87, slh_dsa_sha2_192s, slh_dsa_sha2_256s, slh_dsa_shake_256s
import parametros as P

OUT = sys.argv[1] if len(sys.argv) > 1 else "resultados"
os.makedirs(OUT, exist_ok=True)
rng = np.random.default_rng(11)
R = {}

def bench(fn, min_t=0.6):
    n, t0 = 0, time.perf_counter()
    while True:
        for _ in range(10): fn()
        n += 10
        if time.perf_counter() - t0 > min_t: return (time.perf_counter() - t0) / n * 1e6

# ---------- 1. Mediciones ----------
msg = os.urandom(64)
R["hash_us_64B"] = {n: round(bench(lambda f=f: f(msg).digest()), 3) for n, f in
                    [("SHA-256", hashlib.sha256), ("SHA-384", hashlib.sha384), ("SHA3-256", hashlib.sha3_256), ("SHA3-384", hashlib.sha3_384)]}
sigs = {}
for name, m in [("ML-DSA-65", ml_dsa_65), ("ML-DSA-87", ml_dsa_87), ("SLH-DSA-SHA2-192s", slh_dsa_sha2_192s),
                ("SLH-DSA-SHA2-256s", slh_dsa_sha2_256s)]:
    pk, sk = m.keygen(); sg = m.sign(sk, msg)
    sigs[name] = dict(pk=len(pk), sig=len(sg), verify_us=round(bench(lambda: m.verify(pk, msg, sg)), 1))
R["firmas"] = sigs

# ---------- 2. Tamaño por transacción y TPS (4 MB / 120 s) ----------
def input_bytes(hash_len=32, mldsa="ML-DSA-65"):
    s = sigs[mldsa]
    return (hash_len + 4) + 4 + 1 + 32 + 64 + s["pk"] + s["sig"] + (hash_len + 1) + 6
def output_bytes(hash_len=32): return 8 + 1 + hash_len
def tx(hash_len=32, mldsa="ML-DSA-65", extra=0):
    return 10 + 2 * input_bytes(hash_len, mldsa) + 2 * output_bytes(hash_len) + extra
BLOCK, T = 4e6, 120
base = tx()
opts = {
    "Base actual": base,
    "Hashes de 384 bits (SHA3-384)": tx(48),
    "Commit-reveal (compromiso de 64 B por tx)": tx(extra=64 + 41),   # salida de compromiso extra
    "Derivación de llaves solo con hash": base,
    "Checkpoints con ML-DSA-87 + SLH-DSA-256s": base,                  # costo fuera de las tx
    "STARK con parámetros demostrables": base,                         # solo clientes ligeros
    "Alternativa: ML-DSA-87 en cada gasto": tx(mldsa="ML-DSA-87"),
    "Todo junto (sin ML-DSA-87)": tx(48, extra=48 + 57),
    "Todo junto + ML-DSA-87": tx(48, "ML-DSA-87", extra=48 + 57),
}
R["tx_bytes"] = {k: v for k, v in opts.items()}
R["tps_4MB_120s"] = {k: round(BLOCK / v / T, 3) for k, v in opts.items()}
R["tps_cambio_pct"] = {k: round((base / v - 1) * 100, 1) for k, v in opts.items()}
# Checkpoints: 5 de 7 firmantes, uno por hora
ck = 5 * (sigs["ML-DSA-87"]["sig"] + sigs["SLH-DSA-SHA2-256s"]["sig"]) + 7 * (sigs["ML-DSA-87"]["pk"] + sigs["SLH-DSA-SHA2-256s"]["pk"])
R["checkpoint_bytes"] = ck
R["checkpoint_pct_del_espacio"] = round(ck / (BLOCK * 3600 / T) * 100, 3)
R["checkpoint_verify_ms"] = round(5 * (sigs["ML-DSA-87"]["verify_us"] + sigs["SLH-DSA-SHA2-256s"]["verify_us"]) / 1000, 2)
# CPU por bloque (4 núcleos)
n_in = BLOCK / base * 2
R["cpu_bloque_s"] = {
    "ML-DSA-65": round(n_in * (P.VERIFY_US["schnorr"] + sigs["ML-DSA-65"]["verify_us"]) / 1e6 / 4, 3),
    "ML-DSA-87": round(BLOCK / opts["Alternativa: ML-DSA-87 en cada gasto"] * 2 * (P.VERIFY_US["schnorr"] + sigs["ML-DSA-87"]["verify_us"]) / 1e6 / 4, 3),
}

# ---------- 3. Reducción de riesgo ----------
# 3a. Robo por adelantamiento en mempool (solo si el atacante rompe a la vez curvas y retículos).
# Sin commit-reveal: gana si deriva la llave antes de que la tx se mine: P = exp(-t/T) (bloque siguiente, Poisson).
# Con commit-reveal (6 bloques de espera): necesita reorganizar >= 6 bloques; con penalización por bloques ocultos.
def p_reorg(q, z=6, trials=200_000, horizon=300):
    att = rng.random((trials, horizon)) < q
    a = 1 + np.cumsum(att, 1); h = np.cumsum(~att, 1)
    return ((h >= z) & (a > 2 * h) & (h <= 20)).any(1).mean()
tb = np.array([10, 30, 60, 120, 300, 600, 1800])
front = np.exp(-tb / T)
R["adelantamiento_sin_commit_pct"] = {f"{t}s": round(float(p) * 100, 2) for t, p in zip(tb, front)}
R["adelantamiento_con_commit_pct"] = {f"atacante {int(q*100)}% hashrate": round(float(p_reorg(q)) * 100, 4) for q in (0.0, 0.1, 0.3)}

# 3b. Hash de 256 vs 384 bits: trabajo para colisión y preimagen (log2)
R["seguridad_hash_log2"] = {
    "256 bits": dict(preimagen_clasica=256, preimagen_grover=128, colision_clasica=128, colision_cuantica_BHT=85),
    "384 bits": dict(preimagen_clasica=384, preimagen_grover=192, colision_clasica=192, colision_cuantica_BHT=128),
}

# ---------- 4. Gráfico ----------
fig, axs = plt.subplots(1, 2, figsize=(10.5, 4))
names = list(opts)
vals = [R["tps_4MB_120s"][k] for k in names]
colors = ["#6b7280"] + ["#2e9e6b"] * 5 + ["#e07a1f", "#2a6fdb", "#c23b5a"]
axs[0].barh(names[::-1], vals[::-1], color=colors[::-1])
for i, v in enumerate(vals[::-1]): axs[0].text(v + .03, i, f"{v:.2f}", va="center", fontsize=8)
axs[0].set_xlabel("TPS con bloques de 4 MB cada 120 s"); axs[0].set_title("Costo en capacidad de cada medida")
axs[0].tick_params(axis="y", labelsize=8); axs[0].set_xlim(0, max(vals) * 1.2)
axs[1].plot(tb, front * 100, "o-", color="#c23b5a", label="sin commit-reveal")
for q, c in [(0.0, "#2e9e6b"), (0.3, "#2a6fdb")]:
    v = max(p_reorg(q) * 100, 1e-4)
    axs[1].axhline(v, color=c, ls="--", label=f"con commit-reveal, atacante con {int(q*100)} % del hashrate")
axs[1].set_xscale("log"); axs[1].set_yscale("log"); axs[1].set_ylim(5e-5, 150)
axs[1].set_xlabel("Segundos que tarda el atacante en derivar la llave"); axs[1].set_ylabel("% de gastos robados")
axs[1].set_title("Robo por adelantamiento en el mempool"); axs[1].legend(fontsize=7)
for ax in axs: ax.spines[["top", "right"]].set_visible(False); ax.grid(alpha=.25)
fig.tight_layout(); fig.savefig(f"{OUT}/9_medidas_pq.png", dpi=130)
json.dump(R, open(f"{OUT}/medidas_pq.json", "w"), indent=2, ensure_ascii=False)
print(json.dumps(R, indent=2, ensure_ascii=False))
