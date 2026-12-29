# Quantic

Blockchain de capa 1 resistente a computadoras cuánticas en **todas** sus capas: firmas,
hashes, transporte P2P y checkpoints. Prueba de trabajo SHA-256d con minería fusionada
con Bitcoin, modelo UTXO y firmas híbridas Schnorr + ML-DSA-87.

> Estado: **pre-alfa**. No usar con fondos reales. Ver `SECURITY.md`.

> **Testnet sin valor.** Las monedas de testnet no tienen valor y la red puede reiniciarse sin
> conservarlas. Si alguien se las quiere vender, es una estafa. Ver [`docs/testnet.md`](docs/testnet.md).

## Estado de las redes

| Red | Estado | Qué falta |
|---|---|---|
| regtest | **Disponible** (local, sin valor) | — |
| testnet | **No lanzada** | Ceremonia de génesis de testnet (génesis y 7 custodios de prueba) y semillas del plan de infraestructura |
| mainnet | **No lanzada** | Fase 1 de testnet cumplida, ceremonia de génesis de mainnet (génesis y 7 custodios) y semillas |

El detalle, valor por valor, está en [`docs/parametros-lanzamiento.md`](docs/parametros-lanzamiento.md).
`quanticd --verificar-lanzamiento --network <red>` lista lo que falta sin arrancar nada. Hasta
que la lista salga completa, un binario de producción no arranca testnet ni mainnet.

## Qué hay aquí

| Carpeta | Contenido |
| --- | --- |
| `crates/` | Código del nodo, la cartera, la CLI y `quantic-ckp` (herramienta sin conexión de los custodios de checkpoints) (Rust, workspace de Cargo) |
| `docs/` | Arquitectura, reglas de consenso, protocolo P2P, RPC, guía de minería fusionada para pools, guía de custodios de checkpoints, despliegue, modelo de amenazas, ADR y QIP |
| `spec/vectors/` | Vectores de prueba de consenso (JSON) compartidos con otras implementaciones, y sus generadores Python independientes |
| `spec/lanzamiento/` | Datos de lanzamiento de testnet y mainnet (custodios, semillas, génesis): hoy `PENDIENTE(usuario)` |
| `simulacion-red/` | Simulación en Python que fijó los parámetros de la red (scripts, figuras y resultados) |
| `fuzz/` | Objetivos de fuzzing (cargo-fuzz) para decodificadores y validación |
| `config/` | Configuración de ejemplo por red (nodo y sembrador DNS) |
| `contrib/systemd/` | Unidades de systemd endurecidas, una instancia por red |
| `docker/` | Imagen reproducible del nodo, red regtest de 4 nodos y archivos de testnet y mainnet |
| `monitoreo/` | Exportador Prometheus externo al nodo, alertas de ejemplo y panel de Grafana ([`docs/monitoreo.md`](docs/monitoreo.md)) |
| `faucet/` | Faucet web de testnet y regtest, fuera del nodo ([`docs/faucet.md`](docs/faucet.md)) |
| `cartera-web/` | Cartera web de testnet y regtest: las llaves no salen del navegador ([`docs/cartera-web.md`](docs/cartera-web.md)) |
| `scripts/` | Utilidades de desarrollo, verificación y publicación |
| `bench-firmas/` | Benchmark de firmas clásicas y post-cuánticas para la Tesis 1, fuera del workspace ([informe](bench-firmas/INFORME.md)) |

## Requisitos

- **Rust** 1.97.0, la versión fijada en `rust-toolchain.toml`: `rustup show` la instala.
- Para `--features production` (RocksDB y verificación doble de ML-DSA): `clang` y `libclang`
  (RocksDB usa bindgen). En Debian/Ubuntu: `sudo apt-get install clang libclang-dev`.
- Para la red de 4 nodos: **Docker** con `docker compose` y **python3**.
- Para los scripts de la ceremonia (`scripts/*-a-rust.py`): Python ≥ 3.11 y `rustfmt`.

Linux, macOS y Windows (el CI prueba los tres).

## Compilar

```bash
cargo build --release -p quantic-node -p quantic-cli -p quantic-ckp   # desarrollo
cargo build --release -p quantic-node --features production           # producción: RocksDB + verificación doble
cargo test --workspace                                                # pruebas
scripts/check.sh                                                      # lo mismo que el CI: fmt, clippy y pruebas
```

