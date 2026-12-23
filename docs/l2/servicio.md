# Servicio local de la L2 federada

> **Solo regtest.** El servicio se niega a arrancar en testnet y en mainnet, y su API solo
> escucha en loopback, aunque se ponga `escuchar_fuera_de_localhost`. Las llaves de la
> federación que firma son de PRUEBA. Las monedas de regtest no tienen valor.

`quantic-l2-servicio` es el operador de la [L2 federada](federada.md) en una máquina: recibe
transacciones, arma lotes con el [puente](federada.md#al-implementar-el-puente) del prototipo y los
publica en la cadena base. No es parte del nodo ni cambia ninguna regla de consenso.

## Qué hace

1. **Recibe** transferencias y retiros firmados (`POST /tx`). Solo acepta los que valen sobre el
   estado del último lote más las pendientes, en orden. Los depósitos no se acreditan por la API.
   Ese estado (el del último lote con las pendientes ya aplicadas) se guarda en memoria: una
   transacción nueva se prueba solo a ella, con las mismas comprobaciones de firma, nonce y saldo.
   Se recalcula desde cero al arrancar, al armar un lote y cuando cambia la punta de la cadena
   (un bloque nuevo o una reorganización; se mira cada 2 s).
2. **Registra depósitos** (`POST /deposito` con `{origen, cuenta}`): la salida tiene que estar en
   un bloque, en la dirección de depósito de esa cuenta, con margen para barrerla antes de que
   venza su reembolso, y por encima del mínimo de D5.
3. **Arma un lote** (`POST /armar`, o cada `intervalo_lote_s` segundos):
   - acredita los depósitos cuyo barrido ya tiene `C_dep` confirmaciones;
   - barre hasta 3 depósitos registrados;
   - aplica las pendientes (las que ya no valen quedan fuera; un lote nunca salta ninguna);
   - firma la transacción de lote con `k` llaves y la publica, con la raíz en la clase `0x0002`.
4. **Guarda en disco** cada lote **antes** de mandarlo al nodo, además de las pendientes y los
   depósitos registrados. Cada archivo se escribe en uno temporal, se sincroniza y se renombra,
   salvo las pendientes: cada una se **añade** al registro `pendientes.reg` y se sincroniza antes
   de responder «aceptada». El registro se reescribe entero al armar un lote y al arrancar. Cada
   entrada lleva una marca, su largo y una suma de comprobación. Si el final no forma una entrada
   sana, sus bytes se copian a `pendientes.reg.descartado-<segundos>-<n>` en la misma carpeta
   (sincronizada y sin pisar copias anteriores; si la copia no se puede guardar, el servicio no
   arranca), el aviso nombra la copia y el final se descarta. Si viene de un corte a mitad de
   escritura, todavía no se había respondido «aceptada»; si la última entrada se dañó después de
   escribirla, puede ser una transacción ya aceptada: por eso se guarda la copia. Si hay daño
   antes del final, el servicio no arranca y dice en qué byte. Un `pendientes.bin` de una versión anterior se lee una vez.
5. **Al arrancar**, vuelve a aplicar los lotes guardados (`Puente::reaplicar`, con todas las
   comprobaciones salvo las 21 confirmaciones) y vuelve a mandar cualquier transacción de lote que
   no esté en un bloque ni en la mempool. Repite esto cada 10 s, por si una reorganización se
   llevó alguna. Solo vigila los lotes que todavía se pueden deshacer: los que tienen más de
   `MAX_REORG` (20) confirmaciones son firmes y salen de la memoria. Siguen en disco y se sirven
   por `GET /lote/<n>`. Así, la memoria y las consultas al nodo de cada vuelta no crecen con toda
   la historia de la L2. `GET /estado` dice cuántos vigila (`lotes_en_vuelo`).

Consultas: `GET /estado` (red y aviso, último lote, raíz del estado, salida puente y su valor,
deuda, pendientes, lotes en vuelo), `GET /cuenta/<id>` (saldo y nonce) y `GET /lote/<n>` (el lote publicado, en
hexadecimal, para que cualquiera reconstruya el estado).

## Topes

| | |
|---|---|
| Escucha | solo loopback |
| Cuerpo de una petición | 32 KiB (413 si se pasa) |
| Peticiones por IP | `peticiones_por_minuto` (120 por defecto, 1 000 como mucho; 429) |
| A la vez | 8 (503) |
| Tiempo por petición | 60 s (504) |
| Pendientes | 1 000 (503 hasta el próximo lote) |
| Depósitos registrados | 100 |
| Barridos por lote | 3 (cada uno suma unos 20 000 vB) |

Las respuestas son JSON con CSP `default-src 'none'` y las cabeceras de `quantic-web`. Un error
interno se anota en el registro del servicio y el visitante solo recibe un mensaje genérico.

## Usuario RPC

El servicio necesita un usuario de `rpcauth` con exactamente estos métodos, y el nodo con
`txindex = true`:

```toml
rpcwhitelist = ["l2:getblockchaininfo,getmempoolinfo,getrawtransaction,gettxout,sendrawtransaction"]
```

La contraseña se lee de un archivo 0600 y no aparece en respuestas ni registros.

## Configuración

Ver [`l2-servicio/servicio.regtest.toml.example`](../../l2-servicio/servicio.regtest.toml.example).

## Prueba de punta a punta

`l2-servicio/tests/servicio_regtest.rs` arranca un nodo regtest efímero y el servicio de verdad:

- se niega a arrancar en testnet, en mainnet y fuera de loopback;
- rechaza entradas inválidas: hexadecimal malo, transacción mal formada, un cuerpo de más de
  32 KiB, un depósito acreditado por la API, ids y números malos;
- depósito: no mientras está en la mempool, ni a nombre de otra cuenta, ni dos veces;
- barrido en el lote 0, sin acreditar con 29 confirmaciones y acreditado con 30 en el lote 1;
- transferencia y retiro; rechaza una repetida, una de más y una firmada para otra federación;
- **corte con transacciones pendientes:** al volver, siguen ahí y entran en el lote 2, que paga el
  retiro en la cadena base;
- **corte entre guardar un lote y publicarlo:** el lote 3 está en disco pero no en el nodo; al
  arrancar, el servicio lo vuelve a aplicar y lo publica;
- **reconstrucción:** un verificador sin la carpeta del servicio baja los 4 lotes por la API, los
  verifica contra su nodo con 21 confirmaciones y obtiene la misma raíz, la misma salida puente y
  la misma deuda;
- límite de peticiones por IP: con 5 por minuto, la sexta recibe 429;
- **reorganización** entre 4 nodos (otra prueba del mismo archivo): el lote 2 se confirma en una
  rama, una rama más larga lo deja fuera, y el servicio ve la punta nueva, recalcula las
  pendientes y conserva el mismo estado; las reglas siguen igual (repetida y nonce usado, no; el
  siguiente nonce, sí), el lote 2 vuelve a la mempool y se confirma, y el estado coincide con el
  que reconstruye cualquiera desde lo publicado.

En `src/pendientes.rs` y `src/disco.rs`:

- en secuencias aleatorias (12 semillas, con lotes, pendientes que se caen, arranques, fallos
  del disco), el estado en memoria es igual al recalculado desde cero, y acepta exactamente lo
  mismo que el servicio de antes (aplicar todas las pendientes y después la nueva);
- un corte a mitad de escritura del registro, en cualquier byte (o con ceros, o con la entrada
  entera sin sus datos), no pierde ninguna transacción ya aceptada;
- un daño antes del final (en la marca, el largo, los datos o la suma, o una entrada cortada con
  otras detrás) detiene la lectura con un error que dice el byte;
- la última entrada completa con un byte cambiado se descarta, y su copia conserva los bytes
  exactos (otra lectura hace otra copia, sin pisar la primera); si la copia no se puede guardar,
  no arranca; los mensajes no llevan tiras de espacios en medio de la frase.

## Lo que no hace

- No funciona en testnet ni en mainnet.
- No reparte las llaves: un servicio de verdad tendría a cada miembro firmando por su cuenta (§ 9.1
  del diseño). Aquí una sola máquina tiene `k` llaves de PRUEBA.
- No sirve los datos a espejos independientes (D7): solo los guarda y los da por `GET /lote/<n>`.
- Dos instancias no pueden usar la misma carpeta de datos: la primera la bloquea (un bloqueo
  exclusivo del sistema sobre `datos/.bloqueo`, que se suelta al terminar el proceso, también si
  se corta), y la segunda no arranca y lo dice.
