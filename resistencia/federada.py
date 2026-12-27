#!/usr/bin/env python3
"""Resistencia larga de la L2 federada en regtest: 4 nodos, coordinador, 15 miembros y 2 espejos.

Extiende `resistencia.py` (mismo tráfico, mismos chequeos de la cadena y de la L2) con la L2 de
miembros separados (`quantic-l2-miembro`) y espejos (`quantic-l2-espejo`). Solo 127.0.0.1,
carpetas de trabajo propias y datos de PRUEBA. Todo se apaga al terminar. No es una red pública.

Eventos nuevos, además de matar nodos o el coordinador, reiniciar nodos y reorganizar hasta 20
bloques:
- `miembros`: se caen de 1 a 4 miembros (SIGKILL) durante 1 a 4 minutos, mientras sigue el
  tráfico; la L2 tiene que seguir con 11 de 15;
- `cinco_caidos`: se caen 5; no se puede publicar ningún lote, nada aceptado se pierde, y al
  volver los 5 la L2 sigue;
- `espejo`: un espejo muere (SIGKILL) y vuelve;
- `tasa`: se llenan las mempools (de `--mempool-mb`) con transacciones de la L1 que pagan más,
  y la tasa mínima sube (con el reemplazo por tarifa, el lote atascado sale con otra versión).

Chequeos nuevos, además de los de `resistencia.py`:
- ningún miembro firmó dos lotes distintos con el mismo número, ni dos miembros lotes distintos
  con el mismo número (`firmados.reg`: una sola huella por número);
- los dos espejos tienen los mismos lotes que el coordinador, hasta el último que tienen los dos;
- el puente cubre la deuda (`valor_puente` ≥ `deuda`);
- memoria y descriptores de todos los procesos, cada minuto (`recursos.csv`, ver `informe.py`).

El saldo de prueba se calcula para toda la corrida: `--deposito-qtic` (por defecto, lo que cuesta
una transferencia por segundo durante `--horas`, con margen) y `--puente-qtic` para las tarifas
de los lotes en la cadena base.

Uso:
    python3.11 resistencia/federada.py --quanticd <quanticd> --medicion <quantic-medicion> \\
        --servicio <quantic-l2-servicio> --miembro <quantic-l2-miembro> \\
        --espejo <quantic-l2-espejo> --horas 3 --semilla 20261224 --salida <carpeta>
"""

from __future__ import annotations

import argparse
import hashlib
import hmac
import json
import os
import random
import re
import secrets
import shutil
import signal
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import resistencia as r  # noqa: E402
from resistencia import (  # noqa: E402
    METODOS_L2, Bitacora, Nodo, Puente, Servicio, ahora, medicion, parar_proc, recursos, tam_dir,
)

TASA_MAX_EVENTO = 30  # tasa más alta que pide una subida de tasa (ver ev_tasa)
MIEMBROS = 15
K = 11
COIN = r.COIN


def privado(p: Path, texto: str):
    fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(texto)


class Proceso(Servicio):
    """Un proceso HTTP de la L2 (miembro o espejo) con puerto fijo, que se puede rearrancar."""

    def __init__(self, nombre: str, bin_: Path, config: Path, puerto: int, log: Path):
        super().__init__(bin_, str(config), puerto, log)
        self.nombre = nombre
        self.url = f"http://127.0.0.1:{puerto}"

    def cambiar_puerto(self, nuevo: int):
        super().cambiar_puerto(nuevo)
        self.url = f"http://127.0.0.1:{nuevo}"


