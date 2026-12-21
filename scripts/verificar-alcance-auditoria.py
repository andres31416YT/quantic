#!/usr/bin/env python3
"""Comprueba que docs/audit-scope.md y docs/auditoria/ siguen describiendo el código que hay.

Falla (código 1, con todos los problemas en stderr) si:
  * un archivo, carpeta o prueba citado en el documento, o en docs/auditoria/*.md (lista de
    verificación y autorrevisión), no existe;
  * hay un vector en spec/vectors/*.json o un objetivo en fuzz/fuzz_targets/*.rs que el documento
    no menciona;
  * una crate en alcance (tabla del § 1.1) tiene un archivo en src/ que el documento no menciona;
  * el número de etiquetas del documento no es el de `tags::ALL`;
  * una crate en alcance no tiene `#![forbid(unsafe_code)]`.

Cómo se resuelve una cita (texto entre comillas invertidas, enlace de Markdown o ruta en un
bloque de código):
  * en una fila de tabla que empieza por una crate (`quantic-x`), un nombre sin carpeta es de
    esa crate: src/ o tests/;
  * lo demás es una ruta desde la raíz, o el final de una única ruta del repositorio. Si hay
    varias, la cita es ambigua y falla: hay que escribir la ruta completa;
  * `archivo.rs::nombre` exige además que el archivo defina `fn nombre`.

Solo lee, sin red, solo biblioteca estándar.

Uso: python3 scripts/verificar-alcance-auditoria.py [--raiz CARPETA] [--documento ARCHIVO]
"""
import argparse
import os
import re
import sys

RAIZ = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DOCUMENTO = "docs/audit-scope.md"
CARPETA = "docs/auditoria/"  # aquí solo se comprueban las citas y los enlaces
ETIQUETAS = "crates/quantic-crypto/src/hash.rs"
OMITIR = {".git", "target", "node_modules", "__pycache__", ".venv", "dist"}
RUTA = r"[\w.-]+(?:/[\w.-]+)*\.(?:rs|py|json|md|sh|toml|lock|yml|mjs)"
CITA = re.compile(rf"({RUTA})(?:::(\w+))?|([\w.-]+(?:/[\w.-]+)*/)")
CRATE = re.compile(r"\|\s*`(quantic-[\w-]+)`\s*\|")


def leer(ruta):
    with open(ruta, encoding="utf-8") as f:
        return f.read()


def sin_comentarios(codigo):
    """Quita los comentarios de Rust (`//` y `/* */`), para no contar lo que está comentado."""
    return re.sub(r"//[^\n]*|/\*.*?\*/", "", codigo, flags=re.S)


class Repositorio:
    def __init__(self, raiz):
        self.raiz = raiz
        self.rutas = []  # archivos, y carpetas terminadas en "/"
        for base, carpetas, archivos in os.walk(raiz):
            carpetas[:] = [c for c in carpetas if c not in OMITIR]
            rel = os.path.relpath(base, raiz).replace(os.sep, "/")
            pre = "" if rel == "." else rel + "/"
            self.rutas += [pre + a for a in archivos] + [pre + c + "/" for c in carpetas]
        self.conjunto = set(self.rutas)

    def leer(self, rel):
        return leer(os.path.join(self.raiz, rel))

    def en(self, carpeta, extension):
        """Archivos directamente en `carpeta` con esa extensión."""
        return sorted(
            r for r in self.rutas
            if r.startswith(carpeta) and "/" not in r[len(carpeta):] and r.endswith(extension)
        )

    def resolver(self, cita, crate=None):
        """(ruta, None) o (None, motivo)."""
        if crate:
            for sub in ("src", "tests"):
                r = f"crates/{crate}/{sub}/{cita}"
                if r in self.conjunto:
                    return r, None
            if "/" not in cita.rstrip("/"):
                return None, f"no existe en crates/{crate}/src ni en crates/{crate}/tests"
        if cita in self.conjunto:
            return cita, None
        fin = [r for r in self.rutas if r.endswith("/" + cita)]
        if len(fin) == 1:
            return fin[0], None
        return None, "no existe" if not fin else f"ambiguo ({len(fin)} rutas): poner la completa"


def citas(doc):
    """(línea, cita, función o None, crate de la fila o None) de cada archivo citado."""
    en_bloque = False
    for n, linea in enumerate(doc.splitlines(), 1):
        if linea.lstrip().startswith("```"):
            en_bloque = not en_bloque
            continue
        if en_bloque:
            for m in re.finditer(rf"(?<![\w./$-]){RUTA}(?![\w/])", linea):
                yield n, m.group(0), None, None
            continue
        fila = CRATE.match(linea)
        for t in re.findall(r"`([^`]+)`", linea):
            m = CITA.fullmatch(t)
            if m:
                yield n, m.group(1) or m.group(3), m.group(2), fila and fila.group(1)


