"""Mejoras de Quantic que NO reducen la seguridad (5-dic-2026).
Uso: python3 mejoras.py [carpeta_salida]
Cada mejora se mide contra la configuración de lanzamiento (ML-DSA-87, adaptativo 4–8 MB / 120 s).
Regla del proyecto: ninguna mejora puede bajar la categoría NIST, el umbral de ataque ni las defensas."""
import sys, os, json, time
import numpy as np
import matplotlib; matplotlib.use("Agg")
import matplotlib.pyplot as plt

OUT = sys.argv[1] if len(sys.argv) > 1 else "resultados"
os.makedirs(OUT, exist_ok=True)
R = {}

# ---------- 1. Transporte P2P: X25519 + ML-KEM-768 (X-Wing) -> X25519 + ML-KEM-1024 ----------
# Tamaños FIPS 203: (clave de encapsulación, texto cifrado)
KEM = {"ML-KEM-768": (1184, 1088), "ML-KEM-1024": (1568, 1568)}
def bench(fn, min_t=0.5):
    n, t0 = 0, time.perf_counter()
    while True:
        for _ in range(20): fn()
        n += 20
        if time.perf_counter() - t0 > min_t: return (time.perf_counter() - t0) / n * 1e6
try:
    from pqcrypto.kem import ml_kem_768, ml_kem_1024
    t = {}
    for name, m in [("ML-KEM-768", ml_kem_768), ("ML-KEM-1024", ml_kem_1024)]:
        pk, sk = m.keygen(); ct, ss = m.encaps(pk)
        t[name] = dict(keygen_us=bench(m.keygen), encaps_us=bench(lambda: m.encaps(pk)),
                       decaps_us=bench(lambda: m.decaps(sk, ct)))
except Exception as e:
    t = {"error": str(e)}
R["transporte"] = {k: dict(ek=v[0], ct=v[1], handshake_bytes=v[0] + v[1] + 64, categoria=3 if "768" in k else 5,
                           **{a: round(b, 1) for a, b in t.get(k, {}).items()}) for k, v in KEM.items()}
R["transporte"]["extra_bytes_por_conexion"] = (1568 + 1568) - (1184 + 1088)

# ---------- 2. Minería fusionada: capital y alquiler según cuota de BTC ----------
BTC_EH, CAPEX_USD_PER_EH, RENT_USD_H_PER_EH = 1033, 15.0e6, 1541.4   # parametros.py / comparacion.py
# Rootstock Q2 2026: 83,96 % del hashrate de BTC hace minería fusionada; pools (cuota del hashrate de RSK)
RSK_POOLS = {"Foundry USA": 32.35, "AntPool": 21.41, "F2Pool": 13.82, "ViaBTC": 10.68, "SpiderPool": 6.52}
def nakamoto(shares, thr=50):
    acc = 0
    for i, s in enumerate(sorted(shares, reverse=True), 1):
        acc += s
        if acc > thr: return i
shares = [0.05, 0.10, 0.30, 0.50, 0.84]
R["fusion"] = {f"{int(s*100)} % de BTC": dict(capital_musd=round(s * BTC_EH * CAPEX_USD_PER_EH / 1e6),
                                              alquiler_usd_h=round(s * BTC_EH * RENT_USD_H_PER_EH)) for s in shares}
R["nakamoto_rootstock_2026q2"] = nakamoto(RSK_POOLS.values())

# ---------- 3. Confirmaciones necesarias con defensas combinadas (pen. + reorg 20) ----------
rng = np.random.default_rng(11)
def success(q, z, D=20, pen=True, trials=200_000, give_up=400):
    att = rng.random((trials, give_up)) < q
    a = 1 + np.cumsum(att, 1); h = np.cumsum(~att, 1)
    ok = (h >= z) & ((a > 2 * h) if pen else (a > h)) & (h <= D)
    return ok.any(1).mean() * 100
R["confirmaciones_q30"] = {f"{z} conf.": round(float(success(0.30, z)), 4) for z in (6, 7, 8, 9, 10)}

