#!/usr/bin/env python3.11
"""Comparación L1 / L2 en regtest: la misma transferencia en la cadena base y en la L2 federada.

ENSAYO: sirve para probar el método. No es un resultado de la tesis.

La L2 es FEDERADA (11 de 15): si 11 miembros se ponen de acuerdo, pueden robar los fondos, y no
hay salida unilateral para el saldo de la L2. Aquí corre en UNA sola máquina, con llaves de
PRUEBA. No tiene la misma seguridad que la L1.

Cada corrida arranca un nodo regtest NUEVO en 127.0.0.1 (y, en la L2, el servicio
`quantic-l2-servicio` real, que solo escucha en loopback) en una carpeta temporal, y los apaga al
terminar, también si algo falla. No se conecta a ninguna red.

Sistemas, en orden aleatorio y en una sola sesión:
  - l1: `--n-l1` transferencias de 1 entrada y 2 salidas (hoja 0x01 híbrida), con la tasa mínima
    del nodo, la misma con la que el servicio paga sus lotes. Se mandan de a una con
    `sendrawtransaction` y se mina un bloque.
  - l2-N: depósito, barrido, acreditación (30 confirmaciones), N transferencias por la API
    (`POST /tx`), un lote (`POST /armar`) y, al final, un retiro en otro lote.

Lo que se MIDE en cada corrida (en regtest, con los bloques minados a pedido):
  - bytes, vbytes, firmas ML-DSA, costo (C23) y tarifa en quanta de cada transacción de la L1:
    la transferencia, el depósito y los lotes (barrido, base, el de N transferencias y el retiro);
  - la latencia de cada petición a la API y de `POST /armar`, y el tiempo hasta que el lote está
    en un bloque minado a pedido;
  - tx/s por la API, con el tope de peticiones por minuto del servicio: ESE NÚMERO MIDE EL TOPE,
    NO LA CAPACIDAD DE LA L2;
  - tx/s del motor de la L2 (`quantic-medicion l2-motor`, en el proceso, sin HTTP).

Lo que se CALCULA (en el informe, nunca mezclado con lo medido): bytes y tarifa de la L1 por
transferencia de la L2, capacidad por bloque, tiempos con bloques de 120 s y el punto en que usar
la L2 compensa.

El tope del servicio (`peticiones_por_minuto`, 1 000 como mucho) no se cambia ni se esquiva: las
peticiones se espacian para no pasarlo, la espera no cuenta como latencia y, si alguna se
rechaza con 429, se anota.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import hmac
import http.client
import json
import math
import random
import secrets
import shutil
import socket
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from piloto import Rpc, carga, esperar, esperar_cookie  # noqa: E402
from puertos import comprobar_que_escucha, puerto_libre  # noqa: E402

REPS = 5
LOTES = (1, 10, 100, 1000)
# Lo mismo que `quantic_l2_servicio::METODOS` y `docs/l2/servicio.md`.
METODOS = "getblockchaininfo,getmempoolinfo,getrawtransaction,gettxout,sendrawtransaction"
# Tope del servicio por IP y minuto (lo que se configura; 1 000 es el máximo que acepta).
TOPE_MINUTO = 1000
# Se deja margen por si un reloj y el otro no parten el minuto en el mismo instante.
POR_MINUTO = 990

CAMPOS = [
    "corrida", "orden", "sistema", "lote", "rep", "carga_1min", "tasa",
    # L1: la transferencia
    "l1_bytes", "l1_vbytes", "l1_tarifa", "l1_costo", "l1_firmas", "l1_tx_por_s",
    "l1_lat_ms_med", "l1_lat_ms_p95", "l1_hasta_bloque_ms", "l1_incluidas",
    # L2: depósito (tx del usuario) y lotes en la L1
    "dep_bytes", "dep_vbytes", "dep_tarifa",
    "lote_barrido_bytes", "lote_barrido_vbytes", "lote_barrido_tarifa",
    "lote_base_bytes", "lote_base_vbytes", "lote_base_tarifa", "lote_base_costo",
    "lote_n_bytes", "lote_n_vbytes", "lote_n_tarifa", "lote_n_costo", "lote_n_firmas",
    "lote_retiro_bytes", "lote_retiro_vbytes", "lote_retiro_tarifa",
    "publicacion_bytes", "l2_tx_bytes", "l2_tarifa",
    # L2: API y motor
    "api_lat_ms_med", "api_lat_ms_p95", "api_lat_ms_max", "api_lat_ms_primer_decil",
    "api_lat_ms_ultimo_decil", "api_tx_por_s", "api_espera_s", "api_429", "api_otros_rechazos",
    "armar_ms", "hasta_bloque_ms",
    "motor_aplicar_tx_por_s", "motor_armar_tx_por_s", "motor_verificar_tx_por_s",
]


def p95(xs: list[float]) -> float:
    s = sorted(xs)
    return s[min(len(s) - 1, math.ceil(0.95 * len(s)) - 1)] if s else float("nan")


def decil(xs: list[float], ultimo: bool) -> float:
    if not xs:
        return float("nan")
    k = max(1, len(xs) // 10)
    return statistics.median(xs[-k:] if ultimo else xs[:k])


def json_de(salida: bytes) -> dict:
    return json.loads(salida.decode().strip().splitlines()[-1])


class Nodo:
    def __init__(self, bin_: Path, dir_: Path, extra: str):
        dir_.mkdir(parents=True)
        self.p2p, self.rpc_puerto = puerto_libre(), puerto_libre()
        cfg = dir_ / "q.toml"
        cfg.write_text(
            f"network = 'regtest'\ndatadir = '{dir_ / 'datos'}'\nlisten = '127.0.0.1:{self.p2p}'\n"
            f"rpc_listen = '127.0.0.1:{self.rpc_puerto}'\n"
            "dnsseed = false\nfixedseeds = false\ntxindex = true\n" + extra
        )
        log = dir_ / "salida.log"
        self.proc = subprocess.Popen([str(bin_), "--config", str(cfg)], stdout=log.open("w"),
                                     stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        self.cookie = dir_ / "datos" / "regtest" / ".cookie"
        self.rpc = esperar_cookie(self.proc, self.cookie, lambda t: Rpc(self.rpc_puerto, t, True), log,
                                  (self.p2p, self.rpc_puerto))

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.rpc_puerto}"

    def parar(self):
        parar(self.proc)


def parar(proc: subprocess.Popen | None):
    if proc is not None and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(30)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def medicion(binm: Path, nodo: Nodo | None, *args: str) -> dict:
    base = [str(binm)]
    if nodo is not None:
        base += ["--rpc", nodo.url, "--cookie", str(nodo.cookie)]
    return json_de(subprocess.check_output(base + list(args), timeout=3600))


def tx_l1(binm: Path, nodo: Nodo, txid: str, tmp: Path) -> dict:
    """Bytes, vbytes, firmas, costo y tarifa (entradas menos salidas) de una tx de la L1."""
    v = nodo.rpc.llamar("getrawtransaction", txid, True)
    entra = 0
    for i in v["vin"]:
        prev = nodo.rpc.llamar("getrawtransaction", i["txid"], True)
        entra += prev["vout"][i["vout"]]["value"]
    sale = sum(o["value"] for o in v["vout"])
    hx = nodo.rpc.llamar("getrawtransaction", txid, False)
    arch = tmp / f"{txid}.hex"
    arch.write_text(hx + "\n")
    c = medicion(binm, None, "costo", "--archivo", str(arch))["txs"][0]
    return {"bytes": c["bytes"], "vbytes": c["vbytes"], "firmas": c["firmas_mldsa"],
            "costo": c["costo"], "tarifa": entra - sale}


class Api:
    """Cliente de la API del servicio con una conexión persistente. Espacia las peticiones para
    no pasar el tope por minuto del servicio: la espera se anota aparte y no cuenta como
    latencia. Un 429 se anota, se espera al minuto siguiente y se repite."""

    def __init__(self, puerto: int):
        self.puerto = puerto
        self.c: http.client.HTTPConnection | None = None
        self.ultima = 0.0
        self.ventana = -1
        self.en_ventana = 0
        self.espera_s = 0.0
        self.rechazos_429 = 0

    def _conectar(self):
        self.c = http.client.HTTPConnection("127.0.0.1", self.puerto, timeout=120)
        self.c.connect()
        self.c.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)

    def _dormir(self, s: float):
        if s > 0:
            time.sleep(s)
            self.espera_s += s

    def _turno(self):
        # Espaciado parejo: como mucho POR_MINUTO por minuto.
        self._dormir(self.ultima + 60.0 / POR_MINUTO - time.time())
        m = int(time.time() // 60)
        if m != self.ventana:
            self.ventana, self.en_ventana = m, 0
        if self.en_ventana >= POR_MINUTO:
            self._dormir((m + 1) * 60 - time.time() + 0.05)
            self.ventana, self.en_ventana = int(time.time() // 60), 0
        self.en_ventana += 1
        self.ultima = time.time()

    def pedir(self, metodo: str, ruta: str, cuerpo: str | None = None):
        while True:
            self._turno()
            if self.c is None:
                self._conectar()
            t = time.perf_counter()
            try:
                self.c.request(metodo, ruta, cuerpo, {"Content-Type": "text/plain"})
                r = self.c.getresponse()
                datos = r.read()
            except (http.client.HTTPException, OSError):
                self.c.close()
                self.c = None
                raise
            lat = time.perf_counter() - t
            if r.status == 429:
                self.rechazos_429 += 1
                print(f"   429 en {ruta}: se espera al minuto siguiente", flush=True)
                self._dormir((int(time.time() // 60) + 1) * 60 - time.time() + 0.05)
                continue
            try:
                j = json.loads(datos)
            except json.JSONDecodeError:
                j = {"texto": datos[:200].decode(errors="replace")}
            return r.status, j, lat

    def ok(self, metodo: str, ruta: str, cuerpo: str | None = None) -> dict:
        st, j, _ = self.pedir(metodo, ruta, cuerpo)
        if st != 200:
            raise RuntimeError(f"{metodo} {ruta}: {st} {j}")
        return j


def minar(nodo: Nodo, minero: str, k: int):
    nodo.rpc.llamar("generatetoaddress", k, minero)


def confirmaciones(nodo: Nodo, txid: str) -> int:
    return nodo.rpc.llamar("getrawtransaction", txid, True).get("confirmations", 0) or 0


# ----------------------------------------------------------------------------------------- L1

def correr_l1(binq: Path, binm: Path, tmp: Path, n: int) -> dict:
    nodo = Nodo(binq, tmp / "a", "")
    try:
        minero = medicion(binm, None, "direccion")["direccion"]
        minar(nodo, minero, 101 + max(1, n // 1000))
        arch = tmp / "txs.hex"
        g = medicion(binm, nodo, "generar", "--n", str(n), "--salida", str(arch))
        txs = arch.read_text().split()
        c = medicion(binm, None, "costo", "--archivo", str(arch))["txs"]
        lat = []
        t0 = time.perf_counter()
        for hx in txs:
            t = time.perf_counter()
            nodo.rpc.llamar("sendrawtransaction", hx)
            lat.append(time.perf_counter() - t)
        total = time.perf_counter() - t0
        ultimo = c[-1]["txid"]
        t = time.perf_counter()
        minar(nodo, minero, 1)
        esperar("tx en un bloque", lambda: confirmaciones(nodo, ultimo) >= 1, 120, 0.001)
        hasta = time.perf_counter() - t
        incluidas = n - nodo.rpc.llamar("getmempoolinfo")["size"]
        return {
            "tasa": g["tasa"], "l1_bytes": c[0]["bytes"], "l1_vbytes": c[0]["vbytes"],
            "l1_tarifa": g["tarifa"], "l1_costo": c[0]["costo"], "l1_firmas": c[0]["firmas_mldsa"],
            "l1_tx_por_s": n / total, "l1_lat_ms_med": statistics.median(lat) * 1e3,
            "l1_lat_ms_p95": p95(lat) * 1e3, "l1_hasta_bloque_ms": hasta * 1e3,
            "l1_incluidas": incluidas,
        }
    finally:
        nodo.parar()


# ----------------------------------------------------------------------------------------- L2

def correr_l2(binq: Path, binm: Path, bins: Path, tmp: Path, n: int) -> dict:
    # El motor primero, con la máquina sin nodos corriendo.
    motor = medicion(binm, None, "l2-motor", "--n", str(n), "--repeticiones", "3")
    clave = secrets.token_hex(16)
    sal = secrets.token_hex(8)
    rpcauth = f"l2:{sal}${hmac.new(sal.encode(), clave.encode(), hashlib.sha256).hexdigest()}"
    nodo = Nodo(binq, tmp / "a", f"rpcauth = ['{rpcauth}']\nrpcwhitelist = ['l2:{METODOS}']\n")
    serv = None
    try:
        minero = medicion(binm, None, "direccion")["direccion"]
        minar(nodo, minero, 110)
        web = puerto_libre()
        prep = medicion(binm, nodo, "l2-preparar", "--dir", str(tmp / "l2"), "--web", str(web),
                        "--clave", clave)
        log = tmp / "servicio.log"
        serv = subprocess.Popen([str(bins), "--config", prep["config"]], stdout=log.open("w"),
                                stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        api = Api(web)

        def arriba() -> bool:
            if serv.poll() is not None:
                raise RuntimeError(f"el servicio terminó:\n{log.read_text(errors='replace')[-2000:]}")
            try:
                api.ok("GET", "/estado")
                return True
            except (OSError, http.client.HTTPException, RuntimeError):
                return False

        esperar("servicio", arriba, 60, 0.2)
        comprobar_que_escucha("el servicio de la L2", serv.pid, web)
        # Depósito y barrido (lote 0).
        api.ok("POST", "/deposito", json.dumps({"origen": prep["deposito"], "cuenta": prep["cuenta"]}))
        barrido = api.ok("POST", "/armar")["txid"]
        minar(nodo, minero, 1)
        lote_barrido = tx_l1(binm, nodo, barrido, tmp)
        # 30 confirmaciones del barrido y el lote 1, que solo acredita el depósito: la base.
        minar(nodo, minero, 29)
        base = api.ok("POST", "/armar")["txid"]
        minar(nodo, minero, 1)
        lote_base = tx_l1(binm, nodo, base, tmp)
        # N transferencias por la API.
        arch = tmp / "l2.hex"
        f = medicion(binm, None, "l2-firmar", "--n", str(n), "--salida", str(arch))
        txs = arch.read_text().split()
        lat, otros = [], 0
        espera0, r0 = api.espera_s, api.rechazos_429
        t0 = time.perf_counter()
        for hx in txs:
            st, j, la = api.pedir("POST", "/tx", hx)
            if st == 200:
                lat.append(la)
            else:
                otros += 1
                print(f"   /tx rechazada: {st} {j}", flush=True)
        total = time.perf_counter() - t0
        # El lote con las N y el tiempo hasta que está en un bloque minado a pedido.
        t = time.perf_counter()
        st, j, armar = api.pedir("POST", "/armar")
        if st != 200 or not j.get("txid"):
            raise RuntimeError(f"/armar: {st} {j}")
        lote_n_txid = j["txid"]
        minar(nodo, minero, 1)
        esperar("lote en un bloque", lambda: confirmaciones(nodo, lote_n_txid) >= 1, 120, 0.001)
        hasta = time.perf_counter() - t
        lote_n = tx_l1(binm, nodo, lote_n_txid, tmp)
        numero = j["lote"]
        publicacion = len(api.ok("GET", f"/lote/{numero}")["hex"]) // 2
        # Un retiro en otro lote.
        arch_r = tmp / "retiro.hex"
        medicion(binm, None, "l2-firmar", "--n", "0", "--nonce", str(n), "--retiro",
                 "--salida", str(arch_r))
        api.ok("POST", "/tx", arch_r.read_text().split()[0])
        retiro = api.ok("POST", "/armar")["txid"]
        minar(nodo, minero, 1)
        lote_retiro = tx_l1(binm, nodo, retiro, tmp)
        return {
            "tasa": prep["deposito_tasa"],
            "dep_bytes": prep["deposito_bytes"], "dep_vbytes": prep["deposito_vbytes"],
            "dep_tarifa": prep["deposito_tarifa"],
            "lote_barrido_bytes": lote_barrido["bytes"], "lote_barrido_vbytes": lote_barrido["vbytes"],
            "lote_barrido_tarifa": lote_barrido["tarifa"],
            "lote_base_bytes": lote_base["bytes"], "lote_base_vbytes": lote_base["vbytes"],
            "lote_base_tarifa": lote_base["tarifa"], "lote_base_costo": lote_base["costo"],
            "lote_n_bytes": lote_n["bytes"], "lote_n_vbytes": lote_n["vbytes"],
            "lote_n_tarifa": lote_n["tarifa"], "lote_n_costo": lote_n["costo"],
            "lote_n_firmas": lote_n["firmas"],
            "lote_retiro_bytes": lote_retiro["bytes"], "lote_retiro_vbytes": lote_retiro["vbytes"],
            "lote_retiro_tarifa": lote_retiro["tarifa"],
            "publicacion_bytes": publicacion, "l2_tx_bytes": f["bytes_tx_l2"],
            "l2_tarifa": f["tarifa_l2"],
            "api_lat_ms_med": statistics.median(lat) * 1e3 if lat else float("nan"),
            "api_lat_ms_p95": p95(lat) * 1e3, "api_lat_ms_max": max(lat) * 1e3 if lat else float("nan"),
            "api_lat_ms_primer_decil": decil(lat, False) * 1e3,
            "api_lat_ms_ultimo_decil": decil(lat, True) * 1e3,
            "api_tx_por_s": len(lat) / total, "api_espera_s": api.espera_s - espera0,
            "api_429": api.rechazos_429 - r0, "api_otros_rechazos": otros,
            "armar_ms": armar * 1e3, "hasta_bloque_ms": hasta * 1e3,
            "motor_aplicar_tx_por_s": motor["aplicar_tx_por_s"],
            "motor_armar_tx_por_s": motor["armar_tx_por_s"],
            "motor_verificar_tx_por_s": motor["verificar_tx_por_s"],
        }
    finally:
        parar(serv)
        nodo.parar()


# ------------------------------------------------------------------------------------- main

def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--quanticd", type=Path, required=True)
    ap.add_argument("--medicion", type=Path, required=True)
    ap.add_argument("--servicio", type=Path, required=True, help="binario quantic-l2-servicio")
    ap.add_argument("--reps", type=int, default=REPS)
    ap.add_argument("--n-l1", type=int, default=500)
    ap.add_argument("--sin-l1", action="store_true", help="solo la L2 (p. ej., para repetir un lote)")
    ap.add_argument("--lotes", default=",".join(map(str, LOTES)),
                    help="tamaños de lote de la L2, separados por comas")
    ap.add_argument("--semilla", type=int, default=None)
    ap.add_argument("--carga-maxima", type=float, default=1.5)
    ap.add_argument("--salida", type=Path, required=True)
    a = ap.parse_args()
    if (a.salida / "corridas.csv").exists():
        print(f"{a.salida} ya tiene corridas.csv: usa una carpeta nueva", file=sys.stderr)
        return 2
    semilla = a.semilla if a.semilla is not None else random.SystemRandom().randrange(2**32)
    rng = random.Random(semilla)
    lotes = tuple(int(x) for x in a.lotes.split(","))
    if any(n < 1 or n > TOPE_MINUTO for n in lotes):
        print("--lotes: entre 1 y 1000 (MAX_PENDIENTES del servicio)", file=sys.stderr)
        return 2
    sistemas = ([] if a.sin_l1 else [("l1", a.n_l1)]) + [("l2", n) for n in lotes]
    plan = [(s, n, r) for s, n in sistemas for r in range(1, a.reps + 1)]
    rng.shuffle(plan)
    a.salida.mkdir(parents=True, exist_ok=True)
    (a.salida / "plan.json").write_text(json.dumps(
        {"semilla": semilla, "reps": a.reps, "n_l1": a.n_l1, "lotes": lotes,
         "tope_por_minuto": TOPE_MINUTO, "espaciado_por_minuto": POR_MINUTO, "plan": plan}, indent=1))
    costo = json_de(subprocess.check_output([str(a.medicion), "costo", "--archivo", "/dev/null"]))
    (a.salida / "parametros.json").write_text(json.dumps(costo, indent=1))
    with (a.salida / "corridas.csv").open("w", newline="") as fcsv:
        wr = csv.DictWriter(fcsv, CAMPOS)
        wr.writeheader()
        for orden, (sis, n, rep) in enumerate(plan, 1):
            esperar("máquina sin carga", lambda: carga() <= a.carga_maxima, 900, 5)
            cg = carga()
            tmp = Path(tempfile.mkdtemp(prefix=f"l1l2-{sis}-{n}-"))
            print(f"[{orden}/{len(plan)}] {sis} n={n} rep {rep} (carga {cg:.2f})", flush=True)
            t = time.time()
            try:
                r = (correr_l1(a.quanticd, a.medicion, tmp, n) if sis == "l1"
                     else correr_l2(a.quanticd, a.medicion, a.servicio, tmp, n))
            except Exception as e:  # una corrida fallida queda anotada y se sigue
                print(f"   FALLÓ: {e}", flush=True)
                (a.salida / "fallos.txt").open("a").write(f"{orden} {sis} {n} {rep}: {e}\n")
                shutil.rmtree(tmp, ignore_errors=True)
                continue
            shutil.rmtree(tmp, ignore_errors=True)
            fila = {"corrida": f"{sis}-{n}-{rep}", "orden": orden, "sistema": sis, "lote": n,
                    "rep": rep, "carga_1min": round(cg, 2), **r}
            wr.writerow(fila)
            fcsv.flush()
            print(f"   {time.time() - t:.0f} s", flush=True)
    print(f"listo: {a.salida / 'corridas.csv'} (semilla {semilla})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
