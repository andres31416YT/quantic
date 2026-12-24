#!/usr/bin/env python3
"""Análisis estadístico de las corridas de la tesis (`corridas.csv` de `piloto.py`).

**La unidad de análisis es la corrida.** Los dos grupos que se contrastan son `quantic` (firma
híbrida, verificación simple) y `solo-schnorr` (el control). `bitcoind` solo se describe, como
referencia: no entra en ningún contraste.

Qué hace:
1. Por combinación (sistema × escenario) y métrica: n, media, mediana, desviación estándar, p95,
   intervalo de confianza del 95 % de la media (t de Student) y cambio relativo de la media
   respecto de `solo-schnorr` (y, como referencia, de `bitcoind`). Marca los valores atípicos
   (fuera de 1,5 veces el rango intercuartílico), **sin quitarlos**.
2. Cinco contrastes unilaterales, α = 0,05, con los valores p corregidos por Holm:
   1. igual, tiempo de verificación por entrada: híbrida mayor que Schnorr;
   2. lleno, tiempo de verificación por bloque: híbrida menor que 12 s;
   3. lleno, tx/s: híbrida menor que Schnorr (antes se comprueba que los bloques se llenaron
      por igual);
   4. igual, latencia: híbrida mayor que Schnorr;
   5. lleno, p95 de la latencia: híbrida menor que 12 s.
   Entre grupos: Shapiro-Wilk en cada uno; si los dos parecen normales, t de Welch y d de Cohen;
   si no, U de Mann-Whitney y delta de Cliff. Contra 12 s: t de una muestra si es normal, si no
   Wilcoxon de rangos con signo sobre `x − 12 s`. El contraste 5 es sobre un **cuantil**: ni la
   t ni Wilcoxon contrastan un p95, así que se usa la prueba binomial exacta del cuantil
   (H1: P(latencia < 12 s) > 0,95); se informa también la t o Wilcoxon, solo como dato.
3. El tamaño por transacción se compara directamente. Solo se agrega como contraste 6 (híbrida
   mayor), dentro de la corrección de Holm, si varía entre corridas.
4. Escribe `tablas/descriptivos.csv`, `tablas/contrastes.csv`, `tablas/faltantes.csv`,
   `graficos/*.png` e `informe.md`, con **todos** los valores p, también los no significativos.

Si faltan corridas (menos de `--reps-esperadas` por combinación), lo dice. Si el CSV trae la
columna `sintetico` con 1, todo sale rotulado como DATOS SINTÉTICOS.

    medicion/venv: pip install -r medicion/requirements-analisis.txt
    python medicion/analisis.py medicion/resultados/<sesión>/corridas.csv --salida <carpeta>
"""
from __future__ import annotations

import argparse
import csv
import math
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np
from scipy import stats

ALFA = 0.05
LIMITE_S = 12.0
HIBRIDA, SCHNORR, BITCOIN = "quantic", "solo-schnorr", "bitcoind"
SISTEMAS = (HIBRIDA, SCHNORR, BITCOIN)
ESCENARIOS = ("igual", "lleno")
# Métricas que se describen (columna, unidad).
METRICAS = [
    ("verif_entrada_us", "µs"), ("verif_bloque_ms", "ms"), ("tx_por_s", "tx/s"),
    ("latencia_ms", "ms"), ("latencia_desde_anuncio_ms", "ms"), ("bytes_tx", "B"),
    ("vbytes_tx", "vB"), ("bytes_bloque", "B"), ("n_incluidas", "tx"), ("duracion_s", "s"),
]
# Tolerancia del llenado de bloques entre grupos (contraste 3): mediana de bytes por bloque.
TOLERANCIA_LLENADO = 0.05


# ---------------------------------------------------------------- estadística básica


def p95(x: np.ndarray) -> float:
    return float(np.percentile(x, 95))


