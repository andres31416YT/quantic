#!/usr/bin/env python3.11
"""Arma el informe de la comparación L1 / L2 (Markdown) a partir de corridas.csv.

Lo MEDIDO y lo CALCULADO van siempre en secciones distintas. Todas las cifras salen de
corridas.csv, plan.json y parametros.json: este script no agrega datos.
"""

from __future__ import annotations

import argparse
import csv
import json
import math
import platform
import statistics
import subprocess
from pathlib import Path

FINAL = 21  # confirmaciones para que un lote sea definitivo (reorganización ≤ 20, C16)
C_DEP = 30  # confirmaciones del barrido antes de acreditar un depósito (D4)


def num(x: str) -> float:
    try:
        return float(x)
    except (TypeError, ValueError):
        return float("nan")


def fmt(x: float, dec: int | None = None) -> str:
    if x != x:
        return "—"
    if dec is not None:
        return f"{x:,.{dec}f}".replace(",", " ")
    if abs(x) >= 1000:
        return f"{x:,.0f}".replace(",", " ")
    if abs(x) >= 10:
        return f"{x:.1f}"
    return f"{x:.3g}"


def med(xs: list[float]) -> float:
    xs = [x for x in xs if x == x]
    return statistics.median(xs) if xs else float("nan")


def cv(xs: list[float]) -> float:
    xs = [x for x in xs if x == x]
    if len(xs) < 2 or statistics.mean(xs) == 0:
        return float("nan")
    return statistics.stdev(xs) / statistics.mean(xs)


def celda(xs: list[float], dec: int | None = None) -> str:
    xs = [x for x in xs if x == x]
    if not xs:
        return "—"
    m = statistics.median(xs)
    if min(xs) == max(xs):
        return fmt(m, dec)
    return f"{fmt(m, dec)} [{fmt(min(xs), dec)}–{fmt(max(xs), dec)}]"


def que_mide(n: int, tx_s: float, espaciado: float) -> str:
    """Qué limita las tx/s por la API en un lote de `n`: nunca es la capacidad de la L2."""
    if n == 1:
        return "una sola petición, no es un ritmo"
    if tx_s >= 0.9 * espaciado / 60:
        return "mide el tope"
    return "lo limita la latencia del servicio, por debajo del tope"


