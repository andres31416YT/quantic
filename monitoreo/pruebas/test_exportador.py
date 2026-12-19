"""Pruebas de monitoreo/exportador.py: contra un `quanticd` regtest real (127.0.0.1, carpeta
temporal, se apaga al terminar) y contra RPC falsos. Datos de prueba, sin valor.

Antes: cargo build -p quantic-node   (o QUANTICD=ruta). Sin el binario, fallan; no se saltan.
Uso: python3 -m unittest discover -s monitoreo/pruebas -v
"""
import hashlib
import hmac
import importlib.util
import json
import os
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer

RAIZ = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
EXPORTADOR = os.path.join(RAIZ, "monitoreo", "exportador.py")
QUANTICD = os.environ.get("QUANTICD", os.path.join(RAIZ, "target", "debug", "quanticd"))
_spec = importlib.util.spec_from_file_location("exportador", EXPORTADOR)
ex = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ex)

CLAVE = "PRUEBA-NO-USAR"
# Direcciones regtest de las frases públicas de prueba de BIP-39.
DIR_A = "rqt1qy873cx22v4r27myyg2nd5kedkx04hukksgyandurzd8ssx2v43vyc69chp77a9n3z3r0c7qrl3vu2st4musk"
DIR_B = "rqt1qxm8ldnmspfc2xgfq9a2xx6kvl78zhd0ms4ct8ex94lkfzsamxhewcrcluewmjd4xee0l8fzw98zt0glus2nk"


def puerto_libre():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def esperar(que, ok, plazo=60):
    fin = time.time() + plazo
    while time.time() < fin:
        if ok():
            return
        time.sleep(0.2)
    raise AssertionError(f"tiempo agotado: {que}")


def leer(puerto):
    with urllib.request.urlopen(f"http://127.0.0.1:{puerto}/metrics", timeout=15) as r:
        assert r.status == 200
        t = r.read().decode()
    valores = {k: float(v) for k, v in re.findall(r"^quantic_(\w+) (\S+)$", t, re.M)}
    info = re.search(r'^quantic_best_block_info\{network="(\w+)",hash="(\w+)"\} 1$', t, re.M)
    return valores, info and info.groups()


