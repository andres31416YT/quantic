# Testnet pública (borrador)

> **Testnet sin valor.** Las monedas de testnet (`tqt1…`) **no tienen valor** y nunca lo van a
> tener. No se compran, no se venden y no se cambian por QTIC de mainnet. La red puede reiniciarse
> desde cero, y entonces se pierden ([§4](#4-política-de-reinicio)). Si alguien se las quiere
> vender, es una estafa.
>
> **Código sin auditoría externa.** La testnet corre con código que todavía no pasó la auditoría
> externa: esa auditoría es una puerta de la mainnet, no de la testnet
> ([ADR 0010](adr/0010-auditoria-puerta-mainnet.md)). Si aparece un fallo grave, la red puede
> reiniciarse ([§4](#4-política-de-reinicio)).

**Estado: borrador.** Describe la fase 1 de la hoja de ruta (`especificacion-repositorio.md`).
No crea el génesis de testnet ni cambia `params.rs`. Hoy `genesis()` devuelve `None` para
testnet y el nodo corre sin cadena. El génesis se crea en su propia ceremonia
([`ceremonia-genesis.md`](ceremonia-genesis.md)) y solo con autorización explícita.

**Puerta de entrada** (la de la fase 0). Se lanza cuando se cumple todo esto:

1. Las pruebas propias y el CI, en verde en el commit que se lance.
2. La autorrevisión de [`auditoria/`](auditoria/README.md) al día con ese commit
   ([`autorrevision.md`](auditoria/autorrevision.md)).
3. `quanticd --network testnet --verificar-lanzamiento` sin pendientes.
4. La autorización explícita del responsable del proyecto.

La auditoría externa no es requisito para lanzar la testnet. Es una puerta de la mainnet (§5,
[ADR 0010](adr/0010-auditoria-puerta-mainnet.md)).

## Qué es

Testnet es la red pública de ensayo: las mismas reglas que mainnet, para encontrar fallas antes de
que haya algo que perder. Sirve para probar nodos, carteras, minería fusionada y capas 2, y para
ensayar la ceremonia y los checkpoints. Al principio la mina un minero propio del proyecto, así que
es **fácil de atacar**, y eso se acepta porque no protege nada ([ADR 0009](adr/0009-mineria-testnet.md)).

`quanticd` y `quantic-cli` muestran un aviso por stderr cada vez que la red es testnet.

**Todavía no está lanzada.** Falta, y lo decide el responsable del proyecto:

| Dato | Estado |
|---|---|
| Génesis (hora, mensaje e id) | `PENDIENTE(usuario)` |
| 7 custodios de prueba | `PENDIENTE(usuario)` |
| Semillas DNS y direcciones fijas | `PENDIENTE(usuario)` |

## Correr un nodo

**Hoy no arranca**: un binario de producción se niega mientras falte algo de la tabla, y dice qué.
Cuando testnet esté lanzada:

```sh
cargo build --release -p quantic-node -p quantic-cli --features quantic-node/production
cp config/testnet.toml.example testnet.toml            # los predeterminados son seguros
target/release/quanticd --network testnet --verificar-lanzamiento --ya-arrancada   # tiene que salir con 0
target/release/quanticd --config testnet.toml
target/release/quantic-cli --network testnet rpc getblockchaininfo
```

- P2P en el puerto 19733; ábralo en el cortafuegos si quiere aceptar conexiones entrantes.
- RPC en `127.0.0.1:19734`. **No lo abra**: no va cifrado. Desde otra máquina, por túnel SSH.
- Datos en `~/.quantic/testnet/`, separados de los de mainnet.
- Use una frase nueva, **solo para testnet**. Nunca la de una cartera con fondos reales.

Para probar hoy mismo, use regtest ([`regtest.md`](regtest.md)). Servidores, systemd y Docker:
[`despliegue.md`](despliegue.md).

## Conectarse al monitoreo

Cada operador monitorea su propio nodo con el exportador de Prometheus, el panel de Grafana y las
alertas de ejemplo de [`monitoreo.md`](monitoreo.md). Para testnet, el RPC es `127.0.0.1:19734`:

```sh
monitoreo/exportador.py --rpc 127.0.0.1:19734 --usuario monitoreo \
  --contrasena-archivo /etc/quantic/rpc-monitoreo
```

Si el nodo está en otra máquina, se llega por túnel SSH; nunca abriendo el RPC. Todavía no hay un
panel público de testnet. Qué señales se vigilan en toda la red: [§3](#3-qué-se-monitorea).

## Conseguir monedas de prueba

El [faucet](faucet.md) entrega un monto fijo por dirección y por conexión cada 24 h. Todavía no hay
uno público: su dirección web es `PENDIENTE(usuario)`.

## Las llaves de custodio son de prueba

Las 7 llaves que firman los checkpoints de testnet **son de prueba y nunca se reutilizan en
mainnet**: ni las llaves, ni las frases, ni el equipo donde se generaron. Las de mainnet salen de
otra ceremonia, sin conexión y con llaves nuevas ([`ceremonia-genesis.md`](ceremonia-genesis.md),
[ADR 0009](adr/0009-mineria-testnet.md)).

## 1. Parámetros

Testnet hereda **todo** de mainnet (`ChainParams::testnet()` usa `..Self::mainnet()`), salvo:

| Parámetro | Mainnet | Testnet |
|---|---|---|
| Bytes mágicos | `QTI\x01` | `QTI\x02` |
| Puerto P2P | 9733 | 19733 |
| Prefijo de direcciones | `qt` | `tqt` |

Las reglas de consenso, ASERT (120 s, vida media 12 h), el límite adaptativo (4–8 MB), la tarifa
base, el costo por firma, la reorganización máxima (20), los checkpoints (5 de 7, cada 30
bloques, caducan a 262.800) y la emisión son los de mainnet. Esa es la intención: lo que se mide
en testnet tiene que valer para mainnet.

Lo que hay que llenar antes de lanzar (en un PR aparte, con autorización):

- **Génesis:** hora y mensaje, con la ceremonia de testnet. `PENDIENTE(usuario)`.
- **Custodios de prueba:** 7 llaves con `quantic-ckp`. `PENDIENTE(usuario)`. Sin ellas, el umbral 5 hace imposible
  cualquier checkpoint y esa defensa no se prueba. Los criterios de S4 se relajan (pueden ser
  miembros del proyecto), pero se sigue el procedimiento completo para ensayarlo.
- **Semillas:** al menos 1 semilla DNS con DNSSEC **y** 3 direcciones fijas en 2 ASN (mainnet
  exige 3, 6 y 4; [ADR 0008](adr/0008-minimos-semillas-testnet.md), `seeder.md`). Un
  binario de producción no arranca testnet ni mainnet sin ellas. Hoy están vacías, marcadas
  `PENDIENTE(usuario)`, en `spec/lanzamiento/testnet/semillas.toml` (y su `.rs` generado),
  hasta tener los nodos del plan de infraestructura.
- **`min_chainwork`:** 0 hasta el génesis. Después del lanzamiento se fija en cada versión con el
  trabajo de la cadena real, igual que en mainnet.
- **Minería fusionada:** con **testnet4** de Bitcoin (decidido; `getauxblock` /
  `submitauxblock`, `mineria-fusionada.md`). Al principio la mina un minero propio; los pools
  reales de testnet4 se invitan después ([ADR 0009](adr/0009-mineria-testnet.md)).

## 2. Qué se prueba en la fase 1

- Minería fusionada real con pools piloto, y el ajuste de ASERT cuando el hashrate entra y sale.
- El límite adaptativo y la tarifa base con carga real y con spam deliberado.
- La ceremonia de checkpoints de prueba, la emisión cada 30 bloques y la rotación de custodios
  por hard fork (ensayo).
- Carteras de terceros, un explorador de bloques y un grifo (*faucet*) con tope por dirección y
  por IP.
- Canales L2 sobre hojas 0x03 (`l2.md`) entre implementaciones distintas.
- Reorganizaciones provocadas: hasta 20 bloques, y el modo seguro por encima de eso.
- Poda, presincronización de encabezados y nodos en Linux, macOS y Windows.

## 3. Qué se monitorea

Al menos 5 nodos de monitoreo en 3 regiones y 2 sistemas operativos, más los de quien quiera
sumarse. Cada uno consulta su RPC cada minuto y guarda la serie; los avisos van a un canal
público.

| Señal | Cómo se mide | Aviso |
|---|---|---|
| **Bifurcaciones** | `getchaintips`: ramas `valid-fork` e `invalid`. Comparar `getbestblockhash` y `getblockhash <h>` entre nodos a la misma altura | Dos nodos con puntas distintas a la misma altura por más de 2 bloques. Cualquier rama `invalid` que otro nodo tenga como `active` es una **división de consenso** |
| **Reorganizaciones** | Profundidad de cada cambio de punta (registro del nodo y `getchaintips`); `getsafemode` | Cualquiera ≥ 3 bloques. Modo seguro activo (> 20 bloques, o rama oculta sin 2× trabajo) |
| **Tiempo entre bloques** | `time` de `getblockheader` en la cadena activa: media, mediana y p99 por ventanas de 1 h, 24 h y 7 días; `bits` | Media de 24 h fuera de 90–150 s. Un hueco de más de 30 min |
| **Tamaño de la mempool** | `getmempoolinfo` (transacciones y bytes), `getblockchaininfo` (tarifa base), `estimatefee` | Mempool por encima de la mitad de su tope durante más de 1 h. Diferencia de más de 20 % entre nodos (problema de retransmisión) |
| **Pares por nodo** | `getconnectioncount` y `getpeerinfo` (entrantes, salientes, tipo, versión) | Un nodo con menos de 10 salientes; más de 2 salientes en el mismo /16; versiones de protocolo mezcladas |
| Checkpoints | `getcheckpointstatus`: último checkpoint, firmantes, si está en la cadena activa | Más de 2 h sin checkpoint nuevo. Uno que no esté en la cadena activa |
| Minería fusionada | Proporción de bloques con AuxPoW, y por pool (identificado en la coinbase del bloque padre de Bitcoin) | Un pool con más del 40 % en 24 h |

[`monitoreo.md`](monitoreo.md) cubre lo básico con Prometheus y Grafana: altura, punta,
dificultad, pares, mempool, tamaño de bloque y reorganizaciones de **un** nodo, con alertas de
ejemplo. Comparar puntas entre nodos, los checkpoints y el reparto por pool todavía no están:
son una tarea de la fase 1 y usan la RPC existente (`rpc.md`).

## 4. Política de reinicio

Reiniciar testnet significa un génesis nuevo, con una ceremonia y una autorización nuevas. Solo
se hace si una división de consenso deja la red sin arreglo posible, si un hard fork planeado
no se puede ensayar de otra forma, o si aparece un fallo grave (la testnet corre sin auditoría
externa) que solo se arregla con un génesis nuevo. Se avisa con al menos 2 semanas, salvo
emergencia. Las monedas de testnet no tienen valor y no se migran.

## 5. Criterios de salida de la fase 1

La fase 1 termina, y se puede preparar la ceremonia de mainnet, cuando se cumplen **todos**:

1. **3 meses seguidos sin división de consenso.** Una división es que dos nodos con versiones
   publicadas y reglas que deberían coincidir acepten bloques distintos como válidos (una rama
   `invalid` en uno es `active` en otro), o que un bloque válido según `consensus-rules.md` sea
   rechazado. Si ocurre, el reloj vuelve a cero cuando se publica el arreglo. Las
   reorganizaciones normales y el modo seguro no la reinician, salvo que vengan de una división.
2. **Primera auditoría externa** de `crypto`, `script`, `consensus` y `chainstate`
   ([`audit-scope.md`](audit-scope.md)), sin hallazgos críticos abiertos.
3. **Segunda auditoría externa** sin hallazgos críticos abiertos. Cubre lo que cambió desde la
   primera, y además lo que la primera dejó fuera: P2P y transporte, RPC, cartera, mempool,
   sembrador y `quantic-ckp`.
4. Pools que suman al menos el **10 % del hashrate de BTC** comprometidos a la minería
   fusionada en mainnet (lo pide la hoja de ruta).

Además, antes de pasar a mainnet:

- Ningún aviso de bifurcación ni de reorganización ≥ 3 sin explicar en los últimos 30 días.
- La media de 30 días del tiempo entre bloques está entre 110 y 130 s.
- Cada checkpoint de prueba de los últimos 30 días salió a tiempo, firmado por al menos 5
  custodios.
