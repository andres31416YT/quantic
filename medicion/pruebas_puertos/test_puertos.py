"""Puertos de los scripts de medición: fuera del rango efímero y, al arrancar quanticd, bitcoind
o el servicio de la L2, que quien responde sea el proceso arrancado y no otro en su puerto.

Con un nodo falso (Python) que hace de quanticd o de bitcoind: lee sus puertos de la
configuración o de los argumentos, escribe la cookie y contesta JSON-RPC. Solo 127.0.0.1.

    python3 -m unittest discover -s medicion/pruebas_puertos
"""
import http.server
import json
import sys
import tempfile
import textwrap
import threading
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import l1l2  # noqa: E402
import memoria_nodo  # noqa: E402
import piloto  # noqa: E402
import puertos  # noqa: E402

FALSO = textwrap.dedent("""\
    #!/usr/bin/env python3
    # Nodo falso: con --config, como quanticd; si no, con los argumentos de bitcoind.
    import http.server, json, re, sys, time
    from pathlib import Path
    a = sys.argv[1:]
    if a and a[0] == "--config":
        cfg = open(a[1]).read()
        datos = Path(re.search(r"^datadir = '(.*)'", cfg, re.M).group(1))
        p2p = int(re.search(r"^listen = '127.0.0.1:(\\d+)'", cfg, re.M).group(1))
        rpc = int(re.search(r"^rpc_listen = '127.0.0.1:(\\d+)'", cfg, re.M).group(1))
    else:
        o = dict(x[1:].split("=", 1) for x in a if "=" in x)
        datos = Path(o["datadir"])
        p2p = int(o["bind"].rsplit(":", 1)[1])
        rpc = int(o["rpcport"])
    class H(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            self.rfile.read(int(self.headers["Content-Length"]))
            d = json.dumps({"result": {"chain": "regtest", "yo": "falso"}, "error": None}).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(d)))
            self.end_headers()
            self.wfile.write(d)
        def log_message(self, *x):
            pass
    servidores = []
    for p in (p2p, rpc):
        try:
            servidores.append(http.server.HTTPServer(("127.0.0.1", p), H))
        except OSError:
            # Como un proceso que no pudo abrir su puerto pero sigue vivo.
            print(f"Address already in use: {p}", flush=True)
    (datos / "regtest").mkdir(parents=True, exist_ok=True)
    (datos / "regtest" / ".cookie").write_text("u:clave")
    if len(servidores) == 2:
        servidores[1].serve_forever()
    time.sleep(600)
""")


class Ajeno:
    """Otro proceso (aquí, un hilo) que contesta JSON-RPC en un puerto."""

    def __init__(self, puerto: int):
        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self):
                self.rfile.read(int(self.headers["Content-Length"]))
                d = json.dumps({"result": {"chain": "regtest"}, "error": None}).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(d)))
                self.end_headers()
                self.wfile.write(d)

            do_GET = do_POST

            def log_message(self, *a):
                pass

        self.s = http.server.ThreadingHTTPServer(("127.0.0.1", puerto), H)
        threading.Thread(target=self.s.serve_forever, daemon=True).start()

    def cerrar(self):
        self.s.shutdown()
        self.s.server_close()


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        self.bin = self.d / "bin" / "bitcoind"  # el mismo falso hace de quanticd
        self.bin.parent.mkdir()
        self.bin.write_text(FALSO)
        self.bin.chmod(0o755)
        self.nodos = []
        self.ajenos = []

    def tearDown(self):
        for n in self.nodos:
            n.parar()
        for a in self.ajenos:
            a.cerrar()
        self.tmp.cleanup()

    def fuera_del_rango(self, *ps):
        lo, hi = puertos.rango_efimero()
        for p in ps:
            self.assertFalse(lo <= p <= hi, f"{p} en el rango efímero {lo}-{hi}")
            self.assertGreaterEqual(p, puertos.PUERTO_MIN)

    def con_rpc_tomado(self, modulo):
        """Hace que el próximo puerto de RPC que elija `modulo` ya lo tenga otro proceso."""
        p2p, rpc = puertos.puerto_libre(), puertos.puerto_libre()
        self.ajenos.append(Ajeno(rpc))
        dados = iter([p2p, rpc] if modulo is not memoria_nodo else [rpc, p2p])
        viejo = modulo.puerto_libre
        modulo.puerto_libre = lambda: next(dados)
        self.addCleanup(setattr, modulo, "puerto_libre", viejo)


