# Alcance de la auditoría externa

Este documento fija qué se audita, contra qué amenazas y con qué material de prueba. Es la
entrada para el equipo auditor; las reglas normativas siguen en
[`consensus-rules.md`](consensus-rules.md) y el modelo de amenazas general en
[`threat-model.md`](threat-model.md).

**Estado:** antes del génesis. No existe bloque génesis de mainnet ni de testnet (C18, SUPUESTO
S4); solo regtest. Cualquier hallazgo que obligue a un hard fork se puede corregir sin
coordinación de red hasta la ceremonia.

**Versión auditada:** el commit de `main` que se indique al abrir la auditoría. Toolchain
`1.97.0` (`rust-toolchain.toml`); `Cargo.lock` fijo; las cuatro crates del alcance tienen
`#![forbid(unsafe_code)]`.

## 1. Qué entra

### 1.1 Crates

| Crate | Archivos | Qué revisar en especial |
|---|---|---|
| `quantic-crypto` | `hash.rs`, `ids.rs`, `hybrid.rs`, `mldsa.rs`, `slhdsa.rs`, `schnorr.rs`, `kem.rs`, `kdf.rs`, `rng.rs`, `kat.rs` | Combinador híbrido no separable (C11); verificación doble de ML-DSA-87 (`dual-verify`: RustCrypto `ml-dsa` **y** `libcrux-ml-dsa` deben aceptar); firma ML-DSA "hedged"; contextos de firma; registro de etiquetas de dominio (`tags::ALL`); manejo de secretos (`zeroize`, comparaciones en tiempo constante con `subtle`); fallo cerrado del RNG |
| `quantic-script` | `leaf.rs`, `verify.rs`, `sighash.rs` | Decodificación de hojas 0x01/0x02/0x03 y versiones desconocidas (C14); pruebas de inclusión en el árbol de hojas; `verify_input`; sighash v1 y v2 (C24); `after_ok` / `older_ok` |
| `quantic-consensus` | `validation.rs`, `blocksize.rs`, `fees.rs`, `timelock.rs`, `commit_reveal.rs`, `checkpoint.rs`, `reorg.rs`, `auxpow.rs`, `pow.rs`, `emission.rs`, `params.rs`, `genesis.rs` | `check_header`, `check_tx_basic`, `check_block`, `connect_block`; costo por firma (C23); quema por bloque (C10); bloqueos (C20/C21); commit-reveal (C13); checkpoints 5 de 7 (C15); reorg ≤ 20 (C16); AuxPoW (C5/C6); ASERT (C4); emisión (C17) |
| `quantic-chainstate` | `lib.rs`, `chain.rs`, `index.rs` | `apply_block` / `undo_block` (UTXO, commits pendientes, deshacer); `activate_best_chain` y reorganizaciones; invalidez permanente (C19); índice de secuencias para BIP-68 |

`quantic-primitives` (codificación canónica, C1; `Transaction`, `Extension`) entra en la medida
en que la usan las cuatro crates: los decodificadores son superficie de ataque directa.

### 1.2 Serie L2 (cambios de consenso nuevos)

