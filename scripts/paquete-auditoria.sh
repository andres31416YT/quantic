#!/usr/bin/env bash
# Arma en local el paquete para el equipo auditor, en target/auditoria/quantic-<commit>/:
#
#   fuentes/           reproducible: dos corridas sobre el mismo commit dan los mismos bytes
#     quantic-<commit>.tar   `git archive` del commit
#     Cargo.lock, cargo-metadata.json, crates.tsv (cada crate con su versión y su hash)
#     arbol-git.txt          commit y hash del árbol git
#     SHA256SUMS, SHA3-384SUMS
#   registros/         salida de check.sh y verificar-generadores.sh; cambia en cada corrida
#   sbom-cyclonedx/    con `cargo cyclonedx`; lleva fecha, así que tampoco es reproducible
#   MANIFIESTO.md      fecha, commit, toolchain y cómo verificar los hashes
#   SHA256SUMS, SHA3-384SUMS   de todo lo anterior
#
# No sube nada, no crea etiquetas ni releases y no usa la red, salvo cargo si falta alguna crate.
# Se niega a correr si el árbol tiene cambios sin confirmar o si el commit lleva algo que parezca
# un secreto. Las rutas de la máquina se borran de los metadatos y de los registros.
#
# Uso: bash scripts/paquete-auditoria.sh <commit> [--sin-pruebas] [--sin-sbom]
#   --sin-pruebas   no corre check.sh ni los generadores (el CI ya los corre aparte). Es una
#                   comprobación rápida, no el paquete para entregar: sin `cargo cyclonedx` avisa
#                   y sigue sin SBOM. El manifiesto lo dice.
#   --sin-sbom      arma el paquete completo sin SBOM, a propósito. Sin esta opción, el paquete
#                   completo se niega a armarse si falta `cargo cyclonedx`.
set -euo pipefail
export LC_ALL=C

error() { echo "error: $*" >&2; exit 1; }

commit_pedido=""
pruebas=si
sin_sbom=no
for a in "$@"; do
  case "$a" in
    --sin-pruebas) pruebas=no ;;
    --sin-sbom) sin_sbom=si ;;
    -*) error "opción desconocida: $a" ;;
    *) [ -z "$commit_pedido" ] || error "sobra un argumento: $a"; commit_pedido=$a ;;
  esac
done
[ -n "$commit_pedido" ] || error "uso: bash scripts/paquete-auditoria.sh <commit> [--sin-pruebas] [--sin-sbom]"

cd "$(git rev-parse --show-toplevel)"
raiz=$PWD

# El SBOM se decide antes de nada: el paquete completo tarda minutos.
hay_cyclonedx=no
cargo cyclonedx --version > /dev/null 2>&1 && hay_cyclonedx=si
if [ "$hay_cyclonedx" = no ] && [ "$sin_sbom" = no ]; then
  [ "$pruebas" = no ] || error "falta \`cargo cyclonedx\` y sin él no hay SBOM.
  Instálelo (cargo install cargo-cyclonedx --version 0.5.10 --locked) o, si de verdad quiere el
  paquete sin SBOM, pase --sin-sbom."
  echo "aviso: falta \`cargo cyclonedx\`: este paquete de comprobación sale sin SBOM" >&2
fi
[ -z "$(git status --porcelain)" ] \
  || error "el árbol tiene cambios sin confirmar: confírmelos o apártelos antes de armar el paquete"
commit=$(git rev-parse --verify --quiet --end-of-options "$commit_pedido^{commit}") \
  || error "no existe el commit $commit_pedido"
arbol=$(git rev-parse "$commit^{tree}")
corto=${commit:0:12}

# Nada de target/ ni de secretos, tampoco si alguien los confirmó por error.
prohibidos=$(git ls-tree -r --name-only "$commit" \
  | grep -E '(^|/)(target/|\.env$|\.env\.[^/]*$|id_(rsa|ed25519|ecdsa)$|[^/]*\.(pem|key|p12|pfx|cookie)$)' \
  | grep -vE '\.env\.(example|ejemplo)$' || true)
