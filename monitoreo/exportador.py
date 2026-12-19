#!/usr/bin/env python3
"""Exportador Prometheus de un nodo Quantic. Corre FUERA del nodo y solo lee su RPC.

Solo se conecta a una dirección de loopback (127.0.0.1 o ::1): para un nodo en otra máquina,
abra antes un túnel SSH. Usa un usuario de `rpcauth` limitado por `rpcwhitelist` a METODOS, nunca
la cookie del nodo. Si el RPC no responde, sigue en pie y publica `quantic_up 0`.
Ver docs/monitoreo.md. Python ≥ 3.10, solo biblioteca estándar.

Uso: exportador.py --rpc 127.0.0.1:29734 --usuario monitoreo --contrasena-archivo RUTA
"""
import argparse
import base64
import http.client
import ipaddress
import json
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

# Todos los métodos que llama: es la `rpcwhitelist` que necesita, y ninguno escribe.
METODOS = ("getblockchaininfo", "getmempoolinfo", "getconnectioncount", "getblockheader",
           "getblock", "getblockhash")
PLAZO = 3  # s por petición; una lectura hace dos como mucho (scrape_timeout: 10 s)
MAX_RESPUESTA = 32 * 1024 * 1024
VENTANA = 64  # bloques recordados; el nodo no reorganiza más de 20
PROFUNDA = 6  # una reorganización de más bloques que esto cuenta como profunda
OBJETIVO_1 = 0xFFFF << 208  # dificultad 1, como en Bitcoin


class ErrorRpc(Exception):
    pass


def direccion(texto):
    """`ip:puerto` con una IP literal (`[::1]:puerto` en IPv6)."""
    ip, sep, puerto = texto.rpartition(":")
    try:
        if not sep or (":" in ip and not (ip.startswith("[") and ip.endswith("]"))):
            raise ValueError
        ip, puerto = ipaddress.ip_address(ip.strip("[]")), int(puerto)
        if not 0 <= puerto < 65536:
            raise ValueError
    except ValueError:
        raise argparse.ArgumentTypeError(f"{texto!r} no es ip:puerto") from None
    return ip, puerto


def direccion_rpc(texto):
    ip, puerto = direccion(texto)
    if not ip.is_loopback:
        raise argparse.ArgumentTypeError(
            f"{ip} no es loopback: el RPC no va cifrado. Use 127.0.0.1 o un túnel SSH")
    return ip, puerto


class Rpc:
    def __init__(self, ip, puerto, usuario, contrasena):
        self.destino = (str(ip), puerto)
        cred = base64.b64encode(f"{usuario}:{contrasena}".encode()).decode()
        self.cabeceras = {"Authorization": f"Basic {cred}", "Content-Type": "application/json"}

    def lote(self, llamadas):
        """Ejecuta [(método, parámetros)] en un lote. Cada resultado, o ErrorRpc en su lugar."""
        cuerpo = [{"jsonrpc": "2.0", "id": i, "method": m, "params": p}
                  for i, (m, p) in enumerate(llamadas)]
        con = http.client.HTTPConnection(*self.destino, timeout=PLAZO)
        try:
            con.request("POST", "/", json.dumps(cuerpo), self.cabeceras)
            r = con.getresponse()
            if r.status != 200:
                raise ErrorRpc(f"HTTP {r.status}")
            datos = r.read(MAX_RESPUESTA + 1)
        finally:
            con.close()
        if len(datos) > MAX_RESPUESTA:
            raise ErrorRpc("respuesta demasiado grande")
        respuestas = json.loads(datos)
        if not isinstance(respuestas, list) or [x["id"] for x in respuestas] != list(
                range(len(llamadas))):
            raise ErrorRpc("respuesta inesperada")
        return [ErrorRpc(f"{m}: {x['error']}") if x.get("error") else x.get("result")
                for (m, _), x in zip(llamadas, respuestas)]


