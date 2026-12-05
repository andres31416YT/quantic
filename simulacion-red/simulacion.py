"""Simulación de capacidad y resistencia de la red Quantic (PoW + firma híbrida Schnorr/ML-DSA-65).
Uso:  python3 simulacion.py [carpeta_salida]
Requiere: numpy, matplotlib
"""
import sys, os, json, math, heapq
import numpy as np
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
import parametros as P

OUT = sys.argv[1] if len(sys.argv) > 1 else "resultados"
os.makedirs(OUT, exist_ok=True)
rng = np.random.default_rng(42)
R = {}  # resultados numéricos
plt.rcParams.update({"figure.dpi": 130, "font.size": 10, "axes.spines.top": False, "axes.spines.right": False,
                     "axes.grid": True, "grid.alpha": .25})
C = ["#2a6fdb", "#e07a1f", "#2e9e6b", "#c23b5a", "#7a5cc7", "#6b7280"]

YEAR_S = 365.25 * 86400
TX = P.tx_bytes(P.TX_IN, P.TX_OUT)
R["bytes_por_entrada"] = P.INPUT_BYTES
R["bytes_por_tx_tipica"] = TX
R["bytes_por_entrada_recuperacion"] = P.INPUT_RECOVERY_BYTES

# =====================================================================
# 1. CAPACIDAD
# =====================================================================
def tps(block_mb, interval):
    return block_mb * 1e6 / TX / interval

grid = np.array([[tps(b, t) for b in P.BLOCK_SIZES_MB] for t in P.BLOCK_INTERVALS_S])
R["tps_grid"] = {f"{t}s": {f"{b}MB": round(tps(b, t), 2) for b in P.BLOCK_SIZES_MB} for t in P.BLOCK_INTERVALS_S}

fig, ax = plt.subplots(figsize=(7, 3.8))
im = ax.imshow(grid, cmap="Blues", aspect="auto")
for i in range(grid.shape[0]):
    for j in range(grid.shape[1]):
        ax.text(j, i, f"{grid[i,j]:.1f}", ha="center", va="center", color="white" if grid[i, j] > grid.max()*.5 else "black")
ax.set_xticks(range(len(P.BLOCK_SIZES_MB)), [f"{b} MB" for b in P.BLOCK_SIZES_MB])
ax.set_yticks(range(len(P.BLOCK_INTERVALS_S)), [f"{t} s" for t in P.BLOCK_INTERVALS_S])
ax.set_xlabel("Tamaño máximo de bloque"); ax.set_ylabel("Intervalo entre bloques")
ax.set_title(f"Transacciones por segundo (tx típica 2→2 = {TX/1000:.1f} KB)"); ax.grid(False)
fig.tight_layout(); fig.savefig(f"{OUT}/1_tps.png"); plt.close(fig)

# Carga del nodo: ancho de banda y almacenamiento
def node_load(block_mb, interval, peers=P.PEERS):
    rate = block_mb * 1e6 / interval                 # B/s de datos nuevos
    # SUPUESTO: cada tx se recibe 1 vez y se anuncia (inv) a los pares; se reenvía ~1 vez en promedio
    down_mbps = rate * 8 / 1e6 * 1.1
    up_mbps = rate * 8 / 1e6 * 1.1                   # promedio en régimen; picos mayores
    storage_gb_year = rate * YEAR_S / 1e9
    return down_mbps, up_mbps, storage_gb_year

sizes = np.array(P.BLOCK_SIZES_MB, float)
fig, axs = plt.subplots(1, 2, figsize=(9, 3.6))
for k, t in enumerate([60, 120, 600]):
    d = [node_load(b, t) for b in sizes]
    axs[0].plot(sizes, [x[0] for x in d], "o-", color=C[k], label=f"{t} s")
    axs[1].plot(sizes, [x[2] for x in d], "o-", color=C[k], label=f"{t} s")
