# Protocolo P2P

- TCP, puerto 9733 (mainnet), 19733 (testnet), 29733 (regtest).
- Apretón de manos híbrido X25519 + ML-KEM-1024 (`quantic-p2p/src/transport`). Sin modo en claro.
- Tramas: AEAD(longitud) ‖ AEAD(carga), ChaCha20-Poly1305, nonce = contador, rotación cada 2^20 tramas.
- Mensajes: `version`, `verack`, `ping`, `pong`, `inv`, `getdata`, `notfound`, `getheaders`,
  `headers`, `sendheaders`, `block`, `tx`, `cmpctblock`, `getblocktxn`, `blocktxn`, `checkpoint`,
  `getaddr`, `addr`. Versión del protocolo 4 (mínima aceptada: 4). La 3 lleva la AuxPoW de cada
  encabezado en `headers`: sin ella un bloque de minería fusionada no se valida solo por su
  encabezado. La 4 hace obligatorios los bloques compactos (ver más abajo).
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
- Servicios: `NODE_NETWORK` (1), nodo archivo con todos los bloques; o `NODE_NETWORK_LIMITED`
  (1024, sin el bit 1), nodo podado que garantiza solo los últimos 1.440. A un par podado no se
  le piden bloques que estén a 1.440 o más de su mejor bloque. Los pide igual quien los
  necesite, a otro par. El sembrador solo lista nodos con `NODE_NETWORK`.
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
| `headers` | 2.000 encabezados (con su AuxPoW, si la tienen; la trama sigue topada en 9 MiB) |
| Localizador de `getheaders` | 101 hashes |
| `cmpctblock`, `getblocktxn`, `blocktxn` | 157.286 tx (9 MiB / 60 B); índices estrictamente crecientes y dentro del bloque |
| Cualquier trama | 9 MiB |

## Mal comportamiento y baneos

| Falta | Puntos | Efecto además del puntaje |
| --- | --- | --- |
| Mensaje mal formado | 100 | Baneo inmediato |
| Encabezado con PoW inválido | 100 | Baneo inmediato |
| Transacción inválida por consenso (firma) | 100 | Baneo inmediato; una solo no estándar o de tarifa baja no suma |
| `addr` con más de 1.000 direcciones | 20 | Se ignora el mensaje |
| Mensaje antes de `verack` | 10 | Se desconecta |
| `version` o `verack` repetido | 1 | Se ignora |

Con 100 puntos la conexión se corta y la IP queda baneada 24 h. Los baneos se guardan en
`<datadir>/<red>/banlist.dat` (mainnet: `<datadir>/banlist.dat`; versión y suma de control; escritura atómica) y se cargan al arrancar.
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
- **Enlaces manuales** (`connect`, `addnode`): el primer intento es inmediato; después se espera
  5 s y el doble en cada intento, hasta 60 s. Solo un enlace que estuvo listo al menos 60 s
  vuelve a empezar en 5 s: un par que acepta y corta enseguida se sigue reintentando cada 60 s,
  igual que antes. Con `connect` el nodo no tiene otra fuente, así que un corte al arrancar ya no
  lo deja aislado un minuto entero.
- **Desalojo de entrantes** (al llegar a 117): se protege a 4 grupos de red, a los 8 de menor
  latencia, a 4 que dieron transacciones y 4 que dieron bloques hace poco, y a la mitad más
  antigua del resto. Se desaloja la conexión más nueva del grupo de red más representado. Si
  todas quedan protegidas, se rechaza la nueva.
- **Rotación anti-eclipse**: si en 30 min la punta no avanza y algún par anunció más altura, se
  abre una saliente extra; cuando la punta avanza, se cierra la más nueva.
- **Regtest** (`allow_same_netgroup`): permite varias salientes al mismo /16, direcciones locales
  y muchas entrantes desde la misma IP, para probar varios nodos en `127.0.0.1`: así un nodo
  aprende por gossip las direcciones locales de los demás sin `addnode`. En mainnet y testnet es
  `false` y la libreta descarta `127.0.0.1` recibida por `addr` (hay pruebas que lo exigen).

## Arranque sin pares

Anclas → `peers.dat` → semillas DNS (todas, a los 11 s o con < 1.000 direcciones; solo con DNSSEC
válido; ≤ 256 por semilla; cada semilla es su propio grupo de origen) → lista fija (a los 60 s).
Con salientes sanas no se vuelven a usar. Detalles y operación del sembrador en
[`seeder.md`](seeder.md).

## Sincronización (M0-2)

Código: `quantic-node/src/sync.rs` y `presync.rs`.

**Encabezados primero.** Al quedar listo un par se le manda `sendheaders` y `getheaders` con el
localizador del mejor encabezado conocido. Durante la descarga inicial (punta con menos trabajo
que `min_chainwork` o de hace más de 24 h) los encabezados se piden a un solo par a la vez. Fuera
de ella, a todos. Las tandas de 2.000 siguen hasta que el par manda menos.

