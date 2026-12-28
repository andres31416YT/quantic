#!/usr/bin/env python3.11
"""Piloto de medición para la tesis: Quantic, el control solo con Schnorr y bitcoind.

Los pilotos (--reps 5) son ensayos: sirven para afinar el método y estimar cuántas repeticiones
hacen falta, y no son el resultado de la tesis. Para la tesis quedan fijadas REPS_TESIS = 40
repeticiones por combinación de sistema y escenario (3 × 2 × 40 = 240 corridas), en una sola
sesión (una sola ejecución de este script, en una carpeta nueva) y en orden aleatorio.

Cada corrida arranca nodos regtest NUEVOS en 127.0.0.1, en una carpeta temporal, y los apaga al
terminar (también si algo falla). No se conecta a ninguna red pública.

Escenarios, con el mismo patrón de carga en los tres sistemas (transacciones de 1 entrada y
2 salidas, firmadas antes de medir):
  - igual: el mismo número de transacciones en un bloque (--n-igual).
  - lleno: más transacciones de las que caben en un bloque; se mide lo que entró.

Métricas por corrida:
  - bytes por transacción y por entrada (tamaño serializado completo y vbytes);
  - envío: transacciones y bytes por segundo aceptados por la mempool del nodo A;
  - latencia de propagación del bloque de A a B (B ya tiene las transacciones en su mempool);
  - verificación por bloque y por entrada, en un solo hilo:
      Quantic: `quantic-medicion verificar` (la función del consenso, fuera del nodo);
      bitcoind: la línea «Verify N txins» de -debug=bench en un nodo C con -blocksonly=1 y
      -par=1, que verifica el bloque entero al recibirlo.
    Son dos métodos distintos: el informe lo dice.
"""

from __future__ import annotations

REPS_TESIS = 40

import argparse
import base64
import csv
import http.client
import json
import math
import os
import random
import re
import shutil
import socket
import statistics
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
# Puertos fuera del rango efímero y la comprobación de quién escucha (`puertos.py`), los mismos
# que usa el arnés de resistencia.
from puertos import comprobar_que_escucha, puerto_libre  # noqa: E402,F401

CAMPOS = [
    "corrida", "orden", "sistema", "escenario", "rep", "n_generadas", "n_incluidas",
    "bytes_tx", "vbytes_tx", "bytes_entrada", "envio_s", "tx_por_s", "bytes_por_s",
    "latencia_ms", "verif_bloque_ms", "verif_entrada_us", "bytes_bloque", "carga_1min",
    "minado_ms", "espera_anuncio_ms", "anuncio_a_pedido_ms", "recepcion_ms", "validacion_ms",
    "ida_vuelta", "bytes_a_b", "latencia_desde_anuncio_ms", "hasta_anuncio_ms",
    # Duración de la corrida (arranque de nodos, carga y medición) y espera previa a que la
    # máquina quedara sin carga: para estimar cuánto tarda una sesión (`analisis.py`).
    "duracion_s", "espera_carga_s",
]
# Métricas que se resumen y para las que se estima el número de repeticiones.
METRICAS = [
    "bytes_tx", "vbytes_tx", "tx_por_s", "bytes_por_s", "latencia_ms",
    "verif_bloque_ms", "verif_entrada_us", "n_incluidas",
    "minado_ms", "espera_anuncio_ms", "anuncio_a_pedido_ms", "recepcion_ms", "validacion_ms",
    "latencia_desde_anuncio_ms", "hasta_anuncio_ms",
]


