#!/usr/bin/env python3
"""Compara la latencia de `POST /tx` del servicio de la L2 antes y después de un cambio.

Lee carpetas de `l1l2.py --sin-l1 --lotes 1000 --reps 1` llamadas `antes-<k>` y `despues-<k>`
dentro de la carpeta dada, y escribe `resumen.md` con la mediana entre corridas de cada métrica
(entre corchetes, mínimo y máximo). Es un ensayo, no un resultado de la tesis.
"""

import csv
import statistics
import sys
from pathlib import Path

METRICAS = [
    ("api_lat_ms_med", "Latencia de `POST /tx`, mediana (ms)"),
    ("api_lat_ms_p95", "p95 (ms)"),
    ("api_lat_ms_max", "máximo (ms)"),
    ("api_lat_ms_primer_decil", "primer décimo (ms)"),
    ("api_lat_ms_ultimo_decil", "último décimo (ms)"),
    ("api_tx_por_s", "tx/s por la API (con el tope de 1000 por minuto)"),
    ("api_429", "rechazos 429"),
    ("api_otros_rechazos", "otros rechazos"),
    ("armar_ms", "`POST /armar` (ms)"),
    ("hasta_bloque_ms", "hasta que el lote está en un bloque minado a pedido (ms)"),
]


def filas(d: Path, version: str) -> list[dict]:
    out = []
    for c in sorted(d.glob(f"{version}-*/corridas.csv")):
        with c.open() as f:
            out += [r for r in csv.DictReader(f) if r.get("error", "") == ""]
    return out


def celda(v: list[float]) -> str:
    if not v:
        return "—"
    enteros = all(x == int(x) for x in v)
    f = (lambda x: f"{x:.0f}") if enteros or max(v) >= 100 else (lambda x: f"{x:.2f}")
    return f"{f(statistics.median(v))} [{f(min(v))}–{f(max(v))}]"


def main() -> int:
    if len(sys.argv) != 2:
        print("uso: comparar_latencia.py <carpeta>", file=sys.stderr)
        return 2
    d = Path(sys.argv[1])
    antes, despues = filas(d, "antes"), filas(d, "despues")
    if not antes or not despues:
        print(f"{d}: faltan corridas antes-* o despues-*", file=sys.stderr)
        return 1
    orden = (d / "orden.txt").read_text().split() if (d / "orden.txt").exists() else []
    o = ["# Latencia de `POST /tx` con 1000 pendientes: antes y después (ensayo)\n",
         "> Es un ensayo, no un resultado de la tesis. La L2 es federada (11 de 15), sin salida "
         "unilateral, y aquí corre en una sola máquina con llaves de prueba.\n",
         f"L2 con lote de 1000, {len(antes)} corridas con el servicio de antes y {len(despues)} con "
         "el de después, alternadas en pares en una sola sesión"
         + (f" (orden: {' '.join(orden)})" if orden else "") + ". Mismo nodo, misma medición "
         "(`l1l2.py --sin-l1 --lotes 1000 --reps 1`), mismo tope del servicio. Mediana entre "
         "corridas; entre corchetes, mínimo y máximo. La espera por el tope no cuenta como "
         "latencia.\n",
         "| Métrica | Antes | Después |", "|---|---|---|"]
    for k, nombre in METRICAS:
        a = [float(r[k]) for r in antes if r.get(k)]
        b = [float(r[k]) for r in despues if r.get(k)]
        o.append(f"| {nombre} | {celda(a)} | {celda(b)} |")
    (d / "resumen.md").write_text("\n".join(o) + "\n")
    print(d / "resumen.md")
    return 0


if __name__ == "__main__":
    sys.exit(main())
