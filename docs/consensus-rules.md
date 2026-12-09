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
| C13 | Con válvula activa: commit previo con ≥ 21 bloques de profundidad | `commit_reveal.rs` |
| C14 | Versiones de hoja desconocidas: válidas en consenso, no estándar en política | `verify.rs` |
| C15 | Checkpoint 5 de 7 (ML-DSA-87 y SLH-DSA-256s) vigente por 262 800 bloques | `checkpoint.rs` |
| C16 | Reorg máx. 20; rama oculta necesita 2× trabajo; si no, modo seguro. Se aplica en cada cambio de rama de `activate_best_chain` | `reorg.rs`, `quantic-chainstate/src/chain.rs` |
| C17 | Subsidio: reducción cada 1 051 200 bloques, cola permanente | `emission.rs` |
| C18 | Génesis: solo regtest está definido; mainnet y testnet se fijan en la ceremonia (SUPUESTO S4). Su coinbase no entra al UTXO | `genesis.rs` |
| C19 | Un bloque inválido y todos sus descendientes quedan inválidos para siempre (salvo cuerpo que no coincide con la raíz Merkle, que solo se descarta) | `quantic-chainstate/src/chain.rs` |