class Nodo:
    def __init__(self, dir_, nombre):
        self.p2p, self.rpc = puerto_libre(), puerto_libre()
        datos = os.path.join(dir_, nombre)
        sal = "sal0"
        h = hmac.new(sal.encode(), CLAVE.encode(), hashlib.sha256).hexdigest()
        cfg = datos + ".toml"
        with open(cfg, "w") as f:
            f.write(f"network = 'regtest'\ndatadir = '{datos}'\nlisten = '127.0.0.1:{self.p2p}'\n"
                    f"rpc_listen = '127.0.0.1:{self.rpc}'\ndnsseed = false\nfixedseeds = false\n"
                    f"rpcauth = ['monitoreo:{sal}${h}']\n"
                    f"rpcwhitelist = ['monitoreo:{','.join(ex.METODOS)}']\n")
        self.proceso = subprocess.Popen([QUANTICD, "--config", cfg],
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.cookie = os.path.join(datos, "regtest", ".cookie")
        self.solo_lectura = ex.Rpc("127.0.0.1", self.rpc, "monitoreo", CLAVE)
        esperar("el nodo arranca", self.listo)

    def listo(self):
        try:
            with open(self.cookie) as f:
                self.todo = ex.Rpc("127.0.0.1", self.rpc, "__cookie__", f.read())
            self("getblockchaininfo")
            return True
        except (OSError, ex.ErrorRpc):
            return False

    def __call__(self, metodo, *params):
        return ex.exigir(self.todo.lote([(metodo, list(params))])[0])

    def parar(self):
        self.proceso.kill()
        self.proceso.wait()


class ConNodo(unittest.TestCase):
    def setUp(self):
        self.assertTrue(os.path.exists(QUANTICD), f"falta {QUANTICD}: cargo build -p quantic-node")
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.dir = d.name

    def nodo(self, nombre):
        n = Nodo(self.dir, nombre)
        self.addCleanup(n.parar)
        return n

    def exportar(self, nodo):
        clave = os.path.join(self.dir, "clave")
        with open(clave, "w") as f:
            f.write(CLAVE + "\n")
        puerto = puerto_libre()
        p = subprocess.Popen([sys.executable, "-I", EXPORTADOR, "--rpc", f"127.0.0.1:{nodo.rpc}",
                              "--usuario", "monitoreo", "--contrasena-archivo", clave,
                              "--escuchar", f"127.0.0.1:{puerto}"], stderr=subprocess.PIPE)
        self.addCleanup(p.stderr.close)
        self.addCleanup(p.wait)
        self.addCleanup(p.kill)
        self.assertIn(b"/metrics", p.stderr.readline())
        self.exportador = p
        return puerto

    def test_metricas_reorganizacion_y_caida(self):
        a, b = self.nodo("a"), self.nodo("b")
        a("generatetoaddress", 8, DIR_A)
        b("generatetoaddress", 10, DIR_B)
        puerto = self.exportar(a)

        m, info = leer(puerto)
        punta = a("getbestblockhash")
        self.assertEqual(info, ("regtest", punta))
        cab, bloque = a("getblockheader", punta), a("getblock", punta, 1)
        ahora = m.pop("seconds_since_last_block")
        self.assertTrue(0 <= ahora <= max(0, time.time() - cab["time"]) + 1, ahora)
        self.assertEqual(m, {
            "up": 1, "block_height": 8, "difficulty": ex.dificultad(cab["bits"]),
            "last_block_timestamp_seconds": cab["time"], "last_block_size_bytes": bloque["size"],
            "peers": 0, "mempool_transactions": 0, "mempool_bytes": 0, "safe_mode": 0,
            "reorganizations_total": 0, "deep_reorganizations_total": 0,
            "last_reorganization_depth_blocks": 0, "exporter_rpc_failures_total": 0,
        })

        # `a` conoce la rama de `b`, con más trabajo: deshace sus 8 bloques.
        a("addnode", f"127.0.0.1:{b.p2p}", "add")
        esperar("a sigue a b", lambda: a("getbestblockhash") == b("getbestblockhash"))
        m, info = leer(puerto)
        self.assertEqual(info[1], b("getbestblockhash"))
        self.assertEqual(m["block_height"], 10)
        self.assertIn(m["peers"], (1, 2))  # `b` puede conectarse también a `a`
        self.assertEqual((m["reorganizations_total"], m["deep_reorganizations_total"],
                          m["last_reorganization_depth_blocks"]), (1, 1, 8))
        # Un bloque más que extiende la cadena no es una reorganización.
        a("generatetoaddress", 1, DIR_A)
        m, _ = leer(puerto)
        self.assertEqual((m["block_height"], m["reorganizations_total"]), (11, 1))

        # Nodo caído: el exportador sigue, lo dice, y no repite datos viejos del nodo.
        a.parar()
        for i in (1, 2):
            m, info = leer(puerto)
            self.assertEqual(m, {"up": 0, "reorganizations_total": 1,
                                 "deep_reorganizations_total": 1,
                                 "last_reorganization_depth_blocks": 8,
                                 "exporter_rpc_failures_total": i})
            self.assertIsNone(info)
        self.assertIsNone(self.exportador.poll())

    def test_la_credencial_solo_lee(self):
        n = self.nodo("a")
        for m in ("generatetoaddress", "sendrawtransaction", "addnode", "setban", "getnewaddress"):
            with self.assertRaisesRegex(ex.ErrorRpc, "HTTP 403"):
                n.solo_lectura.lote([(m, [])])


class SinNodo(unittest.TestCase):
    def falso(self, responder):
        """RPC falso: `responder(lote)` devuelve los bytes de la respuesta."""
        class M(BaseHTTPRequestHandler):
            def do_POST(self):
                lote = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                cuerpo = responder(lote)
                self.send_response(200)
                self.send_header("Content-Length", str(len(cuerpo)))
                self.end_headers()
                try:
                    self.wfile.write(cuerpo)
                except OSError:
                    pass

            def log_message(self, *_):
                pass

        s = HTTPServer(("127.0.0.1", 0), M)
        threading.Thread(target=s.serve_forever, daemon=True).start()
        self.addCleanup(s.server_close)
        self.addCleanup(s.shutdown)
        return ex.Estado(ex.Rpc("127.0.0.1", s.server_address[1], "u", "c"))

    def test_respuestas_rotas_no_tumban_el_exportador(self):
        for cuerpo in (b"", b"no es json", b"null", b"[]", b"{}", b'[{"id":0}]',
                       b'[{"id":0,"result":null},{"id":1,"result":null},{"id":2,"result":null}]',
                       b'[{"id":0,"error":"x"},{"id":1,"result":{}},{"id":2,"result":0}]'):
            t = self.falso(lambda _, c=cuerpo: c).metricas()
            self.assertIn("\nquantic_up 0.0\n", t, cuerpo)
            self.assertNotIn("quantic_peers ", t, cuerpo)

    def test_nodo_que_no_contesta(self):
        viejo, ex.PLAZO = ex.PLAZO, 0.3
        self.addCleanup(setattr, ex, "PLAZO", viejo)
        e = self.falso(lambda _: time.sleep(1) or b"")
        self.assertIn("\nquantic_up 0.0\n", e.metricas())

    def test_red_sin_genesis(self):
        r = {"getblockchaininfo": {"network": "Testnet", "blocks": None, "bestblockhash": None,
                                   "safe_mode": False},
             "getmempoolinfo": {"size": 0, "bytes": 0}, "getconnectioncount": 3}
        t = self.falso(lambda lote: json.dumps(
            [{"id": x["id"], "result": r[x["method"]]} for x in lote]).encode()).metricas()
        self.assertIn("\nquantic_up 1.0\n", t)
        self.assertIn("\nquantic_peers 3.0\n", t)
        self.assertNotIn("quantic_block_height", t)

    def test_red_con_caracteres_raros_no_se_publica(self):
        r = {"getblockchaininfo": {"network": 'x"} 1', "blocks": 0, "bestblockhash": "aa",
                                   "safe_mode": False},
             "getmempoolinfo": {"size": 0, "bytes": 0}, "getconnectioncount": 3,
             "getblockheader": {"bits": "1d00ffff", "time": 1}, "getblock": {"size": 1},
             "getblockhash": "aa"}
        t = self.falso(lambda lote: json.dumps(
            [{"id": x["id"], "result": r[x["method"]]} for x in lote]).encode()).metricas()
        self.assertIn("\nquantic_up 0.0\n", t)
        self.assertNotIn("network=", t)

    def test_profundidad(self):
        v = {h: f"a{h}" for h in range(5, 11)}
        self.assertEqual(ex.profundidad({}, v), 0)
        self.assertEqual(ex.profundidad(v, v), 0)
        self.assertEqual(ex.profundidad(v, {**v, 11: "a11"}), 0)
        self.assertEqual(ex.profundidad(v, {**v, 9: "b9", 10: "b10", 11: "b11"}), 2)
        # Saltó más que la ventana: alcanza con que la punta vieja siga en la cadena.
        self.assertEqual(ex.profundidad(v, {10: "a10", 200: "a200"}), 0)
        self.assertEqual(ex.profundidad(v, {h: f"b{h}" for h in range(5, 12)}), 6)

    def test_dificultad(self):
        self.assertEqual(ex.dificultad("1d00ffff"), 1)
        self.assertAlmostEqual(ex.dificultad("1b0404cb"), 16307.420938523983)

    def test_argumentos_inseguros_se_rechazan(self):
        with tempfile.NamedTemporaryFile("w") as f:
            base = ["--contrasena-archivo", f.name]
            casos = [
                (["--rpc", "10.0.0.5:9734", "--usuario", "m"], "túnel SSH"),
                (["--rpc", "0.0.0.0:9734", "--usuario", "m"], "túnel SSH"),
                (["--rpc", "nodo.example:9734", "--usuario", "m"], "no es ip:puerto"),
                (["--rpc", "127.0.0.1:9734", "--usuario", "__cookie__"], "la cookie puede todo"),
                (["--rpc", "127.0.0.1:9734", "--usuario", "m", "--escuchar", "0.0.0.0:9736"],
                 "--escuchar-fuera-de-localhost"),
            ]
            for args, mensaje in casos:
                r = subprocess.run([sys.executable, "-I", EXPORTADOR, *base, *args],
                                   capture_output=True, text=True, timeout=30)
                self.assertEqual(r.returncode, 2, args)
                self.assertIn(mensaje, r.stderr)


if __name__ == "__main__":
    unittest.main()
