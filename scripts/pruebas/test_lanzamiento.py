"""Pruebas de scripts/custodios-a-rust.py y scripts/semillas-a-rust.py.

Todos los datos son ficticios, se generan aquí, se marcan PRUEBA-NO-USAR y se escriben en una
carpeta temporal: nunca en spec/lanzamiento/ ni en el código de las redes.

Uso: python3 -m unittest discover -s scripts/pruebas -v   (Python ≥ 3.11)
"""
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest


def leer(ruta):
    with open(ruta) as f:
        return f.read()

RAIZ = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
CUSTODIOS = os.path.join(RAIZ, "scripts", "custodios-a-rust.py")
SEMILLAS = os.path.join(RAIZ, "scripts", "semillas-a-rust.py")
REAL = os.path.join(RAIZ, "crates", "quantic-consensus", "src", "lanzamiento")


def correr(script, *args):
    return subprocess.run([sys.executable, "-I", script, *args], capture_output=True, text=True)


def custodio():
    return {"mldsa_pk": os.urandom(2592).hex(), "slh_pk": os.urandom(64).hex()}


class Custodios(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.json = os.path.join(self.dir.name, "PRUEBA-NO-USAR-custodios.json")
        self.out = os.path.join(self.dir.name, "custodios.rs")

    def tearDown(self):
        self.dir.cleanup()

    def escribir(self, datos):
        with open(self.json, "w") as f:
            json.dump(datos, f, indent=2)

    def falla(self, datos, mensaje):
        self.escribir(datos)
        r = correr(CUSTODIOS, "testnet", "--json", self.json, "--out", self.out)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn(mensaje, r.stderr)
        self.assertFalse(os.path.exists(self.out))

    def test_siete_llaves_validas(self):
        datos = [custodio() for _ in range(7)]
        self.escribir(datos)
        r = correr(CUSTODIOS, "testnet", "--json", self.json, "--out", self.out)
        self.assertEqual(r.returncode, 0, r.stderr)
        rs = leer(self.out)
        with open(self.json, "rb") as f:
            sha = hashlib.sha3_384(f.read()).hexdigest()
        self.assertIn(f'pub const CUSTODIOS_SHA3_384: &str = "{sha}";', rs)
        self.assertIn(sha, r.stdout)
        for c in datos:
            self.assertIn(f'"{c["mldsa_pk"]}"', rs)
            self.assertIn(f'"{c["slh_pk"]}"', rs)
        # En el orden del JSON.
        pos = [rs.index(c["mldsa_pk"]) for c in datos]
        self.assertEqual(pos, sorted(pos))
        self.assertNotIn("PENDIENTE", rs)
        # Ya pasado por rustfmt: volver a formatear no cambia nada.
        r = subprocess.run(["rustfmt", "--check", "--config-path", os.path.join(RAIZ, "rustfmt.toml"), self.out],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_exactamente_siete(self):
        self.falla([custodio() for _ in range(6)], "exactamente 7")
        self.falla([custodio() for _ in range(8)], "exactamente 7")
        self.falla([], "exactamente 7")

    def test_llaves_distintas(self):
        d = [custodio() for _ in range(7)]
        d[6]["mldsa_pk"] = d[0]["mldsa_pk"]
        self.falla(d, "mldsa_pk repetidas")
        d = [custodio() for _ in range(7)]
        d[3]["slh_pk"] = d[1]["slh_pk"]
        self.falla(d, "slh_pk repetidas")

    def test_largos_y_hex(self):
        d = [custodio() for _ in range(7)]
        d[2]["mldsa_pk"] = d[2]["mldsa_pk"][:-2]
        self.falla(d, "mide 2591 B")
        d = [custodio() for _ in range(7)]
        d[4]["slh_pk"] += "00"
        self.falla(d, "mide 65 B")
        d = [custodio() for _ in range(7)]
        d[0]["slh_pk"] = d[0]["slh_pk"].upper()
        self.falla(d, "minúscula")
        d = [custodio() for _ in range(7)]
        d[5]["nombre"] = "x"
        self.falla(d, "campos desconocidos")
        self.falla({"custodios": []}, "arreglo")

    def test_prueba_nunca_va_a_la_red(self):
        self.escribir([custodio() for _ in range(7)])
        real = os.path.join(REAL, "testnet", "custodios.rs")
        antes = leer(real)
        r = correr(CUSTODIOS, "testnet", "--json", self.json)
        self.assertEqual(r.returncode, 1)
        self.assertIn("PRUEBA-NO-USAR", r.stderr)
        self.assertEqual(leer(real), antes)

    def test_plantilla_vacia_no_genera(self):
        for red in ("mainnet", "testnet"):
            r = correr(CUSTODIOS, red, "--out", self.out)
            self.assertEqual(r.returncode, 1)
            self.assertIn("exactamente 7", r.stderr)


def fija(ip, asn, puerto=19733):
    return f'[[fija]]\nip = "{ip}"\npuerto = {puerto}\nasn = {asn}\noperador = "op-{asn}"\n'


def dns(n, operador=None, registrador=None, dnssec="true"):
    return (f'[[dns]]\ndominio = "semilla{n}.prueba-no-usar.example"\n'
            f'operador = "{operador or f"operador {n}"}"\n'
            f'registrador = "{registrador or f"registrador {n}"}"\ndnssec = {dnssec}\n')


# Direcciones públicas (ficticias para la prueba; no son semillas) en 6 grupos /16 y 4 ASN (64500–64503, reservados para documentación).
FIJAS_OK = [("8.8.4.1", 64500), ("9.9.9.1", 64501), ("1.0.0.1", 64502), ("4.4.4.1", 64503),
            ("2001:4860:4860::8888", 64500), ("2606:4700:4700::1111", 64501)]


class Semillas(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.toml = os.path.join(self.dir.name, "PRUEBA-NO-USAR-semillas.toml")
        self.out = os.path.join(self.dir.name, "semillas.rs")

    def tearDown(self):
        self.dir.cleanup()

    def correr(self, texto, red="testnet"):
        with open(self.toml, "w") as f:
            f.write(texto)
        return correr(SEMILLAS, red, "--toml", self.toml, "--out", self.out)

    def base(self, fijas=FIJAS_OK, dnss=None, puerto=19733):
        d = dnss if dnss is not None else [dns(1), dns(2), dns(3)]
        return "".join(d) + "".join(fija(ip, a, puerto) for ip, a in fijas)

    def mainnet(self, fijas=FIJAS_OK, dnss=None):
        return self.base(fijas, dnss, puerto=9733)

    def falla(self, texto, mensaje, red="testnet"):
        r = self.correr(texto, red)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn(mensaje, r.stderr)
        self.assertFalse(os.path.exists(self.out))

    def test_plan_valido(self):
        r = self.correr(self.base())
        self.assertEqual(r.returncode, 0, r.stderr)
        rs = leer(self.out)
        self.assertIn('"semilla1.prueba-no-usar.example"', rs)
        self.assertIn("Ipv4Addr::new(8, 8, 4, 1)), 19733)", rs)
        self.assertIn("Ipv6Addr::new(\n            0x2001, 0x4860, 0x4860, 0x0000, 0x0000, 0x0000, 0x0000, 0x8888,", rs)
        r = subprocess.run(["rustfmt", "--check", "--config-path", os.path.join(RAIZ, "rustfmt.toml"), self.out],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def pasa(self, texto, red):
        r = self.correr(texto, red)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(os.path.exists(self.out))
        os.remove(self.out)

    def test_minimos_mainnet(self):
        # Mainnet no cambia (ADR 0008): 3 DNS, 6 fijas y 4 ASN, ni uno menos.
        self.pasa(self.mainnet(), "mainnet")
        self.falla(self.mainnet(dnss=[dns(1), dns(2)]), "se exigen ≥ 3 en mainnet", "mainnet")
        self.falla(self.mainnet(fijas=FIJAS_OK[:5]), "se exigen ≥ 6 en mainnet", "mainnet")
        tres_asn = [(ip, 64500 + i % 3) for i, (ip, _) in enumerate(FIJAS_OK)]
        self.falla(self.mainnet(fijas=tres_asn), "3 ASN; se exigen ≥ 4 en mainnet", "mainnet")

    def test_minimos_testnet(self):
        # Testnet: 1 DNS, 3 fijas y 2 ASN.
        minimo = [("8.8.4.1", 64500), ("9.9.9.1", 64501), ("1.0.0.1", 64500)]
        self.pasa(self.base(fijas=minimo, dnss=[dns(1)]), "testnet")
        self.falla(self.base(fijas=minimo[:2], dnss=[dns(1)]), "se exigen ≥ 3 en testnet")
        self.falla(self.base(fijas=minimo, dnss=[]), "se exigen ≥ 1 en testnet")
        un_asn = [(ip, 64500) for ip, _ in minimo]
        self.falla(self.base(fijas=un_asn, dnss=[dns(1)]), "1 ASN; se exigen ≥ 2 en testnet")
        # Lo que basta en testnet no basta en mainnet.
        mismo = "".join([dns(1)]) + "".join(fija(ip, a, 9733) for ip, a in minimo)
        self.falla(mismo, "se exigen ≥ 3 en mainnet", "mainnet")

    def test_red_desconocida(self):
        # Ni regtest, ni mayúsculas, ni otra red: nunca hay mínimos por defecto.
        with open(self.toml, "w") as f:
            f.write(self.base())
        for red in ("regtest", "Mainnet", "signet", ""):
            r = correr(SEMILLAS, red, "--toml", self.toml, "--out", self.out)
            self.assertNotEqual(r.returncode, 0, red)
            self.assertIn("invalid choice", r.stderr)
            self.assertFalse(os.path.exists(self.out))
        # Y la validación por dentro tampoco acepta una red sin entrada en MINIMOS.
        import importlib.util
        spec = importlib.util.spec_from_file_location("semillas_a_rust", SEMILLAS)
        m = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(m)
        self.assertEqual(m.MINIMOS["mainnet"], {"dns": 3, "fijas": 6, "asn": 4})
        self.assertEqual(m.MINIMOS["testnet"], {"dns": 1, "fijas": 3, "asn": 2})
        self.assertEqual(set(m.MINIMOS), {"mainnet", "testnet"})
        for red in ("regtest", "signet", None):
            with self.assertRaisesRegex(m.Error, "red desconocida"):
                m.validar(red, {"dns": [], "fija": []})

    def test_dns_distintos_y_con_dnssec(self):
        self.falla(self.base(dnss=[dns(1), dns(2), dns(3, operador="operador 1")]), "operadores repetidos")
        self.falla(self.base(dnss=[dns(1), dns(2), dns(3, registrador="registrador 2")]), "registradores repetidos")
        self.falla(self.base(dnss=[dns(1), dns(2), dns(3, dnssec="false")]), "dnssec = true")

    def test_maximo_dos_por_grupo(self):
        f = FIJAS_OK + [("8.8.8.8", 64501), ("8.8.9.9", 64502)]
        self.falla(self.base(fijas=f), "más de 2")
        # IPv4 mapeada en IPv6 cuenta en su /16 de IPv4.
        f = FIJAS_OK + [("8.8.8.8", 64501), ("::ffff:8.8.9.9", 64502)]
        self.falla(self.base(fijas=f), "más de 2")

    def test_dos_asn_en_testnet(self):
        f = [(ip, 64500) for ip, _ in FIJAS_OK]
        self.falla(self.base(fijas=f), "1 ASN")

    def test_direcciones(self):
        self.falla(self.base(fijas=FIJAS_OK[:5] + [("10.0.0.1", 64503)]), "no es una dirección pública")
        self.falla(self.base(fijas=FIJAS_OK[:5] + [("127.0.0.1", 64503)]), "no es una dirección pública")
        self.falla(self.base(fijas=FIJAS_OK + [FIJAS_OK[0]]), "repetida")
        mal = self.base(fijas=FIJAS_OK[:5]) + fija("4.4.8.1", 64503, puerto=9733)
        self.falla(mal, "19733")

    def test_pendiente_no_genera(self):
        for red in ("mainnet", "testnet"):
            r = correr(SEMILLAS, red, "--out", self.out)
            self.assertEqual(r.returncode, 1)
            self.assertFalse(os.path.exists(self.out))

    def test_prueba_nunca_va_a_la_red(self):
        real = os.path.join(REAL, "testnet", "semillas.rs")
        antes = leer(real)
        with open(self.toml, "w") as f:
            f.write(self.base())
        r = correr(SEMILLAS, "testnet", "--toml", self.toml)
        self.assertEqual(r.returncode, 1)
        self.assertIn("PRUEBA-NO-USAR", r.stderr)
        self.assertEqual(leer(real), antes)


if __name__ == "__main__":
    unittest.main()
