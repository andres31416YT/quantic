#!/usr/bin/env python3.11
"""Arma el informe del piloto (Markdown) a partir de corridas.csv y resumen.csv.

Todas las cifras salen de los CSV: este script no inventa ni redondea hacia ningún lado. Es un
PILOTO: el informe lo dice arriba de todo.
"""

from __future__ import annotations

import argparse
import csv
import json
import platform
import subprocess
from pathlib import Path

NOMBRES = {
    "bytes_tx": "bytes por transacción (= por entrada)",
    "vbytes_tx": "vbytes por transacción",
    "tx_por_s": "envío: tx/s aceptadas por la mempool",
    "bytes_por_s": "envío: bytes/s aceptados",
    "latencia_ms": "latencia de propagación del bloque, de punta a punta (ms)",
    "latencia_desde_anuncio_ms": "latencia desde el anuncio hasta la punta en B (ms)",
    "verif_bloque_ms": "verificación del bloque, 1 hilo (ms)",
    "verif_entrada_us": "verificación por entrada, 1 hilo (µs)",
    "n_incluidas": "transacciones en el bloque",
}
# Etapas de la latencia (desde que existen en el CSV).
ETAPAS = {
    "minado_ms": "llamada que mina (armar y conectar el bloque en A)",
    "hasta_anuncio_ms": "desde que empieza a minar hasta el primer byte de A a B",
    "espera_anuncio_ms": "desde que vuelve la llamada que mina hasta ese primer byte",
    "anuncio_a_pedido_ms": "del anuncio al pedido de B",
    "recepcion_ms": "del pedido al último byte de A",
    "validacion_ms": "del último byte a la nueva punta en B (reconstruir y validar)",
    "latencia_desde_anuncio_ms": "del anuncio a la nueva punta",
    "latencia_ms": "de punta a punta",
}
ORDEN_SIS = ["quantic", "solo-schnorr", "bitcoind"]


