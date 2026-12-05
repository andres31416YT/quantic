# Protocolo P2P

- TCP, puerto 9733 (mainnet), 19733 (testnet), 29733 (regtest).
- Apretón de manos híbrido X25519 + ML-KEM-1024 (`quantic-p2p/src/transport`). Sin modo en claro.
- Tramas: AEAD(longitud) ‖ AEAD(carga), ChaCha20-Poly1305, nonce = contador, rotación cada 2^20 tramas.
- Mensajes: `version`, `verack`, `ping`, `pong`, `inv`, `getdata`, `notfound`, `getheaders`,
  `headers`, `sendheaders`, `block`, `tx`, `cmpctblock` (obligatorio), `checkpoint`, `getaddr`,
  `addr`. Versión del protocolo 2 (mínima aceptada: 2).
- Mínimo 10 salientes completas más 2 solo-bloques, máximo 2 por /16; 117 entrantes, 4 por IP.
- Sincronización: primero encabezados (con validación de PoW/AuxPoW), luego bloques en paralelo
  desde varios pares; checkpoints firmados acotan la rama válida.

## Apretón de manos y estados del par

```text
Conectado ──version──▶ VersiónRecibida ──verack──▶ Listo
```

- Cada lado manda su `version` apenas termina el apretón cifrado: versión, servicios, altura
  real de su punta, reloj, dirección con la que se anuncia, nonce y `relay` (si quiere
  transacciones).
- Antes de `Listo` solo se aceptan `version` y `verack`. Cualquier otro mensaje suma 10 puntos y
  desconecta.
- Si el nonce recibido es uno de los nuestros, es una autoconexión: se corta.
- Una versión de protocolo menor que la mínima se desconecta sin penalizar.
- Plazos: 60 s para el apretón cifrado más `version`/`verack`; `ping` cada 2 min y corte si no
  hay `pong` en 20 min.

## Topes por mensaje

Se comprueban al decodificar, **antes** de reservar memoria.

| Mensaje | Tope |
| --- | --- |
| `addr` | 1.000 direcciones |
| `inv`, `getdata`, `notfound` | 50.000 entradas |
| `headers` | 2.000 encabezados |
| Localizador de `getheaders` | 101 hashes |
| Cualquier trama | 9 MiB |

## Mal comportamiento y baneos

| Falta | Puntos | Efecto además del puntaje |
| --- | --- | --- |
| Mensaje mal formado | 100 | Baneo inmediato |
| Encabezado con PoW inválido | 100 | Baneo inmediato |
| `addr` con más de 1.000 direcciones | 20 | Se ignora el mensaje |
| Mensaje antes de `verack` | 10 | Se desconecta |
| `version` o `verack` repetido | 1 | Se ignora |

Con 100 puntos la conexión se corta y la IP queda baneada 24 h. Los baneos se guardan en
`<datadir>/banlist.dat` (versión y suma de control; escritura atómica) y se cargan al arrancar.
Un archivo dañado se ignora.

## Defensa de CPU en entrantes

El apretón ML-KEM-1024 cuesta CPU. Una entrante de IP baneada se cierra justo después de
`accept()`, sin responder. Además se admiten como máximo 8 apretones simultáneos y 6 por IP por
minuto; el cupo se libera al llegar a `Listo`.

## Gestor de conexiones (M0-5)

| Tipo | Cantidad | Qué intercambia |
| --- | --- | --- |
| Saliente completa | 10 (se puede subir, nunca bajar) | Todo |
| Saliente solo-bloques | 2 | Bloques; ni transacciones ni direcciones (`relay = false`) |
| Manual (`addnode`, `connect`) | Sin límite | Todo; no cuenta en las 10 |
| Prueba (*feeler*) | 1 cada 2 min | Solo el apretón de manos |
| Entrante | 117, máx. 4 por IP | Todo |

- **Libreta** (`peers.dat`): tablas *new* (1.024 × 64) y *tried* (256 × 64). La cubeta sale de
  un hash con llave secreta del nodo. En *new* depende del /16 de la dirección y del /16 de quien
  la anunció: un mismo origen alcanza como máximo 64 cubetas. Un choque en *tried* prueba primero
  la dirección vieja (*test-before-evict*). Se guarda cada 15 min y al apagar, con escritura
  atómica; un archivo dañado se ignora.
- **`addr`**: máximo 1.000 por mensaje; 0,1 direcciones/s por par, con 1.000 de cupo después de
  pedirle `getaddr`. Se descartan direcciones no enrutables (salvo regtest) y fechas a más de
  10 min en el futuro. Los anuncios frescos de hasta 10 direcciones se reenvían a 2 pares.
- **`getaddr`**: se responde una vez por conexión, solo a entrantes, con hasta el 23 % de la
  libreta (máx. 1.000).
- **Anuncio propio**: al abrir una saliente se manda `addr` con nuestra dirección de escucha.
  De una entrante se anota la IP desde la que llegó con el puerto que anunció en `version`.
- **Anclas** (`anchors.dat`): al apagar se guardan las 2 solo-bloques; al arrancar se prueban
  primero y el archivo se borra.
- **Reintentos**: una dirección que falló espera 10 min, y el doble con cada fallo (hasta 64×).
- **Desalojo de entrantes** (al llegar a 117): se protege a 4 grupos de red, a los 8 de menor
  latencia, a 4 que dieron transacciones y 4 que dieron bloques hace poco, y a la mitad más
  antigua del resto. Se desaloja la conexión más nueva del grupo de red más representado. Si
  todas quedan protegidas, se rechaza la nueva.
- **Rotación anti-eclipse**: si en 30 min la punta no avanza y algún par anunció más altura, se
  abre una saliente extra; cuando la punta avanza, se cierra la más nueva.
- **Regtest** (`allow_same_netgroup`): permite varias salientes al mismo /16, direcciones locales
  y muchas entrantes desde la misma IP, para probar varios nodos en `127.0.0.1`. En mainnet y
  testnet es `false` (hay una prueba que lo exige).

## Arranque sin pares

Anclas → `peers.dat` → semillas DNS (todas, a los 11 s o con < 1.000 direcciones; solo con DNSSEC
válido; ≤ 256 por semilla; cada semilla es su propio grupo de origen) → lista fija (a los 60 s).
Con salientes sanas no se vuelven a usar. Detalles y operación del sembrador en
[`seeder.md`](seeder.md).
