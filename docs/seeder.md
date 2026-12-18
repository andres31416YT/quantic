# Sembrador DNS (`quantic-seeder`)

Un nodo nuevo no conoce a nadie. Para arrancar, `quanticd` sigue este orden:

1. Anclas (`anchors.dat`), luego la libreta (`peers.dat`).
2. Si la libreta tiene menos de 1.000 direcciones, o no hay salientes a los 11 s, consulta
   **todas** las semillas DNS de la red, mezcla los resultados y anota cada dirección con su
   semilla de origen (cada semilla cuenta como un grupo distinto en la libreta).
3. Si a los 60 s sigue sin salientes, usa la lista fija compilada en el binario.
4. Con salientes sanas deja de usar las semillas.

Opciones del nodo: `dnsseed = true|false` y `fixedseeds = true|false`.

**Una respuesta DNS se acepta solo si todos sus registros validan con DNSSEC** hasta la raíz.
Si no, se descarta entera y se registra un aviso. Cada semilla aporta como máximo 256 direcciones.
Un binario compilado con `--features production` no arranca mainnet con menos de 3 semillas DNS
o menos de 6 direcciones fijas, ni testnet con menos de 1 y 3 ([ADR 0008](adr/0008-minimos-semillas-testnet.md)). Hoy las listas de mainnet y testnet están vacías (SUPUESTO: se
llenan cuando existan los servidores).

## Qué hace el sembrador

- **Rastrea** con el mismo código P2P del nodo: transporte híbrido X25519 + ML-KEM-1024,
  apretón de manos completo y `getaddr`. Solo guarda direcciones enrutables en el puerto de la
  red (el DNS no lleva puerto), hasta 100.000.
- **Mide disponibilidad** en ventanas de 2 h, 8 h, 1 día, 1 semana y 1 mes, con decaimiento
  exponencial.
- **Nodo bueno**: cumple todas estas condiciones.
  - Su último sondeo salió bien y tiene menos de 2 h.
  - Anuncia `NODE_NETWORK` y protocolo ≥ 2.
  - Usa el puerto de la red.
  - Además, supera alguno de estos umbrales:
    - 2 h > 85 % (más de 2 sondeos);
    - 8 h > 70 % (más de 4);
    - 1 día > 55 % (más de 8);
    - 1 semana > 45 % (más de 16);
    - 1 mes > 35 % (más de 32);
    - o es nuevo: 3 sondeos o menos, todos buenos.
- **Reintentos**:
  - Un nodo vivo se vuelve a probar cada 20 min.
  - Uno caído, a los 10 min, y la espera se duplica con cada fallo hasta 1 día.
  - Uno que nunca respondió se olvida tras 8 fallos.
- **Sirve DNS autoritativo** (UDP y TCP):
  - Registros A y AAAA, hasta 25 por respuesta, con como mucho 2 por /16 (IPv4) o /32 (IPv6).
  - TTL 60 s.
  - La selección es al azar y se renueva cada `refresh_secs` (30 s por defecto).
- **Firma la zona con DNSSEC** (Ed25519, algoritmo 15). La zona se refirma entera en cada
  refresco y las consultas se responden de la zona ya firmada: firmar por consulta dejaría
  que cualquiera gaste CPU del servidor. Sin AXFR.

## Puesta en marcha

1. Copie `config/quantic-seeder.<red>.toml.example` (mainnet o testnet) y llene `zone`, `ns`,
   `mbox` y `seeds`, hoy `PENDIENTE(usuario)`. Con systemd: `contrib/systemd/quantic-seeder@.service`
   ([`despliegue.md`](despliegue.md)). Levantar una semilla requiere autorización explícita.
2. Arranque una vez. Si no existe `datadir/zsk.pk8`, se genera (permisos 0600), y el registro
   muestra el `DNSKEY` y el `DS`.
3. En la zona padre:
   - delegue `zone` con un registro NS hacia `ns`;
   - publique el `DS`. Sin el DS los nodos descartan las respuestas.
4. No lo corra como root (se niega). Escucha en 5353; publique el 53 con Docker o nftables.

```bash
docker compose -f docker/docker-compose.seeder.yml up -d
```

El servicio de compose corre con `read_only`, `cap_drop: [ALL]` y `no-new-privileges`.

Guarde una copia de `zsk.pk8` fuera del servidor. Si se pierde, hay que publicar un DS nuevo.