axs[0].axhline(P.BANDWIDTH_MBPS_MEDIAN, ls="--", color=C[5]); axs[0].text(1, P.BANDWIDTH_MBPS_MEDIAN*1.1, "conexión mediana supuesta", color=C[5], fontsize=8)
axs[0].set_xscale("log", base=2); axs[0].set_yscale("log"); axs[0].set_xlabel("Bloque (MB)"); axs[0].set_ylabel("Mbps sostenidos")
axs[0].set_title("Ancho de banda promedio por nodo")
axs[1].axhline(1000, ls="--", color=C[5]); axs[1].text(1, 1100, "1 TB/año", color=C[5], fontsize=8)
axs[1].set_xscale("log", base=2); axs[1].set_yscale("log"); axs[1].set_xlabel("Bloque (MB)"); axs[1].set_ylabel("GB por año (bloques llenos)")
axs[1].set_title("Crecimiento de la cadena (nodo de archivo)")
axs[1].legend(title="intervalo", fontsize=8)
fig.tight_layout(); fig.savefig(f"{OUT}/2_carga_nodo.png"); plt.close(fig)

b0, t0 = P.CONFIG_BASE["block_mb"], P.CONFIG_BASE["interval_s"]
dl, ul, st = node_load(b0, t0)
n_in_block = b0 * 1e6 / TX * P.TX_IN
verify_block_s = n_in_block * (P.VERIFY_US["schnorr"] + P.VERIFY_US["mldsa65"]) / 1e6 / P.NODE_CORES
# UTXO set: solo salidas (41 B + metadatos ~ 20 B) -> crece lento
utxo_growth_gb = (b0 * 1e6 / TX) * (P.TX_OUT - P.TX_IN + 0.15) * 61 * (YEAR_S / t0) / 1e9  # SUPUESTO: +0,15 salidas netas por tx
R["config_base"] = dict(intervalo_s=t0, bloque_mb=b0, tps=round(tps(b0, t0), 2), mbps=round(dl, 2),
                        gb_por_anio=round(st), entradas_por_bloque=round(n_in_block),
                        verificacion_bloque_s=round(verify_block_s, 3),
                        sincronizacion_inicial_1_anio_h=round(verify_block_s * YEAR_S / t0 / 3600, 2),
                        utxo_gb_por_anio=round(utxo_growth_gb, 2))

# Verificación: tiempo por bloque según tamaño y núcleos
fig, ax = plt.subplots(figsize=(7, 3.6))
for k, cores in enumerate([1, 4, 16]):
    vt = [b * 1e6 / TX * P.TX_IN * (P.VERIFY_US["schnorr"] + P.VERIFY_US["mldsa65"]) / 1e6 / cores for b in sizes]
    ax.plot(sizes, vt, "o-", color=C[k], label=f"{cores} núcleo(s)")
vt_slh = [b * 1e6 / P.tx_bytes(P.TX_IN, P.TX_OUT, True) * P.TX_IN * P.VERIFY_US["slh192s"] / 1e6 / 4 for b in sizes]
ax.plot(sizes, vt_slh, "s--", color=C[3], label="emergencia: todo por hoja B (SLH-DSA), 4 núcleos")
ax.set_xscale("log", base=2); ax.set_yscale("log"); ax.set_xlabel("Bloque lleno (MB)"); ax.set_ylabel("segundos")
ax.set_title("Tiempo de verificar todas las firmas de un bloque"); ax.legend(fontsize=8)
fig.tight_layout(); fig.savefig(f"{OUT}/3_verificacion.png"); plt.close(fig)

# =====================================================================
# 2. PROPAGACIÓN Y BLOQUES HUÉRFANOS (simulación de red)
# =====================================================================
N = P.N_NODES
adj = [set() for _ in range(N)]
for i in range(N):
    while len(adj[i]) < P.PEERS:
        j = int(rng.integers(N))
        if j != i: adj[i].add(j); adj[j].add(i)
