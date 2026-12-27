#!/usr/bin/env python3
"""Memoria de un nodo `quanticd` de producción (RocksDB) bajo tráfico constante, en regtest.

Levanta **un** nodo regtest en una carpeta temporal, solo en 127.0.0.1, y lo hace trabajar:
transacciones de `quantic-medicion generar` y un bloque tras cada tanda. Cada `--cada-s`
segundos anota:
- la memoria del proceso (RSS);
- la memoria de RocksDB que el nodo escribe en su registro con `estadisticas_almacen_s`
  (memtables, inmutables, caché de bloques, lectores);
- en disco, el WAL (`*.log`) y las tablas SST, para ver cuándo se vuelcan las memtables.

También mide la velocidad: cuánto tarda `generatetoaddress` en conectar cada bloque, y cuántas
transacciones entran por segundo.

Al final comprueba que **un SIGKILL no pierde ningún bloque**: varias veces mata el nodo
justo después de que `generatetoaddress` responde, lo vuelve a arrancar y exige la misma punta.

No levanta ninguna red: un nodo, sin pares, sin semillas, y se apaga al terminar.

    python3 medicion/memoria_nodo.py --quanticd target/release/quanticd \\
        --medicion target/release/quantic-medicion --minutos 30 --salida /tmp/mem
"""
import argparse
import csv
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from piloto import Rpc  # noqa: E402
from puertos import comprobar_que_escucha, puerto_libre  # noqa: E402

PATRON = re.compile(
    r'memoria del almacén.*?memtables_mib="?([\d.]+)"?.*?inmutables=(\d+).*?'
    r'cache_bloques_mib="?([\d.]+)"?.*?lectores_mib="?([\d.]+)"?.*?sst_mib="?([\d.]+)"?.*?'
    r'mayor="?(\w+)"?.*?mayor_mib="?([\d.]+)"?')
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def rss_kib(pid: int) -> int:
    for l in Path(f"/proc/{pid}/status").read_text().splitlines():
        if l.startswith("VmRSS:"):
            return int(l.split()[1])
    return 0


def disco(cadena: Path) -> tuple[int, int, int]:
    """(bytes de WAL, número de SST, bytes de SST) en la carpeta de RocksDB."""
    wal = sst_n = sst_b = 0
    for f in cadena.glob("*"):
        try:
            t = f.stat().st_size
        except OSError:
            continue
        if f.suffix == ".log":
            wal += t
        elif f.suffix == ".sst":
            sst_n += 1
            sst_b += t
    return wal, sst_n, sst_b


class Nodo:
    def __init__(self, bin_: Path, dir_: Path, extra: str, cada_s: int):
        self.bin, self.dir = bin_, dir_
        self.rpc_puerto, self.p2p = puerto_libre(), puerto_libre()
        self.cfg = dir_ / "q.toml"
        self.cfg.write_text(
            f"network = 'regtest'\ndatadir = '{dir_ / 'datos'}'\n"
            f"listen = '127.0.0.1:{self.p2p}'\nrpc_listen = '127.0.0.1:{self.rpc_puerto}'\n"
            "connect = []\ndnsseed = false\nfixedseeds = false\n"
            f"estadisticas_almacen_s = {cada_s}\n{extra}")
        self.log = dir_ / "salida.log"
        self.proc: subprocess.Popen | None = None
        self.rpc: Rpc | None = None

    @property
    def cookie(self) -> Path:
        return self.dir / "datos" / "regtest" / ".cookie"

    @property
    def cadena(self) -> Path:
        return self.dir / "datos" / "regtest" / "chain"

    def arrancar(self):
        self.cookie.unlink(missing_ok=True)
        # El registro de la memoria es de nivel info.
        entorno = dict(os.environ, RUST_LOG="warn,quanticd=info")
        self.proc = subprocess.Popen([str(self.bin), "--config", str(self.cfg)],
                                     stdout=self.log.open("a"), stderr=subprocess.STDOUT,
                                     stdin=subprocess.DEVNULL, env=entorno)
        fin = time.time() + 120
        while time.time() < fin:
            if self.proc.poll() is not None:
                raise RuntimeError(f"quanticd terminó: {self.log.read_text()[-2000:]}")
            if self.cookie.exists() and self.cookie.read_text().strip():
                try:
                    self.rpc = Rpc(self.rpc_puerto, self.cookie.read_text().strip(), True)
                    self.rpc.llamar("getblockchaininfo")
                except Exception:
                    time.sleep(0.2)
                    continue
                try:
                    comprobar_que_escucha("quanticd", self.proc.pid, self.p2p, self.rpc_puerto)
                except RuntimeError:
                    self.matar()
                    raise
                return
            time.sleep(0.2)
        raise RuntimeError("quanticd no respondió")

    def matar(self):
        if self.proc and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGKILL)
            self.proc.wait()

    def apagar(self):
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(60)
            except subprocess.TimeoutExpired:
                self.matar()

    def llamar(self, *a):
        assert self.rpc is not None
        return self.rpc.llamar(*a)

    def altura(self) -> int:
        return self.llamar("getblockchaininfo")["blocks"]