class Rpc:
    """JSON-RPC con una conexión persistente."""

    def __init__(self, puerto: int, auth: str, bearer: bool):
        self.puerto = puerto
        self.cab = {"Content-Type": "application/json"}
        if bearer:
            self.cab["Authorization"] = f"Bearer {auth}"
        else:
            self.cab["Authorization"] = "Basic " + base64.b64encode(auth.encode()).decode()
        self.c = self._conectar()

    def _conectar(self) -> http.client.HTTPConnection:
        # Sin Nagle: http.client manda encabezados y cuerpo por separado, y con el ACK diferido
        # cada llamada esperaría ~40 ms. Eso mediría el cliente, no el nodo.
        c = http.client.HTTPConnection("127.0.0.1", self.puerto, timeout=600)
        c.connect()
        c.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        return c

    def llamar(self, metodo: str, *params, ruta: str = "/"):
        cuerpo = json.dumps({"jsonrpc": "2.0", "id": 1, "method": metodo, "params": list(params)})
        for intento in range(2):
            try:
                self.c.request("POST", ruta, cuerpo, self.cab)
                r = self.c.getresponse()
                datos = r.read()
                break
            except (http.client.HTTPException, OSError):
                if intento:
                    raise
                self.c.close()
                self.c = self._conectar()
        v = json.loads(datos)
        if v.get("error"):
            raise RuntimeError(f"{metodo}: {v['error']}")
        return v["result"]