class Federada(r.Prueba):
    def __init__(self, a):
        super().__init__(a)
        self.miembros: list[Proceso] = []
        self.espejos: list[Proceso] = []
        self.caidos_hasta: dict[int, float] = {}  # miembro → cuándo vuelve
        self.caidas: list[dict] = []
        self.subidas_tasa: list[dict] = []
        self.cinco: list[dict] = []

    # -- red: como en resistencia.py, con mempools chicas para poder subir la tasa.
    def montar(self):
        a = self.a
        self.clave = secrets.token_hex(16)
        s = secrets.token_hex(8)
        auth = f"l2:{s}${hmac.new(s.encode(), self.clave.encode(), hashlib.sha256).hexdigest()}"
        extra = (f"rpcauth = ['{auth}']\nrpcwhitelist = ['l2:{METODOS_L2}']\n"
                 f"mempool_mb = {a.mempool_mb}\n")
        if a.estadisticas_almacen_s > 0:
            extra += f"estadisticas_almacen_s = {a.estadisticas_almacen_s}\n"
        self.puentes = [Puente(0) for _ in range(4)]
        self.nodos = [Nodo(i, a.quanticd, self.trab / f"n{i}", self.puentes[(i + 1) % 4].puerto,
                           extra) for i in range(4)]
        for n, p in zip(self.nodos, self.puentes):
            p.destino = n.p2p
        for n, p in zip(self.nodos, self.puentes):
            n.arrancar()
            p.destino = n.p2p  # si el primer arranque tuvo que cambiar de puerto
        self.minero = medicion(a.medicion, None, "direccion")["direccion"]
        # Más bloques que en resistencia.py: el puente y el depósito son más grandes.
        self.minar(0, 130)
        self.converger("arranque")

    # -- L2 federada
    def montar_l2(self):
        a, n0 = self.a, self.nodos[0]
        web = r.puerto_libre()
        d = self.trab / "l2"
        prep = medicion(a.medicion, n0, "l2-preparar", "--dir", str(d), "--web", str(web),
                        "--clave", self.clave,
                        "--deposito-quanta", str(int(a.deposito_qtic * COIN)),
                        "--puente-quanta", str(int(a.puente_qtic * COIN)))
        self.puente_inicial = prep["puente_inicial"]
        # La reconstrucción tiene que partir del mismo valor del puente que `l2-preparar`.
        self.reconstruir_extra = ("--puente-quanta", str(int(a.puente_qtic * COIN)))
        base = Path(prep["config"]).read_text()
        # Los parámetros comunes, tal cual los escribió l2-preparar.
        comunes = "".join(l + "\n" for l in base.splitlines()
                          if re.match(r"^(federacion_llaves|consejo_llaves|k|k_consejo|t_r|t_d|"
                                      r"c_dep|cuenta_tarifas|puente_inicial) =", l))
        # Miembros: cada uno con su llave de PRUEBA (la i+1 de l2-preparar) y su clave HMAC.
        # La mitad en n0 y la otra en n1: en una partición siguen todos del mismo lado.
        for i in range(MIEMBROS):
            md = d / f"m{i}"
            md.mkdir(parents=True, exist_ok=True)
            privado(md / "llave", bytes([i + 1] * 32).hex() + "\n")
            privado(md / "hmac", secrets.token_hex(32))
            puerto = r.puerto_libre()
            nodo = self.nodos[i % 2]
            cfg = md / "miembro.toml"
            cfg.write_text(
                f"[servidor]\nred = 'regtest'\nescuchar = '127.0.0.1:{puerto}'\n"
                f"rpc = 'http://127.0.0.1:{nodo.rpc_puerto}'\nrpc_usuario = 'l2'\n"
                f"rpc_contrasena_archivo = '{d}/clave-rpc'\npeticiones_por_minuto = 1000\n"
                f"[miembro]\ndatos = '{md}/datos'\nllave_archivo = '{md}/llave'\n"
                f"clave_coordinador_archivo = '{md}/hmac'\n{comunes}")
            m = Proceso(f"m{i}", a.miembro, cfg, puerto, md / "salida.log")
            self.miembros.append(m)
        for m in self.miembros:
            m.arrancar(self.b)
        # Después de arrancarlos: si alguno tuvo que cambiar de puerto, ya está en su `url`.
        urls = [(m.url, i, d / f"m{i}" / "hmac") for i, m in enumerate(self.miembros)]
        # El coordinador: la configuración de l2-preparar sin firmantes, con los 15 miembros.
        cfg = "".join(l + "\n" for l in base.splitlines() if not l.startswith("firmantes_archivo"))
        for u, i, h in urls:
            cfg += f"[[l2.miembros]]\nurl = '{u}'\nindice = {i}\nclave_archivo = '{h}'\n"
        Path(prep["config"]).write_text(cfg)
        self.serv = Servicio(a.servicio, prep["config"], web, self.trab / "servicio.log")
        self.serv.arrancar(self.b)
        # Espejos: en n2 y n3, con el coordinador y un miembro como fuentes.
        for j in range(2):
            ed = d / f"espejo{j}"
            ed.mkdir(parents=True, exist_ok=True)
            puerto = r.puerto_libre()
            nodo = self.nodos[2 + j]
            fuentes = f"['http://127.0.0.1:{self.serv.puerto}', '{self.miembros[j].url}']"
            c = ed / "espejo.toml"
            c.write_text(
                f"[servidor]\nred = 'regtest'\nescuchar = '127.0.0.1:{puerto}'\n"
                f"rpc = 'http://127.0.0.1:{nodo.rpc_puerto}'\nrpc_usuario = 'l2'\n"
                f"rpc_contrasena_archivo = '{d}/clave-rpc'\npeticiones_por_minuto = 1000\n"
                f"[espejo]\ndatos = '{ed}/datos'\n{comunes}fuentes = {fuentes}\ncada_s = 10\n")
            e = Proceso(f"espejo{j}", a.espejo, c, puerto, ed / "salida.log")
            e.arrancar(self.b)
            self.espejos.append(e)
        self.minar(0, 1)
        self.ok("POST", "/deposito", json.dumps({"origen": prep["deposito"], "cuenta": prep["cuenta"]}))
        self.ok("POST", "/armar")
        self.minar(0, 30)
        # Los miembros miran sus propios nodos: si alguno no llegó a la punta, ve el depósito
        # con menos de 30 confirmaciones y no firma el barrido.
        self.converger("depósito confirmado en los 4 nodos")
        self.ok("POST", "/armar")
        self.minar(0, 1)
        self.converger("L2 lista")
        self.nonce = 0
        self.max_nonce = int(prep["deposito_monto"]) // (r.MONTO_L2 + r.TARIFA_L2)
        self.b("L2:", f"saldo de prueba para {self.max_nonce} transferencias "
               f"(~{self.max_nonce / 3600:.1f} h a una por segundo)")
        self.l2_agotada_en = None
        self.cola_l2: list[str] = []

    def procesos(self) -> list:
        def responde(p):
            try:
                return p.pedir("GET", "/estado", timeout=20)[0] == 200
            except OSError:
                return False

        return super().procesos() + [(p.nombre, p.proc, [p.puerto], lambda p=p: responde(p))
                                     for p in self.miembros + self.espejos]

    def estado_de(self, p: Proceso) -> dict | None:
        try:
            st, j = p.pedir("GET", "/estado", timeout=20)
            return j if st == 200 else None
        except OSError:
            return None

    def lote_coordinador(self):
        try:
            st, j = self.serv.pedir("GET", "/estado", timeout=30)
            return j.get("lote") if st == 200 else None
        except OSError:
            return None

    # -- eventos
    def evento(self):
        tipos = ([t for t in self.a.tipos.split(",") if t] or
                 ["matar_nodo", "matar_servicio", "reiniciar_nodo", "reorg", "reorg", "miembros",
                  "miembros", "cinco_caidos", "espejo", "tasa"])
        tipo = self.rng_ev.choice(tipos)
        with self.lock:
            t0 = time.time()
            det = getattr(self, f"ev_{tipo}")()
            self.eventos.append({"hora": ahora(), "tipo": tipo, "s": round(time.time() - t0, 1),
                                 **det})
            self.b("evento", tipo, det)

    def ev_miembros(self):
        vivos = [i for i in range(MIEMBROS) if i not in self.caidos_hasta]
        k = self.rng_ev.randint(1, max(1, 4 - len(self.caidos_hasta)))
        k = min(k, 4 - len(self.caidos_hasta))
        if k <= 0:
            return {"caen": [], "nota": "ya hay 4 caídos"}
        caen = sorted(self.rng_ev.sample(vivos, k))
        dur = self.rng_ev.uniform(60, 240)
        for i in caen:
            parar_proc(self.miembros[i].proc, signal.SIGKILL)
            self.caidos_hasta[i] = time.time() + dur
        self.caidas.append({"hora": ahora(), "miembros": caen, "lote_antes": self.lote_coordinador(),
                            "dur_s": round(dur)})
        return {"caen": caen, "fuera_s": round(dur), "caidos_ahora": sorted(self.caidos_hasta)}

    def volver_miembros(self, todos=False):
        t = time.time()
        for i, hasta in list(self.caidos_hasta.items()):
            if todos or t >= hasta:
                self.miembros[i].arrancar(self.b)
                del self.caidos_hasta[i]
                for c in self.caidas:
                    if i in c["miembros"] and "lote_despues" not in c:
                        c["lote_despues"] = self.lote_coordinador()

    def ev_cinco_caidos(self):
        # Primero vuelven los que estuvieran caídos, para que sean exactamente 5.
        self.volver_miembros(todos=True)
        caen = sorted(self.rng_ev.sample(range(MIEMBROS), 5))
        for i in caen:
            parar_proc(self.miembros[i].proc, signal.SIGKILL)
        antes = self.lote_coordinador()
        for _ in range(5):
            self.enviar_l2()
        intentos = []
        for _ in range(2):
            try:
                st, j = self.serv.pedir("POST", "/armar", timeout=180)
                intentos.append(st)
                if st == 200 and j.get("lote") is not None:
                    self.fallo(f"con 5 miembros caídos se publicó el lote {j['lote']}")
            except OSError:
                intentos.append(-1)
            self.minar(0, 1)
        durante = self.lote_coordinador()
        if antes is not None and durante is not None and durante != antes:
            self.fallo(f"con 5 caídos el lote pasó de {antes} a {durante}")
        for i in caen:
            self.miembros[i].arrancar(self.b)
        # Al volver, la L2 sigue: un lote nuevo en pocos intentos (puede tener que esperar a
        # que un lote reemplazado sea firme, ~21 bloques).
        despues = None
        for _ in range(30):
            try:
                st, j = self.serv.pedir("POST", "/armar", timeout=180)
                if st == 200 and j.get("lote") is not None:
                    despues = j["lote"]
                    self.lotes_armados += 1
                    break
            except OSError:
                pass
            self.minar(0, 1)
            time.sleep(1)
        if despues is None:
            self.fallo("al volver los 5 miembros, la L2 no publicó ningún lote")
        det = {"caen": caen, "lote_antes": antes, "lote_durante": durante,
               "armar_durante": intentos, "lote_al_volver": despues}
        self.cinco.append(det)
        return det

    def ev_espejo(self):
        j = self.rng_ev.randrange(2)
        parar_proc(self.espejos[j].proc, signal.SIGKILL)
        fuera = self.rng_ev.uniform(5, 30)
        time.sleep(fuera)
        self.espejos[j].arrancar(self.b)
        return {"espejo": j, "fuera_s": round(fuera, 1)}

    def tasa_minima(self, k: int = 0) -> int:
        n = self.nodos[k]
        base = n.llamar("getblockchaininfo").get("base_fee", 1)
        return int(base) + int(n.llamar("getmempoolinfo").get("min_tip_rate", 1))

    def tasas(self) -> list:
        res = []
        for k in range(len(self.nodos)):
            try:
                res.append(self.tasa_minima(k))
            except Exception:  # noqa: BLE001 (un nodo caído)
                res.append(None)
        return res

    def ev_tasa(self):
        antes = self.tasa_minima()
        # `generar` gasta monedas de 200 000 quanta y exige que la tarifa no pase de la mitad: con
        # transacciones de unos 2000 vbytes, una tasa de más de ~50 no se puede pagar. Tope 30, con margen.
        tasa = min(antes * self.rng_ev.randint(3, 8), TASA_MAX_EVENTO)
        if tasa <= antes:
            return {"tasa_antes": antes, "nota": f"la mínima ya llega al tope {TASA_MAX_EVENTO}"}
        arch = self.trab / "tasa.hex"
        medicion(self.a.medicion, self.nodos[0], "generar", "--n", str(self.a.tx_tasa),
                 "--tasa", str(tasa), "--salida", str(arch))
        # A los 4 nodos, como una subida de verdad, que llega a toda la red. Si solo llenara la
        # mempool de n0, las tasas mínimas de los nodos se separarían más del doble y los
        # miembros de los otros nodos no firmarían (TASA_MAXIMA_FACTOR): la L2 pararía hasta que
        # se acercaran. Ese caso está anotado en las notas de la corrida, para decidir aparte.
        enviadas = 0
        for hx in arch.read_text().split():
            ok = False
            for n in self.nodos:
                try:
                    n.llamar("sendrawtransaction", hx)
                    ok = True
                except Exception:  # noqa: BLE001 (ya la tenía, o un nodo caído)
                    pass
            enviadas += ok
        arch.unlink()
        despues = self.tasa_minima()
        det = {"tasa_antes": antes, "pagan": tasa, "enviadas": enviadas, "tasa_despues": despues,
               "tasas_nodos": self.tasas()}
        self.subidas_tasa.append({"hora": ahora(), **det})
        return det

    # -- chequeos
    def chequear_l2(self, final: bool) -> dict:
        res = super().chequear_l2(final)
        if final:
            res.update(self.tamanos_lote())
        res.update(self.chequear_firmas())
        res.update(self.chequear_espejos())
        try:
            e = self.ok("GET", "/estado")
            cubre = int(e["valor_puente"]) >= int(e["deuda"])
            if not cubre:
                self.fallo(f"el puente no cubre la deuda: {e['valor_puente']} < {e['deuda']}")
            res.update({"valor_puente": e["valor_puente"], "deuda": e["deuda"],
                        "puente_cubre": cubre})
        except Exception as ex:  # noqa: BLE001
            self.fallo(f"no se pudo leer el estado del coordinador: {ex}")
        return res

    def tamanos_lote(self) -> dict:
        """vsize de la transacción de cada lote publicado, para el peor caso de la tarifa."""
        tam = []
        for t in getattr(self, "txids_lote", []):
            try:
                tam.append(int(self.nodos[0].llamar("getrawtransaction", t, True)["vsize"]))
            except Exception:  # noqa: BLE001
                pass
        if not tam:
            return {}
        tam.sort()
        return {"lote_vsize_min": tam[0], "lote_vsize_mediana": tam[len(tam) // 2],
                "lote_vsize_max": tam[-1], "lote_vsize_n": len(tam)}

    def chequear_firmas(self) -> dict:
        """Una sola huella (o un solo hash, en líneas de antes) por número, en todos los
        miembros juntos."""
        por_numero: dict[int, set[str]] = {}
        versiones = 0
        for i in range(MIEMBROS):
            f = self.trab / "l2" / f"m{i}" / "datos" / "firmados.reg"
            try:
                texto = f.read_text()
            except OSError:
                continue
            lineas = texto.splitlines()
            if lineas and not texto.endswith("\n"):
                lineas.pop()  # cola a medio escribir (SIGKILL): el miembro la descarta al abrir
            for l in lineas:
                c = l.split()
                if not c:
                    continue
                # «v n huella hash tarifa» (y una suma al final, con la suma de comprobación);
                # «w n huella hash tarifa altura suma» (lo mismo, con la altura del límite de
                # gasto, docs/l2/federada.md § 13); «n hash» (y una suma).
                if (len(c) in (5, 6) and c[0] == "v") or (len(c) == 7 and c[0] == "w"):
                    por_numero.setdefault(int(c[1]), set()).add("h:" + c[2])
                    versiones += 1
                elif len(c) in (2, 3):
                    por_numero.setdefault(int(c[0]), set()).add("t:" + c[1])
                else:
                    self.fallo(f"firmados.reg del miembro {i}: línea que no se reconoce: {l[:40]}")
        dobles = {n: len(s) for n, s in por_numero.items() if len(s) > 1}
        if dobles:
            self.fallo(f"lotes distintos firmados con el mismo número: {dobles}")
        return {"firmas_numeros": len(por_numero), "firmas_versiones": versiones,
                "firmas_dobles": len(dobles)}

    def chequear_espejos(self) -> dict:
        estados = []
        for e in self.espejos:
            if not e.vivo():
                e.arrancar(self.b)
            estados.append(self.estado_de(e))
        if any(s is None for s in estados):
            self.fallo("un espejo no responde a /estado")
            return {"espejos_ok": False}
        lotes = [s.get("lote") for s in estados]
        comun = min((x for x in lotes if x is not None), default=None)
        distintos = 0
        if comun is not None and all(x is not None for x in lotes):
            for k in range(comun + 1):
                hexes = set()
                for e in self.espejos:
                    st, j = e.pedir("GET", f"/lote/{k}", timeout=30)
                    hexes.add(j.get("hex") if st == 200 else None)
                hexes.add(self.ok("GET", f"/lote/{k}").get("hex"))
                if len(hexes) != 1:
                    distintos += 1
        if distintos:
            self.fallo(f"espejos y coordinador con {distintos} lotes distintos")
        mentiras = sum(f.get("mentiras", 0) for s in estados for f in s.get("fuentes", []))
        return {"espejos_lote": lotes, "espejos_distintos": distintos, "espejos_mentiras": mentiras}

    # -- recursos: también miembros y espejos.
    def muestrear(self, f):
        t = round(time.time() - self.t0)
        procs = [(f"n{n.i}", n.proc, n.dir) for n in self.nodos] + \
                [("servicio", self.serv.proc, self.trab / "l2" / "datos")] + \
                [(m.nombre, m.proc, self.trab / "l2" / m.nombre) for m in self.miembros] + \
                [(e.nombre, e.proc, self.trab / "l2" / e.nombre) for e in self.espejos]
        if not hasattr(self, "fmem"):
            self.fmem = (self.sal / "memoria.csv").open("w")
            self.fmem.write("t_s,rol,pid,rss_kib,anon_kib\n")
        for rol, p, d in procs:
            vivo = p is not None and p.poll() is None
            rss, fds = recursos(p.pid) if vivo else (-1, -1)
            f.write(f"{t},{rol},{p.pid if p else -1},{rss},{fds},{tam_dir(d)}\n")
            if rol.startswith("n") or rol == "servicio":
                mr, ma = r.memoria(p.pid) if vivo else (-1, -1)
                self.fmem.write(f"{t},{rol},{p.pid if p else -1},{mr},{ma}\n")
        f.flush()
        self.fmem.flush()

    def enviar_l2(self):
        # Los miembros que tocaba que volvieran, vuelven antes de seguir.
        self.volver_miembros()
        super().enviar_l2()

    def correr(self):
        try:
            super().correr()
        finally:
            self.volver_miembros(todos=True)

    def parar_todo(self):
        for p in self.espejos + self.miembros:
            parar_proc(p.proc)
        super().parar_todo()

    def resumen(self) -> dict:
        s = super().resumen()
        s.update({"caidas_miembros": self.caidas, "cinco_caidos": self.cinco,
                  "subidas_tasa": self.subidas_tasa,
                  "arranques_miembros": [m.arranques for m in self.miembros],
                  "arranques_espejos": [e.arranques for e in self.espejos]})
        return s


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    for b in ("quanticd", "medicion", "servicio", "miembro", "espejo"):
        ap.add_argument(f"--{b}", type=Path, required=True)
    ap.add_argument("--horas", type=float, default=3.0)
    ap.add_argument("--margen-min", type=float, default=45.0)
    ap.add_argument("--disco-gb", type=float, default=20.0)
    ap.add_argument("--chequeo-min", type=float, default=20.0)
    ap.add_argument("--evento-min", type=float, default=3.0)
    ap.add_argument("--evento-max", type=float, default=7.0)
    ap.add_argument("--mempool-mb", type=int, default=2)
    ap.add_argument("--estadisticas-almacen-s", type=int, default=0,
                    help="si > 0, los nodos anotan la memoria de RocksDB cada tantos segundos "
                         "(necesita un quanticd con estadisticas_almacen_s, de #146)")
    ap.add_argument("--tx-tasa", type=int, default=400, help="transacciones por subida de tasa")
    ap.add_argument("--deposito-qtic", type=float, default=None,
                    help="por defecto, una transferencia por segundo durante --horas, ×1,5")
    ap.add_argument("--puente-qtic", type=float, default=50.0)
    ap.add_argument("--semilla", type=int, default=None)
    ap.add_argument("--tipos", default="",
                   help="solo estos eventos, separados por comas (para corridas cortas de prueba)")
    ap.add_argument("--salida", type=Path, required=True)
    ap.add_argument("--conservar", action="store_true")
    a = ap.parse_args()
    for b in (a.quanticd, a.medicion, a.servicio, a.miembro, a.espejo):
        if not b.is_file():
            print(f"falta {b}", file=sys.stderr)
            return 2
    if (a.salida / "resumen.json").exists():
        print(f"{a.salida} ya tiene resumen.json", file=sys.stderr)
        return 2
    if a.semilla is None:
        a.semilla = random.SystemRandom().randrange(2**32)
    if a.deposito_qtic is None:
        # El tráfico manda una cada 0,5 a 1,5 s: una por segundo de media.
        a.deposito_qtic = round(a.horas * 3600 * 1.5 * (r.MONTO_L2 + r.TARIFA_L2) / COIN + 0.5, 1)
    a.salida.mkdir(parents=True, exist_ok=True)
    (a.salida / "plan.json").write_text(json.dumps(
        {k: (str(v) if isinstance(v, Path) else v) for k, v in vars(a).items()
         if k not in ("quanticd", "medicion", "servicio", "miembro", "espejo", "salida")},
        indent=1))
    p = Federada(a)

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
        res = p.resumen()
        (a.salida / "resumen.json").write_text(json.dumps(res, indent=1))
        if not a.conservar:
            shutil.rmtree(p.trab, ignore_errors=True)
        p.b(f"fin: {len(res['fallos'])} fallos; resumen en {a.salida / 'resumen.json'}")
    return 1 if p.fallos else 0


if __name__ == "__main__":
    sys.exit(main())