**Turno de encabezados en la descarga inicial.** El par de encabezados pasa su turno a otro par
conectado (el de menor dirección entre los candidatos):

- cuando contesta con todo lo que tiene (una tanda de menos de 2.000, o vacía);
- cuando no contesta en 20 s (`headers_switch`). No se lo castiga: estar atrasado o lento no es
  mala conducta. Si contesta después, lo que manda se procesa igual, y el corte por no contestar
  en 120 s (`headers_timeout`) sigue valiendo;
- cuando se desconecta.

Un par que ya dio todo lo que tenía no vuelve a ser candidato hasta que anuncia un bloque que no
conocemos. El `tick` elige uno nuevo si no hay par de encabezados.

**Presincronización.** Si la cadena del par parte de un punto con menos trabajo que
`min_chainwork`, sus encabezados no se guardan:

1. Se validan todos (encadenamiento, ASERT, tiempo, PoW o AuxPoW, checkpoints) guardando solo un
   compromiso salado de 8 B cada 512 encabezados.
2. Cuando llega al trabajo mínimo, se redescargan desde el mismo punto y se entregan a la cadena
   en tandas de a lo sumo 512 que coinciden con los compromisos.

Reglas:

- Una cadena que termina sin el trabajo no deja nada en disco y no es una falta.
- Una redescarga distinta castiga al par.
- Tampoco se aceptan más encabezados de los que caben en el tiempo transcurrido (6 por segundo).

**Descarga de bloques.**

- Ventana de 1.024 bloques sobre la punta y hasta 16 en vuelo por par.
- Hasta 256 MiB estimados en vuelo entre todos los pares. Cada bloque cuenta como el límite
  de tamaño vigente, el peor caso.
- Solo se piden a un par bloques que estén en su mejor cadena conocida.

**Plazos.**

- Un bloque pedido vence a `120 s · (1 + 0,5 · pares que descargan)`.
- Si la ventana está llena y el siguiente bloque lo tiene un par que no responde, se le corta a
  los 2 s, pero solo si **otro par con cupo también tiene ese bloque** (está en su cadena
  conocida). Nunca se corta a la única fuente útil: un par atrasado o en otra rama no cuenta.
  Ese plazo se duplica con cada corte (hasta 64 s) y baja de a poco cuando la punta avanza.
- `getheaders` sin respuesta en 2 min también corta.

**Datos hostiles.**

- Un encabezado o bloque inválido, o encabezados que no encadenan, castigan al par: baneo de 24 h
  (en regtest solo se corta).
- Un cuerpo que no coincide con su raíz Merkle solo desconecta.
- Más de 10 tandas de encabezados que no conectan con nada desconectan.
- Un bloque que no se pidió se guarda solo si trae más trabajo que la punta.

**Servir.**

- `getheaders`: hasta 2.000 encabezados de la cadena activa tras el primer id del localizador que
  esté en ella.
- `getdata`: hasta 16 bloques por mensaje; el resto va en `notfound`.

**Difusión.** Fuera de la descarga inicial, se lleva por cada par lo que sabe que tenemos: el
bloque de más trabajo que nos dio y el último que le anunciamos o le servimos por `headers`
(como `pindexBestKnownBlock` y `pindexBestHeaderSent` de Bitcoin Core). Si nuestra punta no está
en esa cadena:

- se manda `headers` con los bloques que le faltan (hasta 8) a quien pidió `sendheaders`;
- si le faltan más de 8, o no pidió `sendheaders`, se manda `inv` con la punta;
- a un par que ya la conoce no se le manda nada.

No hay un punto de partida global: una punta que ya existía al arrancar el nodo, o al conectarse
el par, se anuncia igual.

## Bloques compactos (M0-3)

`crates/quantic-p2p/src/compact.rs` (formato) y `crates/quantic-node/src/compact.rs` (armado).
Al estilo de BIP152, con ids cortos de 8 B en vez de 6.

| Mensaje | Contenido |
| --- | --- |
| `getdata` tipo 3 | Pide un bloque como `cmpctblock` |
| `cmpctblock` | Encabezado, AuxPoW, `nonce` (u64), ids cortos (u64 c/u) y tx incluidas como (índice, tx); la coinbase va siempre incluida |
| `getblocktxn` | Id del bloque e índices de las tx que faltan (CompactSize, absolutos, estrictamente crecientes) |
| `blocktxn` | Id del bloque y las tx pedidas, en el mismo orden |