def medicion(binm: Path, nodo: Nodo | None, *args: str) -> dict:
    cmd = [str(binm)]
    if nodo is not None:
        cmd += ["--rpc", f"http://127.0.0.1:{nodo.rpc_puerto}", "--cookie", str(nodo.cookie)]
    out = subprocess.run(cmd + list(args), check=True, capture_output=True, timeout=1800).stdout
    return json.loads(out.decode().strip().splitlines()[-1])


def ultima_memoria(log: Path) -> dict | None:
    with log.open("rb") as f:
        f.seek(0, os.SEEK_END)
        f.seek(max(0, f.tell() - 65536))
        cola = f.read().decode(errors="replace")
    ms = PATRON.findall(ANSI.sub("", cola))
    if not ms:
        return None
    m = ms[-1]
    return {"memtables_mib": float(m[0]), "inmutables": int(m[1]),
            "cache_bloques_mib": float(m[2]), "lectores_mib": float(m[3]),
            "sst_mib": float(m[4]), "mayor": m[5], "mayor_mib": float(m[6])}


def enviar(nodo: Nodo, binm: Path, trab: Path, n: int) -> tuple[int, int]:
    arch = trab / "tx.hex"
    medicion(binm, nodo, "generar", "--n", str(n), "--salida", str(arch))
    bien = mal = 0
    for hx in arch.read_text().split():
        try:
            nodo.llamar("sendrawtransaction", hx)
            bien += 1
        except Exception:
            mal += 1
    return bien, mal


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--quanticd", type=Path, required=True)
    ap.add_argument("--medicion", type=Path, required=True)
    ap.add_argument("--minutos", type=float, default=30)
    ap.add_argument("--tx-por-bloque", type=int, default=200)
    ap.add_argument("--cada-s", type=int, default=15)
    ap.add_argument("--pausa-s", type=float, default=0.0,
                    help="espera tras cada bloque (tráfico lento, como en la resistencia)")
    ap.add_argument("--matar", type=int, default=5, help="SIGKILL al final")
    ap.add_argument("--extra", default="", help="líneas de configuración del nodo")
    ap.add_argument("--salida", type=Path, required=True)
    ap.add_argument("--conservar", action="store_true")
    a = ap.parse_args()
    a.salida.mkdir(parents=True, exist_ok=True)
    # La carpeta de datos va dentro de la salida, no en /tmp (que puede borrarse a media corrida).
    trab = Path(tempfile.mkdtemp(prefix="trabajo-", dir=a.salida))
    nodo = Nodo(a.quanticd, trab, a.extra.replace("\\n", "\n"), a.cada_s)
    filas, bloques, resumen = [], [], {}
    try:
        nodo.arrancar()
        minero = medicion(a.medicion, None, "direccion")["direccion"]
        nodo.llamar("generatetoaddress", 110, minero)
        inicio = time.time()
        fin = inicio + a.minutos * 60
        proxima = inicio
        enviadas = rechazadas = 0
        while time.time() < fin:
            b, m = enviar(nodo, a.medicion, trab, a.tx_por_bloque)
            enviadas, rechazadas = enviadas + b, rechazadas + m
            t0 = time.perf_counter()
            nodo.llamar("generatetoaddress", 1, minero)
            bloques.append(time.perf_counter() - t0)
            time.sleep(a.pausa_s)
            if time.time() >= proxima:
                proxima += a.cada_s
                wal, sst_n, sst_b = disco(nodo.cadena)
                fila = {"t_s": round(time.time() - inicio), "rss_kib": rss_kib(nodo.proc.pid),
                        "altura": nodo.altura(), "wal_bytes": wal,
                        "sst_n": sst_n, "sst_bytes": sst_b, "enviadas": enviadas}
                fila.update(ultima_memoria(nodo.log) or {})
                filas.append(fila)
                print(json.dumps(fila), flush=True)
        dur = time.time() - inicio
        orden = sorted(bloques)
        resumen = {
            "minutos": round(dur / 60, 1), "tx_por_bloque": a.tx_por_bloque,
            "extra": a.extra, "pausa_s": a.pausa_s, "bloques": len(bloques),
            "tx_enviadas": enviadas, "tx_rechazadas": rechazadas,
            "tx_por_s": round(enviadas / dur, 1),
            "bloque_ms_mediana": round(orden[len(orden) // 2] * 1000, 1),
            "bloque_ms_p95": round(orden[int(len(orden) * 0.95)] * 1000, 1),
            "rss_mib_inicio": round(filas[0]["rss_kib"] / 1024, 1) if filas else None,
            "rss_mib_max": round(max(f["rss_kib"] for f in filas) / 1024, 1) if filas else None,
            "rss_mib_final": round(filas[-1]["rss_kib"] / 1024, 1) if filas else None,
            "rss_mib_mediana": round(sorted(f["rss_kib"] for f in filas)[len(filas) // 2] / 1024, 1)
            if filas else None,
            "malloc_arena_max": os.environ.get("MALLOC_ARENA_MAX"),
            "memtables_mib_max": max((f.get("memtables_mib", 0) for f in filas), default=0),
            "sst_final": filas[-1]["sst_n"] if filas else None,
        }
        # SIGKILL justo después de confirmar un bloque: ninguno se pierde.
        perdidos = 0
        for _ in range(a.matar):
            enviar(nodo, a.medicion, trab, 20)
            nodo.llamar("generatetoaddress", 1, minero)
            antes = (nodo.llamar("getbestblockhash"), nodo.altura())
            nodo.matar()
            nodo.arrancar()
            if (nodo.llamar("getbestblockhash"), nodo.altura()) != antes:
                perdidos += 1
        resumen["sigkill"] = a.matar
        resumen["sigkill_bloques_perdidos"] = perdidos
    finally:
        nodo.apagar()
        if filas:
            with (a.salida / "muestras.csv").open("w", newline="") as f:
                campos = sorted({k for fi in filas for k in fi})
                w = csv.DictWriter(f, fieldnames=campos)
                w.writeheader()
                w.writerows(filas)
        (a.salida / "resumen.json").write_text(json.dumps(resumen, indent=1))
        if nodo.log.exists():
            shutil.copy(nodo.log, a.salida / "nodo.log")
        if not a.conservar:
            shutil.rmtree(trab, ignore_errors=True)
    print(json.dumps(resumen), flush=True)
    if resumen.get("sigkill_bloques_perdidos"):
        sys.exit(1)


if __name__ == "__main__":
    main()