[ -z "$prohibidos" ] || error "el commit lleva archivos que no pueden ir en el paquete:
$prohibidos"
llaves=$(git grep -lIE -e '-----BEGIN ([A-Z0-9]+ )*PRIVATE KEY-----' "$commit" -- || true)
[ -z "$llaves" ] || error "el commit lleva una llave privada:
$llaves"

mkdir -p "$raiz/target/auditoria"
final=$raiz/target/auditoria/quantic-$corto
tmp=$(mktemp -d "$raiz/target/auditoria/.armando-XXXXXX")
copia=$tmp/copia
limpiar() {
  git -C "$raiz" worktree remove --force "$copia" 2>/dev/null || true
  rm -rf "$tmp"
}
trap limpiar EXIT
paquete=$tmp/paquete
mkdir -p "$paquete/fuentes"

# Sin la configuración de quien lo corre: `core.autocrlf` o `tar.umask` cambiarían los bytes.
git_limpio() {
  GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null git -c core.autocrlf=false \
    -c core.eol=lf -c core.hooksPath=/dev/null -c tar.umask=0022 "$@"
}

# Copia limpia del commit: todo se calcula ahí, no en el árbol de trabajo.
git_limpio worktree add -q --detach "$copia" "$commit"

sin_rutas() { # reemplaza en $1 las rutas de esta máquina
  python3 -I - "$1" "$copia" "${CARGO_HOME:-$HOME/.cargo}" "$HOME" <<'PY'
import sys
archivo, copia, cargo, casa = sys.argv[1:]
with open(archivo, encoding="utf-8", errors="replace") as f:
    t = f.read()
for ruta, nombre in ((copia, "/quantic"), (cargo, "/cargo"), (casa, "/home")):
    if len(ruta) > 1:
        t = t.replace(ruta, nombre)
with open(archivo, "w", encoding="utf-8", newline="\n") as f:
    f.write(t)
PY
}

sumas() { # SHA256SUMS y SHA3-384SUMS de todo lo que hay en $1, en orden
  python3 -I - "$1" <<'PY'
import hashlib, os, sys
raiz = sys.argv[1]
rutas = sorted(
    os.path.relpath(os.path.join(d, f), raiz).replace(os.sep, "/")
    for d, _, fs in os.walk(raiz) for f in fs
)
rutas = [r for r in rutas if r not in ("SHA256SUMS", "SHA3-384SUMS")]
for archivo, algoritmo in (("SHA256SUMS", "sha256"), ("SHA3-384SUMS", "sha3_384")):
    with open(os.path.join(raiz, archivo), "w", encoding="utf-8", newline="\n") as out:
        for r in rutas:
            h = hashlib.new(algoritmo)
            with open(os.path.join(raiz, r), "rb") as f:
                for trozo in iter(lambda: f.read(1 << 20), b""):
                    h.update(trozo)
            out.write(f"{h.hexdigest()}  {r}\n")
PY
}

echo "== fuentes de $commit"
git_limpio archive --format=tar --prefix="quantic-$corto/" \
  -o "$paquete/fuentes/quantic-$corto.tar" "$commit"
cp "$copia/Cargo.lock" "$paquete/fuentes/Cargo.lock"
chmod 644 "$paquete/fuentes/Cargo.lock"
printf 'commit %s\narbol %s\n' "$commit" "$arbol" > "$paquete/fuentes/arbol-git.txt"
(cd "$copia" && cargo metadata --locked --format-version 1) > "$paquete/fuentes/cargo-metadata.json"
sin_rutas "$paquete/fuentes/cargo-metadata.json"
python3 -I - "$copia/Cargo.lock" > "$paquete/fuentes/crates.tsv" <<'PY'
import re, sys
print("crate\tversion\torigen\tsha256")
with open(sys.argv[1], encoding="utf-8") as f:
    bloques = f.read().split("[[package]]")[1:]
for b in bloques:
    c = dict(re.findall(r'^(name|version|source|checksum) = "(.*)"$', b, re.M))
    print(c["name"], c["version"], c.get("source", "workspace"), c.get("checksum", "-"), sep="\t")
PY
sumas "$paquete/fuentes"

