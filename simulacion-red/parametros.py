"""Parámetros de la red simulada. Todo lo marcado SUPUESTO se puede cambiar aquí."""

# ---------- Tamaños de transacción (bytes) ----------
# Gasto por hoja A: Schnorr + ML-DSA-65 (tamaños FIPS 204 / BIP-340)
OUTPOINT = 36           # txid 32 + índice 4
SEQ = 4
LEAF_VER = 1
SCHNORR_PK, SCHNORR_SIG = 32, 64
MLDSA65_PK, MLDSA65_SIG = 1952, 3309
MERKLE_PATH = 33        # 1 hermano de 32 B + 1 B de control (SUPUESTO)
VARINTS = 6             # longitudes de campos (SUPUESTO)
INPUT_BYTES = (OUTPOINT + SEQ + LEAF_VER + SCHNORR_PK + SCHNORR_SIG +
               MLDSA65_PK + MLDSA65_SIG + MERKLE_PATH + VARINTS)
OUTPUT_BYTES = 8 + 1 + 32   # valor + longitud + H(raíz Merkle)
TX_OVERHEAD = 10
# Recuperación (hoja B, SLH-DSA-SHA2-192s): solo en emergencias
SLH192_PK, SLH192_SIG = 48, 16224
INPUT_RECOVERY_BYTES = OUTPOINT + SEQ + LEAF_VER + SLH192_PK + SLH192_SIG + MERKLE_PATH + VARINTS
TAPROOT_INPUT_BYTES = 57 + 66   # referencia Bitcoin (aprox.)

def tx_bytes(n_in=2, n_out=2, recovery=False):
    i = INPUT_RECOVERY_BYTES if recovery else INPUT_BYTES
    return TX_OVERHEAD + n_in * i + n_out * OUTPUT_BYTES

# SUPUESTO: transacción típica 2 entradas / 2 salidas (conservador; Bitcoin ronda 1,5–2 entradas)
TX_IN, TX_OUT = 2, 2

# ---------- Configuraciones de bloque a evaluar ----------
BLOCK_INTERVALS_S = [30, 60, 120, 300, 600]
BLOCK_SIZES_MB = [1, 2, 4, 8, 16, 32]
CONFIG_BASE = dict(interval_s=120, block_mb=8)   # propuesta a evaluar (SUPUESTO)

# ---------- Verificación (medida en bench_firmas.py; 1 núcleo Xeon 2,3 GHz, impl. de referencia) ----------
VERIFY_US = {"schnorr": 24.6, "mldsa65": 159.3, "slh192s": 498.5}
NODE_CORES = 4   # SUPUESTO: nodo doméstico con 4 núcleos para verificar en paralelo

# ---------- Red P2P (SUPUESTOS) ----------
N_NODES = 1000
PEERS = 8
LINK_LATENCY_MS = (20, 200)        # uniforme por enlace
BANDWIDTH_MBPS_MEDIAN = 50         # lognormal por nodo
BANDWIDTH_SIGMA = 0.8
MEMPOOL_HIT = 0.95                 # fracción de tx ya conocidas al recibir un bloque compacto
MINER_PARETO_ALPHA = 1.2           # concentración del hashrate

# ---------- Economía de ataque ----------
# Hashprice Bitcoin ~29,4 USD/PH/día (Hashrate Index, 23-nov-2026) -> costo de oportunidad de SHA-256
HASHPRICE_USD_PH_DAY = 29.36
RENTAL_PREMIUM = 1.2               # SUPUESTO: alquiler ~20 % sobre hashprice
BTC_NETWORK_EH = 1033              # Hashrate Index, 7d SMA, 23-nov-2026
# SUPUESTO: hashrate alquilable de inmediato en mercados SHA-256 (fracción de la red Bitcoin)
RENTABLE_FRACTION_OF_BTC = 0.01
