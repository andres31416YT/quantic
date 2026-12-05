# Protocolo P2P

- TCP, puerto 9733 (mainnet), 19733 (testnet), 29733 (regtest).
- Apretón de manos híbrido X25519 + ML-KEM-1024 (`quantic-p2p/src/transport`). Sin modo en claro.
- Tramas: AEAD(longitud) ‖ AEAD(carga), ChaCha20-Poly1305, nonce = contador, rotación cada 2^20 tramas.
- Mensajes: `version`, `verack`, `ping`, `pong`, `inv`, `getdata`, `notfound`, `getheaders`,
  `headers`, `sendheaders`, `block`, `tx`, `cmpctblock` (obligatorio), `checkpoint`, `getaddr`,
  `addr`. Versión del protocolo 2 (mínima aceptada: 2).
- Mínimo 10 salientes, máximo 2 por /16; 117 entrantes.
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
