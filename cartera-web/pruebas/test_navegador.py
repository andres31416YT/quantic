"""La cartera web en Firefox sin interfaz, contra su servidor y un `quanticd` regtest efímero.
Todo en 127.0.0.1 y en una carpeta temporal; se apaga al terminar. Datos PRUEBA-NO-USAR.

Entre el navegador y el servidor hay un intermediario que anota cada petición: así se comprueba
que la frase y la contraseña no salen del navegador.

Antes: cartera-web/compilar.sh && cargo build -p quantic-node -p quantic-cli -p quantic-cartera-web
Necesita Firefox y geckodriver. Sin algo de esto falla; no se salta.
Uso: python3 -m unittest discover -s cartera-web/pruebas -v
"""
import hashlib
import hmac
import http.client
import itertools
import json
import os
import shutil
import socket
import subprocess
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

RAIZ = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BIN = os.path.join(RAIZ, "target", "debug")
DIST = os.path.join(RAIZ, "cartera-web", "dist")
CLAVE_RPC = "PRUEBA-NO-USAR"
CONTRASENA = "PRUEBA-NO-USAR-navegador"
# Frases de PRUEBA (vectores públicos de BIP-39): nunca con fondos reales.
FRASE_A = "zoo " * 23 + "vote"
FRASE_B = "abandon " * 23 + "art"
METODOS = ["getblockchaininfo", "getmempoolinfo", "estimatefee", "scanutxos", "scanhistory",
           "sendrawtransaction"]
ELEMENTO = "element-6066-11e4-a52e-4f735466cecf"


_puertos = itertools.count(10_000 + os.getpid() % 200 * 40)


def puerto_libre():
    """Por debajo del rango efímero: el sistema no se lo da a otra conexión antes de usarlo."""
    for p in _puertos:
        if p in (19733, 19734):
            continue
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", p))
                return p
            except OSError:
                continue


def esperar(que, f, plazo=60):
    fin, ultimo = time.time() + plazo, None
    while time.time() < fin:
        try:
            v = f()
            if v:
                return v
        except (OSError, http.client.HTTPException, AssertionError) as e:
            ultimo = e
        time.sleep(0.1)
    raise AssertionError(f"tiempo agotado: {que} ({ultimo})")


def pedir(puerto, metodo, ruta, cuerpo=None, cabeceras=None):
    c = http.client.HTTPConnection("127.0.0.1", puerto, timeout=60)
    try:
        c.request(metodo, ruta, cuerpo, cabeceras or {})
        r = c.getresponse()
        return r.status, r.getheaders(), r.read()
    finally:
        c.close()


class Navegador:
    """Lo justo del protocolo WebDriver."""

    def __init__(self, puerto):
        self.puerto = puerto
        r = self._("POST", "/session", {"capabilities": {"alwaysMatch": {
            "browserName": "firefox", "moz:firefoxOptions": {"args": ["-headless"]}}}})
        self.sesion = f"/session/{r['sessionId']}"
        self("POST", "/timeouts", {"script": 60000})

    def _(self, metodo, ruta, cuerpo=None):
        datos = None if cuerpo is None else json.dumps(cuerpo)
        c, _, b = pedir(self.puerto, metodo, ruta, datos, {"Content-Type": "application/json"})
        v = json.loads(b)["value"]
        if c != 200:
            raise AssertionError(f"{ruta}: {v['error']}: {v['message']}")
        return v

    def __call__(self, metodo, ruta, cuerpo=None):
        return self._(metodo, self.sesion + ruta, cuerpo)

    def js(self, codigo, *args):
        return self("POST", "/execute/sync", {"script": codigo, "args": list(args)})

    def js_async(self, codigo, *args):
        """Corre `codigo` como función asíncrona; su error vuelve como {"error": …}."""
        return self("POST", "/execute/async", {"args": list(args), "script":
                    "const fin = arguments[arguments.length - 1];"
                    f"(async (...args) => {{ {codigo} }})(...arguments)"
                    ".then(fin, (e) => fin({ error: e.message }));"})

    def elemento(self, css):
        return self("POST", "/element", {"using": "css selector", "value": css})[ELEMENTO]

    def pulsar(self, css):
        self("POST", f"/element/{self.elemento(css)}/click", {})

    def escribir(self, css, texto):
        e = self.elemento(css)
        self("POST", f"/element/{e}/clear", {})
        self("POST", f"/element/{e}/value", {"text": texto})

    def texto(self, css):
        return self("GET", f"/element/{self.elemento(css)}/text")

    def visible(self, css):
        return self("GET", f"/element/{self.elemento(css)}/displayed")