def ic95_media(x: np.ndarray) -> tuple[float, float]:
    n = len(x)
    if n < 2:
        return (math.nan, math.nan)
    m, ee = float(np.mean(x)), float(np.std(x, ddof=1)) / math.sqrt(n)
    t = float(stats.t.ppf(0.975, n - 1))
    return (m - t * ee, m + t * ee)


def atipicos(x: np.ndarray) -> int:
    if len(x) < 4:
        return 0
    q1, q3 = np.percentile(x, [25, 75])
    r = q3 - q1
    return int(np.sum((x < q1 - 1.5 * r) | (x > q3 + 1.5 * r)))


def normal(x: np.ndarray) -> tuple[bool, float]:
    """Shapiro-Wilk: (¿se acepta normalidad?, p). Con menos de 3 valores o sin variación, no."""
    if len(x) < 3 or float(np.ptp(x)) == 0.0:
        return (False, math.nan)
    p = float(stats.shapiro(x).pvalue)
    return (p > ALFA, p)


def d_cohen(a: np.ndarray, b: np.ndarray) -> float:
    na, nb = len(a), len(b)
    s = math.sqrt(((na - 1) * np.var(a, ddof=1) + (nb - 1) * np.var(b, ddof=1)) / (na + nb - 2))
    return float((np.mean(a) - np.mean(b)) / s) if s > 0 else math.nan


def delta_cliff(a: np.ndarray, b: np.ndarray) -> float:
    """P(a > b) − P(a < b), por todos los pares."""
    dif = np.subtract.outer(a, b)
    return float((np.sum(dif > 0) - np.sum(dif < 0)) / dif.size)


def holm(ps: list[float]) -> list[float]:
    """Valores p ajustados por Holm (paso a paso hacia abajo), en el orden de entrada."""
    m = len(ps)
    orden = sorted(range(m), key=lambda i: ps[i])
    ajust = [0.0] * m
    previo = 0.0
    for rango, i in enumerate(orden):
        v = min(1.0, (m - rango) * ps[i])
        previo = max(previo, v)
        ajust[i] = previo
    return ajust


@dataclass
class Contraste:
    numero: int
    descripcion: str
    metrica: str
    escenario: str
    hipotesis: str
    prueba: str = ""
    estadistico: float = math.nan
    p: float = math.nan
    p_holm: float = math.nan
    efecto: str = ""
    valor_efecto: float = math.nan
    n_h: int = 0
    n_s: int = 0
    normal_h: float = math.nan
    normal_s: float = math.nan
    nota: str = ""
    extra: dict = field(default_factory=dict)

    @property
    def significativo(self) -> bool:
        return not math.isnan(self.p_holm) and self.p_holm < ALFA


def entre_grupos(c: Contraste, h: np.ndarray, s: np.ndarray, alternativa: str) -> Contraste:
    """`alternativa` es la de la híbrida frente a Schnorr: 'greater' o 'less'."""
    c.n_h, c.n_s = len(h), len(s)
    if len(h) < 2 or len(s) < 2:
        c.nota = "datos insuficientes"
        return c
    nh, c.normal_h = normal(h)
    ns, c.normal_s = normal(s)
    if nh and ns:
        r = stats.ttest_ind(h, s, equal_var=False, alternative=alternativa)
        c.prueba, c.estadistico, c.p = "t de Welch", float(r.statistic), float(r.pvalue)
        c.efecto, c.valor_efecto = "d de Cohen", d_cohen(h, s)
    else:
        r = stats.mannwhitneyu(h, s, alternative=alternativa, method="auto")
        c.prueba, c.estadistico, c.p = "U de Mann-Whitney", float(r.statistic), float(r.pvalue)
        c.efecto, c.valor_efecto = "delta de Cliff", delta_cliff(h, s)
    return c


def contra_valor(c: Contraste, x: np.ndarray, valor: float) -> Contraste:
    """H1: el centro de `x` es menor que `valor`."""
    c.n_h = len(x)
    if len(x) < 2:
        c.nota = "datos insuficientes"
        return c
    nx, c.normal_h = normal(x)
    if nx:
        r = stats.ttest_1samp(x, valor, alternative="less")
        c.prueba = "t de una muestra"
    else:
        r = stats.wilcoxon(x - valor, alternative="less")
        c.prueba = "Wilcoxon de rangos con signo"
    c.estadistico, c.p = float(r.statistic), float(r.pvalue)
    c.efecto, c.valor_efecto = "media − límite", float(np.mean(x) - valor)
    return c