lat = {}
for i in range(N):
    for j in adj[i]:
        if (j, i) not in lat: lat[(i, j)] = lat[(j, i)] = rng.uniform(*P.LINK_LATENCY_MS) / 1000
bw = np.exp(rng.normal(np.log(P.BANDWIDTH_MBPS_MEDIAN), P.BANDWIDTH_SIGMA, N)) * 1e6 / 8  # B/s
miners = rng.choice(N, 40, replace=False)
share = rng.pareto(P.MINER_PARETO_ALPHA, 40) + 1; share /= share.sum()

def propagate(src, block_bytes, compact):
    n_tx = block_bytes / TX
    if compact:
        miss_tx = n_tx * (1 - P.MEMPOOL_HIT)
        payload = 80 + 6 * n_tx + miss_tx * TX
        extra_rtt = True
        verify = miss_tx * P.TX_IN * (P.VERIFY_US["schnorr"] + P.VERIFY_US["mldsa65"]) / 1e6 / P.NODE_CORES
    else:
        payload = block_bytes; extra_rtt = False
        verify = n_tx * P.TX_IN * (P.VERIFY_US["schnorr"] + P.VERIFY_US["mldsa65"]) / 1e6 / P.NODE_CORES
    dist = np.full(N, np.inf); dist[src] = 0; pq = [(0.0, src)]
    while pq:
        d, u = heapq.heappop(pq)
        if d > dist[u]: continue
        send = d + (verify if u != src else 0)
        # SUPUESTO: subida = 1/2 del ancho de banda, repartida entre 4 envíos simultáneos
        up = bw[u] * 0.5 / 4
        for v in adj[u]:
            t = send + lat[(u, v)] * (3 if extra_rtt else 1) + payload / min(up, bw[v])
            if t < dist[v]: dist[v] = t; heapq.heappush(pq, (t, v))
    return dist + verify

def stale_rate(block_mb, interval, compact):
    s = 0.0; t50 = []
    for i, m in enumerate(miners):
        d = propagate(m, block_mb * 1e6, compact)
        dm = d[miners]
        s += share[i] * np.sum(share * (1 - np.exp(-dm / interval)))
        t50.append(np.percentile(d, 90))
    return s, float(np.average(t50, weights=share))

prop = {}
fig, axs = plt.subplots(1, 2, figsize=(9.5, 3.7))
for k, t in enumerate([60, 120, 600]):
    for compact, ls in [(True, "-"), (False, "--")]:
        vals = [stale_rate(b, t, compact) for b in sizes]
        prop[(t, compact)] = vals
        axs[0].plot(sizes, [v[0] * 100 for v in vals], ls, marker="o", color=C[k],
                    label=f"{t} s, {'compacto' if compact else 'completo'}")
for compact, ls in [(True, "-"), (False, "--")]:
    axs[1].plot(sizes, [v[1] for v in prop[(120, compact)]], ls, marker="o", color=C[1], label="compacto" if compact else "bloque completo")
axs[0].axhline(1, color=C[5], ls=":"); axs[0].axhline(5, color=C[3], ls=":")
axs[0].set_xscale("log", base=2); axs[0].set_yscale("log"); axs[0].set_xlabel("Bloque (MB)"); axs[0].set_ylabel("% bloques huérfanos")
axs[0].set_title("Tasa de bloques huérfanos (simulación 1.000 nodos)"); axs[0].legend(fontsize=6.5, loc="lower right", ncol=2)
axs[1].set_xscale("log", base=2); axs[1].set_yscale("log"); axs[1].set_xlabel("Bloque (MB)"); axs[1].set_ylabel("segundos")
axs[1].set_title("Tiempo hasta el 90 % de los nodos"); axs[1].legend(fontsize=8)
fig.tight_layout(); fig.savefig(f"{OUT}/4_propagacion.png"); plt.close(fig)
R["huerfanos_pct"] = {f"{t}s_{'compacto' if c else 'completo'}": {f"{b}MB": round(v[0]*100, 3) for b, v in zip(P.BLOCK_SIZES_MB, vals)}
                     for (t, c), vals in prop.items()}
