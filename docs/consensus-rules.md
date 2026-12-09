# Reglas de consenso (normativo)

Cada regla cita el archivo que la implementa. Un cambio aquí sin cambio de código (o al revés) es un error.

| # | Regla | Código |
| --- | --- | --- |
| C1 | Codificación canónica: CompactSize mínimo, sin bytes sobrantes | `quantic-primitives/src/encode.rs` |
| C2 | txid = SHA3-384 etiquetado sin testigos; wtxid con testigos | `quantic-crypto/src/ids.rs` |
| C3 | Merkle con etiqueta y sin duplicar el último nodo | `quantic-crypto/src/hash.rs` |
| C4 | `bits` = ASERT (vida media 12 h, 120 s) con el génesis como ancla (su "padre" se toma 120 s antes); regtest sin ajuste | `quantic-consensus/src/pow.rs` (`expected_bits`) |
| C5 | PoW: SHA-256d(encabezado) ≤ objetivo, o AuxPoW válido | `quantic-consensus/src/validation.rs`, `auxpow.rs` |
| C6 | AuxPoW: etiqueta `QNTCBLK:` + id exactamente una vez en la coinbase de BTC | `auxpow.rs` |
| C7 | Tiempo > mediana de 11 anteriores y ≤ reloj + 10 min | `validation.rs` |
| C8 | Tamaño ≤ clamp(1,25 · mediana 720, 4 MB, 8 MB); penalización cuadrática sobre la mediana | `blocksize.rs` |
| C9 | Coinbase: primera y única; `lock_time` = altura; madurez 100 bloques | `validation.rs` |
| C10 | Tarifa ≥ base · vsize; la base se quema. base' = base + Δ, Δ = base·(B − O)/O/8 con divisiones enteras truncadas hacia cero, B = **bytes** del bloque padre (no vbytes), O = límite duro vigente para el bloque hijo / 2 (bytes). Si B > O, Δ ≥ +1; si B < O, Δ ≤ −1; la base nunca baja de 1 quanta/vB. El bloque 1 usa la base mínima. Vector: `spec/vectors/base_fee.json` | `fees.rs`, `quantic-chainstate/src/chain.rs` |
| C11 | Hoja 0x01: Schnorr y ML-DSA-87 válidas con el combinador no separable | `quantic-crypto/src/hybrid.rs`, `quantic-script/src/verify.rs` |
| C12 | Hoja 0x02 (SLH-DSA): solo con la válvula de emergencia activa | `quantic-script/src/verify.rs` |
| C13 | Commit = salida de valor 0 con `commitment` = clave `H("Quantic/commit-key" ‖ hash_hoja)` y, solo en esas salidas, 48 B más con `C = H("Quantic/commit" ‖ txid_reveal ‖ hash_hoja)`; no entra al UTXO. Con la válvula activa (`emergency_from_height`, hoy `None` en todas las redes), cada tx que gasta una hoja con llaves híbridas (`Leaf::needs_commit_reveal()`: hoy la hoja A) exige que el commit pendiente **más antiguo** de su clave (altura, luego posición en el bloque) sea su `C` y tenga ≥ 21 bloques. Lo consume (uno por tx; una segunda tx de la misma hoja en el bloque se rechaza). Hasta 8 pendientes por clave; los siguientes se ignoran. Se deshace con el bloque. Vector: `spec/vectors/commit_reveal.json` | `commit_reveal.rs`, `validation.rs`, `quantic-chainstate/src/lib.rs` |
| C14 | Versiones de hoja: el testigo es `[hoja, prueba, …]` y la hoja se decodifica antes de exigir forma. `0x01` y `0x02` exigen exactamente 3 elementos. Una versión desconocida es válida en consenso con cualquier número de elementos (≤ 16; sin prueba, la prueba es vacía) si la hoja está en el compromiso; la política la rechaza. Registro: `docs/qip/0001-registro-de-hojas.md`. Vector: `spec/vectors/leaf_versions.json` | `quantic-script/src/verify.rs` |
| C15 | Checkpoint 5 de 7 (ML-DSA-87 y SLH-DSA-256s) vigente por 262 800 bloques | `checkpoint.rs` |
| C16 | Reorg máx. 20; rama oculta necesita 2× trabajo; si no, modo seguro. Se aplica en cada cambio de rama de `activate_best_chain` | `reorg.rs`, `quantic-chainstate/src/chain.rs` |
| C17 | Subsidio: reducción cada 1 051 200 bloques, cola permanente | `emission.rs` |
| C18 | Génesis: solo regtest está definido; mainnet y testnet se fijan en la ceremonia (SUPUESTO S4). Su coinbase no entra al UTXO | `genesis.rs` |
| C19 | Un bloque inválido y todos sus descendientes quedan inválidos para siempre (salvo cuerpo que no coincide con la raíz Merkle, que solo se descarta) | `quantic-chainstate/src/chain.rs` |
| C20 | Bloqueo absoluto: toda tx no coinbase del bloque es final (ver "Bloqueos por tiempo"); si no, `NonFinal`. Vector: `spec/vectors/timelocks.json` | `timelock.rs`, `validation.rs` |
| C21 | Bloqueo relativo (BIP-68, todas las versiones de tx): cada entrada cumple su `sequence`; si no, `SequenceLock`. Vector: `spec/vectors/timelocks.json` | `timelock.rs`, `validation.rs`, `quantic-chainstate/src/index.rs` |

