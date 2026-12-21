"""Pruebas de scripts/verificar-alcance-auditoria.py sobre un repositorio inventado, en una carpeta
temporal: un caso que pasa y uno por cada motivo de fallo. Y el documento real, que tiene que pasar.

Uso: python3 -m unittest discover -s scripts/pruebas -v
"""
import os
import subprocess
import sys
import tempfile
import unittest

RAIZ = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SCRIPT = os.path.join(RAIZ, "scripts", "verificar-alcance-auditoria.py")

HASH_RS = """pub mod tags {
    pub const A: &str = "QTC-A-v1";
    pub const B: &str = "QTC-B-v1";
    pub const ALL: &[&str] = &[
        A,
        // C, retirada
        B,
    ];
}
"""
DOC = """# Alcance

### 1.1 Crates

| Crate | Archivos |
|---|---|
| `quantic-crypto` | `lib.rs`, `hash.rs` |

### 1.2 Otros

Las 2 etiquetas. La prueba `prop.rs::conserva` y el modelo [amenazas](amenazas.md#uno).

| Archivo | Objetivo |
|---|---|
| `uno.json` | `decode_tx` |

```sh
bash scripts/check.sh
```
"""


class Alcance(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        for ruta, texto in {
            "docs/audit-scope.md": DOC,
            "docs/amenazas.md": "",
            "scripts/check.sh": "",
            "spec/vectors/uno.json": "{}",
            "fuzz/fuzz_targets/decode_tx.rs": "",
            "crates/quantic-crypto/src/lib.rs": "//! Doc.\n#![forbid(unsafe_code)]\npub mod hash;\n",
            "crates/quantic-crypto/src/hash.rs": HASH_RS,
            "crates/quantic-crypto/tests/prop.rs": "#[test]\nfn conserva() {}\n",
        }.items():
            self.escribir(ruta, texto)

    def escribir(self, ruta, texto):
        r = os.path.join(self.dir.name, ruta)
        os.makedirs(os.path.dirname(r), exist_ok=True)
        with open(r, "w", encoding="utf-8") as f:
            f.write(texto)

    def documento(self, viejo, nuevo):
        self.assertIn(viejo, DOC)
        self.escribir("docs/audit-scope.md", DOC.replace(viejo, nuevo))

    def correr(self, *args):
        return subprocess.run(
            [sys.executable, "-I", SCRIPT, *args], capture_output=True, text=True, encoding="utf-8",
            env={**os.environ, "PYTHONUTF8": "1"},
        )

    def falla(self, *mensajes):
        """Falla exactamente con estos problemas, ni uno más."""
        r = self.correr("--raiz", self.dir.name)
        self.assertEqual(r.returncode, 1, r.stdout)
        errores = [x for x in r.stderr.splitlines() if x.startswith("ERROR: ")]
        self.assertEqual(len(errores), len(mensajes), r.stderr)
        for m in mensajes:
            self.assertIn(m, r.stderr)

    def test_documento_al_dia(self):
        r = self.correr("--raiz", self.dir.name)
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_el_documento_real_esta_al_dia(self):
        r = self.correr()
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_archivo_que_no_existe(self):
        self.documento("`uno.json`", "`uno.json`, `scripts/no-esta.sh`")
        self.falla("`scripts/no-esta.sh` no existe")

    def test_archivo_que_no_es_de_la_crate_de_la_fila(self):
        self.documento("`lib.rs`, `hash.rs`", "`lib.rs`, `hash.rs`, `decode_tx.rs`")
        self.falla("`decode_tx.rs` no existe en crates/quantic-crypto/src")

    def test_archivo_que_no_existe_en_un_bloque_de_codigo(self):
        self.documento("bash scripts/check.sh", "bash scripts/no-esta.sh")
        self.falla("`scripts/no-esta.sh` no existe")

    def test_enlace_roto(self):
        self.documento("(amenazas.md#uno)", "(no-esta.md)")
        self.falla("el enlace a no-esta.md no existe")

    def test_prueba_que_no_existe(self):
        self.documento("prop.rs::conserva", "prop.rs::no_esta")
        self.falla("no define la prueba o función `no_esta`")

    def test_cita_ambigua(self):
        self.escribir("crates/quantic-otra/tests/prop.rs", "fn conserva() {}\n")
        self.falla("`prop.rs` ambiguo (2 rutas)")

    def test_vector_sin_mencionar(self):
        self.escribir("spec/vectors/dos.json", "{}")
        self.falla("vector sin mencionar: spec/vectors/dos.json")

    def test_fuzzer_sin_mencionar(self):
        self.escribir("fuzz/fuzz_targets/decode_block.rs", "")
        self.falla("objetivo de fuzzing sin mencionar: fuzz/fuzz_targets/decode_block.rs")

    def test_numero_de_etiquetas(self):
        self.documento("Las 2 etiquetas", "Las 3 etiquetas")
        self.falla("dice 3 etiquetas y `tags::ALL` tiene 2")

    def test_sin_numero_de_etiquetas(self):
        self.documento("Las 2 etiquetas", "Las etiquetas")
        self.falla("no dice cuántas etiquetas hay")

    def test_crate_sin_forbid_unsafe(self):
        for texto in ("pub mod hash;\n", "// #![forbid(unsafe_code)]\npub mod hash;\n"):
            self.escribir("crates/quantic-crypto/src/lib.rs", texto)
            self.falla("sin #![forbid(unsafe_code)]: crates/quantic-crypto/src/lib.rs")

    def test_archivo_nuevo_en_una_crate_en_alcance(self):
        self.escribir("crates/quantic-crypto/src/nuevo.rs", "")
        self.falla("sin mencionar: crates/quantic-crypto/src/nuevo.rs")

    def test_lista_de_verificacion_al_dia(self):
        self.escribir(
            "docs/auditoria/lista.md",
            "| C1 | `crates/quantic-crypto/src/hash.rs` | `prop.rs::conserva` | [a](../amenazas.md) |\n",
        )
        r = self.correr("--raiz", self.dir.name)
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_lista_de_verificacion_con_citas_rotas(self):
        self.escribir(
            "docs/auditoria/lista.md",
            "`crates/no/esta.rs`, `prop.rs::no_esta` y [a](amenazas.md)\n",
        )
        self.falla(
            "docs/auditoria/lista.md: línea 1: `crates/no/esta.rs` no existe",
            "docs/auditoria/lista.md: línea 1: `prop.rs` no define la prueba o función `no_esta`",
            "docs/auditoria/lista.md: línea 1: el enlace a amenazas.md no existe",
        )

    def test_la_lista_no_cuenta_como_mencion_del_alcance(self):
        self.escribir("spec/vectors/dos.json", "{}")
        self.escribir("docs/auditoria/lista.md", "`dos.json`\n")
        self.falla("vector sin mencionar: spec/vectors/dos.json")

    def test_sin_crates_en_alcance(self):
        self.documento("### 1.1 Crates", "### 1.9 Crates")
        self.falla("ninguna crate en alcance")


if __name__ == "__main__":
    unittest.main()