class Selección(Base):
    def test_los_scripts_usan_la_seleccion_comun(self):
        for m in (piloto, l1l2, memoria_nodo):
            self.assertIs(m.puerto_libre, puertos.puerto_libre, m.__name__)

    def test_puertos_fuera_del_rango_y_sin_repetir(self):
        vistos = [puertos.puerto_libre() for _ in range(300)]
        self.assertEqual(len(set(vistos)), 300)
        self.fuera_del_rango(*vistos)

    def test_comprobar_que_escucha_dice_quien_falla(self):
        p = puertos.puerto_libre()
        self.ajenos.append(Ajeno(p))
        # Este proceso de Python escucha (con el hilo), pero el pid 1 no.
        puertos.comprobar_que_escucha("este", __import__("os").getpid(), p)
        with self.assertRaisesRegex(RuntimeError, r"otro: no es quien escucha en \[%d\]" % p):
            puertos.comprobar_que_escucha("otro", 1, p)


class Piloto(Base):
    def test_quanticd_arranca_en_puertos_fuera_del_rango(self):
        n = piloto.quanticd(self.bin, self.d / "a", 1)
        self.nodos.append(n)
        self.fuera_del_rango(n.p2p, n.rpc_puerto)
        self.assertTrue(puertos.escucha(n.proc.pid, n.rpc_puerto))

    def test_quanticd_con_el_rpc_en_manos_de_otro_proceso_falla(self):
        self.con_rpc_tomado(piloto)
        with self.assertRaisesRegex(RuntimeError, "no es quien escucha"):
            n = piloto.quanticd(self.bin, self.d / "a", 1)
            self.nodos.append(n)

    def test_bitcoind_arranca_en_puertos_fuera_del_rango(self):
        n = piloto.bitcoind(self.bin.parent, self.d / "b", 1, [])
        self.nodos.append(n)
        self.fuera_del_rango(n.p2p, n.rpc_puerto)

    def test_bitcoind_con_el_rpc_en_manos_de_otro_proceso_falla(self):
        self.con_rpc_tomado(piloto)
        with self.assertRaisesRegex(RuntimeError, "no es quien escucha"):
            n = piloto.bitcoind(self.bin.parent, self.d / "b", 1, [])
            self.nodos.append(n)

    def test_el_proxy_escucha_fuera_del_rango(self):
        prx = piloto.Proxy(1)
        try:
            self.fuera_del_rango(prx.puerto)
        finally:
            prx.parar()


class L1L2(Base):
    def test_nodo_fuera_del_rango(self):
        n = l1l2.Nodo(self.bin, self.d / "a", "")
        self.nodos.append(n)
        self.fuera_del_rango(n.p2p, n.rpc_puerto)

    def test_nodo_con_el_rpc_en_manos_de_otro_proceso_falla(self):
        self.con_rpc_tomado(l1l2)
        with self.assertRaisesRegex(RuntimeError, "no es quien escucha"):
            self.nodos.append(l1l2.Nodo(self.bin, self.d / "a", ""))


class Memoria(Base):
    def nodo(self):
        (self.d / "m").mkdir()
        n = memoria_nodo.Nodo(self.bin, self.d / "m", "", 60)
        self.addCleanup(lambda: n.proc and piloto.Nodo(n.proc, None, 0, 0, n.dir, n.cookie).parar())
        return n

    def test_nodo_fuera_del_rango(self):
        n = self.nodo()
        n.arrancar()
        self.fuera_del_rango(n.p2p, n.rpc_puerto)

    def test_nodo_con_el_rpc_en_manos_de_otro_proceso_falla(self):
        self.con_rpc_tomado(memoria_nodo)
        n = self.nodo()
        with self.assertRaisesRegex(RuntimeError, "no es quien escucha"):
            n.arrancar()


if __name__ == "__main__":
    unittest.main()
