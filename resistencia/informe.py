#!/usr/bin/env python3
"""Informe de una corrida de resistencia.py: chequeos, eventos y recursos a lo largo del tiempo.

Uso: python3 resistencia/informe.py <carpeta de salida> [--md informe.md]

Lee resumen.json, plan.json y recursos.csv. Para la memoria (RSS) y los descriptores abiertos
mira cada proceso entre dos reinicios (un reinicio los vuelve a bajar) y toma el tramo más largo:
pendiente por mínimos cuadrados y mediana de cada cuarto del tramo. Dice que algo **crece sin
parar** si la mediana sube en los cuatro cuartos y el último supera al primero en más de un 10 %.
El disco se mira en toda la corrida, porque no se reinicia: en los nodos crece con la cadena y en
el servicio con los lotes, y lo que importa es si crece más rápido que eso.

Solo biblioteca estándar.
"""

from __future__ import annotations

import argparse
import csv
import json
import statistics
import sys
from pathlib import Path

UMBRAL = 0.10  # subida mínima, primer cuarto → último, para decir que crece
TRAMO_MIN_S = 1800  # un tramo más corto no dice nada de una fuga


def pendiente(xs: list[float], ys: list[float]) -> float:
    """Mínimos cuadrados: unidades de y por unidad de x."""
    if len(xs) < 2:
        return 0.0
    mx, my = statistics.fmean(xs), statistics.fmean(ys)
    den = sum((x - mx) ** 2 for x in xs)
    return 0.0 if den == 0 else sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / den


