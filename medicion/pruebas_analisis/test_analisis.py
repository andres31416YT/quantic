"""Pruebas de medicion/analisis.py, solo con datos SINTÉTICOS.

    python -m unittest discover -s medicion/pruebas_analisis   (con requirements-analisis.txt)
"""
import math
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
from scipy import stats

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import analisis as A  # noqa: E402


def correr(**kw):
    d = Path(tempfile.mkdtemp(prefix="analisis-"))
    A.generar_sinteticos(d / "c.csv", **kw)
    return A.analizar(d / "c.csv", d, esperadas=kw.get("reps", 40), con_graficos=False), d


class ValoresConocidos(unittest.TestCase):
    def test_holm(self):
        self.assertEqual([round(x, 10) for x in A.holm([0.01, 0.04, 0.03, 0.005])],
                         [0.03, 0.06, 0.06, 0.02])
        # 2 × 0,5 = 1 y el máximo acumulado no baja: [1, 1].
        self.assertEqual(A.holm([0.5, 0.9]), [1.0, 1.0])
        self.assertEqual(A.holm([0.001, 0.2]), [0.002, 0.2])

    def test_delta_de_cliff(self):
        self.assertAlmostEqual(A.delta_cliff(np.array([1, 2, 3.]), np.array([2, 3, 4.])), -5 / 9)
        self.assertEqual(A.delta_cliff(np.array([5, 6.]), np.array([1, 2.])), 1.0)

    def test_d_de_cohen(self):
        d = A.d_cohen(np.array([1, 2, 3, 4, 5.]), np.array([2, 3, 4, 5, 6.]))
        self.assertAlmostEqual(d, -1 / math.sqrt(2.5))

    def test_welch_contra_la_formula(self):
        # Una semilla con los dos grupos normales según Shapiro, para que use Welch.
        for semilla in range(100):
            rng = np.random.default_rng(semilla)
            a, b = rng.normal(10, 1, 30), rng.normal(9.5, 2, 25)
            if A.normal(a)[0] and A.normal(b)[0]:
                break
        c = A.entre_grupos(A.Contraste(1, "", "", "", ""), a, b, "greater")
        va, vb = a.var(ddof=1) / 30, b.var(ddof=1) / 25
        t = (a.mean() - b.mean()) / math.sqrt(va + vb)
        gl = (va + vb) ** 2 / (va ** 2 / 29 + vb ** 2 / 24)
        self.assertEqual(c.prueba, "t de Welch")
        self.assertAlmostEqual(c.estadistico, t, places=10)
        self.assertAlmostEqual(c.p, float(stats.t.sf(t, gl)), places=10)

    def test_ic95_y_p95(self):
        x = np.arange(1, 101, dtype=float)
        self.assertAlmostEqual(A.p95(x), 95.05)
        lo, hi = A.ic95_media(np.array([1, 2, 3, 4, 5.]))
        self.assertAlmostEqual((lo + hi) / 2, 3)
        self.assertAlmostEqual(hi - 3, stats.t.ppf(0.975, 4) * math.sqrt(2.5) / math.sqrt(5))

    def test_atipicos_se_cuentan_y_no_se_quitan(self):
        x = np.array([1, 2, 3, 4, 5, 6, 100.])
        self.assertEqual(A.atipicos(x), 1)
        self.assertEqual(len(x), 7)

    def test_cuantil_minimo_de_corridas(self):
        # Con 40 corridas, ni 40 de 40 bajo el límite dan p < 0,05; con 59, sí.
        self.assertGreater(stats.binomtest(40, 40, 0.95, alternative="greater").pvalue, 0.05)
        self.assertLess(stats.binomtest(59, 59, 0.95, alternative="greater").pvalue, 0.05)

    def test_estimacion_de_duracion(self):
        d = {(s, e): [10.0, 20.0] for s in A.SISTEMAS for e in A.ESCENARIOS}
        r = A.estimar_duracion(d, reps=40, espera_s=5)
        self.assertAlmostEqual(r["horas_media"], 6 * 40 * 20 / 3600)
        self.assertEqual(r["sin_datos"], [])
        self.assertEqual(len(A.estimar_duracion({}, 40)["sin_datos"]), 6)


