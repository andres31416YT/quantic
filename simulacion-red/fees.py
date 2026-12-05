"""Modelo de fees de Quantic. Uso: python3 fees.py resultados
1) Fee de equilibrio según demanda y capacidad (subasta: entran los que más pagan).
2) Ataque de spam: fee mínimo fijo vs tarifa base adaptativa (estilo EIP-1559).
3) Presupuesto de seguridad: hashrate que paga una cadena sin minería fusionada según sus ingresos."""
import sys, os, json, math
import numpy as np
import matplotlib; matplotlib.use("Agg")
import matplotlib.pyplot as plt
OUT = sys.argv[1] if len(sys.argv) > 1 else "resultados"; os.makedirs(OUT, exist_ok=True)
R = {}
# ---------- Supuestos ----------
WTP_MEDIAN, WTP_SIGMA = 0.05, 1.5      # SUPUESTO: disposición a pagar por tx (USD), lognormal
MIN_FEE = 0.001                         # SUPUESTO: fee mínimo de relevo, USD por tx típica
TX_KB = 15.0                            # tx 2->2 con ML-DSA-87 y SHA3-384 (~15 KB)
CAPS = {"Lanzamiento 4 MB (2,2 TPS)": 2.2, "Fase 1, 8 MB (4,5 TPS)": 4.5, "Fase 2, DAG + Falcon (15 TPS)": 15, "Fase 3, STARK (280 TPS)": 280}
FEES_HOY = {"Bitcoin": 0.743, "Ethereum": 0.723, "Solana": 0.00245}   # Chainspect, promedio 1 día, 5-dic-2026

def p_wtp_gt(f):  # P(disposición > f)
    z = (math.log(f) - math.log(WTP_MEDIAN)) / WTP_SIGMA
    return 0.5 * math.erfc(z / math.sqrt(2))
def clearing_fee(demand_tps, cap):
    if demand_tps * p_wtp_gt(MIN_FEE) <= cap: return MIN_FEE
    lo, hi = MIN_FEE, 1e4
    for _ in range(100):
        mid = math.sqrt(lo * hi)
        if demand_tps * p_wtp_gt(mid) > cap: lo = mid
        else: hi = mid
    return hi

demands = np.logspace(0, 3.3, 120)   # TPS que la gente querría hacer (a fee casi cero)
fig, ax = plt.subplots(figsize=(8, 4))
colors = ["#c23b5a", "#e07a1f", "#2e9e6b", "#7a5cc7"]
R["fee_equilibrio_usd"] = {}
for (name, cap), c in zip(CAPS.items(), colors):
    f = [clearing_fee(d, cap) for d in demands]
    ax.plot(demands, f, color=c, label=name)
    R["fee_equilibrio_usd"][name] = {f"demanda {d} TPS": round(clearing_fee(d, cap), 4) for d in (1, 5, 20, 100, 1000)}
for lab, v, ls in [("Bitcoin y Ethereum hoy (~0,73 USD promedio)", 0.733, "--"), ("Solana hoy (0,0025 USD)", 0.00245, "-.")]:
    ax.axhline(v, color="#6b7280", ls=ls, lw=1); ax.text(1.05, v * 1.15, lab, fontsize=7, color="#6b7280")
ax.set_xscale("log"); ax.set_yscale("log"); ax.set_ylim(5e-4, 30)
ax.set_xlabel("Demanda de transacciones (TPS que la gente quiere hacer)"); ax.set_ylabel("Fee por transacción (USD)")
ax.set_title("Fee de equilibrio según demanda y capacidad", fontsize=10); ax.legend(fontsize=7, loc="upper left", bbox_to_anchor=(0, 0.85))
ax.grid(alpha=.25); ax.spines[["top", "right"]].set_visible(False)
fig.tight_layout(); fig.savefig(f"{OUT}/13_fees_demanda.png", dpi=130); plt.close(fig)

# ---------- 2. Spam ----------
BLOCK_TARGET_MB, BLOCK_MAX_MB, T = 4, 8, 120
tx_per_target = BLOCK_TARGET_MB * 1e3 / TX_KB
def spam_cost(hours, adaptive):
    n = int(hours * 3600 / T); base = MIN_FEE; cost = 0.0
    for _ in range(n):
        fill_tx = BLOCK_MAX_MB * 1e3 / TX_KB if adaptive else BLOCK_TARGET_MB * 1e3 / TX_KB
        cost += fill_tx * base
        if adaptive: base *= 1.125            # bloque al doble del objetivo: +12,5 %
    return cost
R["spam_costo_usd"] = {f"{h} h": dict(fee_fijo=round(spam_cost(h, False)), tarifa_base=float(f"{spam_cost(h, True):.3g}")) for h in (1, 2, 3)}
R["spam_tarifa_base_tras_1h_usd"] = round(MIN_FEE * 1.125 ** 30, 3)
R["spam_tarifa_base_tras_3h_usd"] = round(MIN_FEE * 1.125 ** 90, 1)

# ---------- 3. Presupuesto de seguridad sin fusión ----------
HASHPRICE_PH_DAY = 29.36
def equil_hashrate_ph(rev_usd_day): return rev_usd_day / HASHPRICE_PH_DAY
def attack_cost_h(rev_usd_day): return equil_hashrate_ph(rev_usd_day) * 1.05 * HASHPRICE_PH_DAY * 1.2 / 24
R["sin_fusion_costo_ataque_usd_h"] = {f"ingresos {r} USD/día": round(attack_cost_h(r), 1) for r in (100, 1_000, 10_000, 100_000)}
# Con minería fusionada: los pools ya pagan su hashrate en Bitcoin; nuestros ingresos solo deben cubrir su costo de integración.

# ---------- 4. Capa 2 ----------
onchain = 0.01
R["l2_fee_por_pago_usd"] = {f"{n} pagos por canal": round(2 * onchain / n, 5) for n in (10, 100, 1000)}
json.dump(R, open(f"{OUT}/fees.json", "w"), indent=2, ensure_ascii=False); print(json.dumps(R, indent=2, ensure_ascii=False))