## Bloqueos por tiempo

**MTP.** El MTP de un bloque de altura *h* es la mediana de las horas de su padre y los 10
bloques anteriores (menos si la cadena es más corta); es la misma cota de C7. `MTP(k)` es la
mediana de las horas del bloque *k* y sus 10 anteriores, de modo que el MTP del bloque *h* es
`MTP(h − 1)`.

**Absoluto (C20, IsFinalTx + BIP-113).** Una tx no coinbase es final en el bloque de altura *h*
si se cumple cualquiera de:

1. `lock_time == 0`;
2. `lock_time < 500 000 000` y `lock_time < h`;
3. `lock_time ≥ 500 000 000` y `lock_time < MTP` del bloque (**no** la hora del encabezado);
4. todas sus entradas tienen `sequence == 0xFFFF_FFFF`.

La coinbase está exenta: su `lock_time` es la altura (C9) y su `sequence` no se mira.

**Relativo (C21, BIP-68 exacto, para todas las versiones de tx).** Para cada entrada que gasta
una moneda creada a la altura *c*:

- bit 31 de `sequence` a 1: sin bloqueo;
- si no, valor `v = sequence & 0xFFFF`; los bits 16–21 y 23–30 se ignoran;
- bit 22 a 0 (bloques): hace falta `h ≥ c + v`;
- bit 22 a 1 (unidades de 512 s): hace falta `MTP del bloque ≥ MTP(c − 1) + v · 512`, con
  `MTP(−1)` = `MTP(0)`.

Una moneda creada en el mismo bloque tiene `c = h`: con bloques solo vale `v = 0`, y con tiempo
`MTP(c − 1)` es el MTP del propio bloque, así que también solo vale `v = 0`.

`MTP(c − 1)` se toma de la **rama que se valida** (ancestros del padre del bloque), no de la
cadena activa: una reorganización vuelve a evaluar todo con su propia rama.

**Mempool (política, igual regla).** Se evalúa contra el próximo bloque: altura = punta + 1 y
MTP = `MTP(punta)`. Las monedas sin confirmar (padres en la mempool o en el mismo paquete) cuentan
como creadas a la altura punta + 1. Tras una reorganización se sacan las tx que dejaron de
cumplirlo, con sus descendientes. Rechazarlas no castiga al par: pueden volverse válidas.

## Aplicación de un bloque al UTXO

Lo que `connect_block` valida se aplica en un solo lote (`ChainState::apply_block`):

- Las monedas que gasta el bloque salen del UTXO.
- Entran las salidas nuevas con valor, **menos las que el mismo bloque gasta**. Una salida
  creada y gastada dentro del bloque nunca queda viva: si quedara, se podría gastar otra vez
  en un bloque posterior (error corregido; estaba desde d714048).
- Las salidas de valor 0 (commits, C13) no entran nunca.
- Los datos de deshacer guardan solo las monedas que existían antes del bloque.
  `undo_block` borra todas las salidas del bloque y devuelve esas monedas, nunca una creada
  por el propio bloque.

Propiedad probada (`quantic-chainstate/tests/utxo_propiedad.rs`): después de cualquier
secuencia de bloques conectados y desconectados, con reorgs de hasta 20, el UTXO es igual al
recalculado desde cero con la cadena activa.