Los binarios quedan en `target/release/`: `quanticd` (nodo), `quantic-cli` (RPC y cartera) y
`quantic-ckp` (custodios y génesis, sin conexión).

**Sin `production` el nodo guarda la cadena en memoria**: al detenerlo se pierde. Sirve para
regtest y desarrollo. Mainnet exige `production`.

## Ejecutar un nodo

### Regtest

Red local: dificultad mínima, bloques a demanda, sin semillas. P2P en 29733, RPC en
127.0.0.1:29734 y datos en `~/.quantic/regtest/`.

```bash
target/release/quanticd --network regtest
```

En otra terminal:

```bash
quantic-cli() { target/release/quantic-cli "$@"; }
quantic-cli new-wallet                         # frase de PRUEBA (en regtest no vale nada); pide 3 palabras
ADDR=$(quantic-cli --network regtest address)  # pide la frase sin eco; rqt1…; la ruta sale por stderr
quantic-cli --network regtest rpc generatetoaddress 10 "\"$ADDR\""
quantic-cli --network regtest rpc getblockchaininfo   # altura ("blocks": 10), punta, tarifa base
quantic-cli --network regtest rpc getpeerinfo         # pares
quantic-cli --network regtest rpc getmempoolinfo      # mempool
```

`--network regtest` apunta al RPC de regtest y lee el token de `~/.quantic/regtest/.cookie`.
Detenga el nodo con Ctrl-C.

### Testnet y mainnet

```bash
quanticd --verificar-lanzamiento --network testnet   # ✓ / ✗ de lo que falta; sale con 1
quanticd --verificar-lanzamiento --network mainnet
quanticd --network testnet                           # hoy NO arranca con production
quanticd --network mainnet                           # hoy NO arranca
```

Hoy **no arrancan**: no tienen génesis ni custodios (se fijan en la
[ceremonia de génesis](docs/ceremonia-genesis.md), con autorización explícita del responsable
del proyecto) ni semillas. Un binario de producción se niega a arrancarlas y dice qué falta.
Sin `production`, testnet arranca sin cadena, solo para desarrollo. Mainnet exige `production`.
`--verificar-lanzamiento` no abre la base, no escucha, no se conecta a nadie y no escribe en
disco.

## Configuración

`quanticd --config <archivo.toml>`. Sin `--config` se usan los predeterminados, que son
seguros. Ejemplos comentados, uno por red: [`config/mainnet.toml.example`](config/mainnet.toml.example),
[`config/testnet.toml.example`](config/testnet.toml.example) y
[`config/regtest.toml.example`](config/regtest.toml.example). `--network` en la línea de
comandos gana sobre el TOML.

| Opción | Por defecto | Qué hace |
|---|---|---|
| `network` | `mainnet` | `mainnet`, `testnet` o `regtest` |
| `datadir` | `~/.quantic` | Carpeta base; cada red usa la suya (abajo) |
| `listen` | `0.0.0.0:<P2P de la red>` | P2P. Un puerto de otra red no arranca |
| `rpc_listen` | `127.0.0.1:<RPC de la red>` | RPC; nunca lo publique (no va cifrado) |
| `rpc_allow_remote` | `false` | Sin esto, un `rpc_listen` fuera de localhost no arranca |
| `outbound` | 10 | Salientes; el mínimo es 10 |
| `seeds` | `[]` | Pares extra (`ip`, `ip:puerto`, `host[:puerto]`) |
| `connect` | `[]` | Conectar **solo** a estos (pruebas): sin libreta ni semillas |
| `addnode` | `[]` | Conexiones manuales permanentes |
| `dnsseed` | `true` | Semillas DNS de la red, solo con DNSSEC válido |
| `fixedseeds` | `true` | Lista fija de respaldo si las DNS no responden en 60 s |
| `prune_mb` | 0 | 0 = nodo archivo; si poda, mínimo 11 520 MB ([`docs/poda.md`](docs/poda.md)) |
| `mempool_mb` | 300 | Tope de la mempool |
| `estadisticas_almacen_s` | 0 | Cada cuántos segundos anotar la memoria de RocksDB (memtables, caché, lectores, SST); 0 = nunca ([`docs/despliegue.md`](docs/despliegue.md) § 6) |
| `persistmempool` | `true` | Guarda la mempool en `mempool.dat` al apagar y la recarga al arrancar, revalidando cada tx contra el UTXO actual |
| `mining_address` | — | Cobra los bloques de `getauxblock` sin dirección |