| Tema | Regla | Código | Documentación |
|---|---|---|---|
| Hoja de política 0x03: k-de-n híbrida + `after` + `older` + hashlock, todo con Y | C22 | `quantic-script/src/leaf.rs`, `verify.rs` | `consensus-rules.md` § Hoja de política; `qip/0001-registro-de-hojas.md` |
| Versiones de hoja desconocidas (válidas en consenso, no estándar) | C14 | `verify.rs` | `qip/0001-registro-de-hojas.md` |
| Costo por firma: `max(bytes, firmas ML-DSA-87 × 7 380)` contra el límite del bloque | C23 | `blocksize.rs`, `validation.rs` | `consensus-rules.md` § Costo por firma; `benchmarks.md` |
| Quema por bloque: Σ tarifa ≥ base · Σ vsize; se quema exactamente base · Σ vsize | C10 | `fees.rs`, `validation.rs`, `chain.rs` | `consensus-rules.md` § Quema por bloque |
| Extensiones de transacción (versión ≥ 2, ≤ 8, `kind` creciente, ≤ 4 096 B, en el txid, pesan completas) | C24 | `quantic-primitives/src/tx.rs`, `validation.rs` | `qip/0002-extensiones.md` |
| Sighash v2 con extensiones, etiqueta `QTC-SH-EXT-v1`; v1 sin cambios | C24 | `quantic-script/src/sighash.rs` | `consensus-rules.md` § Extensiones |
| Bloqueos por tiempo (BIP-65/68 adaptados) | C20, C21 | `timelock.rs`, `index.rs` | `consensus-rules.md` § Bloqueos por tiempo |
| Uso en capas 2: canal LN-penalty, HTLC, intercambio atómico, federación | — | `quantic-testkit/tests/canal_l2.rs` | `l2.md` |

La política de mempool para paquetes TRUC 1+1 bajo la base (`quantic-mempool`) no es consenso,
pero se pide revisarla junto con C10: un desacuerdo entre política y consenso puede dejar
transacciones válidas sin camino al bloque o permitir DoS del mempool.

### 1.3 Qué no entra

P2P y transporte cifrado (`quantic-p2p`, `kem.rs` solo en lo criptográfico), RPC, cartera,
semillero, almacenamiento (`quantic-storage`, salvo como lo usa `chainstate`), el minero y la
herramienta de custodios. Se auditarán aparte; los fuzzers de esas áreas se listan abajo solo
como referencia.

## 2. Modelo de amenazas

### 2.1 Atacantes

| Atacante | Capacidad | Objetivo |
|---|---|---|
| Remitente de transacciones | Envía tx y bloques arbitrarios (también mal formados) por P2P o RPC | Gastar lo ajeno, crear moneda, partir el consenso, agotar CPU/memoria de los nodos |
| Minero | Arma bloques válidos con PoW o AuxPoW; ordena y elige tx | Saltarse la quema, inflar el costo de validación, reorganizar, gastar doble |
| Minero con mayoría temporal de SHA-256 | Alquila potencia | Reorganización profunda, bloques ocultos |
| Adversario cuántico | Rompe ECDLP (Schnorr) y ve llaves públicas en el mempool | Robar gastando con la llave rota |
| Rotura de retículos (futura) | Falsifica ML-DSA-87 | Robar; forzar la válvula de emergencia |
| Implementación defectuosa | Bug de una librería ML-DSA que acepta firmas inválidas | Falsificar gastos sin romper la matemática |
| Custodios de checkpoints | Hasta 4 de 7 coludidos o comprometidos | Fijar una cadena falsa |
| Contraparte en L2 | Publica un estado revocado, retiene preimágenes, juega con los plazos | Robar fondos del canal o del HTLC |

### 2.2 Propiedades que deben valer

1. **Ninguna firma falsificable con un solo esquema roto.** Un gasto de hoja 0x01 o 0x03 exige
   Schnorr **y** ML-DSA-87 válidas sobre el mismo resumen, que ata las dos llaves y el mensaje;
   ML-DSA cubre también la firma Schnorr. Con `dual-verify`, ML-DSA debe pasar en dos librerías.
2. **Separación de dominios.** Ningún hash etiquetado ni contexto de firma de un uso es válido
   en otro. Las 26 etiquetas `QTC-<NOMBRE>-v1` son distintas y una prueba lo exige; una firma
   v1 no vale como v2 ni al revés (`sighash_ext.json`).
3. **Codificación canónica.** Cada objeto tiene una sola codificación aceptada; decodificar y
   re-codificar da los mismos bytes; nunca hay pánico ni reservas desproporcionadas.
