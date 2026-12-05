"""Opciones para acelerar Quantic sin bajar seguridad. Uso: python3 velocidad.py resultados
Reutiliza la red simulada de simulacion.py (se ejecuta al importarla)."""
import sys, os, json, io, contextlib
OUT = sys.argv[1] if len(sys.argv) > 1 else "resultados"
sys.argv = [sys.argv[0], OUT]
with contextlib.redirect_stdout(io.StringIO()):
    import simulacion as S
import matplotlib.pyplot as plt

H = 48  # SHA3-384
def inp(pk, sig): return (H + 4) + 4 + 1 + 32 + 64 + pk + sig + (H + 1) + 6
def tx(pk, sig): return 10 + 2 * inp(pk, sig) + 2 * (8 + 1 + H)
SIG = {"ML-DSA-65": (1952, 3309), "ML-DSA-87": (2592, 4627), "Falcon-512": (897, 666), "Falcon-1024": (1793, 1280)}
TXB = {k: tx(*v) for k, v in SIG.items()}
NOWIT = 10 + 2 * ((H + 4) + 4) + 2 * (8 + 1 + H)            # tx sin testigo (firmas fuera del bloque)
STARK_PROOF = 500e3                                          # SUPUESTO: prueba STARK por bloque, parámetros demostrables

def tps(block_mb, T, txb, overhead=0): return (block_mb * 1e6 - overhead) / txb / T
def thr(s): return (1 - s) / (2 - s) * 100                   # umbral del atacante con huérfanos s

opts = []
def add(name, block_mb, T, txb, fin_min, s, nota, overhead=0, fase="1"):
    opts.append(dict(opcion=name, tps=round(tps(block_mb, T, txb, overhead), 2), finalidad_min=fin_min,
                     huerfanos_pct=round(s * 100, 2), umbral_pct=round(thr(s), 1), fase=fase, nota=nota))

s4 = S.stale_rate(4, 120, True)[0]; s8 = S.stale_rate(8, 120, True)[0]; s16 = S.stale_rate(16, 120, True)[0]
s30 = S.stale_rate(1, 30, True)[0]
add("Base: 4 MB / 120 s, ML-DSA-65", 4, 120, TXB["ML-DSA-65"], 12, s4, "lanzamiento")
add("Bloques de 8 MB", 8, 120, TXB["ML-DSA-65"], 12, s8, "requiere poda de testigos")
add("Bloques de 16 MB", 16, 120, TXB["ML-DSA-65"], 12, s16, "4 TB/año en nodos de archivo")
add("Cadena lineal 1 MB / 30 s", 1, 30, TXB["ML-DSA-65"], 3, s30, "más huérfanos")
add("DAG (GHOSTDAG) 1 MB / 10 s", 1, 10, TXB["ML-DSA-65"], 2, 0.0, "huérfanos se incluyen; finalidad estimada", fase="2")
add("Falcon-1024 en lugar de ML-DSA-65 (4 MB)", 4, 120, TXB["Falcon-1024"], 12, s4, "categoría 5; FIPS 206 sin publicar", fase="2")
add("Falcon-512 (4 MB)", 4, 120, TXB["Falcon-512"], 12, s4, "baja a categoría 1: descartado", fase="—")
add("Agregación STARK por bloque (4 MB)", 4, 120, NOWIT, 12, s4, "prueba de 500 KB supuesta; probador sin resolver", overhead=STARK_PROOF, fase="3")
add("Combinada fase 2: DAG 1 MB/10 s + Falcon-1024", 1, 10, TXB["Falcon-1024"], 2, 0.0, "", fase="2")
# Fase 3: las firmas salen del bloque pero siguen viajando por el mempool. SUPUESTO: un nodo dedica 15 Mbps al relevo.
BW_CAP_TPS = 15e6 / 8 / TXB["Falcon-1024"]
opts.append(dict(opcion="Combinada fase 3: DAG + Falcon-1024 + STARK", tps=round(BW_CAP_TPS, 1), finalidad_min=2,
                 huerfanos_pct=0.0, umbral_pct=50.0, fase="3", nota="limitada por ancho de banda del mempool (15 Mbps)"))
for o in opts: print(o)

# Canales de pago (capa 2): cada canal = 2 tx en cadena (abrir y cerrar)
l2 = {f"{n} pagos por canal": round(3.01 * n / 2) for n in (10, 100, 1000)}
print("L2 TPS efectivos con 3 TPS en cadena:", l2)

fig, ax = plt.subplots(figsize=(8, 4.2))
col = {"1": "#2a6fdb", "2": "#2e9e6b", "3": "#7a5cc7", "—": "#9ca3af"}
for o in opts:
    ax.scatter(o["finalidad_min"], o["tps"], s=60, color=col[o["fase"]], zorder=3)
    ax.annotate(o["opcion"], (o["finalidad_min"], o["tps"]), fontsize=7, xytext=(5, 3), textcoords="offset points")
ax.set_xscale("log"); ax.set_yscale("log"); ax.set_xlim(16, 0.6)
ax.set_xticks([12, 6, 3, 2, 1], ["12", "6", "3", "2", "1"]); ax.minorticks_off()
ax.set_xlabel("Finalidad práctica (min, 6 conf.; DAG estimado)  →  más rápido"); ax.set_ylabel("TPS en cadena")
ax.set_title("Opciones para acelerar Quantic (azul: fase 1, verde: fase 2, morado: fase 3, gris: descartada)", fontsize=9)
ax.grid(alpha=.25); ax.spines[["top", "right"]].set_visible(False)
fig.tight_layout(); fig.savefig(f"{OUT}/12_velocidad_opciones.png", dpi=130)
json.dump(dict(opciones=opts, tx_bytes=TXB, tx_sin_testigo=NOWIT, l2=l2), open(f"{OUT}/velocidad.json", "w"), indent=2, ensure_ascii=False)