def cuantil_bajo(c: Contraste, x: np.ndarray, valor: float, q: float = 0.95) -> Contraste:
    """H1: el cuantil `q` de `x` es menor que `valor`, es decir P(X < valor) > q.

    Prueba binomial exacta sobre cuántas corridas quedan por debajo de `valor`. Con pocas
    corridas no puede salir significativa aunque todas estén por debajo (con 40, hacen falta 40
    de 40 para p < 0,13: el informe lo dice).
    """
    c.n_h = len(x)
    if len(x) < 1:
        c.nota = "datos insuficientes"
        return c
    k = int(np.sum(x < valor))
    r = stats.binomtest(k, len(x), q, alternative="greater")
    c.prueba, c.estadistico, c.p = "binomial exacta del cuantil", float(k), float(r.pvalue)
    c.efecto, c.valor_efecto = "p95 − límite", p95(x) - valor
    # Solo como dato (no entra en Holm): t o Wilcoxon contra el límite.
    d = contra_valor(Contraste(0, "", c.metrica, c.escenario, ""), x, valor)
    c.extra = {"aparte": d.prueba, "p_aparte": d.p}
    return c


# ---------------------------------------------------------------- datos


def leer(ruta: Path) -> list[dict]:
    with ruta.open() as f:
        return list(csv.DictReader(f))


def valores(filas: list[dict], sistema: str, escenario: str, col: str) -> np.ndarray:
    v = []
    for f in filas:
        if f["sistema"] == sistema and f["escenario"] == escenario and f.get(col, "") != "":
            v.append(float(f[col]))
    return np.array(v, dtype=float)


def sintetico(filas: list[dict]) -> bool:
    return any(f.get("sintetico") in ("1", "True", "true") for f in filas)


# ---------------------------------------------------------------- análisis


def descriptivos(filas: list[dict]) -> list[dict]:
    out = []
    for esc in ESCENARIOS:
        for col, unidad in METRICAS:
            base = {s: valores(filas, s, esc, col) for s in SISTEMAS}
            for s in SISTEMAS:
                x = base[s]
                if len(x) == 0:
                    continue
                lo, hi = ic95_media(x)
                fila = {"escenario": esc, "metrica": col, "unidad": unidad, "sistema": s,
                        "n": len(x), "media": float(np.mean(x)), "mediana": float(np.median(x)),
                        "desviacion": float(np.std(x, ddof=1)) if len(x) > 1 else math.nan,
                        "p95": p95(x), "ic95_inf": lo, "ic95_sup": hi, "atipicos": atipicos(x)}
                for ref, nombre in ((SCHNORR, "cambio_vs_schnorr"), (BITCOIN, "cambio_vs_bitcoind")):
                    r = base[ref]
                    fila[nombre] = (float(np.mean(x) / np.mean(r) - 1)
                                    if s != ref and len(r) and np.mean(r) != 0 else math.nan)
                out.append(fila)
    return out


def llenado(filas: list[dict]) -> dict:
    """¿Se llenaron por igual los bloques de los dos grupos en «lleno»?"""
    res = {}
    for s in (HIBRIDA, SCHNORR):
        gen = valores(filas, s, "lleno", "n_generadas")
        inc = valores(filas, s, "lleno", "n_incluidas")
        res[s] = {"bytes_bloque_mediana": float(np.median(valores(filas, s, "lleno", "bytes_bloque")))
                  if len(inc) else math.nan,
                  "corridas_sin_llenar": int(np.sum(inc >= gen)) if len(inc) else 0}
    bh, bs = res[HIBRIDA]["bytes_bloque_mediana"], res[SCHNORR]["bytes_bloque_mediana"]
    dif = abs(bh / bs - 1) if bs and not math.isnan(bh) and not math.isnan(bs) else math.nan
    res["diferencia_relativa"] = dif
    res["iguales"] = (not math.isnan(dif) and dif <= TOLERANCIA_LLENADO
                      and res[HIBRIDA]["corridas_sin_llenar"] == 0
                      and res[SCHNORR]["corridas_sin_llenar"] == 0)
    return res


