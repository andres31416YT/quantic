#!/usr/bin/env python3
"""Compara la memoria y la velocidad de varias builds de `quanticd` con `memoria_nodo.py`.

Cada bloque (un ritmo y una repetición) corre **a la vez** todas las variantes, con la misma
carga y duración, para que compartan las condiciones de la máquina. El orden de los bloques y el
orden de arranque dentro de cada bloque salen de `--semilla`. Al final escribe `tabla.md`: por
variante y ritmo, la mediana entre repeticiones y, entre corchetes, el mínimo y el máximo.

Solo regtest local: cada nodo va solo, en 127.0.0.1, y se apaga al terminar.

    python3 medicion/comparar_memoria.py --bin sin=.../quanticd-0 --bin 64=.../quanticd-64 \\
        --bin 128=.../quanticd-128 --bin 64+arena2=.../quanticd-64:MALLOC_ARENA_MAX=2 \\
        --medicion .../quantic-medicion --salida ~/mediciones/memoria --reps 3
"""
import argparse
import json
import os
import random
import statistics
import subprocess
import sys
from pathlib import Path

AQUI = Path(__file__).resolve().parent
RITMOS = {
    # Como en la resistencia: poco tráfico, la memoria sigue a lo escrito hasta el primer volcado.
    "lento": ["--tx-por-bloque", "50", "--pausa-s", "3"],
    # Sin pausa: muchos volcados.
    "rapido": ["--tx-por-bloque", "200", "--pausa-s", "0"],
}
CAMPOS = [("rss_mib_mediana", "RSS mediano MiB"), ("rss_mib_max", "RSS pico MiB"),
          ("memtables_mib_max", "memtables pico MiB"), ("tx_por_s", "tx/s"),
          ("bloque_ms_mediana", "bloque ms mediana"), ("bloque_ms_p95", "bloque ms p95"),
          ("sigkill_bloques_perdidos", "bloques perdidos tras SIGKILL")]


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--bin", action="append", required=True,
                    help="nombre=ruta[:VAR=valor,...] (variables de entorno del nodo)")
    ap.add_argument("--medicion", type=Path, required=True)
    ap.add_argument("--salida", type=Path, required=True)
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--semilla", type=int, default=20261223)
    ap.add_argument("--min-lento", type=float, default=25)
    ap.add_argument("--min-rapido", type=float, default=12)
    ap.add_argument("--ritmos", default="lento,rapido")
    ap.add_argument("--matar", type=int, default=3)
    a = ap.parse_args()
    variantes = {}
    for b in a.bin:
        nombre, resto = b.split("=", 1)
        ruta, _, env = resto.partition(":")
        variantes[nombre] = (Path(ruta), dict(e.split("=", 1) for e in env.split(",") if e))
    rng = random.Random(a.semilla)
    bloques = [(r, i) for r in a.ritmos.split(",") for i in range(a.reps)]
    rng.shuffle(bloques)
    a.salida.mkdir(parents=True, exist_ok=True)
    (a.salida / "plan.json").write_text(json.dumps(
        {"semilla": a.semilla, "bloques": bloques,
         "variantes": {k: [str(v[0]), v[1]] for k, v in variantes.items()}}, indent=1))
    for ritmo, rep in bloques:
        orden = list(variantes)
        rng.shuffle(orden)
        minutos = a.min_lento if ritmo == "lento" else a.min_rapido
        print(f"bloque {ritmo} rep {rep}: {orden}", flush=True)
        procs = []
        for nombre in orden:
            ruta, env = variantes[nombre]
            dest = a.salida / ritmo / f"rep{rep}" / nombre
            if (dest / "resumen.json").exists() and json.loads((dest / "resumen.json").read_text()):
                continue  # ya hecho (se puede reanudar)
            dest.mkdir(parents=True, exist_ok=True)
            cmd = [sys.executable, str(AQUI / "memoria_nodo.py"), "--quanticd", str(ruta),
                   "--medicion", str(a.medicion), "--minutos", str(minutos), "--cada-s", "30",
                   "--matar", str(a.matar), "--salida", str(dest)] + RITMOS[ritmo]
            procs.append((nombre, subprocess.Popen(
                cmd, env={**os.environ, **env}, stdout=(dest / "salida.txt").open("w"),
                stderr=subprocess.STDOUT)))
        for nombre, p in procs:
            if p.wait() != 0:
                print(f"  {nombre}: salió con {p.returncode}", flush=True)
    tabla(a.salida, list(variantes), a.ritmos.split(","))


def tabla(salida: Path, variantes: list[str], ritmos: list[str]):
    lineas = []
    for ritmo in ritmos:
        lineas += [f"### Ritmo {ritmo}", "",
                   "| variante | " + " | ".join(t for _, t in CAMPOS) + " |",
                   "|---" * (len(CAMPOS) + 1) + "|"]
        for v in variantes:
            res = []
            for d in sorted((salida / ritmo).glob(f"rep*/{v}/resumen.json")):
                r = json.loads(d.read_text())
                if r:
                    res.append(r)
            celdas = []
            for c, _ in CAMPOS:
                xs = [r[c] for r in res if r.get(c) is not None]
                celdas.append(f"{statistics.median(xs):g} [{min(xs):g}–{max(xs):g}]" if xs else "—")
            lineas.append(f"| {v} ({len(res)} rep.) | " + " | ".join(celdas) + " |")
        lineas.append("")
    (salida / "tabla.md").write_text("\n".join(lineas))
    print("\n".join(lineas))


if __name__ == "__main__":
    main()