def exigir(valor):
    if isinstance(valor, ErrorRpc):
        raise valor
    return valor


def dificultad(bits):
    """Dificultad relativa a `0x1d00ffff`, a partir de `bits` en hex."""
    n = int(bits, 16)
    return OBJETIVO_1 / ((n & 0x7FFFFF) * 2.0 ** (8 * ((n >> 24) - 3)))


def profundidad(vieja, nueva):
    """Bloques de la ventana `vieja` {altura: id} que ya no están en la cadena `nueva`."""
    if not vieja:
        return 0
    comunes = [h for h, i in vieja.items() if nueva.get(h) == i]
    # Sin nada en común (otra cadena): se cuenta toda la ventana, como mínimo.
    return max(vieja) - (max(comunes) if comunes else min(vieja) - 1)


class Estado:
    """Lo que se recuerda entre lecturas. Los contadores empiezan en 0 al arrancar."""

    def __init__(self, rpc):
        self.rpc = rpc
        self.cerrojo = threading.Lock()
        self.ventana = {}
        self.punta = None
        self.bloque = {}
        self.reorgs = self.profundas = self.ultima = self.fallos = 0

    def leer(self):
        info, mempool, pares = map(exigir, self.rpc.lote(
            [("getblockchaininfo", []), ("getmempoolinfo", []), ("getconnectioncount", [])]))
        m = {
            "peers": pares,
            "mempool_transactions": mempool["size"],
            "mempool_bytes": mempool["bytes"],
            "safe_mode": int(info["safe_mode"]),
        }
        altura, punta = info["blocks"], info["bestblockhash"]
        if punta is None:  # red sin génesis: el nodo corre sin cadena
            return m, None
        if punta != self.punta:
            self.leer_punta(altura, punta)
        m.update(self.bloque)
        m["block_height"] = altura
        m["seconds_since_last_block"] = max(0, time.time() - m["last_block_timestamp_seconds"])
        return m, (info["network"].lower(), punta)

    def leer_punta(self, altura, punta):
        alturas = set(range(max(0, altura - VENTANA + 1), altura + 1))
        # La punta anterior, por si la cadena avanzó más que la ventana (sincronización).
        if self.ventana:
            alturas.add(max(self.ventana))
        alturas = sorted(alturas)
        cab, bloque, *ids = self.rpc.lote(
            [("getblockheader", [punta]), ("getblock", [punta, 1])]
            + [("getblockhash", [h]) for h in alturas])
        cab, bloque = exigir(cab), exigir(bloque)
        self.bloque = {
            "difficulty": dificultad(cab["bits"]),
            "last_block_timestamp_seconds": cab["time"],
            "last_block_size_bytes": bloque["size"],
        }
        nueva = {h: i for h, i in zip(alturas, ids) if isinstance(i, str)}
        if nueva.get(altura) != punta:
            return  # la punta cambió entre las dos peticiones: se compara en la próxima lectura
        n = profundidad(self.ventana, nueva)
        if n > 0:
            self.reorgs += 1
            self.profundas += n > PROFUNDA
            self.ultima = n
        self.ventana = {h: i for h, i in nueva.items() if h > altura - VENTANA}
        self.punta = punta

    def metricas(self):
        with self.cerrojo:
            try:
                m, info = self.leer()
                m["up"] = 1
                texto(m, info)  # valores con forma inesperada: también es un fallo del RPC
            # Cualquier fallo del nodo es un dato, no una caída del exportador.
            except Exception as e:  # noqa: BLE001
                print(f"no se pudo leer el RPC: {type(e).__name__}: {e}", file=sys.stderr)
                self.fallos += 1
                m, info = {"up": 0}, None
            m["reorganizations_total"] = self.reorgs
            m["deep_reorganizations_total"] = self.profundas
            m["last_reorganization_depth_blocks"] = self.ultima
            m["exporter_rpc_failures_total"] = self.fallos
        return texto(m, info)


