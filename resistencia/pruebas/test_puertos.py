"""Puertos del arnés: fuera del rango efímero, sin repetir, otro puerto si el primero está
ocupado y ninguna corrida con un proceso que falta o que no es quien escucha en su puerto.

Con un servidor HTTP falso que hace de miembro (lee `escuchar` de su configuración, como los
binarios de la L2). Solo 127.0.0.1. Uso: python3 -m unittest discover -s resistencia/pruebas
"""
import http.server
import os
import socket
import sys
import tempfile
import textwrap
import threading
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import resistencia as r  # noqa: E402
import federada as f  # noqa: E402

FALSO = textwrap.dedent("""\
    #!/usr/bin/env python3
    import http.server, re, socket, sys
    cfg = open(sys.argv[2]).read()
    if "modo = 'falla'" in cfg:
        print("Error: no se pudo leer la llave", flush=True)
        sys.exit(1)
    puerto = int(re.search(r"^escuchar = '127.0.0.1:(\\d+)'", cfg, re.M).group(1))
    class H(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"yo": "falso"}')
        def log_message(self, *a):
            pass
    try:
        s = http.server.HTTPServer(("127.0.0.1", puerto), H)
    except OSError:
        print("Error: Address already in use (os error 98)", flush=True)
        sys.exit(1)
    s.serve_forever()
""")


class Ajeno:
    """Otro proceso (aquí, un hilo) que contesta 200 en un puerto: como el de la corrida 1."""

    def __init__(self, puerto: int):
        class H(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b"{}")

            def log_message(self, *a):
                pass

        self.s = http.server.HTTPServer(("127.0.0.1", puerto), H)
        threading.Thread(target=self.s.serve_forever, daemon=True).start()

    def cerrar(self):
        self.s.shutdown()
        self.s.server_close()


def nada(*a):
    pass


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        self.bin = self.d / "falso"
        self.bin.write_text(FALSO)
        self.bin.chmod(0o755)
        self.procs = []
        r.Servicio.INTENTOS, r.Servicio.PAUSA_S = 4, 0.1

    def tearDown(self):
        for p in self.procs:
            r.parar_proc(p.proc)
        self.tmp.cleanup()

    def proceso(self, nombre: str, puerto: int, modo: str = "") -> f.Proceso:
        cfg = self.d / f"{nombre}.toml"
        cfg.write_text(f"[servidor]\nescuchar = '127.0.0.1:{puerto}'\n{modo}")
        p = f.Proceso(nombre, self.bin, cfg, puerto, self.d / f"{nombre}.log")
        self.procs.append(p)
        return p


class Puertos(unittest.TestCase):
    def test_fuera_del_rango_efimero_sin_repetir(self):
        with tempfile.TemporaryDirectory() as t:
            rango = Path(t) / "rango"
            rango.write_text("30000\t60999\n")
            ps = r.Puertos(rango)
            vistos = [ps.nuevo() for _ in range(500)]
        self.assertEqual(len(set(vistos)), 500, "sin repetir")
        self.assertTrue(all(not 30000 <= p <= 60999 and p >= r.PUERTO_MIN for p in vistos))

    def test_no_da_un_puerto_ocupado(self):
        with tempfile.TemporaryDirectory() as t:
            rango = Path(t) / "rango"
            # Fuera del rango solo quedan 20000-20009: se ocupan dos.
            rango.write_text(f"{r.PUERTO_MIN + 10} 65535\n")
            ocupados = []
            for p in (r.PUERTO_MIN + 3, r.PUERTO_MIN + 7):
                s = socket.socket()
                s.bind(("127.0.0.1", p))
                s.listen(1)
                ocupados.append(s)
            try:
                ps = r.Puertos(rango)
                dados = {ps.nuevo() for _ in range(8)}
                self.assertEqual(dados, set(range(r.PUERTO_MIN, r.PUERTO_MIN + 10))
                                 - {r.PUERTO_MIN + 3, r.PUERTO_MIN + 7})
                with self.assertRaises(RuntimeError):
                    ps.nuevo()
            finally:
                for s in ocupados:
                    s.close()

    def test_rango_efimero_del_sistema(self):
        lo, hi = r.rango_efimero()
        self.assertLess(lo, hi)


