#!/usr/bin/env python3
"""Prueba de resistencia en regtest: 4 nodos `quanticd` y el servicio de la L2, durante horas.

Solo 127.0.0.1, carpetas temporales y datos de PRUEBA. Todo se apaga al terminar (también si se
corta con Ctrl-C). No es una red pública ni toca testnet o mainnet.

Qué hace, con un generador de números al azar con semilla (se guarda en `plan.json`):

- tráfico constante: transferencias de la L2 por `POST /tx`, lotes con `POST /armar`,
  transacciones de la L1 a nodos al azar y un bloque cada pocos segundos;
- cada pocos minutos, un evento al azar: matar (SIGKILL) un nodo o el servicio y volver a
  arrancarlo, reiniciar un nodo con SIGTERM, o partir la red y forzar una reorganización de
  1 a 20 bloques (`max_reorg_depth`);
- cada `--chequeo-min` minutos y al final, comprobaciones:
  * misma punta en los 4 nodos y ninguno en modo seguro;
  * el conjunto UTXO, reconstruido bloque a bloque, está entero en los 4 nodos (`gettxout`), y
    las salidas gastadas (una muestra) no están;
  * emisión: ninguna coinbase cobra más que subsidio + tarifas, y la suma del UTXO es la de las
    coinbase menos las tarifas;
  * ninguna transacción que la L2 aceptó (respuesta 200) se perdió, y el estado de la L2 es el
    que se reconstruye desde los lotes publicados (`quantic-medicion l2-reconstruir`);
- cada minuto anota memoria (RSS), descriptores abiertos y disco de cada proceso.

Topes: `--horas` de tráfico, más `--margen-min` para cerrar; y `--disco-gb` de la carpeta de
trabajo. Al pasar un tope se cierra ordenadamente y se anota.

Uso:
    python3.11 resistencia/resistencia.py --quanticd target/release/quanticd \\
        --medicion target/release/quantic-medicion --servicio target/release/quantic-l2-servicio \\
        --horas 3 --salida resistencia/resultados/<fecha>
"""

import argparse
import hashlib
import hmac
import http.client
import json
import os
import random
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "medicion"))
from piloto import Rpc  # noqa: E402

METODOS_L2 = "getblockchaininfo,getmempoolinfo,getrawtransaction,gettxout,sendrawtransaction"
MAX_REORG = 20
# Monto y tarifa de cada transferencia de `quantic-medicion l2-firmar` (medicion/src/l2.rs).
MONTO_L2 = 10_000
TARIFA_L2 = 1_000
COIN = 100_000_000
HALVING = 1_051_200