if [ "$sin_sbom" = si ]; then
  motivo="se pidió \`--sin-sbom\`"
else
  motivo="\`cargo cyclonedx\` no está instalado"
fi
sbom="**No se generó:** $motivo. La lista de crates con versión y hash está en \`fuentes/crates.tsv\`."
if [ "$hay_cyclonedx" = si ] && [ "$sin_sbom" = no ]; then
  echo "== SBOM CycloneDX"
  (cd "$copia" && cargo cyclonedx --format json -q)
  mkdir "$paquete/sbom-cyclonedx"
  while IFS= read -r f; do
    cp "$copia/$f" "$paquete/sbom-cyclonedx/"
    sin_rutas "$paquete/sbom-cyclonedx/$(basename "$f")"
  done < <(cd "$copia" && find . -name '*.cdx.json' -not -path './target/*' | sort)
  [ -n "$(ls "$paquete/sbom-cyclonedx")" ] || error "cargo cyclonedx no generó ningún archivo"
  sbom="En \`sbom-cyclonedx/\`, un archivo por crate. Lleva fecha: cambia en cada corrida."
fi

registros="No incluidos: el paquete se armó con \`--sin-pruebas\`."
if [ "$pruebas" = si ]; then
  mkdir "$paquete/registros"
  for s in check verificar-generadores; do
    echo "== scripts/$s.sh (puede tardar)"
    r=$paquete/registros/$s.log
    rc=0
    # Con su propia carpeta de compilación: nada de lo que haya en el target/ de quien lo corre.
    (cd "$copia" && env -u CARGO_TARGET_DIR -u QUANTICD bash "scripts/$s.sh") > "$r" 2>&1 || rc=$?
    sin_rutas "$r"
    if [ "$rc" != 0 ]; then
      fallo=$raiz/target/auditoria/fallo-$corto-$s.log
      cp "$r" "$fallo"
      tail -n 20 "$r" >&2
      error "scripts/$s.sh falló ($rc) sobre $corto; no se arma el paquete. Registro: $fallo"
    fi
  done
  registros="En \`registros/\`: \`check.sh\` y \`verificar-generadores.sh\` sobre este commit, los dos sin fallos."
fi

toolchain=$(cd "$copia" && rustc --version)
suma_fuentes=$(sha256sum < "$paquete/fuentes/SHA256SUMS" | cut -d' ' -f1)
cat > "$paquete/MANIFIESTO.md" <<MD
# Paquete de auditoría de Quantic

- **Fecha:** $(date -u +%Y-%m-%dT%H:%M:%SZ)
- **Commit:** \`$commit\`
- **Árbol git:** \`$arbol\`
- **Toolchain:** $toolchain
- **SHA-256 de \`fuentes/SHA256SUMS\`:** \`$suma_fuentes\`
- **Registros de pruebas:** $registros
- **SBOM:** $sbom

Empiece por \`docs/auditoria/README.md\`, dentro de \`fuentes/quantic-$corto.tar\`.

## Verificar los hashes

Desde esta carpeta:

\`\`\`sh
sha256sum -c SHA256SUMS
python3 -c 'import hashlib,sys
for l in open("SHA3-384SUMS"):
    h, r = l.rstrip("\n").split("  ", 1)
    ok = hashlib.sha3_384(open(r, "rb").read()).hexdigest() == h
    print(r, "OK" if ok else "FALLA"); ok or sys.exit(1)'
\`\`\`

## Comprobar que las fuentes son las del repositorio

En un clon de Quantic que tenga el commit:

\`\`\`sh
git rev-parse $commit^{tree}                  # el árbol de arriba
bash scripts/paquete-auditoria.sh $corto --sin-pruebas
\`\`\`

El \`fuentes/SHA256SUMS\` que sale tiene que ser idéntico a este. Lo que cambia entre corridas (fecha,
registros y SBOM) está fuera de \`fuentes/\`.
MD
sumas "$paquete"

rm -rf "$final"
mv "$paquete" "$final"
echo "Paquete: $final"
echo "SHA-256 de fuentes/SHA256SUMS: $suma_fuentes"