AYUDA = {
    "up": "1 si el RPC del nodo respondió en esta lectura",
    "block_height": "Altura de la punta activa",
    "difficulty": "Dificultad de la punta, relativa a 0x1d00ffff",
    "last_block_timestamp_seconds": "Hora del encabezado de la punta (Unix)",
    "seconds_since_last_block": "Segundos desde la hora del encabezado de la punta",
    "last_block_size_bytes": "Bytes del último bloque",
    "peers": "Conexiones P2P listas",
    "mempool_transactions": "Transacciones en la mempool",
    "mempool_bytes": "Bytes de la mempool",
    "safe_mode": "1 si el nodo está en modo seguro (rama rival de más de 20 bloques)",
    "reorganizations_total": "Reorganizaciones vistas desde que arrancó el exportador",
    "deep_reorganizations_total": f"Reorganizaciones vistas de más de {PROFUNDA} bloques",
    "last_reorganization_depth_blocks": "Bloques deshechos en la última reorganización vista",
    "exporter_rpc_failures_total": "Lecturas en que el RPC falló",
}


def texto(m, info):
    """Formato de texto de Prometheus."""
    out = []
    for k, ayuda in AYUDA.items():
        if k in m:
            tipo = "counter" if k.endswith("_total") else "gauge"
            out += [f"# HELP quantic_{k} {ayuda}", f"# TYPE quantic_{k} {tipo}",
                    f"quantic_{k} {float(m[k])!r}"]
    if info:
        red, punta = info
        if not (red.isalnum() and punta.isalnum()):
            raise ErrorRpc("red o id de bloque con caracteres inesperados")
        out += ["# HELP quantic_best_block_info Id de la punta activa (siempre 1)",
                "# TYPE quantic_best_block_info gauge",
                f'quantic_best_block_info{{network="{red}",hash="{punta}"}} 1']
    return "\n".join(out) + "\n"


def servidor(escuchar, estado):
    class Manejador(BaseHTTPRequestHandler):
        timeout = 10

        def do_GET(self):
            if self.path != "/metrics":
                return self.send_error(404)
            cuerpo = estado.metricas().encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
            self.send_header("Content-Length", str(len(cuerpo)))
            self.end_headers()
            self.wfile.write(cuerpo)

        def log_message(self, *_):
            pass

    class Servidor(ThreadingHTTPServer):
        daemon_threads = True
        if escuchar[0].version == 6:
            import socket
            address_family = socket.AF_INET6

    return Servidor((str(escuchar[0]), escuchar[1]), Manejador)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--rpc", type=direccion_rpc, required=True, help="ip:puerto del RPC; solo loopback")
    ap.add_argument("--usuario", required=True, help="usuario de rpcauth con rpcwhitelist")
    ap.add_argument("--contrasena-archivo", required=True)
    ap.add_argument("--escuchar", type=direccion, default="127.0.0.1:9736",
                    help="dónde servir /metrics (por defecto 127.0.0.1:9736)")
    ap.add_argument("--escuchar-fuera-de-localhost", action="store_true",
                    help="permite --escuchar en otra dirección: /metrics no pide contraseña")
    a = ap.parse_args(argv)
    if a.usuario == "__cookie__":
        ap.error("la cookie puede todo: use un usuario de rpcauth con rpcwhitelist")
    if not a.escuchar[0].is_loopback and not a.escuchar_fuera_de_localhost:
        ap.error(f"{a.escuchar[0]} no es loopback: falta --escuchar-fuera-de-localhost")
    try:
        with open(a.contrasena_archivo, encoding="utf-8") as f:
            contrasena = f.read().strip()
    except OSError as e:
        ap.error(f"no se pudo leer la contraseña: {e}")
    srv = servidor(a.escuchar, Estado(Rpc(*a.rpc, a.usuario, contrasena)))
    print(f"métricas en http://{a.escuchar[0]}:{srv.server_address[1]}/metrics", file=sys.stderr, flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