def contrastes(filas: list[dict]) -> tuple[list[Contraste], dict]:
    g = lambda s, e, c: valores(filas, s, e, c)  # noqa: E731
    lista = [
        entre_grupos(Contraste(1, "igual: verificación por entrada", "verif_entrada_us", "igual",
                               "híbrida > Schnorr"),
                     g(HIBRIDA, "igual", "verif_entrada_us"), g(SCHNORR, "igual", "verif_entrada_us"),
                     "greater"),
        contra_valor(Contraste(2, "lleno: verificación por bloque", "verif_bloque_ms", "lleno",
                               "híbrida < 12 s"),
                     g(HIBRIDA, "lleno", "verif_bloque_ms") / 1000.0, LIMITE_S),
        entre_grupos(Contraste(3, "lleno: transacciones por segundo", "tx_por_s", "lleno",
                               "híbrida < Schnorr"),
                     g(HIBRIDA, "lleno", "tx_por_s"), g(SCHNORR, "lleno", "tx_por_s"), "less"),
        entre_grupos(Contraste(4, "igual: latencia", "latencia_ms", "igual", "híbrida > Schnorr"),
                     g(HIBRIDA, "igual", "latencia_ms"), g(SCHNORR, "igual", "latencia_ms"),
                     "greater"),
        cuantil_bajo(Contraste(5, "lleno: p95 de la latencia", "latencia_ms", "lleno",
                               "p95 de la híbrida < 12 s"),
                     g(HIBRIDA, "lleno", "latencia_ms") / 1000.0, LIMITE_S),
    ]
    ll = llenado(filas)
    if not ll["iguales"]:
        lista[2].nota = ("los bloques no se llenaron por igual: el contraste no compara lo mismo "
                         f"(diferencia de bytes por bloque {ll['diferencia_relativa']:.1%}, "
                         f"corridas sin llenar: {ll[HIBRIDA]['corridas_sin_llenar']} y "
                         f"{ll[SCHNORR]['corridas_sin_llenar']})")
    # Tamaño por transacción: solo es contraste si varía entre corridas.
    bh, bs = g(HIBRIDA, "igual", "bytes_tx"), g(SCHNORR, "igual", "bytes_tx")
    if len(bh) > 1 and len(bs) > 1 and (np.ptp(bh) > 0 or np.ptp(bs) > 0):
        lista.append(entre_grupos(Contraste(6, "igual: bytes por transacción", "bytes_tx", "igual",
                                            "híbrida > Schnorr"), bh, bs, "greater"))
    validos = [c for c in lista if not math.isnan(c.p)]
    for c, p in zip(validos, holm([c.p for c in validos])):
        c.p_holm = p
    return lista, ll


def faltantes(filas: list[dict], esperadas: int) -> list[dict]:
    out = []
    for s in SISTEMAS:
        for e in ESCENARIOS:
            n = sum(1 for f in filas if f["sistema"] == s and f["escenario"] == e)
            if n < esperadas:
                out.append({"sistema": s, "escenario": e, "tiene": n, "esperadas": esperadas})
    return out


# ---------------------------------------------------------------- salida


def escribir_csv(ruta: Path, filas: list[dict]):
    ruta.parent.mkdir(parents=True, exist_ok=True)
    with ruta.open("w", newline="") as f:
        if not filas:
            f.write("vacio\n")
            return
        w = csv.DictWriter(f, list(filas[0].keys()))
        w.writeheader()
        w.writerows(filas)


