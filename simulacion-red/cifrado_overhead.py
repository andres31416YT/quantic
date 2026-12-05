"""Efecto del cifrado de transporte en la propagación (réplica del modelo de simulacion.py).
Uso: python3 cifrado_overhead.py <carpeta simulacion-red>"""
import sys, heapq, json
sys.path.insert(0, sys.argv[1])
import numpy as np
import parametros as P
rng = np.random.default_rng(42)
TX = P.tx_bytes(P.TX_IN, P.TX_OUT)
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
bw = np.exp(rng.normal(np.log(P.BANDWIDTH_MBPS_MEDIAN), P.BANDWIDTH_SIGMA, N)) * 1e6 / 8
miners = rng.choice(N, 40, replace=False)
share = rng.pareto(P.MINER_PARETO_ALPHA, 40) + 1; share /= share.sum()
AEAD_BPS = 0.5e9      # SUPUESTO conservador: ChaCha20-Poly1305 a 0,5 GB/s por núcleo
MSG_OVH = 20          # 3 B longitud + 1 B tipo + 16 B etiqueta Poly1305 (estilo BIP324)
def propagate(src, block_bytes, enc):
    n_tx = block_bytes / TX
    miss = n_tx * (1 - P.MEMPOOL_HIT)
    payload = 80 + 6 * n_tx + miss * TX
    msgs = 3  # cmpctblock, getblocktxn, blocktxn
    verify = miss * P.TX_IN * (P.VERIFY_US["schnorr"] + P.VERIFY_US["mldsa65"]) / 1e6 / P.NODE_CORES
    if enc:
        payload += msgs * MSG_OVH
        crypto = 2 * payload / AEAD_BPS   # cifrar al enviar + descifrar al recibir
    else:
        crypto = 0.0
    dist = np.full(N, np.inf); dist[src] = 0; pq = [(0.0, src)]
    while pq:
        d, u = heapq.heappop(pq)
        if d > dist[u]: continue
        send = d + (verify if u != src else 0)
        up = bw[u] * 0.5 / 4
        for v in adj[u]:
            t = send + lat[(u, v)] * 3 + payload / min(up, bw[v]) + crypto
            if t < dist[v]: dist[v] = t; heapq.heappush(pq, (t, v))
    return dist + verify
def stale(mb, interval, enc):
    s = 0.0; t90 = []
    for i, m in enumerate(miners):
        d = propagate(m, mb * 1e6, enc); dm = d[miners]
        s += share[i] * np.sum(share * (1 - np.exp(-dm / interval)))
        t90.append(np.percentile(d, 90))
    return s * 100, float(np.average(t90, weights=share))
out = {}
for mb in (8, 32):
    a = stale(mb, 120, False); b = stale(mb, 120, True)
    out[f"{mb}MB"] = dict(huerfanos_sin=round(a[0], 4), huerfanos_con=round(b[0], 4), t90_sin_s=round(a[1], 4), t90_con_s=round(b[1], 4))
# Handshake (bytes por conexión)
hs = dict(iniciador=32 + 1184, respondedor=32 + 1088, auth_opcional_por_lado=1952 + 3309)
out["handshake_bytes"] = hs
conns = P.PEERS * 1000 // 1000
out["handshake_kb_por_nodo_al_conectar_8_pares"] = round(P.PEERS * (hs["iniciador"] + hs["respondedor"]) / 1024, 1)
print(json.dumps(out, indent=2))