R["t90_s_120s"] = {f"{'compacto' if c else 'completo'}": {f"{b}MB": round(v[1], 2) for b, v in zip(P.BLOCK_SIZES_MB, prop[(120, c)])} for c in (True, False)}
s_base = prop[(t0, True)][P.BLOCK_SIZES_MB.index(b0)][0]
R["config_base"]["huerfanos_pct"] = round(s_base * 100, 3)
R["config_base"]["umbral_ataque_efectivo_pct"] = round((1 - s_base) / (2 - s_base) * 100, 2)

# =====================================================================
# 3. DOBLE GASTO (Rosenfeld 2014, verificado con Monte Carlo)
# =====================================================================
def p_double_spend(q, z):
    p = 1 - q
    if q >= p: return 1.0
    if z == 0: return 1.0
    s = 0.0
    for k in range(z + 1):
        s += math.comb(k + z - 1, k) * (p**z * q**k - q**z * p**k)
    return max(0.0, 1 - s)

def p_mc(q, z, trials=40_000, horizon=3000):
    # Fase 1: mientras la red honesta produce z bloques, el atacante mina k (binomial negativa).
    k = rng.negative_binomial(z, 1 - q, trials)
    lead = z - k                                    # ventaja honesta al aceptar el pago
    # Modelo de Rosenfeld: el atacante tiene 1 bloque minado de antemano, así que gana al empatar (ventaja honesta 0)
    win = lead <= 0
    # Fase 2: paseo aleatorio; el atacante gana si la ventaja honesta llega a 0
    steps = np.where(rng.random((trials, horizon)) < q, -1, 1).astype(np.int16)
    path = lead[:, None] + np.cumsum(steps, 1)
    win |= (path <= 0).any(1)
    return win.mean()

qs = [0.10, 0.20, 0.30, 0.40, 0.45]
zs = np.arange(0, 61)
fig, ax = plt.subplots(figsize=(7, 3.8))
conf_needed = {}
for k, q in enumerate(qs):
    pr = [p_double_spend(q, int(z)) for z in zs]
    ax.plot(zs, pr, color=C[k], label=f"atacante {int(q*100)} %")
    conf_needed[q] = next((int(z) for z, v in zip(zs, pr) if v < 1e-3), ">60")
mc = {q: round(float(p_mc(q, 6)), 4) for q in (0.1, 0.3)}
ax.scatter([6, 6], [mc[0.1], mc[0.3]], color="k", zorder=5, s=18, label="Monte Carlo (z = 6)")
ax.axhline(1e-3, ls=":", color=C[5]); ax.text(40, 1.4e-3, "0,1 %", color=C[5], fontsize=8)
ax.set_yscale("log"); ax.set_ylim(1e-6, 1.2); ax.set_xlabel("Confirmaciones esperadas (z)"); ax.set_ylabel("Probabilidad de éxito")
ax.set_title("Doble gasto: probabilidad de que el atacante reescriba la cadena"); ax.legend(fontsize=8)
fig.tight_layout(); fig.savefig(f"{OUT}/5_doble_gasto.png"); plt.close(fig)
R["confirmaciones_para_0.1pct"] = {f"{int(q*100)}%": v for q, v in conf_needed.items()}
R["doble_gasto_z6_formula_vs_mc"] = {f"{int(q*100)}%": [round(p_double_spend(q, 6), 4), mc[q]] for q in mc}