def enlaces(doc):
    """(línea, destino) de cada enlace de Markdown a un archivo del repositorio."""
    for n, linea in enumerate(doc.splitlines(), 1):
        for destino in re.findall(r"\]\(([^)\s]+)\)", linea):
            destino = destino.split("#")[0]
            if destino and "://" not in destino:
                yield n, destino


def crates_en_alcance(doc):
    m = re.search(r"^### 1\.1 .*?(?=^##)", doc, re.S | re.M)
    return CRATE.findall(m.group(0)) if m else []


def contar_etiquetas(codigo):
    m = re.search(r"pub const ALL: &\[&str\] = &\[(.*?)\];", sin_comentarios(codigo), re.S)
    return len([e for e in m.group(1).split(",") if e.strip()]) if m else None


def verificar_citas(repo, doc, origen):
    """(problemas, rutas citadas) de un documento que está en `origen`."""
    problemas = []
    mencionados = set()
    for n, cita, funcion, crate in citas(doc):
        ruta, motivo = repo.resolver(cita, crate)
        if motivo:
            problemas.append(f"línea {n}: `{cita}` {motivo}")
            continue
        mencionados.add(ruta)
        if funcion and not re.search(rf"\bfn {funcion}\b", sin_comentarios(repo.leer(ruta))):
            problemas.append(f"línea {n}: `{cita}` no define la prueba o función `{funcion}`")
    for n, destino in enlaces(doc):
        ruta = os.path.normpath(os.path.join(os.path.dirname(origen), destino))
        ruta = ruta.replace(os.sep, "/")
        if ruta not in repo.conjunto and ruta + "/" not in repo.conjunto:
            problemas.append(f"línea {n}: el enlace a {destino} no existe")
    return problemas, mencionados


def verificar(raiz, documento=None):
    """Lista de problemas; vacía si el documento está al día."""
    repo = Repositorio(raiz)
    doc = leer(documento) if documento else repo.leer(DOCUMENTO)
    problemas, mencionados = verificar_citas(repo, doc, DOCUMENTO)
    for ruta in repo.en(CARPETA, ".md"):
        problemas += [f"{ruta}: {x}" for x in verificar_citas(repo, repo.leer(ruta), ruta)[0]]

    for r in repo.en("spec/vectors/", ".json"):
        if r not in mencionados:
            problemas.append(f"vector sin mencionar: {r}")
    simples = set(re.findall(r"`([^`\n]+)`", doc))
    for r in repo.en("fuzz/fuzz_targets/", ".rs"):
        if r not in mencionados and os.path.basename(r)[:-3] not in simples:
            problemas.append(f"objetivo de fuzzing sin mencionar: {r}")

    hay = contar_etiquetas(repo.leer(ETIQUETAS)) if ETIQUETAS in repo.conjunto else None
    dichos = [int(x) for x in re.findall(r"\b(\d+) etiquetas\b", doc)]
    if hay is None:
        problemas.append(f"no se encontró `tags::ALL` en {ETIQUETAS}")
    elif not dichos:
        problemas.append("el documento no dice cuántas etiquetas hay («N etiquetas»)")
    for x in dichos:
        if hay is not None and x != hay:
            problemas.append(f"el documento dice {x} etiquetas y `tags::ALL` tiene {hay}")

    crates = crates_en_alcance(doc)
    if not crates:
        problemas.append("no se encontró ninguna crate en alcance en la tabla del § 1.1")
    for c in crates:
        src = f"crates/{c}/src/"
        if src + "lib.rs" not in repo.conjunto:
            problemas.append(f"la crate en alcance {c} no tiene {src}lib.rs")
            continue
        for r in (src + "lib.rs", src + "main.rs"):
            if r in repo.conjunto and not re.search(
                r"^#!\[forbid\(unsafe_code\)\]", sin_comentarios(repo.leer(r)), re.M
            ):
                problemas.append(f"crate en alcance sin #![forbid(unsafe_code)]: {r}")
        for r in repo.en(src, ".rs"):
            if r not in mencionados:
                problemas.append(f"archivo de una crate en alcance sin mencionar: {r}")
    return problemas


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--raiz", default=RAIZ, help="raíz del repositorio")
    p.add_argument("--documento", help=f"documento a comprobar (por defecto {DOCUMENTO})")
    a = p.parse_args()
    problemas = verificar(a.raiz, a.documento)
    for x in problemas:
        print(f"ERROR: {x}", file=sys.stderr)
    if problemas:
        print(f"{a.documento or DOCUMENTO}: {len(problemas)} problemas", file=sys.stderr)
        return 1
    print(f"ok: {a.documento or DOCUMENTO} y {CARPETA} coinciden con el código")
    return 0


if __name__ == "__main__":
    sys.exit(main())