def fmt(x: float) -> str:
    if abs(x) >= 1000:
        return f"{x:,.0f}".replace(",", " ")
    if abs(x) >= 10:
        return f"{x:.1f}"
    return f"{x:.3g}"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("carpeta", type=Path)
    a = ap.parse_args()
    d = a.carpeta
    corridas = list(csv.DictReader((d / "corridas.csv").open()))
    resumen = list(csv.DictReader((d / "resumen.csv").open()))
    plan = json.loads((d / "plan.json").read_text())
    fallos = (d / "fallos.txt").read_text().splitlines() if (d / "fallos.txt").exists() else []
    cpu = ""
    try:
        cpu = next(l.split(":", 1)[1].strip() for l in open("/proc/cpuinfo") if l.startswith("model name"))
    except (OSError, StopIteration):
        pass
    nucleos = subprocess.run(["nproc"], capture_output=True, text=True).stdout.strip()
    r = {(x["sistema"], x["escenario"], x["metrica"]): x for x in resumen}
    sis = [s for s in ORDEN_SIS if any(x["sistema"] == s for x in resumen)]
    o = []
    o.append("# Piloto de medición: Quantic, control solo con Schnorr y bitcoind\n")
    o.append("> **ES UN PILOTO, NO EL RESULTADO DE LA TESIS.** Sirve para probar el método y estimar "
             "cuántas repeticiones hacen falta. Pocas repeticiones, una sola máquina y regtest: las "
             "cifras de abajo no deben citarse como resultado.\n")
    o.append("## Condiciones\n")
    o.append(f"- Máquina: {cpu or 'sin datos'}, {nucleos} núcleos; {platform.platform()}.")
    o.append(f"- Corridas: {len(corridas)} de {len(plan['plan'])} planeadas "
             f"({len(fallos)} fallidas), en orden aleatorio (semilla {plan['semilla']}). "
             "Cada corrida arranca nodos regtest nuevos en 127.0.0.1 y los apaga al terminar.")
    cargas = [float(c["carga_1min"]) for c in corridas]
    if cargas:
        o.append(f"- Carga de 1 minuto al empezar cada corrida: entre {min(cargas):.2f} y {max(cargas):.2f} "
                 "(el piloto espera a que baje del tope antes de cada una).")
    o.append("- Binarios en release. bitcoind: Bitcoin Core 32.1 (hash fijado en "
             "`.github/workflows/intercambio-btc.yml`).")
    o.append("- Carga: transacciones de 1 entrada y 2 salidas, firmadas antes de medir. Quantic: hoja "
             "0x01 híbrida (Schnorr + ML-DSA-87). Control: la misma hoja solo con Schnorr (rama "
             "`experimental/solo-schnorr`, no segura). bitcoind: taproot por la llave (P2TR).")
    o.append("- Escenarios: **igual** (el mismo número de transacciones en un bloque) y **lleno** "
             "(más de las que caben; se mide lo que entró).")
    o.append("- En Quantic «lleno» quiere decir unos 4 MB, no 8: el límite de bloque es adaptativo (C8) "
             "y en una cadena regtest nueva la mediana es chica, así que el límite y la zona sin "
             "penalización quedan en el mínimo, 4 MB. En bitcoind regtest el tope es el de siempre, "
             "4 millones de unidades de peso. Por eso, en Quantic, 500 transacciones ya ocupan casi "
             "todo el bloque.\n")
    o.append("## Diferencias de método que hay que tener en cuenta\n")
    o.append("- **Verificación.** Quantic (y el control) se mide fuera del nodo, repitiendo "
             "`verify_input` (la función del consenso) sobre todas las entradas del bloque, en un hilo, "
             "mediana de 3. bitcoind se mide dentro del nodo, con la línea «Verify N txins» de "
             "`-debug=bench` en un nodo con `-blocksonly=1 -par=1`, que no tiene las transacciones en "
             "su mempool ni en su caché de firmas. No es exactamente lo mismo: lo de bitcoind incluye "
             "algo de trabajo además de los scripts.")
    o.append("- **Latencia.** Tiempo desde que A empieza a minar el bloque hasta que B lo tiene como "
             "punta, con B consultando cada 1 ms por RPC. B ya tiene las transacciones en su mempool: "
             "se le mandan también por RPC, sin medir, porque los dos nodos limitan los anuncios de "
             "transacciones por par (defensa contra DoS) y con bloques llenos no le llegarían todas "
             "por la red.")
    etapas = bool(corridas) and "validacion_ms" in corridas[0]
    if etapas:
        o.append("- **Etapas.** B se conecta a A a través de un proxy TCP en 127.0.0.1 que anota la hora, "
                 "el sentido y el tamaño de cada trozo. El P2P va cifrado en los dos programas, así que "
                 "las etapas se deducen del sentido y del orden del tráfico. Antes de minar se espera "
                 "a que el enlace pase 2 s sin tráfico.")
    o.append("- **Envío.** `sendrawtransaction` de a una, por una conexión persistente sin Nagle, al "
             "nodo A sin cartera cargada. Mide la aceptación en la mempool (incluida la verificación), "
             "no la capacidad de la red.")
    o.append("- Con 5 repeticiones, el p95 es casi el máximo: no hay que leerlo como un percentil fino.")
    if etapas:
        o.append("- **En «lleno», la latencia que se compara es la que va desde el anuncio**, en los tres "
                 "sistemas. Las etapas se conservan, pero ahí la recepción y la validación no se pueden "
                 "separar bien. El proxy no ve los mensajes, porque el P2P va cifrado en Quantic y "
                 "en bitcoind (transporte v2, el de Bitcoin Core 32 por defecto). Por eso la "
                 "frontera se pone en el último trozo de A a B antes de la nueva punta. Cualquier otro "
                 "mensaje de A que llegue mientras B valida (un ping, un anuncio, la respuesta a un "
                 "pedido de transacciones que faltaban) corre esa frontera hacia adelante, y parte de "
                 "la validación queda contada como recepción. Con un bloque chico la validación dura "
                 "pocos milisegundos y casi no pasa; con uno lleno dura cientos y pasa a veces. "
                 "Separarlas bien exigiría descifrar el tráfico o marcas de tiempo dentro de los "
                 "nodos, que hoy no hay. La latencia desde el anuncio es la suma de las dos y no "
                 "depende de esa frontera.")
    if etapas:
        o.append("- bitcoind corre con `-checkmempool=0 -checkblockindex=0`. En regtest Bitcoin Core "
                 "revisa por defecto toda la mempool después de cada transacción, una comprobación de "
                 "depuración que hace cada envío O(tamaño de la mempool). Quantic no tiene nada "
                 "parecido.\n")
    else:
        o.append("- El envío a bitcoind baja mucho al crecer la mempool (unas mil "
                 "tx/s con 500 transacciones y menos de cien con un bloque lleno, en el piloto y en los "
                 "ensayos previos), mientras que Quantic se mantiene "
                 "parejo. No se investigó la causa: antes del experimento de verdad hay que revisarla, "
                 "porque puede ser un efecto del método de envío y no del nodo.\n")
    o.append("## Resultados del piloto (media ± desviación; mediana y p95 en la latencia)\n")
    for esc in ("igual", "lleno"):
        o.append(f"### Escenario «{esc}»\n")
        o.append("| Métrica | " + " | ".join(sis) + " |")
        o.append("|---|" + "---|" * len(sis))
        for m, nombre in NOMBRES.items():
            celdas = []
            for s in sis:
                x = r.get((s, esc, m))
                if not x:
                    celdas.append("—")
                    continue
                media, sd = float(x["media"]), float(x["desv"])
                c = f"{fmt(media)} ± {fmt(sd)}"
                if m in ("latencia_ms", "latencia_desde_anuncio_ms"):
                    c += f" (med. {fmt(float(x['mediana']))}, p95 {fmt(float(x['p95']))})"
                c += f" [n={x['n']}]"
                celdas.append(c)
            o.append(f"| {nombre} | " + " | ".join(celdas) + " |")
        o.append("")
    if etapas:
        o.append("## Etapas de la latencia (mediana; entre corchetes, mínimo y máximo), en ms\n")
        for esc in ("igual", "lleno"):
            o.append(f"### Escenario «{esc}»\n")
            o.append("| Etapa | " + " | ".join(sis) + " |")
            o.append("|---|" + "---|" * len(sis))
            for m, nombre in ETAPAS.items():
                celdas = []
                for s in sis:
                    xs = [float(c[m]) for c in corridas
                          if c["sistema"] == s and c["escenario"] == esc and c.get(m) not in ("", None)]
                    xs = [x for x in xs if x == x]
                    if not xs:
                        celdas.append("—")
                        continue
                    xs.sort()
                    med = xs[len(xs) // 2] if len(xs) % 2 else (xs[len(xs) // 2 - 1] + xs[len(xs) // 2]) / 2
                    celdas.append(f"{fmt(med)} [{fmt(xs[0])}–{fmt(xs[-1])}]")
                o.append(f"| {nombre} | " + " | ".join(celdas) + " |")
            o.append("")
    hallazgos = d / "hallazgos.md"
    if hallazgos.exists():
        o.append(hallazgos.read_text().rstrip() + "\n")
    o.append("## Cuántas repeticiones harían falta\n")
    o.append("Para un intervalo de confianza del 95 % con un margen de ±5 % de la media: "
             "n = ⌈(1,96 · CV / 0,05)²⌉, con el coeficiente de variación (CV) del piloto. Si el CV es "
             "muy chico, alcanza con las 5 del piloto. Solo cuentan las métricas que se comparan; "
             "las etapas de la latencia son informativas. La espera desde que vuelve la llamada que "
             "mina tiene una media cerca de 0 (puede ser negativa), así que su CV no dice nada.\n")
    o.append("| Sistema | Escenario | Métrica | CV | Repeticiones | ¿Cuenta? |")
    o.append("|---|---|---|---|---|---|")
    peor = 0
    peor_m = ""
    sin_latencia = 0
    for x in resumen:
        m = x["metrica"]
        if m == "n_incluidas":
            continue
        cuenta = m in NOMBRES
        n = int(x["reps_necesarias"])
        if cuenta and n > peor:
            peor, peor_m = n, f"{NOMBRES[m]} ({x['sistema']}, «{x['escenario']}»)"
        if cuenta and m not in ("latencia_ms", "latencia_desde_anuncio_ms"):
            sin_latencia = max(sin_latencia, n)
        nombre = NOMBRES.get(m) or ETAPAS.get(m) or m
        reps_c = "—" if m == "espera_anuncio_ms" else str(n)
        o.append(f"| {x['sistema']} | {x['escenario']} | {nombre} | {float(x['cv']):.3f} | {reps_c} | "
                 f"{'sí' if cuenta else 'no (etapa)'} |")
    o.append("")
    o.append(f"En este ensayo, de las métricas que se comparan, la más variable es la {peor_m}: pide "
             f"{peor} repeticiones. Sin contar la latencia, ninguna pide más de {sin_latencia}.\n")
    o.append("**Para la tesis quedan fijadas 40 repeticiones por combinación de sistema y escenario: "
             "3 × 2 × 40 = 240 corridas, en una sola sesión y en orden aleatorio, con la máquina sin "
             "otra carga** (`piloto.py` sin `--reps`, en una carpeta nueva). La validación separada por "
             "etapas en «lleno» no se usa para comparar, por lo que explica la sección de método, así "
             "que su CV no cuenta para este número.\n")
    reps = plan.get("reps") or max((int(p[2]) for p in plan["plan"]), default=0)
    if reps < 40:
        o.append(f"Este informe es de un ensayo con {reps} repeticiones por combinación, no de las 240 "
                 "corridas de la tesis.\n")
    if fallos:
        o.append("## Corridas que fallaron\n")
        o.extend(f"- `{f}`" for f in fallos)
        o.append("")
    o.append("## Datos\n")
    o.append("- `corridas.csv`: una fila por corrida, con todas las métricas.")
    o.append("- `resumen.csv`: media, desviación, CV, mediana, p95, mínimo, máximo y repeticiones "
             "necesarias por sistema, escenario y métrica.")
    o.append("- `plan.json`: la semilla y el orden de las corridas.")
    (d / "informe.md").write_text("\n".join(o) + "\n")
    print(d / "informe.md")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