def cuartos(ys: list[float]) -> list[float]:
    n = len(ys)
    if n < 8:
        return []
    return [statistics.median(ys[i * n // 4:(i + 1) * n // 4]) for i in range(4)]


def crece(ys: list[float]) -> bool:
    q = cuartos(ys)
    if not q or q[0] <= 0:
        return False
    return all(b > a for a, b in zip(q, q[1:])) and (q[3] - q[0]) / q[0] > UMBRAL


def tramos(filas: list[dict]) -> list[list[dict]]:
    """Filas de un rol partidas por pid (cada reinicio empieza un tramo). Sin las muestras del
    proceso caído (rss = -1)."""
    out: list[list[dict]] = []
    for f in filas:
        if f["rss_kib"] < 0:
            continue
        if not out or out[-1][-1]["pid"] != f["pid"]:
            out.append([])
        out[-1].append(f)
    return out


def analizar(filas: list[dict]) -> dict:
    por_rol: dict[str, list[dict]] = {}
    for f in filas:
        por_rol.setdefault(f["rol"], []).append(f)
    r = {}
    for rol, fs in sorted(por_rol.items()):
        ts = tramos(fs)
        largo = max(ts, key=lambda t: t[-1]["t_s"] - t[0]["t_s"]) if ts else []
        dur = (largo[-1]["t_s"] - largo[0]["t_s"]) if largo else 0
        x = [f["t_s"] / 3600 for f in largo]
        rss = [f["rss_kib"] / 1024 for f in largo]
        fds = [f["fds"] for f in largo]
        xd = [f["t_s"] / 3600 for f in fs]
        disco = [f["disco_bytes"] / 2**20 for f in fs]
        vivos = [f for f in fs if f["rss_kib"] >= 0]
        r[rol] = {
            "reinicios": max(0, len(ts) - 1),
            "tramo_largo_min": round(dur / 60),
            "rss_mib": {
                "min": round(min(f["rss_kib"] for f in vivos) / 1024, 1) if vivos else None,
                "max": round(max(f["rss_kib"] for f in vivos) / 1024, 1) if vivos else None,
                "final": round(vivos[-1]["rss_kib"] / 1024, 1) if vivos else None,
                "pendiente_mib_h": round(pendiente(x, rss), 2),
                "cuartos": [round(v, 1) for v in cuartos(rss)],
                "crece_sin_parar": dur >= TRAMO_MIN_S and crece(rss),
            },
            "fds": {
                "min": min(f["fds"] for f in vivos) if vivos else None,
                "max": max(f["fds"] for f in vivos) if vivos else None,
                "final": vivos[-1]["fds"] if vivos else None,
                "pendiente_h": round(pendiente(x, fds), 2),
                "cuartos": cuartos(fds),
                "crece_sin_parar": dur >= TRAMO_MIN_S and crece(fds),
            },
            "disco_mib": {
                "inicio": round(disco[0], 1) if disco else None,
                "final": round(disco[-1], 1) if disco else None,
                "pendiente_mib_h": round(pendiente(xd, disco), 2),
            },
        }
    return r


def leer_csv(p: Path) -> list[dict]:
    with p.open() as f:
        return [{"t_s": int(r["t_s"]), "rol": r["rol"], "pid": int(r["pid"]),
                 "rss_kib": int(r["rss_kib"]), "fds": int(r["fds"]),
                 "disco_bytes": int(r["disco_bytes"])} for r in csv.DictReader(f)]


def repetir(plan: dict, res: dict) -> str:
    """La orden que repite la corrida (los binarios y la salida, a elegir)."""
    opciones = " ".join(f"--{k.replace('_', '-')} {plan[k]}" for k in
                        ("horas", "margen_min", "disco_gb", "chequeo_min", "evento_min",
                         "evento_max") if k in plan)
    return ("python3.11 resistencia/resistencia.py --quanticd <quanticd --features production> "
            "--medicion <quantic-medicion> --servicio <quantic-l2-servicio> "
            f"{opciones} --semilla {plan.get('semilla', res['semilla'])} --salida <carpeta>")


def markdown(carpeta: Path) -> str:
    res = json.loads((carpeta / "resumen.json").read_text())
    plan = json.loads((carpeta / "plan.json").read_text()) if (carpeta / "plan.json").exists() else {}
    rec = analizar(leer_csv(carpeta / "recursos.csv"))
    ch = res.get("chequeos", [])
    ev = res.get("eventos", [])
    tipos: dict[str, int] = {}
    for e in ev:
        tipos[e["tipo"]] = tipos.get(e["tipo"], 0) + 1
    reorgs = [e["profundidad"] for e in ev if e["tipo"] == "reorg" and "profundidad" in e]
    fin = ch[-1] if ch else {}
    l = [f"# Prueba de resistencia: semilla {res['semilla']}", ""]
    l += [f"- Duración: {res['duracion_s'] / 3600:.2f} h ({res['horas']} h de tráfico)"
          + (f"; terminó por {res['motivo_fin']}" if res.get("motivo_fin") else ""),
          f"- Repetir: `{repetir(plan, res)}`",
          f"- **Fallos: {len(res['fallos'])}**"]
    l += [f"  - {x}" for x in res["fallos"][:20]]
    l += ["", "## Eventos", "",
          "| Tipo | Veces |", "| --- | --- |"]
    l += [f"| {t} | {n} |" for t, n in sorted(tipos.items())]
    if reorgs:
        l += ["", f"Reorganizaciones: {len(reorgs)}, de {min(reorgs)} a {max(reorgs)} bloques "
              f"(media {statistics.fmean(reorgs):.1f})."]
    l += ["", "## Chequeos", "",
          "| Hora | Final | Misma punta | Altura | UTXO | Diferencias | Emisión | Lote L2 | "
          "Aceptadas | Incluidas | Pendientes | Perdidas | Raíz L2 |",
          "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"]
    for c in ch:
        l.append(f"| {c.get('hora')} | {'sí' if c.get('final') else ''} | "
                 f"{'sí' if c.get('misma_punta') else '**no**'} | {c.get('altura')} | "
                 f"{c.get('utxo')} | {c.get('utxo_diferencias')} | "
                 f"{'bien' if c.get('emision_ok') else '**mal**'} | {c.get('l2_lote')} | "
                 f"{c.get('l2_aceptadas')} | {c.get('l2_incluidas')} | {c.get('l2_pendientes')} | "
                 f"{c.get('l2_perdidas')} | {'igual' if c.get('l2_raiz_ok') else '**distinta**'} |")
    l += ["", "«Incluidas» cuenta todas las transacciones de los lotes reconstruidos, también los "
          "créditos de depósito, que no entran por `POST /tx`; por eso puede pasar a «Aceptadas». "
          "«Perdidas» son las aceptadas que no están ni en un lote ni pendientes."]
    if fin:
        l += ["", f"Al final: coinbase total {fin.get('coinbase_total')} = subsidio teórico "
              f"{fin.get('subsidio_teorico')}; UTXO {fin.get('utxo_valor')} = coinbase − tarifas "
              f"quemadas ({fin.get('tarifas_total')})."]
    l += ["", "## Tráfico", "",
          f"- L2: {res['l2_aceptadas']} aceptadas, {res['l2_dudosas']} dudosas (sin respuesta por "
          f"un corte), {res['l2_rechazos_inesperados']} rechazos inesperados, "
          f"{res['l2_lotes_armados']} lotes armados.",
          f"- L1: {res['l1_enviadas']} enviadas, {res['l1_rechazadas']} rechazadas.",
          *([f"- El saldo de prueba de la L2 se agotó a las {res['l2_saldo_agotado_en']}: "
             "desde ahí no hubo más `/tx`."] if res.get("l2_saldo_agotado_en") else []),
          f"- Arranques: nodos {res['arranques_nodos']}, servicio {res['arranques_servicio']}."]
    l += ["", "## Recursos", "",
          "Memoria y descriptores en el tramo más largo sin reinicio de cada proceso; disco en toda "
          f"la corrida. «Crece» = la mediana sube en los 4 cuartos del tramo y el último supera al "
          f"primero en más de {UMBRAL:.0%} (tramos de al menos {TRAMO_MIN_S // 60} min).", "",
          "| Rol | Reinicios | Tramo (min) | RSS MiB mín/máx/final | RSS MiB/h | RSS cuartos | "
          "¿Crece? | fds mín/máx/final | fds/h | ¿Crece? | Disco MiB inicio → final | Disco MiB/h |",
          "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"]
    alguno = []
    for rol, r in rec.items():
        m, f, d = r["rss_mib"], r["fds"], r["disco_mib"]
        if m["crece_sin_parar"]:
            alguno.append(f"memoria de {rol}")
        if f["crece_sin_parar"]:
            alguno.append(f"descriptores de {rol}")
        l.append(f"| {rol} | {r['reinicios']} | {r['tramo_largo_min']} | {m['min']}/{m['max']}/"
                 f"{m['final']} | {m['pendiente_mib_h']} | {m['cuartos']} | "
                 f"{'**sí**' if m['crece_sin_parar'] else 'no'} | {f['min']}/{f['max']}/{f['final']} | "
                 f"{f['pendiente_h']} | {'**sí**' if f['crece_sin_parar'] else 'no'} | "
                 f"{d['inicio']} → {d['final']} | {d['pendiente_mib_h']} |")
    l += ["", "**Crece sin parar:** " + (", ".join(alguno) if alguno else
                                          "nada, según el criterio de arriba.")]
    return "\n".join(l) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("carpeta", type=Path)
    ap.add_argument("--md", type=Path, help="escribir aquí en vez de la salida estándar")
    a = ap.parse_args()
    t = markdown(a.carpeta)
    if a.md:
        a.md.write_text(t)
    else:
        sys.stdout.write(t)
    return 0


if __name__ == "__main__":
    sys.exit(main())