# =====================================================================
# 4. COSTO DE UN ATAQUE DEL 51 %
# =====================================================================
price_ph_h = P.HASHPRICE_USD_PH_DAY * P.RENTAL_PREMIUM / 24
H_ph = np.logspace(-3, 6, 200)  # hashrate de nuestra cadena en PH/s (1 TH/s .. 1 ZH/s)
cost_h = H_ph * 1.05 * price_ph_h        # atacante con 51,2 % (1,05x la red honesta)
rentable_ph = P.BTC_NETWORK_EH * 1000 * P.RENTABLE_FRACTION_OF_BTC
fig, ax = plt.subplots(figsize=(7, 3.8))
ax.plot(H_ph, cost_h, color=C[0], label="costo por hora (alquiler SHA-256)")
ax.plot(H_ph, cost_h * 6, color=C[1], label="costo de reorganizar 6 h")
ax.axvspan(H_ph[0], rentable_ph, color=C[3], alpha=.08)
ax.text(H_ph[3], cost_h.max() * .05, f"zona alquilable\n(< {rentable_ph/1000:.0f} EH/s, {int(P.RENTABLE_FRACTION_OF_BTC*100)} % de Bitcoin)", color=C[3], fontsize=8)
for lab, h in [("1 PH/s", 1), ("1 EH/s", 1000), ("Bitcoin hoy", P.BTC_NETWORK_EH * 1000)]:
    ax.axvline(h, color=C[5], ls=":", lw=.8); ax.text(h * 1.2, cost_h.min() * 3, lab, fontsize=8, color=C[5], rotation=90)
ax.set_xscale("log"); ax.set_yscale("log"); ax.set_xlabel("Hashrate total de nuestra red (PH/s)"); ax.set_ylabel("USD")
ax.set_title("Costo de un ataque del 51 % con minería SHA-256"); ax.legend(fontsize=8)
fig.tight_layout(); fig.savefig(f"{OUT}/6_costo_51.png"); plt.close(fig)
R["costo_51_usd_por_hora"] = {lab: round(h * 1.05 * price_ph_h, 2) for lab, h in
                              [("1 PH/s", 1), ("100 PH/s", 100), ("1 EH/s", 1000), ("10 EH/s", 10000), ("Bitcoin 1033 EH/s", P.BTC_NETWORK_EH*1000)]}
R["hashrate_alquilable_ph"] = rentable_ph

# =====================================================================
# 5. ATACANTE CUÁNTICO EN LA MINERÍA (Grover)
# =====================================================================
# Bloque esperado requiere D = H*T hashes clásicos. Grover necesita ~ (pi/4)*sqrt(D) iteraciones secuenciales.
# Tasa clásica equivalente de UNA máquina cuántica: Hq = D / ((pi/4) sqrt(D) t_iter) = sqrt(D) / (0.785 t_iter)
# (Grover no se paraleliza bien: k máquinas solo dan sqrt(k) de mejora.)
fig, ax = plt.subplots(figsize=(7, 3.8))
H_hs = H_ph * 1e15
Rq = {}
for k, (tit, lab) in enumerate([(1e-6, "1 µs/iteración (muy optimista)"), (1e-4, "100 µs/iteración"), (1e-2, "10 ms/iteración (conservador)")]):
    D = H_hs * t0
    Hq = np.sqrt(D) / (math.pi / 4 * tit)
    frac = Hq / (Hq + H_hs)
    ax.plot(H_ph, frac * 100, color=C[k], label=lab)
    Rq[lab] = {f"{h} PH/s": round(float(np.interp(h, H_ph, frac)) * 100, 4) for h in (0.001, 1, 1000)}
ax.axhline(50, color=C[3], ls=":"); ax.text(2e-3, 55, "control de la cadena", color=C[3], fontsize=8)
ax.set_xscale("log"); ax.set_yscale("log"); ax.set_ylim(1e-6, 100)
ax.set_xlabel("Hashrate total de nuestra red (PH/s)"); ax.set_ylabel("% del hashrate total")
ax.set_title(f"Peso de 1 minero cuántico con Grover (bloque cada {t0} s)"); ax.legend(fontsize=8)
fig.tight_layout(); fig.savefig(f"{OUT}/7_grover.png"); plt.close(fig)
R["grover_fraccion_pct"] = Rq

json.dump(R, open(f"{OUT}/resultados.json", "w"), indent=2, ensure_ascii=False)
print(json.dumps(R, indent=2, ensure_ascii=False))
