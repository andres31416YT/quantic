"""Monte Carlo de doble gasto con defensas de consenso.
Uso: python3 defensas.py [carpeta_salida]
Modelo: cada bloque nuevo es del atacante con prob. q. El atacante empieza con 1 bloque de ventaja (Rosenfeld).
El receptor entrega cuando la cadena honesta tiene z bloques desde la bifurcación. El atacante publica su
cadena secreta en cuanto la regla de los nodos la acepta; se rinde tras GIVE_UP bloques.
Defensas modeladas:
  D  = reorg máximo: los nodos rechazan reemplazar más de D bloques propios.
  pen= penalización por bloques ocultos (estilo Horizen): una cadena publicada tarde necesita superar a la
       honesta por tantos bloques como bloques honestos se minaron mientras estuvo oculta -> a > 2h.
  C  = checkpoint firmado (ML-DSA, federación k-de-n) cada C bloques: nada anterior a él se puede reorganizar.
"""
import sys, os, json
import numpy as np
import matplotlib; matplotlib.use("Agg")
import matplotlib.pyplot as plt

OUT = sys.argv[1] if len(sys.argv) > 1 else "resultados"
os.makedirs(OUT, exist_ok=True)
rng = np.random.default_rng(7)
TRIALS, GIVE_UP = 40_000, 400

def success(q, z, D=None, pen=False, C=None):
    att = rng.random((TRIALS, GIVE_UP)) < q
    a = 1 + np.cumsum(att, 1)               # bloques del atacante (con 1 de ventaja)
    h = np.cumsum(~att, 1)                  # bloques honestos desde la bifurcación
    ok = h >= z                             # el receptor ya entregó
    ok &= (a > 2 * h) if pen else (a > h)   # la regla de elección de cadena acepta la del atacante
    if D is not None:
        ok &= h <= D                        # reorganización no más profunda que D
    if C is not None:
        # la bifurcación cae en una posición aleatoria del ciclo de checkpoints
        left = rng.integers(1, C + 1, TRIALS)[:, None]  # bloques honestos hasta el próximo checkpoint
        ok &= h < left
    return ok.any(1).mean()

qs = [0.10, 0.30, 0.45, 0.60, 0.90]
configs = {
    "Sin defensas, 6 conf.": dict(z=6),
    "Reorg máx. 20, 6 conf.": dict(z=6, D=20),
    "Reorg máx. 20, 21 conf. (montos grandes)": dict(z=21, D=20),
    "Penalización bloques ocultos, 6 conf.": dict(z=6, pen=True),
    "Checkpoint cada 30 bloques, 6 conf.": dict(z=6, C=30),
    "Esperar checkpoint (≤ 60 min)": dict(z=31, C=30),
    "Combinada: pen. + reorg 20 + 6 conf.": dict(z=6, D=20, pen=True),
    "Combinada + 21 conf. (montos grandes)": dict(z=21, D=20, pen=True),
}
res = {}
for name, cfg in configs.items():
    res[name] = {f"{int(q*100)}%": round(float(success(q, **cfg)) * 100, 4) for q in qs}
    print(f"{name:45s}", res[name])

# Gráfico
fig, ax = plt.subplots(figsize=(8, 4))
cols = ["#6b7280", "#2a6fdb", "#2a6fdb", "#e07a1f", "#2e9e6b", "#2e9e6b", "#c23b5a", "#c23b5a"]
for (name, r), c, ls in zip(res.items(), cols, ["-", "-", "--", "-", "-", "--", "-", "--"]):
    ax.plot([q * 100 for q in qs], [max(v, 1e-3) for v in r.values()], ls, marker="o", color=c, label=name)
ax.set_yscale("log"); ax.set_ylim(8e-4, 150)
ax.set_xlabel("Hashrate del atacante (%)"); ax.set_ylabel("Éxito del doble gasto (%)  [0 se muestra como 0,001]")
ax.set_title("Probabilidad de éxito del atacante con cada defensa (Monte Carlo, 40.000 intentos)")
ax.legend(fontsize=7, loc="lower right"); ax.grid(alpha=.25)
ax.spines[["top", "right"]].set_visible(False)
fig.tight_layout(); fig.savefig(f"{OUT}/8_defensas.png", dpi=130)
json.dump(res, open(f"{OUT}/defensas.json", "w"), indent=2, ensure_ascii=False)
