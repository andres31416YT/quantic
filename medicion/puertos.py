"""Puertos para los procesos que arrancan los scripts de medición y el arnés de resistencia.

Fuera del rango efímero del sistema (`/proc/sys/net/ipv4/ip_local_port_range`), sin repetir en el
mismo proceso de Python y libres al elegirlos. Fuera de ese rango, el sistema no se los da a otro
proceso por su cuenta (bind al 0, conexiones salientes), así que nadie los toma entre elegirlos y
arrancar el programa que los usa. `escucha` comprueba en /proc que quien escucha en un puerto es
el proceso que se arrancó, y no otro que lo tomó. Solo 127.0.0.1 y Linux.
"""
import os
import random
import socket
from pathlib import Path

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


def comprobar_que_escucha(nombre: str, pid: int, *puertos: int):
    """Error claro si `pid` no es quien escucha en todos `puertos`: otro proceso los tomó."""
    ajenos = [p for p in puertos if not escucha(pid, p)]
    if ajenos:
        raise RuntimeError(f"{nombre}: no es quien escucha en {ajenos}; otro proceso tiene ese "
                           "puerto")
