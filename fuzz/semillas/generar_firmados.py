#!/usr/bin/env python3
"""Semillas válidas de firmados.reg (formato con suma) para el objetivo l2_firmados.

Cada semilla es: un byte (el número siguiente al último verificado) y el registro. Las sumas
se calculan aquí con hashlib, aparte del código que se prueba:
  simple:  sha3_384("QTC-L2-FIRMADOS-MARCA-v1"   ‖ anterior ‖ n(le64) ‖ hash)[:16]
  versión: sha3_384("QTC-L2-FIRMADOS-VERSION-v1" ‖ anterior ‖ n(le64) ‖ huella ‖ tx ‖ tarifa(le64))[:16]
  firmada: sha3_384("QTC-L2-FIRMADOS-VERSION-v2" ‖ anterior ‖ n ‖ huella ‖ tx ‖ tarifa ‖ altura(le64))[:16]
Uso: semillas_firmados.py <carpeta>
"""
import hashlib
import struct
import sys
from pathlib import Path


def h(b: int) -> bytes:
    return bytes([b]) * 48


class Registro:
    def __init__(self):
        self.anterior = bytes(16)
        self.texto = ""

    def simple(self, n: int, tx: bytes):
        s = hashlib.sha3_384(b"QTC-L2-FIRMADOS-MARCA-v1" + self.anterior + struct.pack("<Q", n) + tx).digest()[:16]
        self.texto += f"{n} {tx.hex()} {s.hex()}\n"
        self.anterior = s
        return self

    def version(self, n: int, huella: bytes, tx: bytes, tarifa: int):
        s = hashlib.sha3_384(b"QTC-L2-FIRMADOS-VERSION-v1" + self.anterior + struct.pack("<Q", n)
                             + huella + tx + struct.pack("<Q", tarifa)).digest()[:16]
        self.texto += f"v {n} {huella.hex()} {tx.hex()} {tarifa} {s.hex()}\n"
        self.anterior = s
        return self

    def firmada(self, n: int, huella: bytes, tx: bytes, tarifa: int, altura: int):
        s = hashlib.sha3_384(b"QTC-L2-FIRMADOS-VERSION-v2" + self.anterior + struct.pack("<Q", n)
                             + huella + tx + struct.pack("<Q", tarifa) + struct.pack("<Q", altura)).digest()[:16]
        self.texto += f"w {n} {huella.hex()} {tx.hex()} {tarifa} {altura} {s.hex()}\n"
        self.anterior = s
        return self


def semillas():
    yield "vacio", 0, ""
    yield "simples", 4, Registro().simple(0, h(1)).simple(1, h(2)).simple(2, h(3)).simple(3, h(4)).texto
    yield "dudoso", 9, Registro().simple(6, h(0)).simple(7, h(1)).simple(8, h(2)).texto
    yield "versiones", 3, (Registro().version(0, h(10), h(11), 100)
                           .version(1, h(20), h(21), 100).version(1, h(20), h(22), 150)
                           .version(2, h(30), h(31), 5).texto)
    r = Registro()
    for i, tarifa in enumerate([10, 20, 30, 40]):
        r.version(5, h(50), h(51 + i), tarifa)
    yield "maximo_de_versiones", 6, r.texto
    yield "mezcla", 12, (Registro().simple(9, h(0)).simple(10, h(7))
                         .version(11, h(60), h(61), 1000).version(11, h(60), h(62), 2000).texto)
    t = Registro().simple(0, h(1)).version(1, h(20), h(21), 100).texto
    yield "sin_salto_final", 2, t.rstrip("\n")
    yield "cola_cortada", 2, t + "2 " + h(9).hex()[:40]
    yield "cola_v_cortada", 2, t + "v 2 " + h(9).hex()
    yield "tarifa_grande", 1, Registro().version(0, h(70), h(71), 2**64 - 2).texto
    yield "con_altura", 3, (Registro().version(0, h(80), h(81), 100)
                            .firmada(1, h(82), h(83), 200, 500).firmada(1, h(82), h(84), 300, 501)
                            .firmada(2, h(85), h(86), 50, 900).texto)
    t = Registro().firmada(0, h(90), h(91), 7, 10).texto
    yield "cola_w_cortada", 1, t + "w 1 " + h(9).hex() + " " + h(8).hex() + " 5 1"


def main():
    d = Path(sys.argv[1])
    d.mkdir(parents=True, exist_ok=True)
    for nombre, sig, texto in semillas():
        (d / f"semilla-{nombre}").write_bytes(bytes([sig]) + texto.encode())
    print(len(list(semillas())), "semillas en", d)


if __name__ == "__main__":
    main()