# ---------- 4. Modo seguro ante particiones ----------
# Sin modo seguro: un nodo que estuvo aislado > 20 bloques no puede volver a la cadena con más trabajo -> división.
# Con modo seguro: si ve una cadena válida con MÁS trabajo que diverge > 20 bloques, deja de confirmar pagos,
# alerta y espera el siguiente checkpoint o decisión del operador. No sigue automáticamente ninguna de las dos.
# Probabilidad de que una partición de duración T produzca > 20 bloques en el lado minoritario (Poisson).
from math import exp, factorial
def p_more_than(k, lam): return 1 - sum(exp(-lam) * lam**i / factorial(i) for i in range(k + 1))
R["particion"] = {f"{m} min, lado con {int(f*100)} % del hashrate": round(p_more_than(20, m * 60 / 120 * f) * 100, 3)
                  for m in (30, 60, 120) for f in (0.3, 0.5)}

# ---------- 5. Fase 2 sin depender de FIPS 206: GHOSTDAG con ML-DSA-87, mismo ancho de banda ----------
H = 48
def inp(pk, sig): return (H + 4) + 4 + 1 + 32 + 64 + pk + sig + (H + 1) + 6
def tx(pk, sig, n_in=2): return 10 + n_in * inp(pk, sig) + 2 * (8 + 1 + H)
TX87 = tx(2592, 4627)
mb_per_10s = 8 / 12                 # mismo flujo que 8 MB / 120 s
R["dag_mldsa87"] = dict(tx_bytes=TX87, tps=round(mb_per_10s * 1e6 / TX87 / 10, 2), finalidad_min_estimada=2,
                        umbral_pct=50.0, flujo_mb_min=4.0, nota="mismo almacenamiento y ancho de banda que 8 MB/120 s")

# ---------- 6. Opcional en cartera: una firma PQ por llave y transacción ----------
# Si varias entradas usan la MISMA llave ML-DSA-87 (y Schnorr), basta una firma que cubra toda la tx (SIGHASH_ALL).
# ML-DSA es seguro con reutilización de llave (EUF-CMA); coste: privacidad si se reutiliza entre transacciones.
dedup_second = (H + 4) + 4 + 1 + (H + 1) + 6
TXDEDUP = 10 + inp(2592, 4627) + dedup_second + 2 * (8 + 1 + H)
R["dedup"] = dict(tx_bytes=TXDEDUP, ahorro_pct=round((1 - TXDEDUP / TX87) * 100, 1))
for adop in (0, 0.25, 0.5, 1.0):
    avg = (1 - adop) * TX87 + adop * TXDEDUP
    R["dedup"][f"tps_8MB_adopcion_{int(adop*100)}%"] = round(8e6 / avg / 120, 2)

# ---------- 7. Intercambio atómico con Bitcoin (HTLC) ----------
R["htlc"] = dict(tx_en_quantic=2, tx_en_bitcoin=2, custodio=0, nota="sin puente: no añade supuestos de confianza")

for k, v in R.items(): print(k, v)

# Gráfico: capital de ataque vs cuota fusionada
fig, ax = plt.subplots(figsize=(7.5, 3.8))
xs = [int(s * 100) for s in shares]; ys = [v["capital_musd"] / 1e3 for v in R["fusion"].values()]
ax.plot(xs, ys, "o-", color="#2a6fdb", label="Quantic con minería fusionada")
for ref, val, c in [("Solana", 5.78, "#9ca3af"), ("Bitcoin", 15.5, "#e07a1f"), ("Ethereum", 23.0, "#7a5cc7")]:
    ax.axhline(val, ls="--", color=c, lw=1); ax.text(1, val * 1.04, ref, color=c, fontsize=8)
ax.axhline(10, ls=":", color="#2e9e6b", lw=1); ax.text(60, 10.4, "umbral objetivo C2 (10.000 M USD)", color="#2e9e6b", fontsize=8)
ax.axvline(84, ls=":", color="#6b7280", lw=1); ax.text(70, 1, "Rootstock hoy: 84 %", fontsize=8, color="#6b7280")
ax.set_xlabel("Cuota del hashrate de Bitcoin que fusiona con Quantic (%)"); ax.set_ylabel("Capital de ataque (miles de M USD)")
ax.set_title("Capital para un ataque del 51 % según la adopción de la minería fusionada", fontsize=10)
ax.grid(alpha=.25); ax.spines[["top", "right"]].set_visible(False)
fig.tight_layout(); fig.savefig(f"{OUT}/16_fusion_capital.png", dpi=130)
json.dump(R, open(f"{OUT}/mejoras.json", "w"), indent=2, ensure_ascii=False)