def graficos(filas: list[dict], dir_: Path, rotulo: str):
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    dir_.mkdir(parents=True, exist_ok=True)
    for col, unidad in METRICAS:
        fig, ejes = plt.subplots(1, 2, figsize=(9, 3.6))
        hay = False
        for ax, esc in zip(ejes, ESCENARIOS):
            datos = [(s, valores(filas, s, esc, col)) for s in SISTEMAS]
            datos = [(s, x) for s, x in datos if len(x)]
            if not datos:
                ax.set_visible(False)
                continue
            hay = True
            ax.boxplot([x for _, x in datos], tick_labels=[s for s, _ in datos], showfliers=True)
            for i, (_, x) in enumerate(datos, 1):
                ax.scatter(np.full(len(x), i) + np.linspace(-0.08, 0.08, len(x)), x, s=6,
                           alpha=0.5, color="0.3")
            ax.set_title(esc)
            ax.set_ylabel(f"{col} ({unidad})")
        if hay:
            fig.suptitle(f"{col}{rotulo}")
            fig.tight_layout()
            fig.savefig(dir_ / f"{col}.png", dpi=110)
        plt.close(fig)


def formato(v: float, d: int = 4) -> str:
    return "—" if v is None or (isinstance(v, float) and math.isnan(v)) else f"{v:.{d}g}"


def informe(salida: Path, desc, lista, ll, falt, sint: bool, n_filas: int) -> str:
    r = []
    if sint:
        r += ["> **DATOS SINTÉTICOS.** Este informe sale de datos generados para probar el análisis.",
              "> No dice nada de Quantic ni de los pilotos.", ""]
    r += ["# Análisis de las corridas", "",
          f"Corridas leídas: {n_filas}. Unidad de análisis: la corrida. α = {ALFA}, unilateral, "
          "corregido por Holm.", ""]
    if falt:
        r += ["**Faltan corridas:**", ""]
        r += [f"- {f['sistema']} {f['escenario']}: {f['tiene']} de {f['esperadas']}" for f in falt]
        r += [""]
    else:
        r += ["No falta ninguna corrida.", ""]
    r += ["## Contrastes", "",
          "| # | contraste | H1 | prueba | estadístico | p | p (Holm) | ¿significativo? | efecto | n |",
          "|---|---|---|---|---|---|---|---|---|---|"]
    for c in lista:
        n = f"{c.n_h}" + (f" / {c.n_s}" if c.n_s else "")
        r.append(f"| {c.numero} | {c.descripcion} | {c.hipotesis} | {c.prueba} | "
                 f"{formato(c.estadistico)} | {formato(c.p)} | {formato(c.p_holm)} | "
                 f"{'sí' if c.significativo else 'no'} | {c.efecto} {formato(c.valor_efecto, 3)} | {n} |")
    r += [""]
    for c in lista:
        if c.nota:
            r.append(f"- Contraste {c.numero}: {c.nota}.")
        if c.extra:
            r.append(f"- Contraste {c.numero}, solo como dato: {c.extra['aparte']} contra 12 s, "
                     f"p = {formato(c.extra['p_aparte'])}.")
    c5 = next((c for c in lista if c.numero == 5), None)
    if c5 and c5.n_h:
        minimo = next((k for k in range(c5.n_h + 1)
                       if stats.binomtest(k, c5.n_h, 0.95, alternative="greater").pvalue < ALFA), None)
        r.append(f"- Contraste 5: con {c5.n_h} corridas, la prueba del cuantil "
                 + ("no puede salir significativa ni con todas por debajo de 12 s."
                    if minimo is None else f"necesita {minimo} por debajo de 12 s para p < {ALFA}."))
    r.append(f"- Llenado de bloques (contraste 3): diferencia de bytes por bloque "
             f"{formato(ll['diferencia_relativa'], 3)}, corridas que no llenaron el bloque: "
             f"{ll[HIBRIDA]['corridas_sin_llenar']} (híbrida) y {ll[SCHNORR]['corridas_sin_llenar']} "
             f"(Schnorr): {'iguales' if ll['iguales'] else 'NO iguales'}.")
    if not any(c.numero == 6 for c in lista):
        r.append("- Bytes por transacción: no varían entre corridas; se comparan directamente "
                 "(tabla) y no se contrastan.")
    total_atip = sum(d["atipicos"] for d in desc)
    r += ["", f"Valores atípicos (1,5 × RIC) marcados en la tabla: {total_atip}. No se quitó ninguno.",
          "", "## Descriptivos", "",
          "| escenario | métrica | sistema | n | media | mediana | desv. | p95 | IC 95 % | "
          "cambio vs Schnorr | atípicos |", "|---|---|---|---|---|---|---|---|---|---|---|"]
    for d in desc:
        r.append(f"| {d['escenario']} | {d['metrica']} ({d['unidad']}) | {d['sistema']} | {d['n']} | "
                 f"{formato(d['media'])} | {formato(d['mediana'])} | {formato(d['desviacion'])} | "
                 f"{formato(d['p95'])} | [{formato(d['ic95_inf'])}, {formato(d['ic95_sup'])}] | "
                 f"{formato(d['cambio_vs_schnorr'], 3)} | {d['atipicos']} |")
    r += ["", "`bitcoind` es solo referencia: no entra en los contrastes.", ""]
    texto = "\n".join(r)
    (salida / "informe.md").write_text(texto)
    return texto


