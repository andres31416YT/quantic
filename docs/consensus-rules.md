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
| C13 | Commit = salida de valor 0 con `commitment` = clave `H("Quantic/commit-key" ‖ hash_hoja)` y, solo en esas salidas, 48 B más con `C = H("Quantic/commit" ‖ txid_reveal ‖ hash_hoja)`; no entra al UTXO. Con la válvula activa (`emergency_from_height`, hoy `None` en todas las redes), cada tx que gasta la hoja A exige que el commit pendiente **más antiguo** de su clave (altura, luego posición en el bloque) sea su `C` y tenga ≥ 21 bloques. Lo consume (uno por tx; una segunda tx de la misma hoja en el bloque se rechaza). Hasta 8 pendientes por clave; los siguientes se ignoran. Se deshace con el bloque. Vector: `spec/vectors/commit_reveal.json` | `commit_reveal.rs`, `validation.rs`, `quantic-chainstate/src/lib.rs` |
| C14 | Versiones de hoja desconocidas: válidas en consenso, no estándar en política | `verify.rs` |
| C15 | Checkpoint 5 de 7 (ML-DSA-87 y SLH-DSA-256s) vigente por 262 800 bloques | `checkpoint.rs` |
| C16 | Reorg máx. 20; rama oculta necesita 2× trabajo; si no, modo seguro. Se aplica en cada cambio de rama de `activate_best_chain` | `reorg.rs`, `quantic-chainstate/src/chain.rs` |
| C17 | Subsidio: reducción cada 1 051 200 bloques, cola permanente | `emission.rs` |
| C18 | Génesis: solo regtest está definido; mainnet y testnet se fijan en la ceremonia (SUPUESTO S4). Su coinbase no entra al UTXO | `genesis.rs` |
| C19 | Un bloque inválido y todos sus descendientes quedan inválidos para siempre (salvo cuerpo que no coincide con la raíz Merkle, que solo se descarta) | `quantic-chainstate/src/chain.rs` |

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

