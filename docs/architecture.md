# Arquitectura

```
                 quantic-cli ──HTTP/JSON-RPC──┐
                                              ▼
 pares P2P ⇄ quantic-p2p ⇄ quanticd (quantic-node) ⇄ quantic-rpc
                               │
           ┌───────────────────┼────────────────────┐
           ▼                   ▼                    ▼
   quantic-mempool     quantic-chainstate     quantic-wallet
           │                   │
           └──────► quantic-consensus ◄────────────┘
                     │        │
              quantic-script  │
                     │        │
                quantic-crypto ◄── quantic-primitives
                               quantic-storage (RocksDB)
```

Reglas de dependencia (se comprueban en CI con `cargo tree`):

1. `quantic-consensus` no depende de red, disco ni reloj: recibe todo por parámetros y traits.
2. Solo `quantic-crypto` importa librerías criptográficas.
3. `quantic-primitives` no depende de ningún otro crate interno.
4. El estado persistente cambia solo en `ChainState::apply_block` y `undo_block`, en lotes atómicos.

## Flujo de un bloque

1. `quantic-p2p` recibe `cmpctblock`, reconstruye el bloque con la mempool (95 % de acierto esperado).
2. `check_header` (bits ASERT, tiempo, PoW o AuxPoW) — microsegundos.
3. `check_block` (tamaño ≤ límite adaptativo, raíces Merkle, coinbase con altura).
4. `connect_block` (UTXO, madurez, tarifa base, commit-reveal si hay emergencia, firmas en paralelo con rayon).
5. `reorg::choose` decide si se adopta (≤ 20 bloques, penalización por bloques ocultos, modo seguro).
6. `ChainState::apply_block` escribe en un solo lote; la mempool retira lo minado.
