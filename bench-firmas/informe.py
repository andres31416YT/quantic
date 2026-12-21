"""Escribe INFORME.md a partir de resultados/firmas.csv y resultados/entorno.txt. Ninguna cifra
del informe se escribe a mano: todas salen de esos dos archivos.

Uso: python3 bench-firmas/informe.py   (lo llama medir.sh al terminar)
"""
import csv
import os

os.chdir(os.path.dirname(os.path.abspath(__file__)))
filas = list(csv.DictReader(open("resultados/firmas.csv", encoding="utf-8")))
algs, d = [], {}
for r in filas:
    a = r["algoritmo"]
    if a not in d:
        algs.append(a)
        d[a] = {"fila": r}
    d[a][r["operacion"]] = r


def med(a, op):
    return float(d[a][op]["mediana_us"])


def fmt(v):
    s = f"{v:,.1f}" if v < 1000 else f"{v / 1000:,.2f} ms"
    return s.replace(",", " ").replace(".", ",")


def dec(v, n=1):
    return f"{v:.{n}f}".replace(".", ",")


def celda(r):
    return f"{fmt(float(r['mediana_us']))} ({fmt(float(r['q1_us']))}–{fmt(float(r['q3_us']))})"


def buscar(prefijo):
    return next(a for a in algs if a.startswith(prefijo))


tam = "| Algoritmo | Nivel | Llave pública | Llave privada | Firma |\n|---|---|---:|---:|---:|\n"
tim = "| Algoritmo | Generar | Firmar | Verificar |\n|---|---:|---:|---:|\n"
for a in algs:
    r = d[a]["fila"]
    tam += f"| {a} | {r['nivel']} | {r['llave_publica_B']} | {r['llave_privada_B']} | {r['firma_B']} |\n"
    tim += f"| {a} | {celda(d[a]['generar'])} | {celda(d[a]['firmar'])} | {celda(d[a]['verificar'])} |\n"

sch, mld, fal = buscar("Schnorr"), buscar("ML-DSA-87"), buscar("Falcon-512")
hib = buscar("Híbrida Schnorr + ML-DSA-87 (la del nodo)")
doble = [a for a in algs if "verificación doble" in a]
rapido = min(algs, key=lambda a: med(a, "verificar"))
slh = [a for a in algs if a.startswith("SLH-DSA") and a.split("-")[-1].endswith("s")]
firma_slh = [med(a, "firmar") / 1e6 for a in slh]
fb = lambda a: int(d[a]["fila"]["firma_B"])
lectura = [
    f"- **Verificar**, lo que hace cada nodo con cada firma: el más rápido es {rapido}. "
    f"ML-DSA-87 tarda {dec(med(mld, 'verificar') / med(sch, 'verificar'), 1)} veces lo que Schnorr, y la "
    f"híbrida del nodo {dec(med(hib, 'verificar') / med(sch, 'verificar'), 1)} veces"
    + (
        f"; con la verificación doble del binario de producción, "
        f"{dec(med(doble[0], 'verificar') / med(sch, 'verificar'), 1)} veces."
        if doble
        else "."
    ),
    f"- **Tamaño:** la firma híbrida mide {fb(hib) / fb(sch):.0f} veces una de Schnorr y "
    f"{dec(fb(hib) / fb(fal), 1)} veces una de Falcon-512.",
    f"- **SLH-DSA, variantes «s»:** firmar tarda de {dec(min(firma_slh), 2)} a {dec(max(firma_slh), 2)} s. "
    "Sirve para firmas raras (checkpoints, recuperación), no para cada gasto.",
]
muestras = filas[0]["muestras"]
plantilla = open("informe.plantilla.md", encoding="utf-8").read()
salida = (
    plantilla.replace("@ENTORNO@", open("resultados/entorno.txt", encoding="utf-8").read().strip())
    .replace("@TAMANOS@", tam.rstrip())
    .replace("@TIEMPOS@", tim.rstrip())
    .replace("@LECTURA@", "\n".join(lectura))
    .replace("@MUESTRAS@", muestras)
)
assert "@" not in salida.replace("@andres", ""), "queda un marcador sin reemplazar"
open("INFORME.md", "w", encoding="utf-8").write(salida)
print("escrito INFORME.md")