class Arranque(Base):
    def test_primer_arranque_con_el_puerto_ocupado_cambia_de_puerto_y_de_configuracion(self):
        # Otro proceso contesta 200 en el puerto elegido, como en la corrida 1 del 2026-12-27.
        viejo = r.puerto_libre()
        ajeno = Ajeno(viejo)
        try:
            m = self.proceso("m7", viejo)
            avisos = []
            m.al_cambiar_puerto = lambda a, b: avisos.append((a, b))
            m.arrancar(nada)
            self.assertNotEqual(m.puerto, viejo)
            self.assertEqual(avisos, [(viejo, m.puerto)])
            self.assertIn(f"escuchar = '127.0.0.1:{m.puerto}'", Path(m.config).read_text())
            self.assertEqual(m.url, f"http://127.0.0.1:{m.puerto}")
            self.assertTrue(r.escucha(m.proc.pid, m.puerto), "escucha él mismo")
            self.assertFalse(r.escucha(m.proc.pid, viejo))
        finally:
            ajeno.cerrar()

    def test_un_reinicio_conserva_el_puerto(self):
        m = self.proceso("m1", r.puerto_libre())
        m.arrancar(nada)
        p = m.puerto
        r.parar_proc(m.proc)
        m.arrancar(nada)
        self.assertEqual(m.puerto, p)
        self.assertEqual(m.arranques, 2)

    def test_un_reinicio_con_el_puerto_tomado_no_se_cambia_y_falla(self):
        m = self.proceso("m2", r.puerto_libre())
        m.arrancar(nada)
        p = m.puerto
        r.parar_proc(m.proc)
        ajeno = Ajeno(p)
        try:
            with self.assertRaisesRegex(RuntimeError, "m2 no arranca"):
                m.arrancar(nada)
            self.assertEqual(m.puerto, p, "a mitad de corrida el puerto no cambia")
        finally:
            ajeno.cerrar()

    def test_un_miembro_que_no_arranca_falla_con_su_nombre(self):
        m = self.proceso("m3", r.puerto_libre(), "modo = 'falla'\n")
        with self.assertRaisesRegex(RuntimeError, "m3 no arranca"):
            m.arrancar(nada)


class AntesDelTrafico(Base):
    def prueba(self):
        p = f.Federada.__new__(f.Federada)
        p.nodos, p.b = [], nada
        p.serv = self.proceso("servicio", r.puerto_libre())
        p.serv.arrancar(nada)
        p.miembros = [self.proceso(f"m{i}", r.puerto_libre()) for i in range(3)]
        p.espejos = [self.proceso("espejo0", r.puerto_libre())]
        for x in p.miembros + p.espejos:
            x.arrancar(nada)
        return p

    def test_todos_vivos_pasa(self):
        self.prueba().verificar_procesos()

    def test_un_miembro_caido_hace_fallar_la_corrida(self):
        p = self.prueba()
        r.parar_proc(p.miembros[1].proc)
        with self.assertRaisesRegex(RuntimeError, "m1 no está en marcha"):
            p.verificar_procesos()

    def test_un_miembro_cuyo_puerto_contesta_otro_proceso_hace_fallar_la_corrida(self):
        # El proceso del miembro sigue vivo, pero en su puerto contesta otro (el de m0).
        p = self.prueba()
        p.miembros[2].puerto = p.miembros[0].puerto
        with self.assertRaisesRegex(RuntimeError, r"m2 no es quien escucha"):
            p.verificar_procesos()


if __name__ == "__main__":
    unittest.main()
