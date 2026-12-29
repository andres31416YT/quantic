# Parámetros de lanzamiento

<!-- Generado por `cargo run -p quantic-testkit --example tabla-parametros`. NO EDITAR A MANO: el CI lo regenera y falla si difiere. -->

Valores leídos del código. Origen: S1–S13 (fijados el 5-dic-2026) y "especificación" en [`especificacion-repositorio.md`](especificacion-repositorio.md), ADR en [`adr/`](adr/). `fijo`: decidido; cambiarlo obliga a cambiar la prueba `parametros_congelados`. `PENDIENTE(usuario)`: lo fija el responsable del proyecto en la ceremonia de génesis o en el plan de infraestructura ([`ceremonia-genesis.md`](ceremonia-genesis.md), [`spec/lanzamiento/`](../spec/lanzamiento/README.md)). `quanticd --verificar-lanzamiento --network <red>` lista lo que falta.

## mainnet

| Parámetro | Valor | Origen | Estado |
|---|---|---|---|
| Bytes mágicos | `QTI\x01` | especificación | fijo |
| Puerto P2P | 9733 | S2 | fijo |
| Puerto RPC (solo 127.0.0.1) | 9734 | P2P + 1 | fijo |
| HRP Bech32m | `qt` | S2, SLIP-0173 | fijo |
| Tipo de moneda (cartera) | 1364478275 | SLIP-0044, ADR-0007 | fijo |
| Intervalo entre bloques | 120 s | especificación | fijo |
| Vida media de ASERT | 43200 s (12 h) | S7, ADR-0006 | fijo |
| Fase de arranque de ASERT | vida media 3600 s (1 h) hasta el bloque 2160 | dificultad-inicial.md (16-dic-2026) | fijo |
| Ancla de ASERT | `0x1a0099b9` | dificultad-inicial.md (16-dic-2026) | fijo |
| `pow_limit_bits` | `0x1d00ffff` | especificación | fijo |
| Sin ajuste de dificultad | no | solo regtest | fijo |
| Bloque adaptativo | 4–8 MB, mediana de 720 bloques | especificación | fijo |
| `min_chainwork` | 0 | 0 hasta el génesis | fijo |
| Reorganización máxima | 20 bloques | especificación | fijo |
| Madurez de la coinbase | 100 bloques | especificación | fijo |
| Espera del commit | 21 bloques | S8 | fijo |
| Hoja de recuperación | Sha2_256s | S6 | fijo |
| Etiqueta AuxPoW | `QNTCBLK:` | S3 | fijo |
| Varias salientes por /16 | no (máx. 2) | solo regtest | fijo |
| Umbral de checkpoints | 5 de 7, cada 30 bloques, validez 262800 bloques | S4, `checkpoints.md` | fijo |
| Custodios de checkpoints | 0 de 7 | S4, ceremonia §3.3 | `PENDIENTE(usuario)` |
| Semillas | 0 DNS, 0 fijas (mín. 3 y 6) | plan de infraestructura | `PENDIENTE(usuario)` |
| Hora del génesis | — | ceremonia §3.3 | `PENDIENTE(usuario)` |
| Mensaje del génesis | — | ceremonia §3.3 | `PENDIENTE(usuario)` |
| Id del génesis | — | calculado en la ceremonia | `PENDIENTE(usuario)` |

## testnet