| Red | P2P | RPC (solo 127.0.0.1) | Carpeta de datos | Cookie RPC |
|---|---|---|---|---|
| mainnet | 9733 | 9734 | `<datadir>/` | `<datadir>/.cookie` |
| testnet | 19733 | 19734 | `<datadir>/testnet/` | `<datadir>/testnet/.cookie` |
| regtest | 29733 | 29734 | `<datadir>/regtest/` | `<datadir>/regtest/.cookie` |

La carpeta de cada red guarda su cadena (`chain/`), `peers.dat`, `banlist.dat`, `anchors.dat`,
`fee_estimates.dat`, `mempool.dat` y `.cookie`. La base se marca con su red: no se puede abrir con otra. El
token RPC se renueva en cada arranque y solo lo puede leer su usuario (0600).

## Cartera y CLI

```bash
quantic-cli new-wallet                                  # crea una frase de 24 palabras y la comprueba
quantic-cli --network regtest address --account 0 --index 0   # pide la frase sin eco
quantic-cli --network regtest address --listar 20       # 20 direcciones y cuáles ya recibieron fondos
quantic-cli --network regtest saldo                     # confirmado, inmaduro y sin confirmar
quantic-cli --network regtest listar-utxo               # monedas, confirmadas y en la mempool
quantic-cli --network regtest historial                 # movimientos de la cartera
quantic-cli --network regtest enviar rqt1… 1.5 [--tarifa <quanta/vB>]   # pide «si» antes de enviar
quantic-cli --network regtest firmar pago.qpsbt          # firma sin red un QPSBT de createqpsbt
quantic-cli --network <red> rpc <método> [parámetros JSON…]
```

- **La frase de 24 palabras va en papel**, nunca en un archivo, una foto ni la nube. Quien la
  tenga controla los fondos. `new-wallet` solo la muestra en una terminal (con la salida
  redirigida se niega), borra la pantalla y pide 3 palabras al azar para comprobar que quedó
  bien anotada; no guarda nada. `--archivo <ruta>` (solo Unix, pruebas) la escribe en un
  archivo nuevo 0600.
- **De dónde sale la frase:** por defecto se pide **sin eco** en la terminal (nunca por la
  entrada estándar). Sin terminal, `--frase-archivo <ruta>` (solo Unix) la lee de un archivo
  suyo con permisos **0600** (o 0400) y se niega con cualquier otro. `QUANTIC_MNEMONIC` solo se
  usa con `--frase-del-entorno-para-pruebas`, con un aviso. `--contrasena` pide la contraseña
  BIP-39 sin eco (`--contrasena-archivo`, igual que la frase); otra contraseña es otra cartera.
- `address` deriva con SLIP-0021/SLIP-0027 ([`docs/cartera.md`](docs/cartera.md)): el HRP sale
  de `--network` (`qt`, `tqt`, `rqt`), o de `--hrp`, que tiene que coincidir con la red.
  Consulta al nodo si la dirección ya recibió fondos y lo avisa (reutilizarla enlaza los
  pagos); `--listar N` muestra N con su estado y `--sin-nodo` no consulta.