class Cartera(unittest.TestCase):
    def setUp(self):
        for f in [os.path.join(BIN, b) for b in ("quanticd", "quantic-cli", "quantic-cartera-web")
                  ] + [os.path.join(DIST, "nucleo_bg.wasm")]:
            self.assertTrue(os.path.exists(f), f"falta {f}")
        self.assertTrue(shutil.which("geckodriver"), "falta geckodriver")
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.dir = d.name
        self.salidas = []
        self.nodo()
        self.servidor()
        self.intermediario()
        p = puerto_libre()
        self.arrancar("geckodriver", "--port", str(p), "--websocket-port", str(puerto_libre()))
        esperar("geckodriver", lambda: pedir(p, "GET", "/status")[0] == 200)
        self.n = Navegador(p)
        self.addCleanup(lambda: self.n("DELETE", ""))
        self.n("POST", "/url", {"url": f"http://127.0.0.1:{self.entrada}/"})

    def arrancar(self, *orden):
        p = subprocess.Popen(orden, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(p.wait)
        self.addCleanup(p.terminate)

    def archivo(self, nombre, texto):
        ruta = os.path.join(self.dir, nombre)
        with open(os.open(ruta, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as f:
            f.write(texto)
        return ruta

    def nodo(self):
        self.rpc = puerto_libre()
        h = hmac.new(b"sal", CLAVE_RPC.encode(), hashlib.sha256).hexdigest()
        cfg = self.archivo("nodo.toml", f"""
network = 'regtest'
datadir = '{self.dir}/datos'
listen = '127.0.0.1:{puerto_libre()}'
rpc_listen = '127.0.0.1:{self.rpc}'
dnsseed = false
fixedseeds = false
rpcauth = ['cartera-web:sal${h}']
rpcwhitelist = ['cartera-web:{",".join(METODOS)}']
""")
        self.arrancar(os.path.join(BIN, "quanticd"), "--config", cfg)
        esperar("el nodo", lambda: self.llamar("getblockchaininfo"))

    def llamar(self, metodo, *params):
        with open(f"{self.dir}/datos/regtest/.cookie") as f:
            token = f.read().strip()
        c, _, b = pedir(self.rpc, "POST", "/", json.dumps(
            {"jsonrpc": "2.0", "id": 1, "method": metodo, "params": list(params)}),
            {"Content-Type": "application/json", "Authorization": f"Bearer {token}"})
        v = json.loads(b) if c == 200 else {"error": c}
        self.assertIsNone(v.get("error"), v)
        return v["result"]

    def servidor(self):
        self.web = puerto_libre()
        cfg = self.archivo("web.toml", f"""
archivos = '{DIST}'
[servidor]
red = 'regtest'
escuchar = '127.0.0.1:{self.web}'
peticiones_por_minuto = 500
rpc = 'http://127.0.0.1:{self.rpc}'
rpc_usuario = 'cartera-web'
rpc_contrasena_archivo = '{self.archivo("clave", CLAVE_RPC)}'
""")
        self.arrancar(os.path.join(BIN, "quantic-cartera-web"), "--config", cfg)
        esperar("el servidor", lambda: pedir(self.web, "GET", "/")[0] == 200)

    def intermediario(self):
        prueba = self

        class Anota(BaseHTTPRequestHandler):
            def reenviar(self):
                cuerpo = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                prueba.salidas.append((self.command, self.path, str(self.headers), cuerpo.decode()))
                c, h, b = pedir(prueba.web, self.command, self.path, cuerpo, dict(self.headers))
                self.send_response_only(c)
                for k, v in h:
                    if k.lower() not in ("transfer-encoding", "connection"):
                        self.send_header(k, v)
                self.end_headers()
                self.wfile.write(b)

            do_GET = do_POST = reenviar

            def log_message(self, *_):
                pass

        s = ThreadingHTTPServer(("127.0.0.1", 0), Anota)
        threading.Thread(target=s.serve_forever, daemon=True).start()
        self.addCleanup(s.server_close)
        self.addCleanup(s.shutdown)
        self.entrada = s.server_port

    # --- ayudas ---
    def ver(self, pantalla):
        esperar(f"la pantalla {pantalla}: {self.n.texto('#mensaje')}",
                lambda: self.n.visible(f"#{pantalla}"))

    def mensaje(self, parte):
        esperar(f"el mensaje «{parte}»", lambda: parte in self.n.texto("#mensaje"))

    def listo(self):
        """La última operación terminó: vuelven los botones."""
        esperar("los botones", lambda: self.n.js(
            "return !document.querySelector('button:disabled')"))

    def direcciones_cli(self, red, frase, n):
        r = subprocess.run(
            [os.path.join(BIN, "quantic-cli"), "--network", red, "address", "--listar", str(n),
             "--sin-nodo", "--frase-archivo", self.archivo("frase", frase)],
            capture_output=True, text=True, check=True)
        return [l.split()[1] for l in r.stdout.splitlines()]

    def proteger(self):
        self.ver("proteger")
        self.n.escribir("#nueva", CONTRASENA)
        self.n.escribir("#repetida", CONTRASENA)
        self.n.pulsar("#proteger button")

    def guardada(self):
        return self.n.js("return localStorage.getItem('quantic-cartera-web-regtest')")

    # --- pruebas ---
    def test_wasm_deriva_como_la_cli_y_bloquea_mainnet(self):
        for red, frase in [("regtest", FRASE_A), ("testnet", FRASE_B)]:
            r = self.n.js_async("""
                const m = await import("./nucleo.js");
                await m.default();
                const a = new m.App(args[0]);
                a.restaurar(args[1], "");
                a.guardar(args[2]);
                return a.direcciones(5);""", red, frase, CONTRASENA)
            self.assertEqual(r, self.direcciones_cli(red, frase, 5))
        r = self.n.js_async("""
            const m = await import("./nucleo.js");
            await m.default();
            new m.App("mainnet");""")
        self.assertIn("no funciona en mainnet", r["error"])

    def test_crear_comprobar_guardar_y_borrar(self):
        n = self.n
        self.ver("inicio")
        self.assertIn("no funciona en mainnet", " ".join(n.texto(".aviso").split()))
        n.pulsar("#ir-crear")
        self.ver("anotar")
        palabras = esperar("la frase", lambda: n.js(
            "return [...document.querySelectorAll('#palabras li')].map((l) => l.textContent)"))
        self.assertEqual(len(palabras), 24)
        self.listo()
        n.pulsar("#ir-comprobar")
        self.ver("comprobar")
        self.listo()
        pedidas = n.js("return [...document.querySelectorAll('#pedidas label')]"
                       ".map((l) => +l.textContent.match(/\\d+/)[0])")
        self.assertEqual(len(pedidas), 3)

        def responder(malas):
            for i, p in enumerate(pedidas):
                n.escribir(f"#pedidas label:nth-child({i + 1}) input",
                           "mal" if malas else palabras[p - 1])
            n.pulsar("#comprobar button")
        responder(True)
        self.mensaje("no coincide")
        self.listo()
        responder(False)
        self.proteger()
        self.ver("cartera")
        self.listo()
        # Lo guardado va cifrado y la frase ya no está en la página.
        caja = json.loads(self.guardada())
        self.assertEqual((caja["red"], caja["kdf"]), ("regtest", "argon2id-64MiB-3-1"))
        pagina = n.js("return document.documentElement.outerHTML"
                      " + [...document.querySelectorAll('input, textarea')].map((c) => c.value)")
        self.assertNotIn(" ".join(palabras), pagina)
        self.assertFalse(n.js("return document.querySelector('#palabras li') !== null"))

        n.pulsar("#cartera .borrar")
        n.escribir("#escriba", "no")
        n.pulsar("#borrar button")
        self.assertIsNotNone(self.guardada())
        n.escribir("#escriba", "BORRAR")
        n.pulsar("#borrar button")
        self.ver("inicio")
        self.assertIsNone(self.guardada())
        self.nada_secreto(" ".join(palabras))

    def test_restaurar_recibir_enviar_y_bloquear(self):
        n = self.n
        dir_a, dir_b = (self.direcciones_cli("regtest", f, 2) for f in (FRASE_A, FRASE_B))
        self.ver("inicio")
        self.listo()
        n.pulsar("#ir-restaurar")
        n.escribir("#frase", "zoo zoo zoo")
        n.pulsar("#restaurar button")
        self.mensaje("frase de recuperación inválida")
        self.listo()
        n.escribir("#frase", FRASE_A)
        n.pulsar("#restaurar button")
        self.proteger()
        self.ver("cartera")
        self.listo()
        self.assertEqual(n.texto("#direccion"), dir_a[0])
        self.assertTrue(n.js("const q = document.getElementById('qr'); return q.width > 40 && "
                             "q.getContext('2d').getImageData(4, 4, 1, 1).data[0] === 0"))

        self.llamar("generatetoaddress", 101, dir_a[0])
        n.pulsar("#actualizar")
        esperar("el saldo", lambda: n.texto("#confirmado") not in ("—", "0.00000000"))
        self.listo()
        self.assertEqual(n.texto("#direccion"), dir_a[1])

        def preparar(destino, monto):
            n.escribir("#destino", destino)
            n.escribir("#monto", monto)
            n.pulsar("#enviar button")
        # Direcciones del mismo destino en otras redes.
        otra = self.direcciones_cli("testnet", FRASE_B, 1)[0]
        preparar(otra, "1")
        self.mensaje("la dirección es de testnet")
        self.listo()
        otra = self.direcciones_cli("mainnet", FRASE_B, 1)[0]
        preparar(otra, "1")
        self.mensaje("la dirección es de mainnet")
        self.listo()

        preparar(dir_b[0], "1.5")
        esperar("el resumen", lambda: n.visible("#revisar"))
        self.listo()
        r = {k: n.texto(f"#r-{k}") for k in ("red", "destino", "monto", "tarifa", "total")}
        self.assertEqual((r["red"], r["destino"], r["monto"]), ("regtest", dir_b[0], "1.50000000"))
        q = lambda s: int(s.replace(".", ""))
        self.assertGreater(q(r["tarifa"]), 0)
        self.assertEqual(q(r["total"]), q(r["monto"]) + q(r["tarifa"]))
        n.pulsar("#cancelar")
        self.assertEqual(self.llamar("getrawmempool"), [])
        preparar(dir_b[0], "1.5")
        esperar("el resumen", lambda: n.visible("#revisar"))
        self.listo()
        self.assertEqual(self.llamar("getrawmempool"), [], "revisar no envía")
        n.pulsar("#confirmar")
        self.mensaje("Enviado. Transacción: ")
        txid = n.texto("#mensaje").split()[-1]
        # El nodo comprobó las dos firmas hechas en WebAssembly.
        self.assertEqual(self.llamar("getrawmempool"), [txid])
        self.llamar("generatetoaddress", 1, dir_a[0])
        self.assertEqual(self.llamar("getrawmempool"), [])
        self.assertIn(txid, n.texto("#movimientos"))

        # Bloquear, contraseña mala, recargar y abrir.
        self.listo()
        n.pulsar("#bloquear")
        self.ver("abrir")
        self.assertNotIn(txid, n.js("return document.body.textContent"))
        n.escribir("#contrasena", "otra contraseña")
        n.pulsar("#abrir button")
        self.mensaje("contraseña incorrecta")
        n("POST", "/refresh", {})
        self.ver("abrir")
        self.listo()
        n.escribir("#contrasena", CONTRASENA)
        n.pulsar("#abrir button")
        self.ver("cartera")
        esperar("los movimientos", lambda: txid in n.texto("#movimientos"))
        self.nada_secreto(FRASE_A.strip())
        enviadas = [json.loads(c) for m, _, _, c in self.salidas if m == "POST"]
        self.assertEqual([e["method"] for e in enviadas].count("sendrawtransaction"), 1)

    def nada_secreto(self, frase):
        """Todo lo que salió del navegador: archivos fijos y los seis métodos, sin secretos."""
        self.assertTrue(any(m == "POST" for m, *_ in self.salidas))
        for metodo, ruta, cabeceras, cuerpo in self.salidas:
            todo = " ".join((ruta, cabeceras, cuerpo))
            for x in (frase, " ".join(frase.split()[:3]), CONTRASENA,
                      frase.encode().hex(), CONTRASENA.encode().hex()):
                self.assertNotIn(x, todo)
            if metodo == "POST":
                self.assertEqual(ruta, "/rpc")
                c = json.loads(cuerpo)
                self.assertEqual(set(c), {"method", "params"})
                self.assertIn(c["method"], METODOS)


if __name__ == "__main__":
    unittest.main()