def subsidio(h: int) -> int:
    n = h // HALVING
    s = 0 if n >= 64 else (6 * COIN) >> n
    return max(s, 3 * COIN // 10)


def ahora() -> str:
    return time.strftime("%H:%M:%S", time.gmtime())


class Bitacora:
    def __init__(self, ruta: Path):
        self.f = ruta.open("a")
        self.lock = threading.Lock()

    def __call__(self, *a):
        linea = f"{ahora()} " + " ".join(str(x) for x in a)
        with self.lock:
            print(linea, flush=True)
            self.f.write(linea + "\n")
            self.f.flush()


# ------------------------------------------------------------------------------ puertos

RANGO_EFIMERO = Path("/proc/sys/net/ipv4/ip_local_port_range")
# Por debajo, puertos de servicios conocidos; no se usan.
PUERTO_MIN = 20_000


def rango_efimero(ruta: Path = RANGO_EFIMERO) -> tuple[int, int]:
    """El rango del que el sistema saca los puertos efímeros (bind al 0, conexiones salientes)."""
    try:
        lo, hi = (int(x) for x in ruta.read_text().split())
        return lo, hi
    except (OSError, ValueError):
        return 32768, 60999  # el de Linux por defecto


def puerto_libre_ahora(p: int) -> bool:
    """Si se puede escuchar en 127.0.0.1:p ahora mismo (con SO_REUSEADDR, como los procesos)."""
    with socket.socket() as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            s.bind(("127.0.0.1", p))
            s.listen(1)
            return True
        except OSError:
            return False


class Puertos:
    """Los puertos de una corrida: fuera del rango efímero del sistema, sin repetir y libres al
    elegirlos. Fuera del rango efímero, el sistema no se los da a otro proceso por su cuenta
    (bind al 0, conexiones salientes), así que nadie los toma entre elegirlos y arrancar."""

    def __init__(self, ruta: Path = RANGO_EFIMERO):
        lo, hi = rango_efimero(ruta)
        self.candidatos = [p for p in range(PUERTO_MIN, 65536) if not lo <= p <= hi]
        if not self.candidatos:
            raise RuntimeError(f"no quedan puertos fuera del rango efímero {lo}-{hi}")
        self.usados: set[int] = set()
        # Su propio azar: el de la prueba (semilla) no cambia por elegir puertos.
        self.azar = random.SystemRandom()

    def nuevo(self) -> int:
        for _ in range(10_000):
            p = self.azar.choice(self.candidatos)
            if p not in self.usados and puerto_libre_ahora(p):
                self.usados.add(p)
                return p
        raise RuntimeError("no se encontró un puerto libre fuera del rango efímero")


PUERTOS = Puertos()


def puerto_libre() -> int:
    """Un puerto nuevo para esta corrida (ver [`Puertos`])."""
    return PUERTOS.nuevo()


def escucha(pid: int, puerto: int) -> bool:
    """Si el proceso `pid` es el que escucha en el puerto TCP `puerto` (Linux, /proc)."""
    inodos = set()
    for f in ("/proc/net/tcp", "/proc/net/tcp6"):
        try:
            lineas = Path(f).read_text().splitlines()[1:]
        except OSError:
            continue
        for l in lineas:
            c = l.split()
            # local_address = IP:PUERTO en hex; st 0A = LISTEN; c[9] = inodo.
            if len(c) > 9 and c[3] == "0A" and int(c[1].rsplit(":", 1)[1], 16) == puerto:
                inodos.add(c[9])
    if not inodos:
        return False
    try:
        fds = list(Path(f"/proc/{pid}/fd").iterdir())
    except OSError:
        return False
    for fd in fds:
        try:
            enlace = os.readlink(fd)
        except OSError:
            continue
        if enlace.startswith("socket:[") and enlace[8:-1] in inodos:
            return True
    return False


def puerto_en_uso(texto: str) -> bool:
    return "in use" in texto or "en uso" in texto or "ocupad" in texto


def cambiar_escuchar(config: Path, viejo: int, nuevo: int):
    """Cambia el puerto de la línea `escuchar` (o `listen`) de una configuración TOML."""
    t = config.read_text()
    t2, n = re.subn(rf"^((?:escuchar|listen)\s*=\s*'127\.0\.0\.1:){viejo}'", rf"\g<1>{nuevo}'",
                    t, flags=re.M)
    if n != 1:
        raise RuntimeError(f"{config}: no hay una línea escuchar con el puerto {viejo}")
    config.write_text(t2)


# ------------------------------------------------------------------------------ puentes TCP

class Puente:
    """`127.0.0.1:escucha → 127.0.0.1:destino`. Cerrado, corta lo que había y no acepta."""

    def __init__(self, destino: int):
        self.destino = destino
        self.abierto = True
        for _ in range(100):
            self.s = socket.socket()
            self.s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            p = puerto_libre()
            try:
                self.s.bind(("127.0.0.1", p))
                break
            except OSError:  # lo tomó otro entre elegirlo y abrirlo: se elige otro
                self.s.close()
        else:
            raise RuntimeError("el puente no encuentra un puerto libre")
        self.s.listen(64)
        self.puerto = p
        self.conexiones: list[socket.socket] = []
        self.lock = threading.Lock()
        self.vivo = True
        threading.Thread(target=self._aceptar, daemon=True).start()

    def _aceptar(self):
        while self.vivo:
            try:
                c, _ = self.s.accept()
            except OSError:
                return
            if not self.abierto:
                c.close()
                continue
            try:
                d = socket.create_connection(("127.0.0.1", self.destino), timeout=5)
                d.settimeout(None)
            except OSError:
                c.close()
                continue
            with self.lock:
                self.conexiones += [c, d]
            for a, b in ((c, d), (d, c)):
                threading.Thread(target=self._copiar, args=(a, b), daemon=True).start()

    def _copiar(self, a: socket.socket, b: socket.socket):
        try:
            while True:
                x = a.recv(65536)
                if not x:
                    break
                b.sendall(x)
        except OSError:
            pass
        for s in (a, b):
            try:
                s.close()
            except OSError:
                pass

    def cerrar(self):
        self.abierto = False
        with self.lock:
            for s in self.conexiones:
                try:
                    s.shutdown(socket.SHUT_RDWR)
                    s.close()
                except OSError:
                    pass
            self.conexiones = []

    def abrir(self):
        self.abierto = True

    def parar(self):
        self.vivo = False
        self.cerrar()
        self.s.close()


# ------------------------------------------------------------------------------ procesos

def parar_proc(p: subprocess.Popen | None, senal=signal.SIGTERM, espera=30):
    if p is None or p.poll() is not None:
        return
    p.send_signal(senal)
    try:
        p.wait(espera)
    except subprocess.TimeoutExpired:
        p.kill()
        p.wait()


class Nodo:
    def __init__(self, i: int, bin_: Path, dir_: Path, conecta: int, extra: str):
        self.i, self.bin, self.dir = i, bin_, dir_
        dir_.mkdir(parents=True, exist_ok=True)
        self.p2p, self.rpc_puerto = puerto_libre(), puerto_libre()
        self.conecta, self.extra = conecta, extra
        self.proc: subprocess.Popen | None = None
        self.rpc: Rpc | None = None
        self.arranques = 0

    def arrancar(self):
        cfg = self.dir / "q.toml"
        for intento in range(60):
            cfg.write_text(
                f"network = 'regtest'\ndatadir = '{self.dir / 'datos'}'\n"
                f"listen = '127.0.0.1:{self.p2p}'\nrpc_listen = '127.0.0.1:{self.rpc_puerto}'\n"
                f"connect = ['127.0.0.1:{self.conecta}']\ndnsseed = false\nfixedseeds = false\n"
                f"txindex = true\n{self.extra}")
            cookie = self.dir / "datos" / "regtest" / ".cookie"
            cookie.unlink(missing_ok=True)
            log = (self.dir / "salida.log").open("a")
            self.proc = subprocess.Popen([str(self.bin), "--config", str(cfg)], stdout=log,
                                         stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
            fin = time.time() + 120
            ajeno = False
            while time.time() < fin:
                if self.proc.poll() is not None:
                    break
                if cookie.exists() and cookie.read_text().strip():
                    r = Rpc(self.rpc_puerto, cookie.read_text().strip(), True)
                    try:
                        r.llamar("getblockchaininfo")
                    except Exception:
                        time.sleep(0.2)
                        continue
                    # Que conteste él y no otro proceso en su puerto.
                    if escucha(self.proc.pid, self.rpc_puerto) and escucha(self.proc.pid, self.p2p):
                        self.rpc = r
                        self.arranques += 1
                        return
                    ajeno = True
                    break
                time.sleep(0.2)
            parar_proc(self.proc, signal.SIGKILL)
            texto = (self.dir / "salida.log").read_text(errors="replace")[-3000:]
            if not ajeno and not puerto_en_uso(texto):
                raise RuntimeError(f"n{self.i} no arrancó:\n{texto}")
            if self.arranques == 0:
                # Primer arranque: nadie usa todavía estos puertos, se eligen otros (quien
                # conecta a este nodo lee `p2p` y `rpc_puerto` después de arrancarlo).
                self.p2p, self.rpc_puerto = puerto_libre(), puerto_libre()
                continue
            time.sleep(2)  # reinicio: el mismo puerto, todavía ocupado tras un SIGKILL
        raise RuntimeError(f"n{self.i}: puertos ocupados tras 60 intentos")

    def vivo(self) -> bool:
        return self.proc is not None and self.proc.poll() is None

    def llamar(self, *a):
        assert self.rpc is not None
        return self.rpc.llamar(*a)

    def punta(self) -> str:
        return self.llamar("getbestblockhash")


class Servicio:
    # Intentos de arranque y pausa entre ellos (las pruebas los bajan).
    INTENTOS = 30
    PAUSA_S = 3.0

    def __init__(self, bin_: Path, config: str, puerto: int, log: Path):
        self.bin, self.config, self.puerto, self.log = bin_, config, puerto, log
        self.proc: subprocess.Popen | None = None
        self.arranques = 0
        # Si el primer arranque cambia de puerto, quien lo use tiene que enterarse.
        self.al_cambiar_puerto = lambda viejo, nuevo: None

    def cambiar_puerto(self, nuevo: int):
        """Antes del primer arranque: otro puerto, también en su configuración."""
        cambiar_escuchar(Path(self.config), self.puerto, nuevo)
        self.puerto = nuevo

    def arrancar(self, b: "Bitacora"):
        nombre = getattr(self, "nombre", "servicio")
        for intento in range(self.INTENTOS):
            desde = self.log.stat().st_size if self.log.exists() else 0
            self.proc = subprocess.Popen([str(self.bin), "--config", self.config],
                                         stdout=self.log.open("a"), stderr=subprocess.STDOUT,
                                         stdin=subprocess.DEVNULL)
            fin = time.time() + 120
            ajeno = False
            while time.time() < fin:
                if self.proc.poll() is not None:
                    break
                try:
                    st, _ = self.pedir("GET", "/estado", timeout=5)
                except OSError:
                    time.sleep(0.2)
                    continue
                # Que conteste él y no otro proceso en su puerto.
                if self.proc.poll() is None and escucha(self.proc.pid, self.puerto):
                    if st == 200:
                        self.arranques += 1
                        return
                else:
                    ajeno = True
                    break
                time.sleep(0.2)
            parar_proc(self.proc, signal.SIGKILL)
            with self.log.open(errors="replace") as f:
                f.seek(desde)
                cola = f.read()[-2000:]
            ocupado = ajeno or puerto_en_uso(cola)
            b(f"{nombre} no arrancó (intento", intento + 1,
              "puerto ocupado por otro proceso):" if ocupado else "):",
              cola[-400:].replace("\n", " | "))
            if ocupado and self.arranques == 0:
                # Primer arranque: otro puerto, en su configuración y en las de quien lo use.
                viejo, nuevo = self.puerto, puerto_libre()
                self.cambiar_puerto(nuevo)
                self.al_cambiar_puerto(viejo, nuevo)
                continue
            time.sleep(self.PAUSA_S)
        raise RuntimeError(f"{nombre} no arranca")

    def vivo(self) -> bool:
        return self.proc is not None and self.proc.poll() is None

    def pedir(self, metodo: str, ruta: str, cuerpo: str | None = None, timeout=120):
        c = http.client.HTTPConnection("127.0.0.1", self.puerto, timeout=timeout)
        try:
            c.request(metodo, ruta, cuerpo, {"Content-Type": "text/plain"})
            r = c.getresponse()
            d = r.read()
        except http.client.HTTPException as e:
            raise OSError(str(e)) from e
        finally:
            c.close()
        try:
            return r.status, json.loads(d)
        except json.JSONDecodeError:
            return r.status, {"texto": d[:200].decode(errors="replace")}


def medicion(binm: Path, nodo: Nodo | None, *args: str) -> dict:
    cmd = [str(binm)]
    if nodo is not None:
        cmd += ["--rpc", f"http://127.0.0.1:{nodo.rpc_puerto}",
                "--cookie", str(nodo.dir / "datos" / "regtest" / ".cookie")]
    out = subprocess.run(cmd + list(args), check=True, capture_output=True, timeout=1800).stdout
    return json.loads(out.decode().strip().splitlines()[-1])


def tam_dir(p: Path) -> int:
    t = 0
    for r, _, fs in os.walk(p):
        for f in fs:
            try:
                t += os.lstat(os.path.join(r, f)).st_size
            except OSError:
                pass
    return t


def recursos(pid: int) -> tuple[int, int]:
    """(RSS en KiB, descriptores abiertos) de un proceso de Linux."""
    rss = 0
    try:
        for l in Path(f"/proc/{pid}/status").read_text().splitlines():
            if l.startswith("VmRSS:"):
                rss = int(l.split()[1])
        fds = len(os.listdir(f"/proc/{pid}/fd"))
    except (OSError, ValueError):
        return -1, -1
    return rss, fds


def memoria(pid: int) -> tuple[int, int]:
    """(RSS, memoria anónima) en KiB, de /proc/<pid>/smaps_rollup. La anónima es el montón y
    las pilas (lo que reserva el proceso); el resto del RSS son archivos mapeados."""
    rss = anon = -1
    try:
        for l in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
            if l.startswith("Rss:"):
                rss = int(l.split()[1])
            elif l.startswith("Anonymous:"):
                anon = int(l.split()[1])
    except (OSError, ValueError):
        return -1, -1
    return rss, anon


# ------------------------------------------------------------------------------ la prueba

class Prueba:
    def __init__(self, a):
        self.a = a
        # Dos generadores: el tráfico depende del reloj (cuántas veces se le pide), así que los
        # eventos tienen el suyo y con la misma semilla se repite la misma secuencia de eventos.
        self.rng = random.Random(a.semilla)
        self.rng_ev = random.Random(f"{a.semilla}-eventos")
        self.sal = a.salida
        self.trab = a.salida / "trabajo"
        self.b = Bitacora(a.salida / "bitacora.txt")
        self.lock = threading.RLock()  # una sola acción sobre la red a la vez
        self.fallos: list[str] = []
        self.eventos: list[dict] = []
        self.chequeos: list[dict] = []
        self.aceptadas: list[str] = []       # txid de la L2 con respuesta 200
        self.dudosas: list[int] = []         # nonces sin respuesta (corte) y después «ya no vale»
        self.parado = False
        self.motivo_fin = "horas cumplidas"
        self.l1_enviadas = 0
        self.l1_rechazadas = 0
        self.lotes_armados = 0
        self.l2_rechazos_inesperados = 0

    def fallo(self, m: str):
        self.b("FALLO:", m)
        self.fallos.append(f"{ahora()} {m}")

    # -- red
    def montar(self):
        a = self.a
        self.clave = secrets.token_hex(16)
        s = secrets.token_hex(8)
        auth = f"l2:{s}${hmac.new(s.encode(), self.clave.encode(), hashlib.sha256).hexdigest()}"
        extra = f"rpcauth = ['{auth}']\nrpcwhitelist = ['l2:{METODOS_L2}']\n"
        # Anillo con puentes: el nodo i se conecta al puente del nodo i+1.
        self.puentes = [Puente(0) for _ in range(4)]
        self.nodos = [Nodo(i, a.quanticd, self.trab / f"n{i}", self.puentes[(i + 1) % 4].puerto,
                           extra) for i in range(4)]
        for n, p in zip(self.nodos, self.puentes):
            p.destino = n.p2p
        for n, p in zip(self.nodos, self.puentes):
            n.arrancar()
            p.destino = n.p2p  # si el primer arranque tuvo que cambiar de puerto
        self.minero = medicion(a.medicion, None, "direccion")["direccion"]
        self.minar(0, 110)
        self.converger("arranque")

    def procesos(self) -> list:
        """(nombre, proceso, puertos en que escucha, si responde) de cada proceso de la corrida."""
        def nodo_responde(n):
            try:
                n.llamar("getblockchaininfo")
                return True
            except Exception:
                return False

        def http_responde(s):
            try:
                return s.pedir("GET", "/estado", timeout=20)[0] == 200
            except OSError:
                return False

        v = [(f"n{n.i}", n.proc, [n.p2p, n.rpc_puerto], lambda n=n: nodo_responde(n))
             for n in self.nodos]
        v.append(("servicio", self.serv.proc, [self.serv.puerto],
                  lambda: http_responde(self.serv)))
        return v

    def verificar_procesos(self):
        """Antes del tráfico: cada proceso sigue vivo, es él quien escucha en sus puertos (no
        otro proceso que los tomó) y responde. Si falta uno, la corrida no sigue."""
        faltan = []
        for nombre, proc, puertos, responde in self.procesos():
            if proc is None or proc.poll() is not None:
                faltan.append(f"{nombre} no está en marcha")
                continue
            ajenos = [p for p in puertos if not escucha(proc.pid, p)]
            if ajenos:
                faltan.append(f"{nombre} no es quien escucha en {ajenos}")
            elif not responde():
                faltan.append(f"{nombre} no responde")
        if faltan:
            raise RuntimeError("antes del tráfico faltan procesos: " + "; ".join(faltan))
        self.b(f"procesos comprobados: {len(self.procesos())} vivos, cada uno en sus puertos")

    def minar(self, i: int, k: int = 1) -> str:
        n = self.nodos[i]
        n.llamar("generatetoaddress", k, self.minero)
        return n.punta()

    def conexiones(self, i: int) -> int:
        try:
            return self.nodos[i].llamar("getconnectioncount")
        except Exception:
            return -1

    def converger(self, que: str, limite=180.0) -> bool:
        fin = time.time() + limite
        while time.time() < fin:
            try:
                puntas = {n.punta() for n in self.nodos}
                if len(puntas) == 1:
                    return True
            except Exception:
                pass
            time.sleep(0.5)
        self.fallo(f"{que}: los 4 nodos no llegan a la misma punta en {limite:.0f} s")
        return False

    def partir(self):
        # {n0, n1} | {n2, n3}: se cortan n1→n2 (puente de n2) y n3→n0 (puente de n0).
        self.puentes[2].cerrar()
        self.puentes[0].cerrar()

    def unir(self):
        self.puentes[2].abrir()
        self.puentes[0].abrir()

    # -- L2
    def montar_l2(self):
        a, n0 = self.a, self.nodos[0]
        web = puerto_libre()
        prep = medicion(a.medicion, n0, "l2-preparar", "--dir", str(self.trab / "l2"),
                        "--web", str(web), "--clave", self.clave)
        self.puente_inicial = prep["puente_inicial"]
        self.serv = Servicio(a.servicio, prep["config"], web, self.trab / "servicio.log")
        self.serv.arrancar(self.b)
        self.minar(0, 1)
        self.ok("POST", "/deposito", json.dumps({"origen": prep["deposito"], "cuenta": prep["cuenta"]}))
        self.ok("POST", "/armar")
        self.minar(0, 30)
        self.ok("POST", "/armar")
        self.minar(0, 1)
        self.converger("L2 lista")
        self.nonce = 0
        # Lo que alcanza el depósito de prueba: cada transferencia de `l2-firmar` cuesta
        # MONTO + TARIFA_L2 (medicion/src/l2.rs). Al llegar, se deja de mandar tráfico de la L2
        # (sin contarlo como fallo); lo demás sigue.
        self.max_nonce = int(prep["deposito_monto"]) // (MONTO_L2 + TARIFA_L2)
        self.l2_agotada_en = None
        self.cola_l2: list[str] = []

    def ok(self, metodo, ruta, cuerpo=None) -> dict:
        st, j = self.serv.pedir(metodo, ruta, cuerpo)
        if st != 200:
            raise RuntimeError(f"{metodo} {ruta}: {st} {j}")
        return j

    def firmar_mas(self, n=400):
        arch = self.trab / f"l2-{self.nonce}.hex"
        medicion(self.a.medicion, None, "l2-firmar", "--n", str(n), "--nonce", str(self.nonce),
                 "--salida", str(arch))
        self.cola_l2 = arch.read_text().split()
        arch.unlink()

    def enviar_l2(self):
        if self.nonce >= self.max_nonce:
            if self.l2_agotada_en is None:
                self.l2_agotada_en = ahora()
                self.b("L2:", f"se agotó el saldo de prueba en el nonce {self.nonce}; sin más /tx")
            return
        if not self.cola_l2:
            self.firmar_mas()
        hx = self.cola_l2[0]
        sin_respuesta = getattr(self, "_sin_respuesta", False)
        try:
            st, j = self.serv.pedir("POST", "/tx", hx, timeout=30)
        except OSError:
            self._sin_respuesta = True
            return
        self._sin_respuesta = False
        if st == 200:
            self.aceptadas.append(j["txid"])
        elif st == 400 and sin_respuesta:
            # La anterior quedó sin respuesta por un corte: si ahora «ya no vale», la había
            # guardado. Se comprueba al final que esté en un lote.
            self.dudosas.append(self.nonce)
        elif st in (502, 503):
            return  # de paso: nodo caído o demasiadas pendientes; se reintenta
        else:
            self.l2_rechazos_inesperados += 1
            self.fallo(f"/tx nonce {self.nonce}: {st} {j}")
        self.cola_l2.pop(0)
        self.nonce += 1

    # -- L1
    def generar_l1(self, n=200):
        arch = self.trab / "l1.hex"
        with self.lock:
            medicion(self.a.medicion, self.nodos[0], "generar", "--n", str(n), "--salida", str(arch))
        self.cola_l1 = arch.read_text().split()

    def enviar_l1(self):
        if not getattr(self, "cola_l1", None):
            self.generar_l1()
        hx = self.cola_l1.pop()
        vivos = [n for n in self.nodos if n.vivo()]
        try:
            self.rng.choice(vivos).llamar("sendrawtransaction", hx)
            self.l1_enviadas += 1
        except Exception:
            self.l1_rechazadas += 1

    # -- eventos
    def evento(self):
        tipo = self.rng_ev.choice(["matar_nodo", "matar_servicio", "reiniciar_nodo", "reorg",
                                   "reorg"])
        with self.lock:
            t0 = time.time()
            det = getattr(self, f"ev_{tipo}")()
            self.eventos.append({"hora": ahora(), "tipo": tipo, "s": round(time.time() - t0, 1),
                                 **det})
            self.b("evento", tipo, det)

    def ev_matar_nodo(self):
        i = self.rng_ev.randrange(4)
        parar_proc(self.nodos[i].proc, signal.SIGKILL)
        fuera = self.rng_ev.uniform(5, 30)
        time.sleep(fuera)
        self.nodos[i].arrancar()
        self.converger(f"tras matar n{i}")
        return {"nodo": i, "fuera_s": round(fuera, 1)}

    def ev_reiniciar_nodo(self):
        i = self.rng_ev.randrange(4)
        parar_proc(self.nodos[i].proc, signal.SIGTERM)
        self.nodos[i].arrancar()
        self.converger(f"tras reiniciar n{i}")
        return {"nodo": i}

    def ev_matar_servicio(self):
        parar_proc(self.serv.proc, signal.SIGKILL)
        fuera = self.rng_ev.uniform(1, 10)
        time.sleep(fuera)
        self.serv.arrancar(self.b)
        return {"fuera_s": round(fuera, 1)}

    def ev_reorg(self):
        prof = self.rng_ev.randint(1, MAX_REORG)
        pierde = self.rng_ev.choice([(0, 1), (2, 3)])
        gana = (2, 3) if pierde == (0, 1) else (0, 1)
        self.partir()
        fin = time.time() + 30
        while time.time() < fin and any(self.conexiones(i) != 1 for i in range(4)):
            time.sleep(0.2)
        # Un lote de la L2 en la rama de n0, para que la reorganización se lo pueda llevar.
        try:
            self.serv.pedir("POST", "/armar", timeout=60)
        except OSError:
            pass
        for _ in range(prof):
            self.minar(pierde[0], 1)
        self.minar(gana[0], prof + self.rng_ev.randint(1, 3))
        time.sleep(1)
        self.unir()
        ok = self.converger(f"reorg de {prof}")
        modo = [self.nodos[i].llamar("getsafemode") for i in range(4)] if ok else []
        if any(modo):
            self.fallo(f"modo seguro tras una reorganización de {prof}: {modo}")
        return {"profundidad": prof, "rama_perdedora": list(pierde)}

    # -- comprobaciones
    def chequear(self, final=False) -> dict:
        with self.lock:
            t0 = time.time()
            r = {"hora": ahora(), "final": final}
            if not self.converger("chequeo"):
                r["misma_punta"] = False
                self.chequeos.append(r)
                return r
            r["misma_punta"] = True
            r["altura"] = self.nodos[0].llamar("getblockchaininfo")["blocks"]
            r.update(self.chequear_utxo())
            r.update(self.chequear_l2(final))
            r["s"] = round(time.time() - t0, 1)
            self.chequeos.append(r)
            self.b("chequeo", json.dumps(r))
            return r

    def chequear_utxo(self) -> dict:
        n0 = self.nodos[0]
        h = n0.llamar("getblockchaininfo")["blocks"]
        utxo: dict[tuple[str, int], int] = {}
        gastadas: list[tuple[str, int]] = []
        suma_cb = suma_tarifas = 0
        exceso = []
        for altura in range(h + 1):
            b = n0.llamar("getblock", n0.llamar("getblockhash", altura), 2)
            tarifas, cb = 0, 0
            for k, tx in enumerate(b["tx"]):
                if k == 0:
                    cb = sum(o["value"] for o in tx["vout"])
                else:
                    ent = 0
                    for i in tx["vin"]:
                        clave = (i["txid"], i["vout"])
                        if clave not in utxo:
                            self.fallo(f"altura {altura}: gasta {clave}, que no está en el UTXO")
                            continue
                        ent += utxo.pop(clave)
                        gastadas.append(clave)
                    tarifas += ent - sum(o["value"] for o in tx["vout"])
                if altura == 0:
                    continue  # la coinbase del génesis no se puede gastar
                for o in tx["vout"]:
                    utxo[(tx["txid"], o["n"])] = o["value"]
            if altura > 0:
                if cb > subsidio(altura) + tarifas:
                    exceso.append(altura)
                suma_cb += cb
                suma_tarifas += tarifas
        emision_ok = not exceso and sum(utxo.values()) == suma_cb - suma_tarifas
        if not emision_ok:
            self.fallo(f"emisión: coinbase de más en {exceso[:5]}; suma UTXO {sum(utxo.values())} "
                       f"≠ {suma_cb - suma_tarifas}")
        # El UTXO entero en los 4 nodos, y una muestra de lo gastado, en ninguno.
        distintos = 0
        muestra = self.rng.sample(gastadas, min(300, len(gastadas)))
        for n in self.nodos:
            for (txid, vout), valor in utxo.items():
                v = n.llamar("gettxout", txid, vout, False)
                if v is None or v.get("value") != valor:
                    distintos += 1
            for txid, vout in muestra:
                if n.llamar("gettxout", txid, vout, False) is not None:
                    distintos += 1
        if distintos:
            self.fallo(f"UTXO: {distintos} diferencias entre lo reconstruido y los nodos")
        return {"utxo": len(utxo), "utxo_valor": sum(utxo.values()), "utxo_diferencias": distintos,
                "emision_ok": emision_ok, "subsidio_teorico": sum(subsidio(x) for x in range(1, h + 1)),
                "coinbase_total": suma_cb, "tarifas_total": suma_tarifas}

    def chequear_l2(self, final: bool) -> dict:
        if not self.serv.vivo():
            self.serv.arrancar(self.b)
        e = self.ok("GET", "/estado")
        d = self.trab / "lotes"
        shutil.rmtree(d, ignore_errors=True)
        d.mkdir()
        if e["lote"] is not None:
            for k in range(e["lote"] + 1):
                (d / f"{k}.hex").write_text(self.ok("GET", f"/lote/{k}")["hex"])
        rec = medicion(self.a.medicion, self.nodos[0], "l2-reconstruir", "--lotes", str(d),
                       "--puente-inicial", self.puente_inicial,
                       *getattr(self, "reconstruir_extra", ()))
        incluidas = set(rec["txids"])
        faltan = [t for t in self.aceptadas if t not in incluidas]
        raiz_ok = rec["raiz_estado"] == e["raiz_estado"]
        perdidas = len(faltan) if final else max(0, len(faltan) - e["pendientes"])
        if not raiz_ok:
            self.fallo(f"L2: raíz del servicio {e['raiz_estado'][:16]}… ≠ reconstruida "
                       f"{rec['raiz_estado'][:16]}…")
        if perdidas:
            self.fallo(f"L2: {perdidas} transacciones aceptadas que no están ni en un lote ni "
                       f"pendientes ({len(faltan)} sin lote, {e['pendientes']} pendientes)")
        self.txids_lote = rec.get("txids_lote", [])
        return {"l2_lote": e["lote"], "l2_aceptadas": len(self.aceptadas),
                "l2_incluidas": len(incluidas), "l2_pendientes": e["pendientes"],
                "l2_perdidas": perdidas, "l2_raiz_ok": raiz_ok}

    # -- recursos
    def muestrear(self, f):
        t = round(time.time() - self.t0)
        procs = [(f"n{n.i}", n.proc, n.dir) for n in self.nodos] + \
                [("servicio", self.serv.proc, self.trab / "l2")]
        for rol, p, d in procs:
            rss, fds = recursos(p.pid) if p is not None and p.poll() is None else (-1, -1)
            f.write(f"{t},{rol},{p.pid if p else -1},{rss},{fds},{tam_dir(d)}\n")
        f.flush()

    # -- bucle
    def correr(self):
        a = self.a
        self.t0 = time.time()
        fin_trafico = self.t0 + a.horas * 3600
        tope = fin_trafico + a.margen_min * 60
        self.montar()
        self.montar_l2()
        self.verificar_procesos()
        self.b("listo: 4 nodos y la L2 en marcha")
        rec = (self.sal / "recursos.csv").open("w")
        rec.write("t_s,rol,pid,rss_kib,fds,disco_bytes\n")
        prox = {"l2": 0.0, "armar": 0.0, "bloque": 0.0, "l1": 0.0, "evento": time.time() + 60,
                "chequeo": time.time() + a.chequeo_min * 60, "recursos": 0.0, "disco": 0.0}
        while time.time() < fin_trafico:
            t = time.time()
            if t >= prox["disco"]:
                prox["disco"] = t + 60
                if tam_dir(self.trab) > a.disco_gb * 2**30:
                    self.motivo_fin = f"tope de disco ({a.disco_gb} GB)"
                    self.b(self.motivo_fin)
                    break
            try:
                if t >= prox["recursos"]:
                    self.muestrear(rec)
                    prox["recursos"] = t + 60
                if t >= prox["l2"]:
                    with self.lock:
                        if self.serv.vivo():
                            self.enviar_l2()
                    prox["l2"] = t + self.rng.uniform(0.5, 1.5)
                if t >= prox["l1"]:
                    with self.lock:
                        self.enviar_l1()
                    prox["l1"] = t + self.rng.uniform(1, 4)
                if t >= prox["armar"]:
                    with self.lock:
                        if self.serv.vivo():
                            try:
                                st, j = self.serv.pedir("POST", "/armar", timeout=120)
                                if st == 200 and j.get("lote") is not None:
                                    self.lotes_armados += 1
                            except OSError:
                                pass
                    prox["armar"] = t + self.rng.uniform(15, 40)
                if t >= prox["bloque"]:
                    with self.lock:
                        vivos = [n.i for n in self.nodos if n.vivo()]
                        try:
                            self.minar(self.rng.choice(vivos))
                        except Exception as e:
                            self.b("no se pudo minar:", e)
                    prox["bloque"] = t + self.rng.uniform(5, 20)
                if t >= prox["evento"]:
                    self.evento()
                    prox["evento"] = (time.time()
                                      + self.rng_ev.uniform(a.evento_min, a.evento_max) * 60)
                if t >= prox["chequeo"]:
                    self.chequear()
                    prox["chequeo"] = time.time() + a.chequeo_min * 60
                if time.time() > tope:
                    self.motivo_fin = "tope de tiempo"
                    break
            except Exception as e:  # noqa: BLE001 - se anota y se sigue
                self.fallo(f"excepción en el bucle: {type(e).__name__}: {e}")
                time.sleep(5)
            time.sleep(0.05)
        # Cierre: se une la red, se vacían las pendientes de la L2 y se comprueba todo.
        self.b("cierre:", self.motivo_fin)
        self.unir()
        for n in self.nodos:
            if not n.vivo():
                n.arrancar()
        if not self.serv.vivo():
            self.serv.arrancar(self.b)
        self.converger("cierre")
        for _ in range(20):
            e = self.ok("GET", "/estado")
            if e["pendientes"] == 0:
                break
            self.serv.pedir("POST", "/armar", timeout=120)
            self.minar(0, 1)
        self.minar(0, 22)
        self.converger("cierre final")
        self.muestrear(rec)
        rec.close()
        self.chequear(final=True)

    def parar_todo(self):
        for p in getattr(self, "puentes", []):
            p.parar()
        if getattr(self, "serv", None):
            parar_proc(self.serv.proc)
        for n in getattr(self, "nodos", []):
            parar_proc(n.proc)

    def resumen(self) -> dict:
        return {
            "semilla": self.a.semilla, "horas": self.a.horas, "motivo_fin": self.motivo_fin,
            "duracion_s": round(time.time() - self.t0),
            "fallos": self.fallos, "eventos": self.eventos, "chequeos": self.chequeos,
            "l2_aceptadas": len(self.aceptadas), "l2_dudosas": len(self.dudosas),
            "l2_rechazos_inesperados": self.l2_rechazos_inesperados,
            "l2_saldo_agotado_en": getattr(self, "l2_agotada_en", None),
            "l2_lotes_armados": self.lotes_armados,
            "l1_enviadas": self.l1_enviadas, "l1_rechazadas": self.l1_rechazadas,
            "arranques_nodos": [n.arranques for n in getattr(self, "nodos", [])],
            "arranques_servicio": getattr(getattr(self, "serv", None), "arranques", 0),
        }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--quanticd", type=Path, required=True)
    ap.add_argument("--medicion", type=Path, required=True)
    ap.add_argument("--servicio", type=Path, required=True)
    ap.add_argument("--horas", type=float, default=3.0)
    ap.add_argument("--margen-min", type=float, default=45.0, help="tope extra para cerrar")
    ap.add_argument("--disco-gb", type=float, default=20.0)
    ap.add_argument("--chequeo-min", type=float, default=20.0)
    ap.add_argument("--evento-min", type=float, default=4.0, help="minutos entre eventos, mínimo")
    ap.add_argument("--evento-max", type=float, default=10.0)
    ap.add_argument("--semilla", type=int, default=None)
    ap.add_argument("--salida", type=Path, required=True)
    ap.add_argument("--conservar", action="store_true", help="no borrar la carpeta de trabajo")
    a = ap.parse_args()
    for b in (a.quanticd, a.medicion, a.servicio):
        if not b.is_file():
            print(f"falta {b}", file=sys.stderr)
            return 2
    if (a.salida / "resumen.json").exists():
        print(f"{a.salida} ya tiene resumen.json", file=sys.stderr)
        return 2
    if a.semilla is None:
        a.semilla = random.SystemRandom().randrange(2**32)
    a.salida.mkdir(parents=True, exist_ok=True)
    (a.salida / "plan.json").write_text(json.dumps(
        {k: (str(v) if isinstance(v, Path) else v) for k, v in vars(a).items()
         if k not in ("quanticd", "medicion", "servicio", "salida")}, indent=1))
    p = Prueba(a)

    def cortar(*_):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, cortar)
    try:
        p.correr()
    except KeyboardInterrupt:
        p.motivo_fin = "cortada a mano"
        p.fallo("prueba cortada antes de terminar")
    except Exception as e:  # noqa: BLE001
        p.fallo(f"la prueba se detuvo: {type(e).__name__}: {e}")
    finally:
        p.parar_todo()
        r = p.resumen()
        (a.salida / "resumen.json").write_text(json.dumps(r, indent=1))
        if not a.conservar:
            shutil.rmtree(p.trab, ignore_errors=True)
        p.b(f"fin: {len(r['fallos'])} fallos; resumen en {a.salida / 'resumen.json'}")
    return 1 if p.fallos else 0


if __name__ == "__main__":
    sys.exit(main())
