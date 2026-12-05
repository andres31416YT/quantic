"""Límite de bloque adaptativo (estilo Monero) frente a 4 MB y 8 MB fijos. Uso: python3 bloque_adaptativo.py resultados
Regla adaptativa: límite = entre 4 y 8 MB, igual a 1,25 x la mediana de tamaño de los últimos 720 bloques (1 día).
Bloques por encima de la mediana pierden recompensa: R x (B/M - 1)^2 (penalización cuadrática de Monero)."""
import sys, io, contextlib, json
import numpy as np
OUT = sys.argv[1] if len(sys.argv) > 1 else "resultados"
sys.argv = [sys.argv[0], OUT]
with contextlib.redirect_stdout(io.StringIO()):
    import fees as F
import matplotlib.pyplot as plt

TX = 14978; WIT = 2 * (32 + 64 + 2592 + 4627); T = 120; BPD = 720
def cap_tps(L): return L * 1e6 / TX / T
def served(d, L):
    f = F.clearing_fee(d, cap_tps(L)); return min(d * F.p_wtp_gt(f), cap_tps(L)), f

days = np.arange(730)
scen = {"crecimiento 0,5 → 8 TPS en 2 años": np.geomspace(0.5, 8, len(days)),
        "uso bajo estable, 1 TPS": np.full(len(days), 1.0)}
R = {}
fig, axs = plt.subplots(2, 2, figsize=(10, 6), sharex=True)
for row, (sname, dem) in enumerate(scen.items()):
    R[sname] = {}
    for name, c in [("4 MB fijo", "#c23b5a"), ("8 MB fijo", "#2a6fdb"), ("Adaptativo 4→8 MB", "#2e9e6b")]:
        L = 8.0 if name == "8 MB fijo" else 4.0
        st, fees, lims = 0.0, [], []
        stor = []
        for d in dem:
            s, f = served(d, L)
            size_mb = s * TX * T / 1e6
            st += size_mb * BPD / 1e6           # TB
            stor.append(st); fees.append(f); lims.append(L)
            if name.startswith("Adaptativo"): L = float(np.clip(1.25 * size_mb, 4, 8))
        R[sname][name] = dict(archivo_tb_2anios=round(st, 2), podado_gb_2anios=round(st * 1e3 * (1 - WIT / TX), 1),
                              fee_medio_usd=round(float(np.mean(fees)), 4), fee_max_usd=round(float(np.max(fees)), 4))
        axs[row, 0].plot(days, stor, color=c, label=name); axs[row, 1].plot(days, fees, color=c, label=name)
    axs[row, 0].set_ylabel(f"{sname}\nTB acumulados (archivo)", fontsize=8); axs[row, 1].set_ylabel("fee (USD)")
    axs[row, 1].set_yscale("log")
axs[0, 0].set_title("Almacenamiento de un nodo de archivo", fontsize=9); axs[0, 1].set_title("Fee por transacción", fontsize=9)
axs[0, 1].legend(fontsize=7)
for ax in axs.flat: ax.grid(alpha=.25); ax.spines[["top", "right"]].set_visible(False)
for ax in axs[1]: ax.set_xlabel("días desde el lanzamiento")
fig.tight_layout(); fig.savefig(f"{OUT}/15_bloque_adaptativo.png", dpi=130)

# Costo de manipular el límite: un minero que infla bloques a 1,25x la mediana pierde (0,25)^2 = 6,25 % de recompensa
# por bloque; necesita más de la mitad de los bloques del día (361) para mover la mediana. Pasar de 4 a 8 MB = 4 pasos de 25 %.
pasos = int(np.ceil(np.log(2) / np.log(1.25)))
R["manipulacion"] = dict(pasos_4_a_8=pasos, recompensas_perdidas=round(pasos * 361 * 0.0625, 1),
                         hashrate_necesario="más del 50 % de los bloques durante cada día")
# Estado estable por nivel de demanda
R["estable"] = {}
for d in (1, 2, 3, 4, 5, 6):
    row = {}
    for name, L in [("4 MB fijo", 4), ("8 MB fijo", 8)]:
        s, f = served(d, L); row[name] = dict(fee=round(f, 4), archivo_tb_anio=round(s * TX * 365.25 * 86400 / 1e12, 2))
    R["estable"][f"{d} TPS"] = row
print(json.dumps(R, indent=2, ensure_ascii=False))
json.dump(R, open(f"{OUT}/bloque_adaptativo.json", "w"), indent=2, ensure_ascii=False)