- `saldo`, `listar-utxo`, `historial` y `enviar` (`--cuenta`, `--json`) no guardan nada: derivan
  20 direcciones de recepción y 20 de cambio (más si hay usadas cerca del final) y le preguntan
  al nodo con `scanutxos` y `scanhistory`. `enviar` usa solo monedas confirmadas y maduras,
  rechaza direcciones de otra red, firma con Schnorr + ML-DSA-87 y muestra destino, monto,
  tarifa y cambio antes de pedir «si». Ninguno imprime la frase ni las llaves.
  [`docs/cartera.md`](docs/cartera.md#cartera-en-la-línea-de-comandos).
- `htlc` arma intercambios atómicos con Bitcoin: preimagen, HTLC, cobro, reembolso y extracción
  de la preimagen. Guía con el script P2WSH y los tiempos en
  [`docs/intercambio-btc.md`](docs/intercambio-btc.md).
- `rpc` encuentra el puerto y la cookie de la red; `--datadir` cambia dónde se busca. El token
  nunca va como argumento ni del entorno: `--token-archivo <ruta>` (0600) o `--pedir-token`
  (sin eco). `--rpc <url>` solo acepta un nodo de esta máquina (127.0.0.0/8, `::1`,
  `localhost`); otro se rechaza salvo con `--rpc-remoto-sin-cifrar`, y entonces avisa: el RPC
  es HTTP sin cifrar. Mejor un túnel `ssh -L` hacia 127.0.0.1.
- Métodos: `getblockchaininfo`, `getblock`, `getblockhash`, `getrawtransaction`,
  `sendrawtransaction`, `estimatefee`, `getmempoolinfo`, `getpeerinfo`, `getcheckpointstatus`,
  `getauxblock`, `submitauxblock`, `getsafemode` y más. Lista completa en [`docs/rpc.md`](docs/rpc.md).
- **Exchanges y custodios:** [`docs/exchanges.md`](docs/exchanges.md) explica el nodo, el
  formato de las direcciones (`qt1…`, 88 caracteres, sin memo), las 21 confirmaciones,
  depósitos, retiros por lotes, consolidación, modo seguro y una lista de comprobación.

## Docker

```bash
scripts/regtest-4-nodos.sh     # red regtest de 4 nodos: levanta, prueba y baja sola
```

A mano: [`docs/regtest.md`](docs/regtest.md) (`docker/docker-compose.regtest.yml`). La imagen
(`docker/Dockerfile`) se compila con `production` y corre como usuario 10001, con el sistema de
archivos de solo lectura y sin capacidades.

`docker/docker-compose.testnet.yml` y `docker/docker-compose.mainnet.yml` existen, pero **no
deben levantarse antes del lanzamiento** de su red. El CI solo los valida
(`docker compose config -q`).

## Minería fusionada y custodios

- **Minería fusionada:** un pool de Bitcoin agrega 56 bytes a su coinbase y cualquier share que
  llegue al objetivo de Quantic sirve para un bloque (`getauxblock` / `submitauxblock`). Testnet
  se fusiona con Bitcoin testnet4. Guía para pools: [`docs/mineria-fusionada.md`](docs/mineria-fusionada.md).
- **Custodios de checkpoints:** 7 custodios, 5 firmas por checkpoint, llaves ML-DSA-87 +
  SLH-DSA generadas sin conexión con `quantic-ckp`. Ver [`docs/checkpoints.md`](docs/checkpoints.md)
  y la [ceremonia de génesis](docs/ceremonia-genesis.md).

## Desplegar

[`docs/despliegue.md`](docs/despliegue.md): puertos y cortafuegos, systemd
(`contrib/systemd/`), Docker y los pasos de lanzamiento de testnet y mainnet. Cada paso que
publica algo o arranca una red pública requiere la autorización explícita del responsable del
proyecto.

## Parámetros principales

| Parámetro | Valor |
| --- | --- |
| Consenso | PoW SHA-256d, minería fusionada con Bitcoin (AuxPoW) |
| Bloque | 120 s, límite adaptativo 4–8 MB |
| Firma | Schnorr BIP-340 **y** ML-DSA-87; recuperación SLH-DSA |
| Hash | SHA3-384 |
| Transporte | X25519 + ML-KEM-1024, ChaCha20-Poly1305 |
| Defensas | reorg ≤ 20, penalización por bloques ocultos, checkpoints 5 de 7, 7 confirmaciones |

Todos los valores, red por red: [`docs/parametros-lanzamiento.md`](docs/parametros-lanzamiento.md).

## Hoja de ruta

![Hoja de ruta: 4 etapas y 3 puertas](docs/img/hoja-de-ruta.png)

Cada fase empieza solo cuando su puerta se cumple. Detalle y tareas de la fase 0 en
[`docs/especificacion-repositorio.md`](docs/especificacion-repositorio.md#hoja-de-ruta-y-criterios-de-aceptación).
La imagen todavía muestra la auditoría externa en la puerta de la fase 0; ahora está en la de la
fase 1, antes de la mainnet ([ADR 0010](docs/adr/0010-auditoria-puerta-mainnet.md)).

## Licencia

MIT o Apache-2.0, a elección.
