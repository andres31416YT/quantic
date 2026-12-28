# Arquitectura

![Capas del workspace: cada capa depende solo de las de abajo](img/capas-workspace.png)

Las capas sombreadas (`quantic-consensus`, `quantic-script`, `quantic-crypto`, `quantic-primitives`) son de consenso: cambiarlas exige QIP. `quantic-testkit` (solo pruebas) usa todas las capas.

En ejecución, `quanticd` (`quantic-node`) integra P2P, RPC, mempool y estado de cadena; `quantic-cli` habla con él por JSON-RPC sobre HTTP.

## Fuera del nodo

Estos servicios son procesos aparte que hablan con `quanticd` por RPC. Cada uno usa un usuario de
`rpcauth` limitado a sus métodos (`rpcwhitelist`), salvo `medicion`, que usa la cookie de un
nodo regtest efímero. Ninguno cambia el consenso y el nodo no depende de ellos:

| Servicio | Crate | Redes | Doc |
| --- | --- | --- | --- |
| Faucet | `faucet` | testnet, regtest | [faucet.md](faucet.md) |
| Cartera web | `cartera-web/nucleo` (WebAssembly) y `cartera-web/servidor` | testnet, regtest | [cartera-web.md](cartera-web.md) |
| Explorador de bloques (solo lectura) | `explorador` | testnet, regtest | [explorador.md](explorador.md) |
| Servicio de la L2 federada: coordinador (`quantic-l2-servicio`), miembros con una llave cada uno (`quantic-l2-miembro`) y espejos que verifican los lotes (`quantic-l2-espejo`) | `l2-servicio`, sobre el prototipo `l2-federada` | solo regtest, solo loopback | [l2/servicio.md](l2/servicio.md) |
| Carga y medición para la tesis | `medicion` | regtest | [medicion/README.md](../medicion/README.md) |

Los servicios web comparten `quantic-web`: comprobación de red (ninguno arranca en mainnet), RPC
por loopback, límite de peticiones y cabeceras de seguridad. `quantic-ckp` es la herramienta sin
conexión de los custodios de checkpoints y `quantic-seeder`, el sembrador DNS.

Reglas de dependencia (las hace cumplir la revisión de PR; `cargo tree -i <crate>` muestra quién depende de cada crate):

1. `quantic-consensus` no depende de red, disco ni reloj: recibe todo por parámetros y traits.
2. Solo `quantic-crypto` importa librerías criptográficas.
3. `quantic-primitives` no depende de ningún otro crate interno.
4. El estado persistente cambia solo en `ChainState::apply_block` y `undo_block`, en lotes atómicos.

## Capas 2

Lo que usan las capas 2 vive en las capas de consenso y en la cartera. Diseño completo en
[l2.md](l2.md).

- `quantic-primitives`: `Transaction::extensions` (C24, vacías al lanzamiento) y los campos
  `lock_time`/`sequence`.
- `quantic-consensus`: bloqueos por tiempo (`timelock.rs`, C20 y C21), tarifa base cobrada al
  bloque (`fees::split_block_fees`, C10) y costo por firma (`blocksize.rs`, C23).
- `quantic-script`: hoja de política 0x03 (`leaf.rs`, `verify.rs`, C22) y sighash con dominio
  propio para la versión ≥ 2 (`sighash.rs`).
- `quantic-mempool`: paquetes 1+1 por debajo de la base (TRUC), CPFP y full-RBF. Los compromisos
  se publican con un hijo que gasta el ancla.
- `quantic-mempool::persist` y `quantic-node::mempool_file`: `mempool.dat` en la carpeta de la
  red (`persistmempool`, activo por defecto). Se guarda al apagar (temporal + `fsync` +
  `rename`, 0600) con versión, red y SHA3-384; al arrancar, cada tx vuelve a pasar por
  `Mempool::accept` contra el UTXO actual (firmas, tarifa, bloqueos, madurez y límites). Un
  archivo dañado, de otra red o de hace más de 14 días se descarta entero; una tx que entró hace
  más de 10 080 bloques, también.
- `quantic-wallet::policy`: `multisig`, `htlc`, `channel_to_self`, `tree2`, `sign_part` y
  `combine`.

No hay estado de canal en el nodo: los canales, la federación y los HTLC son lógica de la
cartera o de un servicio aparte, sobre las mismas tx de la L1. La L2 federada ya tiene un
prototipo (`l2-federada`: estado, lotes y puente) y un servicio local solo para regtest
(`l2-servicio`), los dos fuera del nodo ([l2/federada.md](l2/federada.md),
[l2/servicio.md](l2/servicio.md)).

## Flujo de un bloque

1. `quantic-p2p` recibe `cmpctblock` y `quantic-node` lo arma con la mempool; lo que falta se pide con `getblocktxn` (95 % de acierto esperado).
2. `check_header` (bits ASERT, tiempo, PoW o AuxPoW) — microsegundos.
3. `check_block` (tamaño ≤ límite adaptativo, raíces Merkle, coinbase con altura).
4. `connect_block` (UTXO, madurez, tarifa base, commit-reveal si hay emergencia, firmas en paralelo con rayon).
5. `reorg::choose` decide si se adopta (≤ 20 bloques, penalización por bloques ocultos, modo seguro).
6. `ChainState::apply_block` escribe en un solo lote; la mempool retira lo minado.
