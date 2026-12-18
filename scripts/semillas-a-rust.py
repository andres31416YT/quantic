#!/usr/bin/env python3
"""Convierte las semillas de una red en código Rust, después de validar el plan de infraestructura.

Lee spec/lanzamiento/<red>/semillas.toml y escribe
crates/quantic-consensus/src/lanzamiento/<red>/semillas.rs. Exige (mínimos por red en MINIMOS;
ADR 0008):

  * semillas DNS (mainnet ≥ 3, testnet ≥ 1), con DNSSEC, de operadores y registradores distintos;
  * direcciones fijas públicas (mainnet ≥ 6, testnet ≥ 3), con el puerto P2P de la red, sin repetir;
  * como mucho 2 fijas por grupo de red (/16 en IPv4, /32 en IPv6), igual que las salientes;
  * fijas en sistemas autónomos (ASN) distintos (mainnet ≥ 4, testnet ≥ 2).

Regtest no tiene semillas: el script no la acepta. Una red que no esté en MINIMOS es un error.

Solo se corre con autorización explícita del responsable del proyecto (spec/lanzamiento/README.md).
Necesita Python ≥ 3.11 (tomllib).

Uso: scripts/semillas-a-rust.py <mainnet|testnet> [--toml RUTA] [--out RUTA]
"""
import argparse
import collections
import ipaddress
import os
import re
import subprocess
import sys

if sys.version_info < (3, 11):
    sys.exit("error: hace falta Python ≥ 3.11 (tomllib)")
import tomllib  # noqa: E402

# Mínimos por red (ADR 0008). Mainnet no cambia; testnet arranca con menos infraestructura
# porque sus monedas no valen nada. No hay valor por defecto: una red sin entrada es un error.
MINIMOS = {
    "mainnet": {"dns": 3, "fijas": 6, "asn": 4},
    "testnet": {"dns": 1, "fijas": 3, "asn": 2},
}
MAX_POR_GRUPO = 2
PUERTO = {"mainnet": 9733, "testnet": 19733}
RAIZ = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MARCA_PRUEBA = "PRUEBA-NO-USAR"
ETIQUETA = re.compile(r"^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$")


class Error(Exception):
    pass


def texto(d, campo, donde):
    v = d.get(campo)
    if not isinstance(v, str) or not v.strip():
        raise Error(f"{donde}: falta {campo}")
    if "PENDIENTE" in v:
        raise Error(f"{donde}: {campo} sigue PENDIENTE")
    return v.strip()


def dominio_valido(d):
    if len(d) > 253 or "." not in d:
        return False
    return all(ETIQUETA.match(e) for e in d.split("."))


def grupo(ip):
    """Grupo de red como en quantic-p2p (addrman::net_group): /16 en IPv4, /32 en IPv6."""
    if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped:
        ip = ip.ipv4_mapped
    if isinstance(ip, ipaddress.IPv4Address):
        return ("v4", ip.packed[:2])
    return ("v6", ip.packed[:4])


def minimos(red):
    """Mínimos de la red. Nunca hay un caso por defecto: una red desconocida es un error."""
    if red not in MINIMOS or red not in PUERTO:
        raise Error(f"red desconocida {red!r}: se acepta {' o '.join(sorted(MINIMOS))}")
    return MINIMOS[red]["dns"], MINIMOS[red]["fijas"], MINIMOS[red]["asn"]