**Ids cortos.** `k = SHA3-384(len ‖ "QTC-CMPCT-v1" ‖ encabezado ‖ nonce)`; `k0` y `k1` son los
bytes 0–7 y 8–15 de `k` en little-endian. Id corto = SipHash-2-4(`k0`, `k1`, wtxid). El `nonce`
lo elige al azar quien envía: un choque fabricado vale para un solo par y una sola vez.

**Quién pide qué.**
- Fuera de IBD, los bloques hasta 2 por encima de la punta se piden con `getdata` tipo 3; el
  resto (y todo durante la IBD), como `block`.
- Se sirve `cmpctblock` solo para bloques a ≤ 10 de la punta; más viejos, el bloque completo.
  `getblocktxn` se responde solo para esos mismos bloques; un índice fuera del bloque corta la
  conexión.
- Un `cmpctblock` o `blocktxn` que no se pidió a ese par se ignora.

**Armado.** Cada id corto se busca en la mempool. Si el bloque repite un id, o las raíces de
Merkle del bloque armado no coinciden, fue un choque y no una falta del par: se pide el bloque
completo al mismo par, sin castigo. Si dos tx de la mempool comparten un id, ese lugar se pide
con `getblocktxn`. Un `blocktxn` con otra cantidad de tx que la pedida corta la conexión. El
bloque armado pasa por la misma validación completa que cualquier otro.

En la prueba con tx híbridas reales, un bloque de 20 tx (150 KB) viaja en 460 bytes.

## Checkpoints (M0-9)

`checkpoint` = altura (u64) ‖ id (48 B) ‖ CompactSize con la cantidad de firmas (≤ 16) ‖ por
firma: índice del custodio (1 B, estrictamente creciente) ‖ ML-DSA-87 (4.627 B) ‖
SLH-DSA-SHA2-256s (29.792 B). Un checkpoint de 5 firmas ocupa ~172 KB.

- Uno ya conocido o caducado se ignora.
- Antes de verificar las firmas se comprueba que nombre al menos el umbral de custodios
  existentes; si no, castigo. Firmas inválidas también castigan.
- Uno nuevo y válido se guarda firmado y se manda a cada par que no lo tiene, también a los
  que se conectan después.
- En una red sin custodios (regtest) se ignoran.

Guía de la ceremonia: [checkpoints.md](checkpoints.md).

## Retransmisión de transacciones

`crates/quantic-node/src/relay.rs`; la mempool sigue a la cadena en `pool.rs`.

**Anuncio.** Por `inv` con el **wtxid** (incluye testigos: dos versiones de la misma tx con
firmas distintas no se confunden). Cada par tiene un reloj con retraso exponencial de media
2 s (salientes) o 5 s (entrantes), topado en 10 veces la media, que se renueva cada vez que vence
aunque no haya nada que anunciar: el primer par en anunciar una tx no delata su origen. Hasta
1.000 wtxid por `inv`; no se anuncia a quien ya la conoce.

**Pedido.** Cada wtxid se le pide a un solo par a la vez, con plazo de 60 s; si no responde o
manda `notfound`, se le pide a otro que la haya anunciado. `getdata` se responde con `tx` (hasta
1.000) y el resto con `notfound`. Una `tx` que no se pidió a ese par se descarta sin validarla.

**Con quién no.** Nada se anuncia, se pide ni se sirve a un par que anunció `relay = false`
ni por las 2 salientes solo de bloques.

**Topes por par** (lo que pasa de ahí se descarta sin castigo):

| Tope | Valor |
| --- | --- |
| Anuncios pendientes de pedir | 5.000 |
| Pedidos en vuelo | 100 |
| Cubeta de anuncios | 5.000, se repone a 100/s |
| wtxid recordados como "ya la conoce" | 50.000 |

Con 100.000 wtxid inventados un par ocupa como mucho ~5.000 entradas y 100 pedidos
(`inundacion_de_100000_anuncios_queda_acotada`).

**Huérfanas** (falta una entrada): hasta 100, de ≤ 100 KB cada una, caducan a los 20 min y, si
no hay lugar, sale una al azar. Entran solas cuando llega el padre.

**Mempool y cadena.** Al conectar un bloque salen sus tx y las que gastan lo mismo. Al
deshacerlo (reorganización), sus tx vuelven revalidadas contra el estado y la tarifa base nuevos.
Las tx rechazadas se recuerdan hasta el próximo bloque.

`sendrawtransaction` acepta la tx en la mempool y la anuncia con el mismo retraso.

**CPFP por la red.** Un padre rechazado solo por propina baja (paga la base) se guarda, con los
mismos topes que las huérfanas. Si llega un hijo que lo gasta, se prueban juntos como paquete
1+1 y, si entran, se anuncian los dos. El orden de llegada no importa: si el hijo llega antes,
queda como huérfano y se vuelve a probar cuando llega el padre. `submitpackage` hace lo mismo
por RPC.
