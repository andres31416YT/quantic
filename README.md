# Quantic

Blockchain de capa 1 resistente a computadoras cuánticas en **todas** sus capas: firmas,
hashes, transporte P2P y checkpoints. Prueba de trabajo SHA-256d con minería fusionada
con Bitcoin, modelo UTXO y firmas híbridas Schnorr + ML-DSA-87.

> Estado: **pre-alfa**. No usar con fondos reales. Ver `SECURITY.md`.

## Qué hay aquí

| Carpeta | Contenido |
| --- | --- |
| `crates/` | Código del nodo, la cartera, la CLI y `quantic-ckp` (herramienta sin conexión de los custodios de checkpoints) (Rust, workspace de Cargo) |
| `docs/` | Arquitectura, reglas de consenso, protocolo P2P, RPC, guía de minería fusionada para pools, guía de custodios de checkpoints, modelo de amenazas, ADR y QIP |
| `spec/vectors/` | Vectores de prueba de consenso (JSON) compartidos con otras implementaciones |
| `simulacion-red/` | Simulación en Python que fijó los parámetros de la red (scripts, figuras y resultados) |
| `fuzz/` | Objetivos de fuzzing (cargo-fuzz) para decodificadores y validación |
| `config/` | Configuración de ejemplo y parámetros de red |
| `docker/` | Imagen reproducible del nodo y red regtest de 4 nodos |
| `scripts/` | Utilidades de desarrollo y publicación |

## Compilar y probar

```bash
rustup show                      # instala la versión fijada en rust-toolchain.toml
cargo test --workspace           # pruebas unitarias e integración
cargo run -p quantic-node --bin quanticd -- --network regtest
cargo build --release -p quantic-node --features production   # mainnet: RocksDB + verificación doble
```

Requisitos para `production`: `clang` y `libclang` (RocksDB usa bindgen).

## Parámetros principales

| Parámetro | Valor |
| --- | --- |
| Consenso | PoW SHA-256d, minería fusionada con Bitcoin (AuxPoW) |
| Bloque | 120 s, límite adaptativo 4–8 MB |
| Firma | Schnorr BIP-340 **y** ML-DSA-87; recuperación SLH-DSA |
| Hash | SHA3-384 |
| Transporte | X25519 + ML-KEM-1024, ChaCha20-Poly1305 |
| Defensas | reorg ≤ 20, penalización por bloques ocultos, checkpoints 5 de 7, 7 confirmaciones |

## Hoja de ruta

![Hoja de ruta: 4 etapas y 3 puertas](docs/img/hoja-de-ruta.png)

Cada fase empieza solo cuando su puerta se cumple. Detalle y tareas de la fase 0 en
[`docs/especificacion-repositorio.md`](docs/especificacion-repositorio.md#hoja-de-ruta-y-criterios-de-aceptación).

## Licencia

MIT o Apache-2.0, a elección.