@dataclass
class Nodo:
    proc: subprocess.Popen
    rpc: Rpc
    p2p: int
    rpc_puerto: int
    dir: Path
    cookie: Path
    extra: dict = field(default_factory=dict)

    def parar(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(30)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()


def esperar_cookie(proc, cookie: Path, crear_rpc, log: Path, puertos: tuple[int, ...] = ()) -> Rpc:
    """Espera a que el nodo responda por RPC. Con `puertos`, además, que sea él quien escucha
    en ellos y no otro proceso que los tomó."""
    fin = time.time() + 90
    while time.time() < fin:
        if proc.poll() is not None:
            raise RuntimeError(f"el nodo terminó al arrancar:\n{log.read_text(errors='replace')[-3000:]}")
        if cookie.exists() and cookie.read_text().strip():
            r = crear_rpc(cookie.read_text().strip())
            try:
                r.llamar("getblockchaininfo")
            except Exception:
                time.sleep(0.1)
                continue
            try:
                comprobar_que_escucha(f"el nodo de {log.parent}", proc.pid, *puertos)
            except RuntimeError:
                # No se deja vivo un proceso que no es quien responde.
                proc.terminate()
                proc.wait(30)
                raise
            return r
        time.sleep(0.1)
    raise RuntimeError("el nodo no arrancó")


def quanticd(bin_: Path, dir_: Path, conecta: int) -> Nodo:
    dir_.mkdir(parents=True)
    p2p, rpcp = puerto_libre(), puerto_libre()
    cfg = dir_ / "q.toml"
    cfg.write_text(
        f"network = 'regtest'\ndatadir = '{dir_ / 'datos'}'\nlisten = '127.0.0.1:{p2p}'\n"
        f"rpc_listen = '127.0.0.1:{rpcp}'\nconnect = ['127.0.0.1:{conecta}']\n"
        "dnsseed = false\nfixedseeds = false\ntxindex = true\n"
    )
    log = dir_ / "salida.log"
    proc = subprocess.Popen([str(bin_), "--config", str(cfg)], stdout=log.open("w"),
                            stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    cookie = dir_ / "datos" / "regtest" / ".cookie"
    rpc = esperar_cookie(proc, cookie, lambda t: Rpc(rpcp, t, True), log, (p2p, rpcp))
    return Nodo(proc, rpc, p2p, rpcp, dir_, cookie)


def bitcoind(bin_dir: Path, dir_: Path, conecta: int, extra: list[str]) -> Nodo:
    dir_.mkdir(parents=True)
    p2p, rpcp = puerto_libre(), puerto_libre()
    log = dir_ / "salida.log"
    proc = subprocess.Popen(
        [str(bin_dir / "bitcoind"), "-regtest", f"-datadir={dir_}", "-listen=1", "-dnsseed=0",
         "-fixedseeds=0", "-discover=0", "-listenonion=0", "-natpmp=0", "-printtoconsole=0",
         f"-bind=127.0.0.1:{p2p}", f"-connect=127.0.0.1:{conecta}", "-rpcbind=127.0.0.1",
         "-rpcallowip=127.0.0.1", f"-rpcport={rpcp}", "-fallbackfee=0.0001",
         "-maxmempool=1000",
         # En regtest Bitcoin Core revisa toda la mempool después de cada transacción
         # (-checkmempool=1 por defecto), lo que hace cada envío O(tamaño de la mempool). Es una
         # comprobación de depuración, no parte de la validación: Quantic no tiene nada parecido.
         "-checkmempool=0", "-checkblockindex=0", *extra],
        stdout=log.open("w"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    cookie = dir_ / "regtest" / ".cookie"
    rpc = esperar_cookie(proc, cookie, lambda t: Rpc(rpcp, t, False), log, (p2p, rpcp))
    return Nodo(proc, rpc, p2p, rpcp, dir_, cookie)


def esperar(que: str, cond, limite=300.0, paso=0.05):
    fin = time.time() + limite
    while time.time() < fin:
        if cond():
            return
        time.sleep(paso)
    raise RuntimeError(f"tiempo agotado esperando {que}")


def a_b(b: Nodo, txs: list[str]):
    """Manda también a B las transacciones (sin medir). Los dos nodos limitan los anuncios por
    par (defensa contra DoS), así que con bloques llenos B no las recibiría todas por la red a
    tiempo. Con todas en su mempool, la latencia mide solo la propagación del bloque. Una que ya
    llegó por la red puede dar error: se ignora, y después se comprueba el total."""
    for t in txs:
        try:
            b.rpc.llamar("sendrawtransaction", t)
        except RuntimeError:
            pass


class Proxy:
    """Proxy TCP en 127.0.0.1 entre B y A que anota cada trozo que pasa: (hora, sentido, bytes).

    El P2P va cifrado en los dos programas, así que no se ven los mensajes: las etapas se deducen
    del sentido y del orden del tráfico. No cambia nada de lo que pasa por él."""

    def __init__(self, destino: int):
        import asyncio
        import threading
        self.destino = destino
        self.eventos: list[tuple[float, str, int]] = []
        self.bloqueo = threading.Lock()
        self.loop = asyncio.new_event_loop()
        listo = threading.Event()

        async def copiar(r, w, sentido):
            try:
                while True:
                    d = await r.read(65536)
                    if not d:
                        break
                    t = time.perf_counter()
                    with self.bloqueo:
                        self.eventos.append((t, sentido, len(d)))
                    w.write(d)
                    await w.drain()
            except (ConnectionError, OSError):
                pass
            finally:
                w.close()

        async def atender(r_b, w_b):
            r_a, w_a = await asyncio.open_connection("127.0.0.1", self.destino)
            for sk in (w_b.get_extra_info("socket"), w_a.get_extra_info("socket")):
                sk.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            await asyncio.gather(copiar(r_b, w_a, "B>A"), copiar(r_a, w_b, "A>B"))

        async def iniciar():
            # Un puerto fuera del rango efímero; si otro lo toma entre elegirlo y abrirlo, otro.
            for _ in range(100):
                p = puerto_libre()
                try:
                    self.servidor = await asyncio.start_server(atender, "127.0.0.1", p)
                    break
                except OSError:
                    continue
            self.puerto = p
            listo.set()

        def correr():
            asyncio.set_event_loop(self.loop)
            self.loop.run_until_complete(iniciar())
            self.loop.run_forever()

        self.hilo = threading.Thread(target=correr, daemon=True)
        self.hilo.start()
        listo.wait(10)

    def ultimo(self) -> float:
        with self.bloqueo:
            return self.eventos[-1][0] if self.eventos else 0.0

    def desde(self, t: float) -> list[tuple[float, str, int]]:
        with self.bloqueo:
            return [e for e in self.eventos if e[0] >= t]

    def parar(self):
        self.loop.call_soon_threadsafe(self.loop.stop)


def medir_bloque(prx: Proxy, a: "Nodo", b: "Nodo", minar) -> dict:
    """Mina un bloque en A y mide sus etapas hasta que B lo tiene como punta.

    Antes espera a que el enlace A-B quede en silencio (2 s sin tráfico, hasta 300 s), para que
    los anuncios de transacciones que todavía circulan no se confundan con el bloque."""
    esperar("enlace en silencio", lambda: time.perf_counter() - prx.ultimo() >= 2.0, 300, 0.1)
    t0 = time.perf_counter()
    bloque = minar()
    t1 = time.perf_counter()
    esperar("bloque en B", lambda: b.rpc.llamar("getbestblockhash") == bloque, 300, 0.001)
    t_punta = time.perf_counter()
    ev = [e for e in prx.desde(t0) if e[0] <= t_punta]
    a_b = [e for e in ev if e[1] == "A>B"]
    b_a = [e for e in ev if e[1] == "B>A"]
    anuncio = a_b[0][0] if a_b else float("nan")
    pedidos = [e for e in b_a if e[0] > anuncio]
    pedido = pedidos[0][0] if pedidos else float("nan")
    fin_rx = a_b[-1][0] if a_b else float("nan")
    ms = lambda x, y: (y - x) * 1e3  # noqa: E731
    return {
        "bloque": bloque,
        "latencia_ms": ms(t0, t_punta),
        "minado_ms": ms(t0, t1),
        # Desde que empieza la llamada que mina hasta el primer byte de A hacia B (incluye armar
        # el bloque). Y desde que la llamada vuelve: puede ser negativo, porque A puede anunciar
        # antes de contestar.
        "hasta_anuncio_ms": ms(t0, anuncio),
        "espera_anuncio_ms": ms(t1, anuncio),
        "anuncio_a_pedido_ms": ms(anuncio, pedido),
        "recepcion_ms": ms(pedido if pedido == pedido else anuncio, fin_rx),
        # Desde el último byte de A hasta que B lo tiene como punta: reconstruir y validar.
        "validacion_ms": ms(fin_rx, t_punta),
        # Veces que B contestó después de recibir algo de A: pedidos y respuestas en el camino.
        "ida_vuelta": sum(1 for i in range(1, len(ev))
                          if ev[i][1] == "B>A" and ev[i - 1][1] == "A>B" and ev[i][0] > anuncio),
        "bytes_a_b": sum(e[2] for e in a_b),
        "latencia_desde_anuncio_ms": ms(anuncio, t_punta),
    }


def carga() -> float:
    return os.getloadavg()[0]


# ------------------------------------------------------------------------------------ Quantic

def correr_quantic(binq: Path, binm: Path, tmp: Path, n: int) -> dict:
    a = quanticd(binq, tmp / "a", puerto_libre())
    b = prx = None
    try:
        prx = Proxy(a.p2p)
        b = quanticd(binq, tmp / "b", prx.puerto)
        esperar("pares", lambda: a.rpc.llamar("getconnectioncount") >= 1, 60)
        url = f"http://127.0.0.1:{a.rpc_puerto}"
        base = [str(binm), "--rpc", url, "--cookie", str(a.cookie)]
        direccion = json.loads(subprocess.check_output([str(binm), "direccion"]))["direccion"]
        # Monedas maduras de sobra para repartir.
        bloques = 100 + max(20, n // 200)
        a.rpc.llamar("generatetoaddress", bloques, direccion)
        arch = tmp / "txs.hex"
        g = json.loads(subprocess.check_output(base + ["generar", "--n", str(n), "--salida", str(arch)],
                                               timeout=3600))
        txs = arch.read_text().split()
        punta = a.rpc.llamar("getbestblockhash")
        esperar("B al día", lambda: b.rpc.llamar("getbestblockhash") == punta, 120)
        total = sum(len(t) // 2 for t in txs)
        t0 = time.perf_counter()
        for t in txs:
            a.rpc.llamar("sendrawtransaction", t)
        envio = time.perf_counter() - t0
        a_b(b, txs)
        esperar("mempool de B", lambda: len(b.rpc.llamar("getrawmempool")) >= len(txs), 120, 0.2)
        et = medir_bloque(prx, a, b, lambda: a.rpc.llamar("generatetoaddress", 1, direccion)[0])
        bloque = et.pop("bloque")
        v = json.loads(subprocess.check_output(base + ["verificar", "--bloque", bloque,
                                                       "--repeticiones", "3"], timeout=3600))
        return {
            "n_generadas": len(txs), "n_incluidas": v["txs"],
            "bytes_tx": g["bytes_tx"], "vbytes_tx": g["vbytes_tx"], "bytes_entrada": g["bytes_tx"],
            "envio_s": envio, "tx_por_s": len(txs) / envio, "bytes_por_s": total / envio,
            "verif_bloque_ms": v["ms_bloque"],
            "verif_entrada_us": v["us_entrada"], "bytes_bloque": v["bytes_bloque"], **et,
        }
    finally:
        for x in (b, a, prx):
            if x:
                x.parar()


# ------------------------------------------------------------------------------------ bitcoind

def correr_bitcoind(bin_dir: Path, tmp: Path, n: int) -> dict:
    a = bitcoind(bin_dir, tmp / "a", puerto_libre(), [])
    b = c = prx = None
    try:
        prx = Proxy(a.p2p)
        b = bitcoind(bin_dir, tmp / "b", prx.puerto, [])
        c = bitcoind(bin_dir, tmp / "c", a.p2p, ["-blocksonly=1", "-par=1", "-debug=bench"])
        esperar("pares", lambda: a.rpc.llamar("getconnectioncount") >= 2, 60)
        a.rpc.llamar("createwallet", "w")
        a.rpc.llamar("createwallet", "m")
        w = "/wallet/w"
        # Las monedas de la carga van a otra cartera («m»): así la cartera que reparte («w») no
        # las vuelve a gastar para pagar el reparto siguiente.
        wm = "/wallet/m"
        minero = a.rpc.llamar("getnewaddress", "", "bech32m", ruta=w)
        a.rpc.llamar("generatetoaddress", 101 + max(1, n // 2000), minero)
        # Reparto: salidas de 0.0002 BTC en direcciones taproot de la cartera, de a 1000.
        monedas = []
        hechas = 0
        while hechas < n:
            k = min(1000, n - hechas)
            dirs = [a.rpc.llamar("getnewaddress", "", "bech32m", ruta=wm) for _ in range(k)]
            txid = a.rpc.llamar("sendmany", "", {d: 0.0002 for d in dirs}, ruta=w)
            monedas.append(txid)
            hechas += k
            # Un bloque por reparto: la cartera encadena el cambio y la mempool de Bitcoin Core
            # limita el grupo de transacciones sin confirmar.
            a.rpc.llamar("generatetoaddress", 1, minero)
        nuestras = set(monedas)
        utxos = [u for u in a.rpc.llamar("listunspent", 1, 9999999, ruta=wm)
                 if u["txid"] in nuestras and abs(u["amount"] - 0.0002) < 1e-12][:n]
        if len(utxos) < n:
            raise RuntimeError(f"solo {len(utxos)} monedas de {n}")
        destino = a.rpc.llamar("getnewaddress", "", "bech32m", ruta=w)
        cambio = a.rpc.llamar("getrawchangeaddress", "bech32m", ruta=w)
        txs, pesos, vbs = [], [], []
        for u in utxos:
            cruda = a.rpc.llamar("createrawtransaction", [{"txid": u["txid"], "vout": u["vout"]}],
                                 [{destino: 0.0001}, {cambio: 0.0000969}])
            f = a.rpc.llamar("signrawtransactionwithwallet", cruda, ruta=wm)
            assert f["complete"]
            txs.append(f["hex"])
        d = a.rpc.llamar("decoderawtransaction", txs[0])
        # Sin cartera cargada al enviar: si no, cada transacción que gasta una moneda suya se
        # escribe en la base de la cartera, y eso mediría la cartera, no el nodo. Quantic tampoco
        # tiene cartera en el nodo al enviar.
        a.rpc.llamar("unloadwallet", "w")
        a.rpc.llamar("unloadwallet", "m")
        punta = a.rpc.llamar("getbestblockhash")
        esperar("B y C al día", lambda: b.rpc.llamar("getbestblockhash") == punta
                and c.rpc.llamar("getbestblockhash") == punta, 120)
        total = sum(len(t) // 2 for t in txs)
        t0 = time.perf_counter()
        for t in txs:
            a.rpc.llamar("sendrawtransaction", t)
        envio = time.perf_counter() - t0
        a_b(b, txs)
        esperar("mempool de B", lambda: b.rpc.llamar("getmempoolinfo")["size"] >= len(txs), 120, 0.2)
        et = medir_bloque(prx, a, b, lambda: a.rpc.llamar("generatetoaddress", 1, minero)[0])
        bloque = et.pop("bloque")
        esperar("bloque en C", lambda: c.rpc.llamar("getbestblockhash") == bloque, 300, 0.01)
        info = a.rpc.llamar("getblock", bloque, 1)
        incluidas = len(info["tx"]) - 1
        log = (c.dir / "regtest" / "debug.log").read_text(errors="replace")
        verif = [(int(m.group(1)), float(m.group(2)))
                 for m in re.finditer(r"Verify (\d+) txins: ([\d.]+)ms", log)]
        # El bloque medido es el último con exactamente `incluidas` entradas (más la coinbase).
        candidatas = [ms for (k, ms) in verif if k in (incluidas, incluidas + 1)]
        ms = candidatas[-1] if candidatas else float("nan")
        return {
            "n_generadas": len(txs), "n_incluidas": incluidas,
            "bytes_tx": total / len(txs), "vbytes_tx": d["vsize"], "bytes_entrada": total / len(txs),
            "envio_s": envio, "tx_por_s": len(txs) / envio, "bytes_por_s": total / envio,
            "verif_bloque_ms": ms,
            "verif_entrada_us": ms * 1e3 / max(incluidas, 1), "bytes_bloque": info["size"], **et,
        }
    finally:
        for x in (c, b, a, prx):
            if x:
                x.parar()


# ------------------------------------------------------------------------------------ resumen

def p95(xs: list[float]) -> float:
    s = sorted(xs)
    return s[max(0, math.ceil(0.95 * len(s)) - 1)]


def resumir(filas: list[dict], margen: float) -> list[dict]:
    grupos: dict[tuple, list[dict]] = {}
    for f in filas:
        grupos.setdefault((f["sistema"], f["escenario"]), []).append(f)
    out = []
    for (sis, esc), fs in sorted(grupos.items()):
        for m in METRICAS:
            xs = [float(f[m]) for f in fs if f[m] not in ("", None) and not math.isnan(float(f[m]))]
            if not xs:
                continue
            media = statistics.fmean(xs)
            sd = statistics.stdev(xs) if len(xs) > 1 else 0.0
            cv = sd / media if media else 0.0
            # Repeticiones para un IC del 95 % con un margen relativo de ±`margen`.
            necesarias = max(len(xs), math.ceil((1.96 * cv / margen) ** 2)) if cv else len(xs)
            out.append({
                "sistema": sis, "escenario": esc, "metrica": m, "n": len(xs),
                "media": media, "desv": sd, "cv": cv, "mediana": statistics.median(xs),
                "p95": p95(xs), "min": min(xs), "max": max(xs), "reps_necesarias": necesarias,
            })
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--quanticd", type=Path, required=True)
    ap.add_argument("--medicion", type=Path, required=True)
    ap.add_argument("--quanticd-schnorr", type=Path, help="quanticd de experimental/solo-schnorr")
    ap.add_argument("--medicion-schnorr", type=Path, help="quantic-medicion de esa rama")
    ap.add_argument("--bitcoin-bin", type=Path, help="carpeta con bitcoind")
    ap.add_argument("--reps", type=int, default=REPS_TESIS,
                    help=f"repeticiones por sistema y escenario (tesis: {REPS_TESIS}; piloto: 5)")
    ap.add_argument("--n-igual", type=int, default=500)
    ap.add_argument("--n-lleno-quantic", type=int, default=700)
    ap.add_argument("--n-lleno-schnorr", type=int, default=16000)
    ap.add_argument("--n-lleno-bitcoin", type=int, default=6500)
    ap.add_argument("--margen", type=float, default=0.05)
    ap.add_argument("--semilla", type=int, default=None)
    ap.add_argument("--carga-maxima", type=float, default=2.0,
                    help="no empieza una corrida si la carga de 1 minuto pasa de esto")
    ap.add_argument("--salida", type=Path, required=True)
    a = ap.parse_args()

    sistemas = ["quantic"]
    if a.quanticd_schnorr and a.medicion_schnorr:
        sistemas.append("solo-schnorr")
    if a.bitcoin_bin:
        sistemas.append("bitcoind")
    semilla = a.semilla if a.semilla is not None else random.SystemRandom().randrange(2**32)
    rng = random.Random(semilla)
    plan = [(s, e, r) for s in sistemas for e in ("igual", "lleno") for r in range(1, a.reps + 1)]
    rng.shuffle(plan)
    # Una sesión por carpeta: no se mezclan corridas de ejecuciones distintas.
    if (a.salida / "corridas.csv").exists():
        print(f"{a.salida} ya tiene corridas.csv: usa una carpeta nueva", file=sys.stderr)
        return 2
    a.salida.mkdir(parents=True, exist_ok=True)
    (a.salida / "plan.json").write_text(
        json.dumps({"semilla": semilla, "reps": a.reps, "plan": plan}, indent=1))
    csv_path = a.salida / "corridas.csv"
    nuevo = not csv_path.exists()
    filas = []
    with csv_path.open("a", newline="") as fcsv:
        wr = csv.DictWriter(fcsv, CAMPOS)
        if nuevo:
            wr.writeheader()
        for orden, (sis, esc, rep) in enumerate(plan, 1):
            t_espera = time.time()
            esperar("máquina sin carga", lambda: carga() <= a.carga_maxima, 900, 5)
            espera_carga_s = time.time() - t_espera
            cg = carga()
            tmp = Path(tempfile.mkdtemp(prefix=f"piloto-{sis}-{esc}-"))
            n = a.n_igual if esc == "igual" else {
                "quantic": a.n_lleno_quantic, "solo-schnorr": a.n_lleno_schnorr,
                "bitcoind": a.n_lleno_bitcoin}[sis]
            print(f"[{orden}/{len(plan)}] {sis} {esc} rep {rep} (n={n}, carga {cg:.2f})", flush=True)
            t = time.time()
            try:
                if sis == "quantic":
                    r = correr_quantic(a.quanticd, a.medicion, tmp, n)
                elif sis == "solo-schnorr":
                    r = correr_quantic(a.quanticd_schnorr, a.medicion_schnorr, tmp, n)
                else:
                    r = correr_bitcoind(a.bitcoin_bin, tmp, n)
            except Exception as e:  # una corrida fallida queda anotada y se sigue
                print(f"   FALLÓ: {e}", flush=True)
                (a.salida / "fallos.txt").open("a").write(f"{orden} {sis} {esc} {rep}: {e}\n")
                shutil.rmtree(tmp, ignore_errors=True)
                continue
            shutil.rmtree(tmp, ignore_errors=True)
            fila = {"corrida": f"{sis}-{esc}-{rep}", "orden": orden, "sistema": sis,
                    "escenario": esc, "rep": rep, "carga_1min": round(cg, 2), **r,
                    "duracion_s": round(time.time() - t, 1),
                    "espera_carga_s": round(espera_carga_s, 1)}
            wr.writerow(fila)
            fcsv.flush()
            filas.append(fila)
            print(f"   {time.time() - t:.0f} s: incluidas {r['n_incluidas']}, "
                  f"latencia {r['latencia_ms']:.1f} ms, verif {r['verif_entrada_us']:.1f} µs/entrada",
                  flush=True)
    with csv_path.open() as f:
        todas = list(csv.DictReader(f))
    res = resumir(todas, a.margen)
    with (a.salida / "resumen.csv").open("w", newline="") as f:
        wr = csv.DictWriter(f, list(res[0].keys()) if res else ["vacio"])
        wr.writeheader()
        wr.writerows(res)
    print(f"listo: {csv_path} y {a.salida / 'resumen.csv'} (semilla {semilla})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
