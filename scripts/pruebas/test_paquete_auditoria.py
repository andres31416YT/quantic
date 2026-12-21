"""Pruebas de scripts/paquete-auditoria.sh sobre un repositorio git inventado, en una carpeta temporal,
con una crate sin dependencias (no usa la red).

Uso: python3 -m unittest discover -s scripts/pruebas -v
"""
import hashlib
import json
import os
import subprocess
import tarfile
import tempfile
import unittest

RAIZ = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SCRIPT = os.path.join(RAIZ, "scripts", "paquete-auditoria.sh")

GIT = ["git", "-c", "user.name=PRUEBA-NO-USAR", "-c", "user.email=prueba@example.invalid",
       "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"]


def leer(ruta, modo="r"):
    with open(ruta, modo, **({} if "b" in modo else {"encoding": "utf-8"})) as f:
        return f.read()


class Paquete(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.repo = os.path.join(d.name, "repo")
        for ruta, texto in {
            ".gitignore": "/target\n",
            "Cargo.toml": '[package]\nname = "prueba"\nversion = "0.1.0"\nedition = "2021"\n',
            "Cargo.lock": 'version = 4\n\n[[package]]\nname = "prueba"\nversion = "0.1.0"\n',
            "src/lib.rs": "//! Prueba.\n",
            "scripts/check.sh": 'echo "check en $PWD"\n',
            "scripts/verificar-generadores.sh": "echo generadores\n",
        }.items():
            self.escribir(ruta, texto)
        self.git("init", "-q")
        self.confirmar()

    def escribir(self, ruta, texto):
        r = os.path.join(self.repo, ruta)
        os.makedirs(os.path.dirname(r), exist_ok=True)
        with open(r, "w", encoding="utf-8") as f:
            f.write(texto)

    def git(self, *args):
        return subprocess.run(
            [*GIT, *args], cwd=self.repo, check=True, capture_output=True, text=True
        ).stdout.strip()

    def confirmar(self):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "prueba")
        return self.git("rev-parse", "HEAD")

    def correr(self, *args, **entorno):
        return subprocess.run(
            ["bash", SCRIPT, *args], cwd=self.repo, capture_output=True, text=True,
            encoding="utf-8", env={**os.environ, **entorno},
        )

    def armar(self, *args, **entorno):
        r = self.correr(*args, **entorno)
        self.assertEqual(r.returncode, 0, r.stderr)
        return self.carpeta(self.git("rev-parse", args[0]))

    def carpeta(self, commit):
        return os.path.join(self.repo, "target", "auditoria", f"quantic-{commit[:12]}")

    def rechaza(self, motivo, *args):
        r = self.correr(*args)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(motivo, r.stderr)
        base = os.path.join(self.repo, "target", "auditoria")
        hay = os.listdir(base) if os.path.isdir(base) else []
        self.assertEqual([x for x in hay if not x.startswith("fallo-")], [])

    def comprobar_sumas(self, carpeta):
        """Los dos archivos de hashes nombran todos los demás y todos cuadran."""
        hay = {
            os.path.relpath(os.path.join(d, f), carpeta).replace(os.sep, "/")
            for d, _, fs in os.walk(carpeta) for f in fs
        } - {"SHA256SUMS", "SHA3-384SUMS"}
        for archivo, h in (("SHA256SUMS", hashlib.sha256), ("SHA3-384SUMS", hashlib.sha3_384)):
            lineas = [x.split("  ", 1) for x in leer(os.path.join(carpeta, archivo)).splitlines()]
            self.assertEqual({r for _, r in lineas}, hay, archivo)
            for suma, ruta in lineas:
                self.assertEqual(h(leer(os.path.join(carpeta, ruta), "rb")).hexdigest(), suma, ruta)

    def test_rechaza_un_arbol_sucio(self):
        self.escribir("nuevo.txt", "sin seguir")
        self.rechaza("cambios sin confirmar", "HEAD", "--sin-pruebas")
        os.remove(os.path.join(self.repo, "nuevo.txt"))
        self.escribir("src/lib.rs", "//! Cambiado.\n")
        self.rechaza("cambios sin confirmar", "HEAD", "--sin-pruebas")
        self.git("add", "-A")
        self.rechaza("cambios sin confirmar", "HEAD", "--sin-pruebas")

    def test_rechaza_argumentos_malos(self):
        self.rechaza("uso:")
        self.rechaza("no existe el commit", "noexiste", "--sin-pruebas")
        self.rechaza("opción desconocida", "HEAD", "--subir")
        self.rechaza("sobra un argumento", "HEAD", "HEAD")

    def test_rechaza_secretos_y_target_confirmados(self):
        for ruta, texto, motivo in (
            (".env", "CLAVE=PRUEBA-NO-USAR", ".env"),
            ("llaves/nodo.pem", "PRUEBA-NO-USAR", "nodo.pem"),
            ("sub/target/x", "PRUEBA-NO-USAR", "sub/target/x"),
            # Partida en dos para que este archivo no parezca llevar una llave.
            ("notas.txt", "-----BEGIN " + "PRIVATE KEY-----\nPRUEBA-NO-USAR\n", "notas.txt"),
        ):
            with self.subTest(ruta):
                self.escribir(ruta, texto)
                self.confirmar()
                self.rechaza(motivo, "HEAD", "--sin-pruebas")
                self.git("rm", "-q", "-r", ruta)
                self.git("commit", "-q", "-m", "fuera")

    def test_dos_corridas_dan_las_mismas_fuentes(self):
        c = self.git("rev-parse", "HEAD")
        def fuentes(p):
            f = os.path.join(p, "fuentes")
            return {n: leer(os.path.join(f, n), "rb") for n in os.listdir(f)}

        a = fuentes(self.armar("HEAD", "--sin-pruebas"))
        self.assertEqual(
            set(a),
            {f"quantic-{c[:12]}.tar", "Cargo.lock", "cargo-metadata.json", "crates.tsv",
             "arbol-git.txt", "SHA256SUMS", "SHA3-384SUMS"},
        )
        # Aunque cambien la punta, la hora y la configuración de git de quien lo corre.
        self.escribir("otro.txt", "otro")
        self.confirmar()
        conf = os.path.join(os.path.dirname(self.repo), "gitconfig")
        with open(conf, "w", encoding="utf-8") as f:
            f.write("[core]\n\tautocrlf = true\n[tar]\n\tumask = 0077\n")
        b = fuentes(self.armar(c, "--sin-pruebas", GIT_CONFIG_GLOBAL=conf))
        self.assertEqual(a, b)

    def test_el_paquete_lleva_el_commit_pedido(self):
        viejo = self.git("rev-parse", "HEAD")
        self.escribir("src/lib.rs", "//! Posterior.\n")
        self.confirmar()
        p = self.armar(viejo, "--sin-pruebas")
        with tarfile.open(os.path.join(p, "fuentes", f"quantic-{viejo[:12]}.tar")) as t:
            pre = f"quantic-{viejo[:12]}/"
            nombres = {m.name[len(pre):] for m in t.getmembers() if m.isfile()}
            self.assertEqual(t.extractfile(pre + "src/lib.rs").read(), b"//! Prueba.\n")
        self.assertEqual(nombres, set(self.git("ls-tree", "-r", "--name-only", viejo).split("\n")))
        arbol = self.git("rev-parse", f"{viejo}^{{tree}}")
        self.assertEqual(
            leer(os.path.join(p, "fuentes", "arbol-git.txt")), f"commit {viejo}\narbol {arbol}\n"
        )
        m = leer(os.path.join(p, "MANIFIESTO.md"))
        for x in (viejo, arbol, "rustc ", "--sin-pruebas"):
            self.assertIn(x, m)

    def test_los_hashes_cuadran_y_no_hay_rutas_de_la_maquina(self):
        p = self.armar("HEAD", "--sin-sbom")
        self.assertEqual(
            sorted(os.listdir(os.path.join(p, "registros"))),
            ["check.log", "verificar-generadores.log"],
        )
        self.assertEqual(leer(os.path.join(p, "registros", "check.log")), "check en /quantic\n")
        self.comprobar_sumas(p)
        self.comprobar_sumas(os.path.join(p, "fuentes"))
        json.loads(leer(os.path.join(p, "fuentes", "cargo-metadata.json")))
        for d, _, fs in os.walk(p):
            for f in fs:
                self.assertNotIn(self.repo.encode(), leer(os.path.join(d, f), "rb"), f)
        # Lo que dice el manifiesto también cuadra con la herramienta del sistema.
        subprocess.run(["sha256sum", "--quiet", "-c", "SHA256SUMS"], cwd=p, check=True)

    def test_si_fallan_las_pruebas_no_hay_paquete(self):
        self.escribir("scripts/check.sh", "echo roto\nexit 3\n")
        c = self.confirmar()
        self.rechaza("scripts/check.sh falló (3)", "HEAD", "--sin-sbom")
        r = os.path.join(self.repo, "target", "auditoria", f"fallo-{c[:12]}-check.log")
        self.assertEqual(leer(r), "roto\n")

    def cyclonedx_falso(self, cuerpo):
        d = os.path.join(os.path.dirname(self.repo), "bin")
        os.makedirs(d, exist_ok=True)
        r = os.path.join(d, "cargo-cyclonedx")
        with open(r, "w", encoding="utf-8") as f:
            f.write('#!/bin/sh\n[ "$2" = --version ] && exit 0\n' + cuerpo)
        os.chmod(r, 0o755)
        return d + os.pathsep + os.environ["PATH"]

    def test_sbom_si_hay_cyclonedx(self):
        camino = self.cyclonedx_falso('printf "%s" "$PWD" > prueba.cdx.json\n')
        p = self.armar("HEAD", "--sin-pruebas", PATH=camino)
        self.assertEqual(leer(os.path.join(p, "sbom-cyclonedx", "prueba.cdx.json")), "/quantic")
        self.comprobar_sumas(p)
        # Si no escribe nada, es un error y no un SBOM vacío.
        camino = self.cyclonedx_falso("exit 0\n")
        r = self.correr("HEAD", "--sin-pruebas", PATH=camino)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("no generó ningún archivo", r.stderr)

    def test_sin_cyclonedx_el_paquete_completo_no_se_arma(self):
        """Ni siquiera empieza: corre check.sh solo si no falta nada."""
        camino = self.cyclonedx_falso("exit 0\n")
        os.remove(os.path.join(camino.split(os.pathsep)[0], "cargo-cyclonedx"))
        self.escribir("scripts/check.sh", "echo corrio > /dev/stderr\nexit 3\n")
        self.confirmar()
        r = self.correr("HEAD", PATH=camino)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("falta `cargo cyclonedx`", r.stderr)
        self.assertIn("--sin-sbom", r.stderr)
        self.assertNotIn("corrio", r.stderr)
        self.assertFalse(os.path.exists(os.path.join(self.repo, "target", "auditoria")))
        # La comprobación rápida avisa y sigue, y el manifiesto lo dice.
        r = self.correr("HEAD", "--sin-pruebas", PATH=camino)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("aviso: falta `cargo cyclonedx`", r.stderr)
        m = leer(os.path.join(self.carpeta(self.git("rev-parse", "HEAD")), "MANIFIESTO.md"))
        self.assertIn("**No se generó:** `cargo cyclonedx` no está instalado", m)

    def test_sin_sbom_a_proposito(self):
        camino = self.cyclonedx_falso('printf x > prueba.cdx.json\n')
        p = self.armar("HEAD", "--sin-sbom", PATH=camino)
        self.assertFalse(os.path.exists(os.path.join(p, "sbom-cyclonedx")))
        self.assertIn("**No se generó:** se pidió `--sin-sbom`", leer(os.path.join(p, "MANIFIESTO.md")))
        self.comprobar_sumas(p)

    def test_no_deja_rastro_en_git(self):
        antes = self.git("for-each-ref"), self.git("worktree", "list")
        self.armar("HEAD", "--sin-pruebas")
        self.assertEqual((self.git("for-each-ref"), self.git("worktree", "list")), antes)
        self.assertEqual(self.git("status", "--porcelain"), "")


if __name__ == "__main__":
    unittest.main()