| Parámetro | Valor | Origen | Estado |
|---|---|---|---|
| Bytes mágicos | `QTI\x02` | especificación | fijo |
| Puerto P2P | 19733 | S2 | fijo |
| Puerto RPC (solo 127.0.0.1) | 19734 | P2P + 1 | fijo |
| HRP Bech32m | `tqt` | S2, SLIP-0173 | fijo |
| Tipo de moneda (cartera) | 1 | SLIP-0044, ADR-0007 | fijo |
| Intervalo entre bloques | 120 s | especificación | fijo |
| Vida media de ASERT | 43200 s (12 h) | S7, ADR-0006 | fijo |
| Fase de arranque de ASERT | vida media 3600 s (1 h) hasta el bloque 2160 | dificultad-inicial.md (16-dic-2026) | fijo |
| Ancla de ASERT | los `bits` del génesis | dificultad-inicial.md (16-dic-2026) | fijo |
| `pow_limit_bits` | `0x1d00ffff` | especificación | fijo |
| Sin ajuste de dificultad | no | solo regtest | fijo |
| Bloque adaptativo | 4–8 MB, mediana de 720 bloques | especificación | fijo |
| `min_chainwork` | 0 | 0 hasta el génesis | fijo |
| Reorganización máxima | 20 bloques | especificación | fijo |
| Madurez de la coinbase | 100 bloques | especificación | fijo |
| Espera del commit | 21 bloques | S8 | fijo |
| Hoja de recuperación | Sha2_256s | S6 | fijo |
| Etiqueta AuxPoW | `QNTCBLK:` | S3 | fijo |
| Varias salientes por /16 | no (máx. 2) | solo regtest | fijo |
| Umbral de checkpoints | 5 de 7, cada 30 bloques, validez 262800 bloques | S4, `checkpoints.md` | fijo |
| Custodios de checkpoints | 0 de 7 | S4, ceremonia §3.3 | `PENDIENTE(usuario)` |
| Semillas | 0 DNS, 0 fijas (mín. 1 y 3) | plan de infraestructura | `PENDIENTE(usuario)` |
| Hora del génesis | — | ceremonia §3.3 | `PENDIENTE(usuario)` |
| Mensaje del génesis | — | ceremonia §3.3 | `PENDIENTE(usuario)` |
| Id del génesis | — | calculado en la ceremonia | `PENDIENTE(usuario)` |

## regtest

| Parámetro | Valor | Origen | Estado |
|---|---|---|---|
| Bytes mágicos | `QTI\x03` | especificación | fijo |
| Puerto P2P | 29733 | S2 | fijo |
| Puerto RPC (solo 127.0.0.1) | 29734 | P2P + 1 | fijo |
| HRP Bech32m | `rqt` | S2, SLIP-0173 | fijo |
| Tipo de moneda (cartera) | 1 | SLIP-0044, ADR-0007 | fijo |
| Intervalo entre bloques | 120 s | especificación | fijo |
| Vida media de ASERT | 43200 s (12 h) | S7, ADR-0006 | fijo |
| Fase de arranque de ASERT | no | dificultad-inicial.md (16-dic-2026) | fijo |
| Ancla de ASERT | los `bits` del génesis | dificultad-inicial.md (16-dic-2026) | fijo |
| `pow_limit_bits` | `0x207fffff` | especificación | fijo |
| Sin ajuste de dificultad | sí | solo regtest | fijo |
| Bloque adaptativo | 4–8 MB, mediana de 720 bloques | especificación | fijo |
| `min_chainwork` | 0 | 0 hasta el génesis | fijo |
| Reorganización máxima | 20 bloques | especificación | fijo |
| Madurez de la coinbase | 100 bloques | especificación | fijo |
| Espera del commit | 21 bloques | S8 | fijo |
| Hoja de recuperación | Sha2_256s | S6 | fijo |
| Etiqueta AuxPoW | `QNTCBLK:` | S3 | fijo |
| Varias salientes por /16 | sí | solo regtest | fijo |
| Custodios de checkpoints | ninguno (umbral 0) | regtest | fijo |
| Semillas | ninguna | regtest | fijo |
| Hora del génesis | 1796428800 | red local, sin ceremonia | fijo |
| Mensaje del génesis | `Quantic regtest` | red local, sin ceremonia | fijo |
| Id del génesis | `e3a8461056890673b971b151f0868fa8e4e5754712d98bddb3346de357c629be85042ea975a19c2a3f5712b338ea772e` | calculado | fijo |

## Comunes a las tres redes

| Parámetro | Valor | Origen | Estado |
|---|---|---|---|
| Subsidio inicial | 6 QTIC | S1 | fijo |
| Reducción a la mitad | cada 1051200 bloques (4 años) | S1 | fijo |
| Emisión de cola | 0,3 QTIC | S1 | fijo |
| `MAX_MONEY` (tope por transacción) | 30000000 QTIC | S1 | fijo |
| Objetivo de la tarifa base | límite duro / 2, en bytes | S9 | fijo |
| Tarifa base mínima | 1 quanta/vbyte | S10 | fijo |
| Adelanto máximo del reloj | 600 s | S11 | fijo |
| Adelanto máximo en la fase de arranque | 120 s (bloques 1 a `asert_launch_height`) | dificultad-inicial.md (16-dic-2026) | fijo |
| Reemplazo por tarifa | full-RBF y CPFP (política) | S12 | fijo |
| Propina mínima de retransmisión | 1 quanta/vbyte | S12 | fijo |
| Confirmaciones exigidas | 7 / 12 / 21 (desde 100 QTIC y 10000 QTIC) | S13 | fijo |
