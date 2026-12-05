"""Comparación de Quantic con Bitcoin, Ethereum y Solana (cifras al 5-dic-2026, ver informe para fuentes).
Uso: python3 comparacion.py [carpeta_salida]"""
import sys, os, json
import matplotlib; matplotlib.use("Agg")
import matplotlib.pyplot as plt
OUT = sys.argv[1] if len(sys.argv) > 1 else "resultados"; os.makedirs(OUT, exist_ok=True)

# --- Velocidad (Chainspect, 5-dic-2026; Quantic = simulación) ---
chains = ["Bitcoin", "Ethereum", "Solana", "Quantic\nML-DSA-65", "Quantic\nML-DSA-87"]
tps_real = [9.17, 28.02, 1613, None, None]
tps_max = [13.48, 81.26, 11015, 3.04, 2.24]       # máx. registrado (100 bloques) / capacidad simulada 4 MB
finality_s = [3600, 768, 0.4, 720, 720]             # 6 conf / 2 épocas / Alpenglow (Chainspect 400 ms) / 6 conf a 120 s
finality_abs_s = [3600, 768, 0.4, 2520, 2520]       # Quantic: 21 conf = final por reorg máx. 20
block_s = [600, 12, 0.4, 120, 120]

# --- Costo de ataque (USD) ---
ETH_P, SOL_P = 1577.82, 65.65                       # ticker The Block, dic-2026 (aprox.)
ASIC_USD_TH = 15                                    # SUPUESTO: costo de hardware SHA-256
HASHPRICE = 29.36 * 1.2 / 24                         # USD por PH/s-hora (alquiler)
cost = {
    "Bitcoin (51 %, hardware)": 1033e6 * ASIC_USD_TH,
    "Ethereum (1/3 del stake, quemado)": 43.8e6 / 3 * ETH_P,
    "Solana (20 % del stake, Alpenglow)": 440.5e6 * 0.20 * SOL_P,
    "Quantic fusionada 10 % BTC (hardware)": 103.3e6 * ASIC_USD_TH,
    "Quantic sin fusión, 1 EH/s (hardware)": 1e6 * ASIC_USD_TH,
}
cost_rent_h = {"Quantic fusionada 10 % BTC": 103.3e3 * 1.05 * HASHPRICE, "Quantic sin fusión, 1 EH/s": 1e3 * 1.05 * HASHPRICE}

fig, axs = plt.subplots(1, 2, figsize=(10, 3.8))
c = ["#f59e0b", "#6366f1", "#14b8a6", "#2a6fdb", "#1e3a8a"]
x = range(len(chains))
axs[0].bar(x, tps_max, color=c)
for i, v in enumerate(tps_max): axs[0].text(i, v * 1.15, (f"{v:,.0f}".replace(",", ".") if v >= 100 else f"{v:.1f}".replace(".", ",")), ha="center", fontsize=8)
axs[0].set_yscale("log"); axs[0].set_xticks(list(x), chains, fontsize=8)
axs[0].set_title("Capacidad: TPS máx. registrado (Quantic: simulado, 4 MB)", fontsize=9)
axs[1].bar(x, [f / 60 for f in finality_s], color=c)
for i, v in enumerate(finality_s):
    lab = f"{v/60:.0f} min" if v >= 60 else f"{v*1000:.0f} ms"
    axs[1].text(i, v / 60 * 1.15, lab, ha="center", fontsize=8)
axs[1].set_yscale("log"); axs[1].set_xticks(list(x), chains, fontsize=8)
axs[1].set_ylabel("minutos"); axs[1].set_title("Tiempo hasta finalidad práctica", fontsize=9)
for ax in axs: ax.spines[["top", "right"]].set_visible(False); ax.grid(alpha=.25, axis="y")
fig.tight_layout(); fig.savefig(f"{OUT}/10_velocidad.png", dpi=130); plt.close(fig)

fig, ax = plt.subplots(figsize=(8, 3.4))
names = list(cost); vals = [cost[k] for k in names]
cols = ["#f59e0b", "#6366f1", "#14b8a6", "#2a6fdb", "#9ca3af"]
ax.barh(names[::-1], vals[::-1], color=cols[::-1]); ax.set_xscale("log")
for i, v in enumerate(vals[::-1]): ax.text(v * 1.2, i, f"{v/1e9:,.1f} mil M USD" if v >= 1e9 else f"{v/1e6:,.0f} M USD", va="center", fontsize=8)
ax.set_xlim(1e6, 5e11); ax.set_xlabel("USD (escala logarítmica)")
ax.set_title("Capital necesario para romper la seguridad de consenso", fontsize=10)
ax.spines[["top", "right"]].set_visible(False); ax.grid(alpha=.25, axis="x"); ax.tick_params(axis="y", labelsize=8)
fig.tight_layout(); fig.savefig(f"{OUT}/11_costo_ataque.png", dpi=130); plt.close(fig)

R = dict(costo_capital_usd={k: round(v) for k, v in cost.items()}, costo_alquiler_usd_h={k: round(v) for k, v in cost_rent_h.items()})
json.dump(R, open(f"{OUT}/comparacion.json", "w"), indent=2, ensure_ascii=False); print(json.dumps(R, indent=2, ensure_ascii=False))