class ConYSinEfecto(unittest.TestCase):
    def test_con_efecto_normal(self):
        r, d = correr(semilla=1, efecto=True)
        c = {x.numero: x for x in r["contrastes"]}
        for n in (1, 2, 3, 4):
            self.assertTrue(c[n].significativo, (n, c[n].p_holm))
        self.assertEqual(c[1].prueba, "t de Welch")
        self.assertGreater(c[1].valor_efecto, 0.8)
        # El 5 no puede salir con 40 corridas, y el informe lo dice.
        self.assertFalse(c[5].significativo)
        self.assertIn("no puede salir significativa", (d / "informe.md").read_text())
        self.assertTrue(r["llenado"]["iguales"])
        self.assertNotIn(6, c, "bytes por transacción constantes: no es contraste")

    def test_con_60_corridas_el_cuantil_sale(self):
        r, _ = correr(semilla=2, efecto=True, reps=60)
        c5 = next(x for x in r["contrastes"] if x.numero == 5)
        self.assertTrue(c5.significativo, c5.p_holm)

    def test_no_normales_usa_mann_whitney_y_cliff(self):
        rng_ok = 0
        for s in range(5):
            r, _ = correr(semilla=10 + s, efecto=True, normales=False)
            c1 = next(x for x in r["contrastes"] if x.numero == 1)
            if c1.prueba == "U de Mann-Whitney":
                rng_ok += 1
                self.assertEqual(c1.efecto, "delta de Cliff")
                self.assertTrue(c1.significativo)
        self.assertGreater(rng_ok, 0, "lognormales: alguna vez Shapiro rechaza")

    def test_sin_efecto_nada_significativo_casi_siempre(self):
        r, _ = correr(semilla=4, efecto=False)
        sig = [x.numero for x in r["contrastes"] if x.significativo]
        self.assertLessEqual(len(sig), 1)

    def test_falsos_positivos_rondan_el_5_por_ciento(self):
        """Sin efecto, cada contraste entre grupos y contra 12 s rechaza ~5 % de las veces
        (sin Holm: la tasa por contraste)."""
        veces = 300
        rech = {1: 0, 2: 0, 3: 0, 4: 0}
        for s in range(veces):
            rng = np.random.default_rng(1000 + s)
            a, b = rng.normal(100, 10, 40), rng.normal(100, 10, 40)
            for n, alt in ((1, "greater"), (3, "less"), (4, "greater")):
                c = A.entre_grupos(A.Contraste(n, "", "", "", ""), a, b, alt)
                rech[n] += c.p < A.ALFA
                a, b = rng.normal(100, 10, 40), rng.normal(100, 10, 40)
            c2 = A.contra_valor(A.Contraste(2, "", "", "", ""), rng.normal(12, 1, 40), 12.0)
            rech[2] += c2.p < A.ALFA
        for n, k in rech.items():
            self.assertTrue(0.02 <= k / veces <= 0.09, (n, k / veces))

    def test_falsos_positivos_del_cuantil_no_pasan_del_5(self):
        # En el borde de la nula: el p95 es exactamente 12.
        veces, rech = 400, 0
        sigma = 1.0
        mu = 12 - 1.6448536 * sigma
        for s in range(veces):
            x = np.random.default_rng(5000 + s).normal(mu, sigma, 80)
            c = A.cuantil_bajo(A.Contraste(5, "", "", "", ""), x, 12.0)
            rech += c.p < A.ALFA
        self.assertLessEqual(rech / veces, 0.07)


class AvisosYRotulos(unittest.TestCase):
    def test_faltantes(self):
        r, d = correr(semilla=5, efecto=True, quitar=3)
        self.assertEqual(r["faltantes"], [{"sistema": "quantic", "escenario": "lleno",
                                           "tiene": 37, "esperadas": 40}])
        self.assertIn("37 de 40", (d / "informe.md").read_text())

    def test_rotulo_sintetico(self):
        r, d = correr(semilla=6, efecto=True)
        self.assertTrue(r["sintetico"])
        self.assertTrue((d / "informe.md").read_text().startswith("> **DATOS SINTÉTICOS.**"))

    def test_llenado_distinto_marca_el_contraste_3(self):
        d = Path(tempfile.mkdtemp(prefix="analisis-"))
        A.generar_sinteticos(d / "c.csv", semilla=7, efecto=True)
        filas = A.leer(d / "c.csv")
        for f in filas:
            if f["sistema"] == "quantic" and f["escenario"] == "lleno":
                f["bytes_bloque"] = str(float(f["bytes_bloque"]) * 0.7)
        A.escribir_csv(d / "c.csv", filas)
        r = A.analizar(d / "c.csv", d, con_graficos=False)
        c3 = next(x for x in r["contrastes"] if x.numero == 3)
        self.assertFalse(r["llenado"]["iguales"])
        self.assertIn("no se llenaron por igual", c3.nota)

    def test_bytes_variables_agregan_el_contraste_6(self):
        d = Path(tempfile.mkdtemp(prefix="analisis-"))
        A.generar_sinteticos(d / "c.csv", semilla=8, efecto=True)
        filas = A.leer(d / "c.csv")
        for i, f in enumerate(filas):
            f["bytes_tx"] = str(float(f["bytes_tx"]) + i % 3)
        A.escribir_csv(d / "c.csv", filas)
        r = A.analizar(d / "c.csv", d, con_graficos=False)
        self.assertIn(6, [x.numero for x in r["contrastes"]])
        self.assertEqual(len([x for x in r["contrastes"] if not math.isnan(x.p_holm)]), 6)

    def test_graficos_y_tablas(self):
        d = Path(tempfile.mkdtemp(prefix="analisis-"))
        A.generar_sinteticos(d / "c.csv", semilla=9, efecto=True, reps=8)
        A.analizar(d / "c.csv", d, esperadas=8)
        self.assertTrue((d / "graficos" / "latencia_ms.png").stat().st_size > 1000)
        for t in ("descriptivos", "contrastes", "faltantes"):
            self.assertTrue((d / "tablas" / f"{t}.csv").exists())


if __name__ == "__main__":
    unittest.main()