def tiempo(s: float) -> str:
    if s < 120:
        return f"{s:.0f} s"
    if s < 7200:
        return f"{s / 60:.0f} min"
    return f"{s / 3600:.1f} h"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("carpeta", type=Path)
    ap.add_argument("--readme", type=Path,
                    help="reescribe la tabla L1 / L2 entre las marcas de este README")
    a = ap.parse_args()
    d = a.carpeta
    filas = list(csv.DictReader((d / "corridas.csv").open()))
    plan = json.loads((d / "plan.json").read_text())
    par = json.loads((d / "parametros.json").read_text())
    fallos = (d / "fallos.txt").read_text().splitlines() if (d / "fallos.txt").exists() else []
    l1 = [f for f in filas if f["sistema"] == "l1"]
    lotes = sorted({int(f["lote"]) for f in filas if f["sistema"] == "l2"})
    l2 = {n: [f for f in filas if f["sistema"] == "l2" and int(f["lote"]) == n] for n in lotes}
    todas_l2 = [f for f in filas if f["sistema"] == "l2"]
    col = lambda fs, k: [num(f[k]) for f in fs]  # noqa: E731
    bloque = par["intervalo_s_mainnet"]
    cpu = ""
    try:
        cpu = next(l.split(":", 1)[1].strip() for l in open("/proc/cpuinfo") if l.startswith("model name"))
    except (OSError, StopIteration):
        pass
    nucleos = subprocess.run(["nproc"], capture_output=True, text=True).stdout.strip()

    o: list[str] = []
    o.append("# Comparación L1 / L2 en regtest\n")
    o.append("> **ES UN ENSAYO, NO UN RESULTADO DE LA TESIS.** Sirve para probar el método. Pocas "
             "repeticiones, una sola máquina y regtest.\n")
    o.append("> **La L2 no tiene la seguridad de la L1.** Es una L2 **federada, 11 de 15**: si 11 "
             "miembros se ponen de acuerdo, pueden robar los fondos. **No tiene salida "
             "unilateral** para el saldo de la L2: lo único que un usuario recupera sin pedir "
             "permiso es un depósito que todavía no se barrió (`docs/l2/federada.md`). En esta "
             "prueba la federación entera corre en **una sola máquina, con llaves de PRUEBA**, y "
             "los datos de las transacciones de la L2 no se publican en la L1: solo su raíz.\n")

    o.append("## Condiciones\n")
    o.append(f"- Máquina: {cpu or 'sin datos'}, {nucleos} núcleos; {platform.platform()}.")
    o.append(f"- Corridas: {len(filas)} de {len(plan['plan'])} planeadas ({len(fallos)} fallidas), "
             f"en orden aleatorio y en una sola sesión (semilla {plan['semilla']}), "
             f"{plan['reps']} por sistema. Cada una arranca un nodo regtest nuevo en 127.0.0.1 "
             "(y el servicio de la L2) y los apaga al terminar.")
    tasas = sorted({f["tasa"] for f in filas})
    o.append(f"- Tasa usada en la L1 y en los lotes: **{', '.join(tasas)} quanta/vB**, la mínima "
             "del nodo (tarifa base más propina mínima). La transferencia de la L1 es de 1 entrada "
             "y 2 salidas (pago y cambio) con la hoja 0x01 híbrida; la de la L2 es un pago de una "
             "cuenta a otra, firmado con la misma firma híbrida (Schnorr + ML-DSA-87).")
    o.append(f"- L1: {plan['n_l1']} transferencias por corrida. L2: lotes de "
             f"{', '.join(map(str, plan['lotes']))} transferencias, una sola cuenta que paga con "
             "nonces seguidos.")
    o.append(f"- La API del servicio tiene un tope de **{plan['tope_por_minuto']} peticiones por "
             f"minuto por IP** (el máximo que acepta su configuración). No se cambió ni se esquivó: "
             f"el cliente espacia las peticiones (como mucho {plan['espaciado_por_minuto']} por "
             "minuto), esa espera no cuenta como latencia y un rechazo por el tope (429) se anota. "
             "El lote de 1 000 coincide con `MAX_PENDIENTES`.")
    o.append("- Los bloques de regtest se minan a pedido. Los tiempos con bloques de "
             f"{bloque} s (el intervalo de mainnet y testnet) son **cálculos**, no mediciones.\n")

    # ------------------------------------------------------------------------------ MEDIDO
    o.append("## Medido en regtest\n")
    o.append("Mediana; entre corchetes, mínimo y máximo de las repeticiones.\n")
    o.append("### Transacciones en la L1\n")
    o.append("| Transacción | Bytes | vB | Costo (C23) | Tarifa (quanta) |")
    o.append("|---|---|---|---|---|")
    o.append(f"| Transferencia en la L1 | {celda(col(l1, 'l1_bytes'))} | {celda(col(l1, 'l1_vbytes'))} | "
             f"{celda(col(l1, 'l1_costo'))} | {celda(col(l1, 'l1_tarifa'))} |")
    o.append(f"| Depósito (tx del usuario a su dirección de depósito) | {celda(col(todas_l2, 'dep_bytes'))} | "
             f"{celda(col(todas_l2, 'dep_vbytes'))} | — | {celda(col(todas_l2, 'dep_tarifa'))} |")
    o.append(f"| Lote que barre un depósito | {celda(col(todas_l2, 'lote_barrido_bytes'))} | "
             f"{celda(col(todas_l2, 'lote_barrido_vbytes'))} | — | {celda(col(todas_l2, 'lote_barrido_tarifa'))} |")
    o.append(f"| Lote base (solo acredita el depósito) | {celda(col(todas_l2, 'lote_base_bytes'))} | "
             f"{celda(col(todas_l2, 'lote_base_vbytes'))} | {celda(col(todas_l2, 'lote_base_costo'))} | "
             f"{celda(col(todas_l2, 'lote_base_tarifa'))} |")
    for n in lotes:
        fs = l2[n]
        o.append(f"| Lote con {n} transferencia{'s' if n != 1 else ''} | {celda(col(fs, 'lote_n_bytes'))} | "
                 f"{celda(col(fs, 'lote_n_vbytes'))} | {celda(col(fs, 'lote_n_costo'))} | "
                 f"{celda(col(fs, 'lote_n_tarifa'))} |")
    o.append(f"| Lote que paga un retiro | {celda(col(todas_l2, 'lote_retiro_bytes'))} | "
             f"{celda(col(todas_l2, 'lote_retiro_vbytes'))} | — | {celda(col(todas_l2, 'lote_retiro_tarifa'))} |")
    o.append("")
    firmas = sorted({f["lote_n_firmas"] for f in todas_l2})
    o.append(f"Cada lote lleva {', '.join(firmas)} firmas ML-DSA-87 (las 11 de la federación): por eso "
             "mide unos 81 KB, y por eso no crece con las transferencias, que no se publican en la "
             "L1. La tarifa de cada lote la paga la federación con el sobrante del puente, nunca "
             "con el saldo de los usuarios.\n")

    o.append("### Rendimiento y latencia\n")
    o.append("| Sistema | tx/s | Latencia de aceptación (ms) | Hasta que está en un bloque minado a pedido (ms) |")
    o.append("|---|---|---|---|")
    o.append(f"| L1: `sendrawtransaction` de a una | {celda(col(l1, 'l1_tx_por_s'))} (mempool) | "
             f"{celda(col(l1, 'l1_lat_ms_med'))} | {celda(col(l1, 'l1_hasta_bloque_ms'))} |")
    for n in lotes:
        fs = l2[n]
        q = que_mide(n, med(col(fs, "api_tx_por_s")), plan["espaciado_por_minuto"])
        o.append(f"| L2, lote de {n}: por la API | {celda(col(fs, 'api_tx_por_s'))} (**{q}**) | "
                 f"{celda(col(fs, 'api_lat_ms_med'))} | {celda(col(fs, 'hasta_bloque_ms'))} |")
    o.append("")
    o.append("**Las tx/s por la API no son la capacidad de la L2.** Las limita el tope de "
             "peticiones por minuto: el espaciado las deja en unas "
             f"{plan['espaciado_por_minuto'] / 60:.1f} tx/s (algo más con lotes chicos, porque la "
             "primera petición no espera). Con un lote de 1 es una sola petición. Si la latencia de "
             "cada petición pasa del espaciado, el ritmo queda por debajo del tope y lo limita el "
             "propio servicio (la tabla siguiente muestra por qué). La capacidad del motor está más "
             "abajo.\n")
    o.append("| Lote | Latencia de `POST /tx` (ms): mediana | p95 | máx. | primer décimo | último décimo | Espera por el tope (s) | Rechazos 429 | Otros rechazos | `POST /armar` (ms) |")
    o.append("|---|---|---|---|---|---|---|---|---|---|")
    for n in lotes:
        fs = l2[n]
        o.append(f"| {n} | {celda(col(fs, 'api_lat_ms_med'))} | {celda(col(fs, 'api_lat_ms_p95'))} | "
                 f"{celda(col(fs, 'api_lat_ms_max'))} | {celda(col(fs, 'api_lat_ms_primer_decil'))} | "
                 f"{celda(col(fs, 'api_lat_ms_ultimo_decil'))} | {celda(col(fs, 'api_espera_s'))} | "
                 f"{int(sum(col(fs, 'api_429')))} | {int(sum(col(fs, 'api_otros_rechazos')))} | "
                 f"{celda(col(fs, 'armar_ms'))} |")
    o.append("")
    o.append("`POST /tx` vuelve a aplicar todas las pendientes antes de aceptar una nueva, y las "
             "guarda en disco: su latencia crece con las pendientes (compárese el primer décimo "
             "con el último). Con muchas pendientes, eso limita el ritmo de la API más que el tope. "
             "Es así en el servicio; no se cambió.\n")
    o.append("### Motor de la L2, sin HTTP\n")
    o.append("`quantic-medicion l2-motor`: llama a `quantic-l2-federada` en el mismo proceso, en un "
             "hilo, con las transferencias ya firmadas (mediana de 3). Incluye verificar cada firma "
             "híbrida. No incluye la API, el disco, la firma del lote con 11 llaves ni la L1.\n")
    o.append("| Lote | Aplicar (tx/s) | Armar el lote (tx/s) | Verificar el lote (tx/s) |")
    o.append("|---|---|---|---|")
    for n in lotes:
        fs = l2[n]
        o.append(f"| {n} | {celda(col(fs, 'motor_aplicar_tx_por_s'))} | {celda(col(fs, 'motor_armar_tx_por_s'))} | "
                 f"{celda(col(fs, 'motor_verificar_tx_por_s'))} |")
    o.append("")
    o.append("### Datos fuera de la L1\n")
    o.append("| Lote | Publicación del lote que guarda la federación (`GET /lote`), bytes | Por transferencia |")
    o.append("|---|---|---|")
    for n in lotes:
        fs = l2[n]
        pub = col(fs, "publicacion_bytes")
        o.append(f"| {n} | {celda(pub)} | {fmt(med(pub) / n)} |")
    o.append("")
    o.append(f"Una transferencia firmada de la L2 mide {fmt(med(col(todas_l2, 'l2_tx_bytes')))} bytes "
             "(llave y firma híbridas). Esos datos los guarda la federación; en la L1 solo queda la "
             "raíz del lote. Sin ellos, nadie puede reconstruir el estado de la L2.\n")

    # --------------------------------------------------------------------------- CALCULADO
    o.append("## Calculado a partir de lo medido\n")
    f1 = med(col(l1, "l1_tarifa"))
    b1 = med(col(l1, "l1_bytes"))
    v1 = med(col(l1, "l1_vbytes"))
    c1 = med(col(l1, "l1_costo"))
    dep = med(col(todas_l2, "dep_tarifa"))
    dep_b = med(col(todas_l2, "dep_bytes"))
    base_f = med(col(todas_l2, "lote_base_tarifa"))
    base_b = med(col(todas_l2, "lote_base_bytes"))
    barr = med(col(todas_l2, "lote_barrido_tarifa")) - base_f
    barr_b = med(col(todas_l2, "lote_barrido_bytes")) - base_b
    ret = med(col(todas_l2, "lote_retiro_tarifa")) - base_f
    ret_b = med(col(todas_l2, "lote_retiro_bytes")) - base_b
    lim_min, lim_max = par["bloque_min"], par["bloque_max"]

    cap4, cap8 = int(lim_min // c1) / bloque, int(lim_max // c1) / bloque
    tabla: list[str] = []
    tabla.append(f"Por transferencia. Tiempos con bloques de {bloque} s. «M» es medido y «C» es calculado.\n")
    tabla.append("| Sistema | tx/s (M) | Bytes en la L1 (M en la L1; C en la L2) | vB en la L1 | Tarifa de la L1 en quanta | Aceptación (M) | Primera confirmación (C) | Definitiva, 21 conf. (C) |")
    tabla.append("|---|---|---|---|---|---|---|---|")
    tabla.append(f"| L1 | {fmt(med(col(l1, 'l1_tx_por_s')))} aceptadas en la mempool, **no confirmadas**; "
             f"capacidad por bloque (C): **{cap4:.2f} tx/s con 4 MB y {cap8:.2f} con 8 MB** | {fmt(b1)} | {fmt(v1)} | {fmt(f1)} | "
             f"{fmt(med(col(l1, 'l1_lat_ms_med')))} ms | ~{tiempo(bloque)} | ~{tiempo(FINAL * bloque)} |")
    for n in lotes:
        fs = l2[n]
        lb, lv, lf = med(col(fs, "lote_n_bytes")), med(col(fs, "lote_n_vbytes")), med(col(fs, "lote_n_tarifa"))
        q = que_mide(n, med(col(fs, "api_tx_por_s")), plan["espaciado_por_minuto"])
        tabla.append(f"| L2, lote de {n} | API {fmt(med(col(fs, 'api_tx_por_s')))} ({q}); motor "
                 f"{fmt(med(col(fs, 'motor_aplicar_tx_por_s')))} | {fmt(lb / n)} | {fmt(lv / n)} | {fmt(lf / n)} | "
                 f"{fmt(med(col(fs, 'api_lat_ms_med')))} ms (la federación) | ~{tiempo(bloque)} + espera del lote | "
                 f"~{tiempo(FINAL * bloque)} + espera del lote |")
    tabla.append("")
    tabla.append(f"Las {fmt(med(col(l1, 'l1_tx_por_s')))} tx/s de la L1 son transacciones que la mempool "
                 "acepta por segundo, no confirmaciones. Lo que la L1 puede confirmar lo limita el "
                 f"espacio: {cap4:.2f} tx/s con bloques de 4 MB y {cap8:.2f} con 8 MB (sección "
                 "«Capacidad por espacio en la L1» del informe).\n")
    o.append("### Tabla L1 / L2\n")
    o.extend(tabla)
    o.append("- En la L2, «bytes en la L1» y «tarifa de la L1» son los del lote divididos entre sus "
             "transferencias. La tarifa la paga la federación; además, cada transferencia paga a la "
             f"federación una tarifa de la L2 (en este ensayo, un parámetro: "
             f"{fmt(med(col(todas_l2, 'l2_tarifa')))} quanta). Para cubrir lo que paga "
             "en la L1, la federación necesita cobrar por lo menos la tarifa del lote dividida entre "
             "sus transferencias.")
    o.append("- «Aceptación» en la L2 es que la federación la tomó como pendiente: es una promesa de "
             "la federación, no una confirmación. La transferencia queda en la L1 recién cuando el "
             "lote se confirma, y es definitiva a las 21 confirmaciones (reorganización máxima de "
             "20, C16). «Espera del lote»: lo que tarde la federación en armar el próximo lote "
             "(`intervalo_lote_s`; en el ensayo, a pedido).")
    o.append("- La primera confirmación tarda en promedio un intervalo de bloque desde que la "
             "transacción llega a la mempool, si entra en el bloque siguiente.\n")

    o.append("### Capacidad por espacio en la L1\n")
    o.append("| | Por bloque de 4 MB (mínimo, C8) | tx/s con 4 MB | Por bloque de 8 MB (máximo) | tx/s con 8 MB |")
    o.append("|---|---|---|---|---|")
    k1, k2 = int(lim_min // c1), int(lim_max // c1)
    o.append(f"| L1 (costo {fmt(c1)} por transferencia) | {k1} | {k1 / bloque:.2f} | {k2} | {k2 / bloque:.2f} |")
    cn = med(col(l2[max(lotes)], "lote_n_costo")) if lotes else float("nan")
    if lotes and cn == cn:
        nmax = max(lotes)
        q1, q2 = int(lim_min // cn), int(lim_max // cn)
        o.append(f"| L2 con lotes de {nmax} (costo {fmt(cn)} por lote) | {q1 * nmax} ({q1} lotes) | "
                 f"{q1 * nmax / bloque:.0f} | {q2 * nmax} ({q2} lotes) | {q2 * nmax / bloque:.0f} |")
    o.append("")
    o.append("Para la L2 es un techo solo por espacio en la L1: no cuenta el motor, la API, el "
             "tope de pendientes por lote ni que la federación sea una sola. El límite real lo pone "
             "lo más lento de todo eso.\n")

    o.append("### Depósito y retiro\n")
    o.append("| | Bytes en la L1 | Tarifa en quanta | Cómo se calcula |")
    o.append("|---|---|---|---|")
    o.append(f"| Depósito (D) | {fmt(dep_b)} | {fmt(dep)} | medido: la tx del usuario |")
    o.append(f"| Barrido (S) | {fmt(barr_b)} | {fmt(barr)} | lote que barre − lote base |")
    o.append(f"| Retiro (W) | {fmt(ret_b)} | {fmt(ret)} | lote que paga el retiro − lote base |")
    o.append(f"| **Total D + S + W** | **{fmt(dep_b + barr_b + ret_b)}** | **{fmt(dep + barr + ret)}** | |")
    o.append("")
    o.append(f"Tiempos, con bloques de {bloque} s (calculados): un depósito se acredita después de que "
             f"su tx tenga una confirmación, la federación lo barra y el barrido tenga {C_DEP} "
             f"confirmaciones (D4): unos {tiempo((1 + C_DEP) * bloque)} más dos esperas de lote. Un "
             f"retiro sale en el próximo lote y es definitivo a las {FINAL} confirmaciones: unos "
             f"{tiempo(FINAL * bloque)} más la espera del lote.\n")

    o.append("### Cuándo compensa usar la L2\n")
    o.append("Se compara lo que se paga en la L1 por `n` transferencias:\n")
    o.append("- directas en la L1: `n · f₁`;")
    o.append("- por la L2, con lotes de `N`: `D + S + W + n · F_N / N`, donde `F_N` es la tarifa del "
             "lote con `N` transferencias, repartida entre ellas.\n")
    o.append("Compensa desde `n* = ⌈(D + S + W) / (f₁ − F_N / N)⌉`, si `f₁ > F_N / N`; si no, "
             "nunca. Lo mismo con bytes en vez de tarifas. No incluye la tarifa de la L2, que es un "
             "pago a la federación dentro de la L2, ni lo que vale confiar en ella.\n")
    o.append(f"| Lote N | F_N / N (quanta) | f₁ (quanta) | n* por tarifa | n* por bytes en la L1 |")
    o.append("|---|---|---|---|---|")
    for n in lotes:
        fs = l2[n]
        fn = med(col(fs, "lote_n_tarifa")) / n
        bn = med(col(fs, "lote_n_bytes")) / n
        nt = math.ceil((dep + barr + ret) / (f1 - fn)) if f1 > fn else None
        nb = math.ceil((dep_b + barr_b + ret_b) / (b1 - bn)) if b1 > bn else None
        o.append(f"| {n} | {fmt(fn)} | {fmt(f1)} | {nt if nt is not None else 'nunca'} | "
                 f"{nb if nb is not None else 'nunca'} |")
    o.append("")

    o.append("### Dispersión\n")
    o.append("CV (desviación / media) de lo que más varía. Los bytes y las tarifas no varían entre "
             "repeticiones: las firmas tienen largo fijo.\n")
    o.append("| Métrica | " + " | ".join(["L1"] + [f"L2-{n}" for n in lotes]) + " |")
    o.append("|---|" + "---|" * (1 + len(lotes)))
    filas_cv = [("tx/s (L1 mempool; L2 API)", "l1_tx_por_s", "api_tx_por_s"),
                ("latencia de aceptación", "l1_lat_ms_med", "api_lat_ms_med"),
                ("hasta el bloque a pedido", "l1_hasta_bloque_ms", "hasta_bloque_ms"),
                ("motor: aplicar", None, "motor_aplicar_tx_por_s")]
    for nombre, k1_, k2_ in filas_cv:
        c = [fmt(cv(col(l1, k1_)), 3) if k1_ else "—"] + [fmt(cv(col(l2[n], k2_)), 3) for n in lotes]
        o.append(f"| {nombre} | " + " | ".join(c) + " |")
    o.append("")
    if fallos:
        o.append("## Corridas que fallaron\n")
        o.extend(f"- `{f}`" for f in fallos)
        o.append("")
    o.append("## Datos\n")
    o.append("- `corridas.csv`: una fila por corrida, con todo lo medido.")
    o.append("- `plan.json`: la semilla, el orden y el tope; `parametros.json`: límites de bloque e "
             "intervalo, de `ChainParams`.")
    (d / "informe.md").write_text("\n".join(o) + "\n")
    if a.readme:
        ini, fin = "<!-- tabla-l1l2: inicio (la escribe informe_l1l2.py) -->", "<!-- tabla-l1l2: fin -->"
        t = a.readme.read_text()
        if t.count(ini) != 1 or t.count(fin) != 1 or t.index(ini) > t.index(fin):
            raise SystemExit(f"{a.readme}: faltan las marcas de la tabla L1 / L2")
        bloque_md = (f"Del ensayo en `{d.as_posix()}` (semilla {plan['semilla']}, "
                     f"{len(filas)} corridas):\n\n" + "\n".join(tabla))
        a.readme.write_text(t[: t.index(ini) + len(ini)] + "\n" + bloque_md.rstrip() + "\n"
                            + t[t.index(fin):])
        print(a.readme)
    print(d / "informe.md")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