def analizar(ruta: Path, salida: Path, esperadas: int = 40, con_graficos: bool = True) -> dict:
    filas = leer(ruta)
    sint = sintetico(filas)
    desc = descriptivos(filas)
    lista, ll = contrastes(filas)
    falt = faltantes(filas, esperadas)
    escribir_csv(salida / "tablas" / "descriptivos.csv", desc)
    escribir_csv(salida / "tablas" / "contrastes.csv", [
        {"numero": c.numero, "descripcion": c.descripcion, "hipotesis": c.hipotesis,
         "prueba": c.prueba, "estadistico": c.estadistico, "p": c.p, "p_holm": c.p_holm,
         "significativo": c.significativo, "efecto": c.efecto, "valor_efecto": c.valor_efecto,
         "n_hibrida": c.n_h, "n_schnorr": c.n_s, "shapiro_p_hibrida": c.normal_h,
         "shapiro_p_schnorr": c.normal_s, "nota": c.nota,
         "aparte": c.extra.get("aparte", ""), "p_aparte": c.extra.get("p_aparte", math.nan)}
        for c in lista])
    escribir_csv(salida / "tablas" / "faltantes.csv", falt)
    if con_graficos:
        graficos(filas, salida / "graficos", " — DATOS SINTÉTICOS" if sint else "")
    informe(salida, desc, lista, ll, falt, sint, len(filas))
    return {"contrastes": lista, "llenado": ll, "faltantes": falt, "descriptivos": desc,
            "sintetico": sint}


# ---------------------------------------------------------------- datos sintéticos


