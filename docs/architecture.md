# Arquitectura

![Capas del workspace: cada capa depende solo de las de abajo](img/capas-workspace.png)

Las capas sombreadas (`quantic-consensus`, `quantic-script`, `quantic-crypto`, `quantic-primitives`) son de consenso: cambiarlas exige QIP. `quantic-testkit` (solo pruebas) usa todas las capas.

En ejecución, `quanticd` (`quantic-node`) integra P2P, RPC, mempool y estado de cadena; `quantic-cli` habla con él por JSON-RPC sobre HTTP.

Reglas de dependencia (las hace cumplir la revisión de PR; `cargo tree -i <crate>` muestra quién depende de cada crate):

1. `quantic-consensus` no depende de red, disco ni reloj: recibe todo por parámetros y traits.
2. Solo `quantic-crypto` importa librerías criptográficas.
3. `quantic-primitives` no depende de ningún otro crate interno.
4. El estado persistente cambia solo en `ChainState::apply_block` y `undo_block`, en lotes atómicos.

## Flujo de un bloque

1. `quantic-p2p` recibe `cmpctblock` y `quantic-node` lo arma con la mempool; lo que falta se pide con `getblocktxn` (95 % de acierto esperado).
2. `check_header` (bits ASERT, tiempo, PoW o AuxPoW) — microsegundos.
3. `check_block` (tamaño ≤ límite adaptativo, raíces Merkle, coinbase con altura).
4. `connect_block` (UTXO, madurez, tarifa base, commit-reveal si hay emergencia, firmas en paralelo con rayon).
5. `reorg::choose` decide si se adopta (≤ 20 bloques, penalización por bloques ocultos, modo seguro).
6. `ChainState::apply_block` escribe en un solo lote; la mempool retira lo minado.
