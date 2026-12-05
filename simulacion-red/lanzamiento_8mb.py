"""Compara lanzar con 4 MB o con 8 MB (+ poda de firmas), ambos con ML-DSA-87 y SHA3-384.
Uso: python3 lanzamiento_8mb.py resultados"""
import sys, io, contextlib, json, math
OUT = sys.argv[1] if len(sys.argv) > 1 else "resultados"
sys.argv = [sys.argv[0], OUT]
with contextlib.redirect_stdout(io.StringIO()):
    import simulacion as S
    import fees as F
import matplotlib.pyplot as plt

H = 48
TX = 10 + 2 * ((H + 4) + 4 + 1 + 32 + 64 + 2592 + 4627 + (H + 1) + 6) + 2 * (8 + 1 + H)   # ML-DSA-87
WIT = 2 * (32 + 64 + 2592 + 4627)          # bytes podables por tx
YEAR = 365.25 * 86400
def escenario(target_mb, max_mb, T=120):
    tps = target_mb * 1e6 / TX / T
    st_t, t90 = S.stale_rate(target_mb, T, True); st_max, _ = S.stale_rate(max_mb, T, True)
    arch_tb = target_mb * 1e6 * YEAR / T / 1e12
    pruned_gb = arch_tb * 1e3 * (1 - WIT / TX)               # lo que queda tras podar firmas
    tx_blk = target_mb * 1e6 / TX
    spam = {f"{h} h": dict(fijo=round(tx_blk * F.MIN_FEE * h * 30),
                           adaptativa=round(sum(max_mb * 1e6 / TX * F.MIN_FEE * 1.125 ** i for i in range(h * 30))))
            for h in (1, 3)}
    fees = {f"{d} TPS": round(F.clearing_fee(d, tps), 4) for d in (1, 3, 5, 10, 20, 100)}
    return dict(tps=round(tps, 2), huerfanos_pct=round(st_t * 100, 2), huerfanos_pico_pct=round(st_max * 100, 2),
                umbral_pct=round((1 - st_t) / (2 - st_t) * 100, 2), t90_s=round(t90, 1),
                archivo_tb_anio=round(arch_tb, 2), podado_gb_anio=round(pruned_gb, 1),
                verif_bloque_s=round(target_mb * 1e6 / TX * 2 * (24.6 + 240.9) / 1e6 / 4, 3), fees_usd=fees, spam_usd=spam)
R = {"tx_bytes": TX, "4 MB (máx. 8)": escenario(4, 8), "8 MB (máx. 16)": escenario(8, 16)}
print(json.dumps(R, indent=2, ensure_ascii=False))
json.dump(R, open(f"{OUT}/lanzamiento_8mb.json", "w"), indent=2, ensure_ascii=False)

ds = [1, 2, 3, 4, 5, 7, 10, 15, 20, 30, 50, 100]
fig, ax = plt.subplots(figsize=(7, 3.6))
for name, cap, c in [("Lanzar con 4 MB (2,2 TPS)", R["4 MB (máx. 8)"]["tps"], "#c23b5a"), ("Lanzar con 8 MB (4,5 TPS)", R["8 MB (máx. 16)"]["tps"], "#2a6fdb")]:
    ax.plot(ds, [F.clearing_fee(d, cap) for d in ds], "o-", color=c, label=name)
ax.set_xscale("log"); ax.set_yscale("log"); ax.set_xlabel("Demanda (TPS)"); ax.set_ylabel("Fee por transacción (USD)")
ax.set_title("Fee según demanda: lanzar con 4 MB o con 8 MB (ML-DSA-87)", fontsize=10); ax.legend(fontsize=8)
ax.grid(alpha=.25); ax.spines[["top", "right"]].set_visible(False)
fig.tight_layout(); fig.savefig(f"{OUT}/14_fees_4_vs_8mb.png", dpi=130)