def generar_sinteticos(ruta: Path, semilla: int, efecto: bool, normales: bool = True,
                       reps: int = 40, quitar: int = 0):
    """`corridas.csv` **sintético** (columna `sintetico` = 1) con o sin efecto.

    Con efecto, la híbrida es más lenta en verificación y latencia, y saca menos tx/s; sus
    bloques llenos se verifican y propagan en menos de 12 s. Sin efecto, los dos grupos salen de
    la misma distribución y los valores «contra 12 s» quedan en el límite (la hipótesis nula).
    `normales=False` usa distribuciones lognormales (asimétricas). `quitar` borra esa cantidad de
    corridas de la híbrida en «lleno», para probar el aviso de faltantes.
    """
    rng = np.random.default_rng(semilla)

    def muestra(media: float, cv: float) -> float:
        if normales:
            return float(rng.normal(media, media * cv))
        s = math.sqrt(math.log(1 + cv * cv))
        return float(rng.lognormal(math.log(media) - s * s / 2, s))

    filas = []
    orden = 0
    for s in SISTEMAS:
        for e in ESCENARIOS:
            for rep in range(reps):
                if s == HIBRIDA and e == "lleno" and rep < quitar:
                    continue
                h = s == HIBRIDA and efecto
                orden += 1
                n_gen = 500 if e == "igual" else 16000
                n_inc = 500 if e == "igual" else 1000
                bytes_tx = 7550.0 if s == HIBRIDA else (327.0 if s == SCHNORR else 153.0)
                if not efecto and s != BITCOIN:
                    bytes_tx = 1000.0
                f = {
                    "corrida": f"{s}-{e}-{rep}", "orden": orden, "sistema": s, "escenario": e,
                    "rep": rep, "n_generadas": n_gen, "n_incluidas": n_inc,
                    "bytes_tx": bytes_tx, "vbytes_tx": round(bytes_tx / 3.5),
                    "bytes_entrada": bytes_tx, "envio_s": muestra(1.0, 0.1),
                    "tx_por_s": muestra(1500 if h else 3000, 0.1),
                    "bytes_por_s": muestra(1e6, 0.1),
                    "verif_entrada_us": muestra(240 if h else 45, 0.1),
                    "bytes_bloque": muestra(3.9e6, 0.01),
                    "carga_1min": 1.0, "duracion_s": muestra(15, 0.3), "sintetico": 1,
                }
                if e == "igual":
                    f["latencia_ms"] = muestra(120 if h else 70, 0.15)
                    f["verif_bloque_ms"] = muestra(117 if h else 22, 0.1)
                else:
                    # Contra 12 s: con efecto, bien por debajo; sin efecto, centrado en 12 s.
                    f["latencia_ms"] = muestra(4000 if efecto else 12000, 0.15)
                    f["verif_bloque_ms"] = muestra(3000 if efecto else 12000, 0.1)
                f["latencia_desde_anuncio_ms"] = f["latencia_ms"] * 0.95
                filas.append(f)
    ruta.parent.mkdir(parents=True, exist_ok=True)
    escribir_csv(ruta, filas)


# ---------------------------------------------------------------- estimación de duración


def estimar_duracion(duraciones: dict[tuple[str, str], list[float]], reps: int = 40,
                     espera_s: float = 0.0) -> dict:
    """Duración estimada de `reps` corridas por combinación a partir de las de los pilotos.

    `espera_s` es la espera media por corrida a que la máquina quede sin carga (`piloto.py`).
    Da la estimación con la media y con el p95 de cada combinación.
    """
    total_media = total_p95 = 0.0
    faltan = []
    for s in SISTEMAS:
        for e in ESCENARIOS:
            d = duraciones.get((s, e), [])
            if not d:
                faltan.append(f"{s} {e}")
                continue
            x = np.array(d, dtype=float)
            total_media += reps * (float(np.mean(x)) + espera_s)
            total_p95 += reps * (p95(x) + espera_s)
    return {"horas_media": total_media / 3600, "horas_p95": total_p95 / 3600,
            "sin_datos": faltan}


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("corridas", type=Path, nargs="?")
    ap.add_argument("--salida", type=Path, required=True)
    ap.add_argument("--reps-esperadas", type=int, default=40)
    ap.add_argument("--sinteticos", choices=["con-efecto", "sin-efecto"],
                    help="genera un corridas.csv sintético en la salida y lo analiza")
    ap.add_argument("--no-normales", action="store_true")
    ap.add_argument("--semilla", type=int, default=1)
    a = ap.parse_args()
    a.salida.mkdir(parents=True, exist_ok=True)
    ruta = a.corridas
    if a.sinteticos:
        ruta = a.salida / "corridas-SINTETICAS.csv"
        generar_sinteticos(ruta, a.semilla, a.sinteticos == "con-efecto", not a.no_normales)
    if ruta is None:
        ap.error("falta corridas.csv (o --sinteticos)")
    r = analizar(ruta, a.salida, a.reps_esperadas)
    print((a.salida / "informe.md").read_text())
    return 0 if r else 1


if __name__ == "__main__":
    raise SystemExit(main())