4. **Conservación de valor.** Salidas ≤ entradas + subsidio; la quema es exacta; ninguna tx
   tiene tarifa negativa; `apply_block` seguido de `undo_block` deja el UTXO idéntico (incluso
   con salidas creadas y gastadas en el mismo bloque, el fallo corregido en #46).
5. **Costo de validación acotado.** El peor bloque válido se valida en tiempo acotado: C23 cobra
   cada firma ML-DSA; los testigos, las extensiones y las pruebas de inclusión tienen topes.
6. **Determinismo.** Dos nodos con el mismo estado aceptan exactamente los mismos bloques
   (sin dependencia de reloj salvo C7, ni de orden de hilos con `rayon`, ni de plataforma).
7. **Compatibilidad hacia adelante segura.** Versiones de hoja y clases de extensión
   desconocidas son válidas en consenso pero no estándar, y pesan completas.
8. **Commit-reveal (con la válvula activa).** Un atacante que ve las llaves en el mempool no
   puede adelantar su commit al del dueño (ver límites en `threat-model.md`).

### 2.3 Supuestos y límites conocidos

- **S4:** los custodios de checkpoints y el génesis de mainnet/testnet no existen todavía.
- La válvula de emergencia (C12, C13) no tiene mecanismo de activación:
  `emergency_from_height` es `None` en todas las redes.
- `ml-dsa` (0.1.2) y `libcrux-ml-dsa` (0.0.12) son anteriores a 1.0; las dos tuvieron fallos
  de verificación en 2026 (CVE-2026-24850, RUSTSEC-2026-0125). Por eso existe `dual-verify`.
- Reutilizar una dirección con la válvula activa no es seguro (`threat-model.md`).
- Las cifras de C23 (7 380 por firma) salen de `benchmarks.md` en hardware concreto; se pide
  opinión sobre el margen.

### 2.4 Preguntas concretas para el equipo auditor

1. ¿El combinador híbrido es realmente no separable? ¿Hay ataque de sustitución de llaves o de
   firmas entre hojas 0x01 y 0x03?
2. ¿Puede una hoja 0x03 mal formada, o una versión desconocida, aceptarse con menos firmas de
   las que fija su `k`, o con una prueba de inclusión que no corresponde a la raíz?
3. ¿El sighash v2 cubre todo lo que debe (extensiones, salidas gastadas, secuencias) y nada que
   pueda cambiar un tercero sin invalidar la firma?
4. ¿Hay forma de que Σ tarifa, Σ vsize o el costo desborden, se trunquen distinto en dos
   plataformas o se calculen distinto en `validation.rs` y en `chain.rs`?
5. ¿`undo_block` deshace exactamente `apply_block` en reorgs de hasta 20 bloques, incluidos los
   commits pendientes (C13) y el índice de secuencias (C21)?
6. ¿Algún decodificador acepta dos codificaciones del mismo objeto?

## 3. Material de prueba

### 3.1 Vectores (`spec/vectors/`)

Todos se comprueban en `crates/quantic-testkit/tests/vectores.rs` (trabajo `vectors` del CI).
Los marcados con generador Python son implementaciones independientes de la de Rust.

| Archivo | Regla | Casos | Generador |
|---|---|---|---|
| `hashes.json` | C2, C3 | SHA3-384 vacío, txid etiquetado, Merkle de 3 hojas | `generadores/hashes.py` y `quantic-testkit/examples/generar_vectores.rs` (coinciden) |
| `base_fee.json` | C10 | 20 bloques de evolución de la base + `quema_por_bloque` | `generadores/quema_por_bloque.py` |
| `commit_reveal.json` | C13 | clave, `C` y codificación de salidas | `generadores/commit_reveal.py` |
| `timelocks.json` | C20, C21 | 56 absolutos, 70 relativos | `generadores/timelocks.py` (semilla 20261207; reproduce el archivo byte a byte) |
| `leaf_versions.json` | C14 | 47 testigos: versiones desconocidas, 0x03 mal formada, pruebas de inclusión, 0x01/0x02 con forma incorrecta | `generadores/leaf_versions.py` |
| `policy_leaf.json` | C22 | 65 casos: forma, compromiso, hashes de llave, hashlock, `after`, `older`, firmas | `generadores/policy_leaf.py` |
| `sig_cost.json` | C23 | 12 conteos de firmas, 8 costos | escrito a mano en Python |
| `tx_extensions.json` | C24 | 16 casos de forma y txid | `generadores/tx_extensions.py` |
| `sighash_ext.json` | C24 | 5 sighash, 7 firmas reales (v1 ≠ v2 en ambos sentidos) | `generadores/sighash_ext.py` + generador Rust (`QTC_GENERAR=1`) |
| `lote_l2.json` | ninguna (diseño de L2, [doc](l2/diseno-encabezado-lote.md)) | 8 encabezados de lote y su raíz de 32 B | `generadores/lote_l2.py` |
| `kat/` | ML-DSA-87, ML-KEM-1024, SLH-DSA | ACVP (NIST) y Wycheproof (C2SP), ver `kat/README.md` | externos, sin cambios |

### 3.2 Fuzzers (`fuzz/fuzz_targets/`)

`cargo +nightly fuzz run <objetivo>`; el flujo `fuzz.yml` corre cada noche 30 min por objetivo (los 12; `decode_policy_leaf` y `mldsa_differential` se agregaron a la matriz con este documento).

| Objetivo | Qué comprueba | En alcance |
|---|---|---|
| `decode_tx` | ida y vuelta canónica de tx (con extensiones), sin pánico | sí |
| `decode_block` | ida y vuelta canónica de bloques | sí |
| `decode_policy_leaf` | ida y vuelta canónica de la hoja 0x03 | sí |
| `decode_commit` | salida de commit (C13): ida y vuelta, una sola forma | sí |
| `verify_input` | testigos arbitrarios: sin pánico, sin aceptación espuria de hojas conocidas | sí |
| `mldsa_differential` | RustCrypto y libcrux dan el mismo veredicto en ML-DSA-87 | sí |
| `auxpow` | AuxPoW arbitraria sin pánico | sí |
| `compact_block` | bloques compactos hostiles | referencia (P2P) |
| `decode_message` | mensajes P2P sin pánico ni reservas enormes | referencia (P2P) |
| `decode_addr` | `addr` con tope de 1 000 | referencia (P2P) |
| `peer_fsm` | máquina de estados del par | referencia (P2P) |
| `decode_fee_estimates` | archivo de estimación de tarifas | referencia (nodo) |

### 3.3 Pruebas de integración y propiedades relevantes

- `quantic-chainstate/tests/utxo_propiedad.rs`: conectar y desconectar bloques al azar y
  comparar el UTXO con uno recalculado desde cero (40 semillas × 120 pasos + proptest).
- `quantic-testkit/tests/`: `gasto_hibrido`, `hoja_politica`, `versiones_de_hoja`,
  `bloqueos_tiempo`, `commit_reveal`, `quema_por_bloque`, `tarifa_base`, `extensiones`,
  `peor_bloque` (C23), `utxo_mismo_bloque`, `checkpoints`, `mineria_fusionada`, `canal_l2`,
  `etiquetas`.
- `quantic-crypto/src/kat.rs`: KAT de ACVP y Wycheproof por las mismas funciones que usa el
  nodo.

## 4. Cómo reproducir

```sh
cargo test --workspace --release
cargo test -p quantic-testkit --test vectores
cargo deny check
cd fuzz && cargo +nightly fuzz run decode_tx -- -max_total_time=600
for g in hashes commit_reveal leaf_versions timelocks tx_extensions quema_por_bloque; do
  python3 spec/vectors/generadores/$g.py
done
python3 spec/vectors/generadores/policy_leaf.py > spec/vectors/policy_leaf.json
git diff --exit-code spec/vectors   # los generadores independientes reproducen los vectores
```

Regtest: `docs/regtest.md`.