def validar(red, datos):
    min_dns, min_fijas, min_asn = minimos(red)
    extra = set(datos) - {"dns", "fija"}
    if extra:
        raise Error(f"secciones desconocidas {sorted(extra)}")
    dns = datos.get("dns", [])
    fijas = datos.get("fija", [])
    if len(dns) < min_dns:
        raise Error(f"hay {len(dns)} semillas DNS; se exigen ≥ {min_dns} en {red}")
    if len(fijas) < min_fijas:
        raise Error(f"hay {len(fijas)} direcciones fijas; se exigen ≥ {min_fijas} en {red}")
    dominios, operadores, registradores = [], [], []
    for i, d in enumerate(dns):
        donde = f"dns[{i}]"
        extra = set(d) - {"dominio", "operador", "registrador", "dnssec"}
        if extra:
            raise Error(f"{donde}: campos desconocidos {sorted(extra)}")
        dom = texto(d, "dominio", donde)
        if dom != dom.lower() or not dominio_valido(dom):
            raise Error(f"{donde}: dominio inválido {dom!r} (minúsculas, letras, dígitos y guiones)")
        if d.get("dnssec") is not True:
            raise Error(f"{donde}: {dom} debe tener dnssec = true")
        dominios.append(dom)
        operadores.append(texto(d, "operador", donde).lower())
        registradores.append(texto(d, "registrador", donde).lower())
    for nombre, lista in (("dominios", dominios), ("operadores", operadores), ("registradores", registradores)):
        if len(set(lista)) != len(lista):
            raise Error(f"semillas DNS con {nombre} repetidos: cada una de un operador y registrador distinto")
    direcciones, grupos, asns = [], collections.Counter(), set()
    for i, f in enumerate(fijas):
        donde = f"fija[{i}]"
        extra = set(f) - {"ip", "puerto", "asn", "operador"}
        if extra:
            raise Error(f"{donde}: campos desconocidos {sorted(extra)}")
        try:
            ip = ipaddress.ip_address(texto(f, "ip", donde))
        except ValueError as e:
            raise Error(f"{donde}: {e}") from e
        if not ip.is_global or ip.is_multicast:
            raise Error(f"{donde}: {ip} no es una dirección pública")
        if f.get("puerto") != PUERTO[red]:
            raise Error(f"{donde}: el puerto debe ser {PUERTO[red]} (P2P de {red})")
        asn = f.get("asn")
        if not isinstance(asn, int) or isinstance(asn, bool) or not 0 < asn < 2**32:
            raise Error(f"{donde}: asn inválido")
        texto(f, "operador", donde)
        if ip in [d for d, _ in direcciones]:
            raise Error(f"{donde}: {ip} repetida")
        grupos[grupo(ip)] += 1
        if grupos[grupo(ip)] > MAX_POR_GRUPO:
            raise Error(f"{donde}: más de {MAX_POR_GRUPO} direcciones fijas en el grupo de {ip}")
        asns.add(asn)
        direcciones.append((ip, PUERTO[red]))
    if len(asns) < min_asn:
        raise Error(f"las direcciones fijas están en {len(asns)} ASN; se exigen ≥ {min_asn} en {red}")
    return dominios, direcciones


def socket_rust(ip, puerto):
    if isinstance(ip, ipaddress.IPv4Address):
        a = ", ".join(str(b) for b in ip.packed)
        return f"SocketAddr::new(IpAddr::V4(Ipv4Addr::new({a})), {puerto})"
    seg = ", ".join(f"0x{int.from_bytes(ip.packed[i:i + 2], 'big'):04x}" for i in range(0, 16, 2))
    return f"SocketAddr::new(IpAddr::V6(Ipv6Addr::new({seg})), {puerto})"


def rust(red, dominios, direcciones):
    d = "".join(f'    "{x}",\n' for x in dominios)
    f = "".join(f"    {socket_rust(ip, p)},\n" for ip, p in direcciones)
    return (
        f"// Generado por scripts/semillas-a-rust.py desde spec/lanzamiento/{red}/semillas.toml.\n"
        "// NO EDITAR A MANO.\n"
        "use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};\n"
        "\n"
        f"/// Semillas DNS de {red} (dominios con DNSSEC).\n"
        f"pub const DNS_SEEDS: &[&str] = &[\n{d}];\n"
        "\n"
        f"/// Lista fija de respaldo de {red}.\n"
        f"pub const FIXED_SEEDS: &[SocketAddr] = &[\n{f}];\n"
    )


def rustfmt(ruta):
    cfg = os.path.join(RAIZ, "rustfmt.toml")
    r = subprocess.run(["rustfmt", "--config-path", cfg, ruta], capture_output=True, text=True)
    if r.returncode != 0:
        raise Error(f"rustfmt falló: {r.stderr.strip()}")


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("red", choices=sorted(MINIMOS))
    ap.add_argument("--toml", help="por defecto spec/lanzamiento/<red>/semillas.toml")
    ap.add_argument("--out", help="por defecto crates/quantic-consensus/src/lanzamiento/<red>/semillas.rs")
    a = ap.parse_args(argv)
    entrada = a.toml or os.path.join(RAIZ, "spec", "lanzamiento", a.red, "semillas.toml")
    real = os.path.join(RAIZ, "crates", "quantic-consensus", "src", "lanzamiento", a.red, "semillas.rs")
    salida = a.out or real
    try:
        if MARCA_PRUEBA in os.path.basename(entrada) and os.path.abspath(salida) == real:
            raise Error(f"{entrada} es de prueba ({MARCA_PRUEBA}): no se escribe en los datos de la red")
        with open(entrada, "rb") as fh:
            try:
                datos = tomllib.load(fh)
            except tomllib.TOMLDecodeError as e:
                raise Error(f"{entrada} no es TOML válido: {e}") from e
        dominios, direcciones = validar(a.red, datos)
        tmp = salida + ".tmp"
        with open(tmp, "w", encoding="utf-8", newline="\n") as fh:
            fh.write(rust(a.red, dominios, direcciones))
        rustfmt(tmp)
        os.replace(tmp, salida)
    except (Error, OSError) as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    print(f"{len(dominios)} semillas DNS y {len(direcciones)} fijas escritas en {salida}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
