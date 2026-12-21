# Reglas de consenso (normativo)

Cada regla cita el archivo que la implementa. Un cambio aquí sin cambio de código (o al revés) es un error.

| # | Regla | Código |
| --- | --- | --- |
| C1 | Codificación canónica: CompactSize mínimo, sin bytes sobrantes | `quantic-primitives/src/encode.rs` |
| C2 | txid = SHA3-384 etiquetado sin testigos; wtxid con testigos | `quantic-crypto/src/ids.rs` |
| C3 | Merkle con etiqueta y sin duplicar el último nodo | `quantic-crypto/src/hash.rs` |
| C4 | `bits` = ASERT (aserti3-2d, 120 s) en dos fases. Hasta el bloque H = `asert_launch_height` (2 160): ancla = `asert_anchor_bits` de la red (mainnet `0x1a0099b9`) o los `bits` del génesis, con su "padre" 120 s antes del génesis, y vida media 1 h. Después: ancla = bloque H (sus `bits`; padre = bloque H − 1) y vida media 12 h. Regtest sin ajuste ([`dificultad-inicial.md`](dificultad-inicial.md)) | `quantic-consensus/src/pow.rs` (`next_bits`, `AsertAnchor`) |
| C5 | PoW: SHA-256d(encabezado) ≤ objetivo, o AuxPoW válido. La AuxPoW tiene topes propios, porque no cuenta en el tamaño del bloque (C8): coinbase de Bitcoin ≤ 100 000 B y rama de Merkle ≤ 32 niveles, 101 110 B en total como mucho | `quantic-consensus/src/validation.rs`, `auxpow.rs` |
| C6 | AuxPoW: etiqueta `QNTCBLK:` + id exactamente una vez en la coinbase de BTC | `auxpow.rs` |
| C7 | Tiempo > mediana de 11 anteriores (si no, inválido) y ≤ reloj + 2 min en los bloques 1 a `asert_launch_height` (2 160) y + 10 min después (si no, `TimeTooNew`: se reintenta, no es inválido; [`dificultad-inicial.md`](dificultad-inicial.md)) | `validation.rs` (`max_future_secs`) |
| C8 | Tamaño ≤ clamp(1,25 · mediana 720, 4 MB, 8 MB); penalización cuadrática sobre la mediana. El límite y la penalización miden el **costo** del bloque (C23); la mediana, los bytes. «Bytes del bloque» es siempre **sin la AuxPoW** (`block_bytes`): no entra en el id, y dos nodos pueden tener dos distintas | `blocksize.rs` |
| C9 | Coinbase: primera y única; `lock_time` = altura; **testigo vacío** (`CoinbaseWitness`; la raíz de testigos no lo cubre; el génesis, que está fijado por su id, queda fuera); madurez 100 bloques | `validation.rs` |
| C10 | Por bloque (L2-4): Σ tarifa ≥ base · Σ vsize sobre las tx no coinbase; se quema exactamente base · Σ vsize y el resto son propinas. Ninguna tx puede tener tarifa negativa. Ver [Quema por bloque](#quema-por-bloque-c10). base' = base + Δ, Δ = base·(B − O)/O/8 con divisiones enteras truncadas hacia cero, B = **bytes** del bloque padre (no vbytes), O = límite duro vigente para el bloque hijo / 2 (bytes). Si B > O, Δ ≥ +1; si B < O, Δ ≤ −1; la base nunca baja de 1 quanta/vB. El bloque 1 usa la base mínima. Vectores: `spec/vectors/base_fee.json` (`bloques` y `quema_por_bloque`) | `fees.rs`, `validation.rs`, `quantic-chainstate/src/chain.rs` |
| C11 | Hoja 0x01: Schnorr y ML-DSA-87 válidas con el combinador no separable | `quantic-crypto/src/hybrid.rs`, `quantic-script/src/verify.rs` |
| C12 | Hoja 0x02 (SLH-DSA): solo con la válvula de emergencia activa | `quantic-script/src/verify.rs` |
| C13 | Commit = salida de valor 0 con `commitment` = clave `H("QTC-COMMIT-KEY-v1" ‖ hash_hoja)` y, solo en esas salidas, 48 B más con `C = H("QTC-COMMIT-v1" ‖ txid_reveal ‖ hash_hoja)`; no entra al UTXO. Con la válvula activa (`emergency_from_height`, hoy `None` en todas las redes), cada tx que gasta una hoja con llaves híbridas (`Leaf::needs_commit_reveal()`: la hoja A y la 0x03) exige que el commit pendiente **más antiguo** de su clave (altura, luego posición en el bloque) sea su `C` y tenga ≥ 21 bloques. Lo consume (uno por tx; una segunda tx de la misma hoja en el bloque se rechaza). Hasta 8 pendientes por clave; los siguientes se ignoran. Se deshace con el bloque. Vector: `spec/vectors/commit_reveal.json` | `commit_reveal.rs`, `validation.rs`, `quantic-chainstate/src/lib.rs` |
| C14 | Versiones de hoja: el testigo es `[hoja, prueba, …]` y la hoja se decodifica antes de exigir forma. `0x01` y `0x02` exigen exactamente 3 elementos; `0x03`, los de C22. Una versión desconocida es válida en consenso con cualquier número de elementos (≤ 16; sin prueba, la prueba es vacía) si la hoja está en el compromiso; la política la rechaza. Registro: `docs/qip/0001-registro-de-hojas.md`. Vector: `spec/vectors/leaf_versions.json` | `quantic-script/src/verify.rs` |
| C15 | Checkpoint 5 de 7 (ML-DSA-87 y SLH-DSA-256s) vigente por 262 800 bloques | `checkpoint.rs` |
| C16 | Reorg máx. 20; rama oculta necesita 2× trabajo; si no, modo seguro. Se aplica en cada cambio de rama de `activate_best_chain` | `reorg.rs`, `quantic-chainstate/src/chain.rs` |
| C17 | Subsidio: reducción cada 1 051 200 bloques, cola permanente | `emission.rs` |
| C18 | Génesis: solo regtest está definido; mainnet y testnet se fijan en la ceremonia (SUPUESTO S4). Su coinbase no entra al UTXO | `genesis.rs` |
| C19 | Un bloque inválido y todos sus descendientes quedan inválidos para siempre (salvo por datos que el id no compromete: raíces de Merkle que no coinciden, testigo en la coinbase o AuxPoW inválida; ese cuerpo solo se descarta, y las raíces se miran antes que nada). La AuxPoW se comprueba en cada bloque que llega, aunque su encabezado ya se conozca | `quantic-chainstate/src/chain.rs` |
| C20 | Bloqueo absoluto: toda tx no coinbase del bloque es final (ver "Bloqueos por tiempo"); si no, `NonFinal`. Vector: `spec/vectors/timelocks.json` | `timelock.rs`, `validation.rs` |
| C21 | Bloqueo relativo (BIP-68, todas las versiones de tx): cada entrada cumple su `sequence`; si no, `SequenceLock`. Vector: `spec/vectors/timelocks.json` | `timelock.rs`, `validation.rs`, `quantic-chainstate/src/index.rs` |
| C22 | Hoja 0x03 (política): k-de-n híbrida + `after` + `older` + hashlock, todo con **Y** (ver "Hoja de política"). Vector: `spec/vectors/policy_leaf.json` | `quantic-script/src/leaf.rs`, `quantic-script/src/verify.rs` |
| C23 | Costo por firma: cada tx cuesta `max(bytes, firmas ML-DSA-87 × 7 380)`; el costo del bloque no pasa del límite duro (ver "Costo por firma"). Vector: `spec/vectors/sig_cost.json` | `blocksize.rs`, `validation.rs` |
| C24 | Extensiones de transacción: con `version ≥ 2`, `≤ 8`, `kind ≠ 0` estrictamente creciente, `≤ 4 096` B de datos; con versión 1, ninguna. Van en el txid y en el sighash (etiqueta `QTC-SH-EXT-v1`); las clases desconocidas se ignoran pero pesan completas. Ver [Extensiones](#extensiones-de-transacción-c24). Vectores: `spec/vectors/tx_extensions.json`, `spec/vectors/sighash_ext.json` | `quantic-primitives/src/tx.rs`, `quantic-script/src/sighash.rs`, `validation.rs` |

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

## Uso en capas 2

Cómo se combinan C10, C20–C24 en canales, HTLC, intercambios atómicos y federaciones:
[l2.md](l2.md). Esa capa no agrega reglas de consenso.

## Hoja de política (C22)

Una sola hoja tipada, **sin lenguaje**. Todas sus condiciones se combinan con **Y**; el **O** se
hace con varias hojas en el árbol de la salida.

**Codificación (exacta, canónica).**

```
0x03 ‖ flags:u8 ‖ k:u8 ‖ n:u8 ‖ n × key_hash:48
     ‖ [after:u32 LE]                  si flags & 0x01
     ‖ [older:u32 LE]                  si flags & 0x02
     ‖ [hash_kind:u8 ‖ hash_lock:32]   si flags & 0x04
```

- `key_hash = SHA3-384(len ‖ "QTC-POLICY-KEY-v1" ‖ schnorr_pk ‖ mldsa_pk)` (el `tagged` de
  siempre). La hoja guarda hashes, no llaves: las llaves de quien no firma nunca se publican.
- `1 ≤ k ≤ n ≤ 16` y `k ≤ 12` (el testigo tiene `4 + k` elementos y el tope es 16). Hashes de
  llave sin repetir.
- `older`: solo puede tener a 1 los bits 22 y 0–15 (el 31 tiene que ir a 0).
- `hash_kind`: `0x01` = SHA3-256, `0x02` = SHA-256 simple (para intercambios atómicos con
  Bitcoin).
- Banderas desconocidas, largo que no cuadra, `k`/`n` fuera de rango, llaves repetidas, bits de
  más en `older` o `hash_kind` desconocido: la hoja es **inválida** (`BadWitness`), no
  "desconocida": la versión 0x03 es conocida.

**Testigo (exacto).** `[hoja, prueba, preimagen_o_vacío, selector:u16 LE, firma_1 … firma_k]`.

- `preimagen_o_vacío`: exactamente 32 bytes si hay hashlock; vacía si no.
- `selector`: mapa de bits de los `n` firmantes, exactamente `k` bits a 1 y ninguno ≥ `n`.
- `firma_i`, en orden creciente de índice: `schnorr_pk(32) ‖ mldsa_pk(2592) ‖ σ_schnorr(64) ‖
  σ_mldsa(4627)`. Su `key_hash` tiene que ser el de la posición `i`; la firma se verifica con
  `hybrid::verify` (contexto `QTC-HYB-v1`) sobre el sighash de siempre, que ya incluye el hash de
  la hoja.

**Orden de comprobación (barato primero).** Forma → compromiso → hashes de llave → hashlock →
`after` → `older` → firmas. Errores: `BadWitness`, `CommitmentMismatch`, `BadSignature` (llave o
firma), `BadPreimage`, `LockNotMet`.

**Bloqueos.** Se comprueban contra la propia tx; que el bloqueo se cumpla en la cadena lo
exigen C20 y C21.

- `after` (como CLTV): `lock_time` del mismo tipo que `after` (los dos < 500 000 000 o los dos
  ≥), `lock_time ≥ after` y `sequence` de la entrada ≠ `0xFFFF_FFFF`.
- `older` (como CSV): bit 31 de la `sequence` de la entrada a 0, mismo bit 22 que `older` y
  `sequence & 0xFFFF ≥ older & 0xFFFF`.

**Sighash.** Solo el modo actual (equivale a SIGHASH_ALL). Otros modos entran como versiones de
hoja nuevas.

**Emergencia.** `needs_commit_reveal()` es `true`: con la válvula activa, el gasto exige su
commit igual que la hoja 0x01 (C13).

## Costo por firma (C23)

Ninguna hoja puede meter más firmas ML-DSA-87 por bloque que la 0x01.

- **Firmas de una entrada**, leídas del primer elemento del testigo sin decodificar la hoja:
  `0x01` → 1; `0x03` → su tercer byte (`k`); cualquier otra cosa → 0. Una hoja mal formada da
  un número que no importa: la entrada es inválida de todos modos.
- **Costo de una tx** = `max(bytes, firmas × 7 380)`. 7 380 bytes es la entrada 0x01 más chica
  posible (hoja sola, prueba vacía): `prevout` 52 + `sequence` 4 + número de elementos 1 + hoja
  3 + 2 625 + prueba 1 + firma 3 + 4 691. Por eso una tx de hojas 0x01 y 0x02 cuesta **siempre**
  sus bytes, y la regla no cambia nada para ellas.
- **Costo del bloque** = bytes del bloque + Σ (costo de cada tx − sus bytes). Tiene que ser
  ≤ límite duro (C8; si no, `TooLarge`), y la penalización cuadrática se calcula sobre el costo.
- La mediana de 720 bloques (C8) y la tarifa base (C10) siguen midiendo **bytes**.
- **Mempool (política, igual regla):** la plantilla de bloque suma el costo de cada tx, no sus
  bytes.

Medido (`crates/quantic-testkit/tests/peor_bloque.rs`): el peor bloque de 8 MB con hojas 0x01
verifica 1 083 firmas. Sin esta regla, uno con entradas 0x03 12-de-12 y el hueco final lleno de
0x01 verificaba 1 085; con la regla, como mucho 1 083.

## Quema por bloque (C10)

Desde L2-4 la tarifa base se cobra al **bloque**, no a cada tx. Sirve para confirmar tx firmadas
de antemano (cierres de canal, compromisos) aunque la base haya subido desde que se firmaron:
un hijo paga lo que le falta al padre.

- Para cada tx no coinbase, `tarifa = Σ entradas − Σ salidas`. Si es negativa, el bloque es
  inválido (`BadAmounts`), aunque el total alcance.
- `quemado = base · Σ vsize` (exacto) y `propinas = Σ tarifa − quemado`. Si `Σ tarifa` no
  alcanza, o si algún producto o suma desborda `u64`, el bloque es inválido (`FeeBelowBase`).
- La coinbase puede cobrar como mucho `subsidio penalizado + propinas`.
- **Mismo resultado de antes** cuando cada tx paga su base: `quemado` y `propinas` son las sumas
  tx por tx (prueba de propiedad en `fees.rs` y `tests/quema_por_bloque.rs`).
- **Por qué no baja ninguna defensa:** lo quemado por bloque sigue siendo `base · Σ vsize`, el
  mismo número de antes. Llenar un bloque cuesta lo mismo, y el minero que mete una tx en cero la
  paga de sus propinas. Es una regla más laxa que la anterior (un bloque viejo sigue siendo
  válido; uno nuevo puede no serlo para un nodo viejo), así que es un hard fork; no hay red
  lanzada.
- **Mempool (política):** una tx suelta sigue pagando su base (`LowFee`). Por debajo de la base
  solo entra un padre en un paquete 1+1 (patrón TRUC/v3): padre ≤ 10 000 vbytes y sin padres sin
  confirmar; un solo hijo, que paga su base y lo que le falta al padre, deja propina ≥ la mínima
  sobre los dos, no tiene otros padres sin confirmar ni hijos propios. La plantilla toma padre e
  hijo juntos o ninguno. Si sale el hijo, sale el padre; un reemplazo del hijo que lo sigue
  pagando lo conserva.

## Extensiones de transacción (C24)

Formato y registro de clases: [QIP-0002](qip/0002-extensiones.md).

- **Codificación:** con `version ≥ 2`, después de `lock_time` y antes de los testigos, va
  `varint n` y luego, por extensión, `kind u16 LE ‖ varint len ‖ data`. Con versión 1 no se
  escribe nada: la codificación, el txid y el sighash de siempre.
- **Topes:** `n ≤ 8`, `kind ≠ 0` y estrictamente creciente, `Σ len ≤ 4 096`. El decodificador
  los exige (`DecodeError`). El consenso los vuelve a mirar en `check_tx_basic`
  (`BadExtensions`) para las tx armadas en memoria, incluida una tx de versión 1 con
  extensiones (su codificación las perdería).
- **Peso:** van en los bytes base. Cuentan completas en vsize, en el tamaño del bloque y en
  su costo (C8/C23), sin descuento.
- **Firma:** con `version ≥ 2`, el sighash usa su propia etiqueta, `QTC-SH-EXT-v1`, sobre los
  mismos campos más la codificación de las extensiones (`n ‖ (kind ‖ len ‖ datos)*`). Con
  versión 1 sigue siendo `QTC-SIGHASH-v1`, sin cambios. Los dominios separados hacen que una
  firma de versión 1 nunca valga en una tx de versión ≥ 2, ni al revés. Vectores:
  `spec/vectors/sighash_ext.json`.
- **Semántica:** hoy ninguna clase tiene reglas de consenso; todas se ignoran. `0x0001` queda
  reservada para activos nativos (borrador, no activo); `0x0002` es el compromiso L2
  ([QIP-0003](qip/0003-compromiso-l2.md)), solo de política.
- **Mempool (política):** estándar solo versión 1 sin extensiones, o versión 2 con **una**
  extensión `0x0002` de exactamente 32 B (QIP-0003, sin descuento). Todo lo demás →
  `NonStandard`: no se retransmite ni va a plantillas.

## Etiquetas de dominio

Todas tienen el formato `QTC-<NOMBRE>-v1` y ninguna se repite. Están registradas en
`quantic_crypto::hash::tags::ALL`. Dos pruebas lo comprueban:
`tags_tienen_formato_y_no_se_repiten` y `quantic-testkit/tests/etiquetas.rs`. Esta última
recorre todo el código y falla si aparece una etiqueta fuera del registro o con otro formato,
o si a esta tabla le falta una fila.

**Cambiar una etiqueta de consenso es un hard fork.** Esta unificación se hizo antes del
génesis.

Un hash etiquetado es `SHA3-384(largo de la etiqueta en 1 byte ‖ etiqueta ‖ datos)`. Los
contextos de firma (`ctx` de ML-DSA y SLH-DSA) y las derivaciones KMAC/SHA3-256 usan la
etiqueta tal cual. La etiqueta de la cartera es una etiqueta de ruta SLIP-0021: sus bytes ASCII
son el primer nivel de la ruta.

| Etiqueta | Uso | Consenso | Antes |
|---|---|---|---|
| `QTC-TXID-v1` | txid: tx sin testigos (C2) | sí | `Quantic/txid` |
| `QTC-WTXID-v1` | wtxid: tx con testigos (C2) | sí | `Quantic/wtxid` |
| `QTC-BLOCK-v1` | id de bloque: encabezado | sí | `Quantic/block` |
| `QTC-MERKLE-v1` | nodo interno del árbol Merkle de tx (C3) | sí | `Quantic/merkle` |
| `QTC-LEAF-v1` | hash de una hoja de gasto | sí | `Quantic/leaf` |
| `QTC-BRANCH-v1` | nodo interno del árbol de hojas | sí | `Quantic/branch` |
| `QTC-SIGHASH-v1` | mensaje firmado por una entrada de una tx versión 1 | sí | `Quantic/sighash` |
| `QTC-SH-EXT-v1` | mensaje firmado por una entrada de una tx versión ≥ 2, con extensiones (C24) | sí | (nueva en L2-5) |
| `QTC-SH-PREVOUTS-v1` | parte del sighash: outpoints de las entradas | sí | `Quantic/sh-prevouts` |
| `QTC-SH-SEQUENCES-v1` | parte del sighash: `sequence` de las entradas | sí | `Quantic/sh-sequences` |
| `QTC-SH-SPENT-v1` | parte del sighash: salidas gastadas | sí | `Quantic/sh-spent` |
| `QTC-SH-OUTPUTS-v1` | parte del sighash: salidas de la tx | sí | `Quantic/sh-outputs` |
| `QTC-HYB-MSG-v1` | resumen `d` que firma la firma híbrida (pk Schnorr, pk ML-DSA, mensaje) | sí | `Quantic/hybrid-v1` |
| `QTC-HYB-v1` | contexto ML-DSA-87 de la firma híbrida | sí | sin cambio |
| `QTC-REC-v1` | contexto SLH-DSA de la hoja de recuperación 0x02 | sí | sin cambio |
| `QTC-POLICY-KEY-v1` | hash de una llave híbrida en la hoja de política 0x03 (C22) | sí | sin cambio |
| `QTC-COMMIT-v1` | `C` de commit-reveal (C13) | sí | `Quantic/commit` |
| `QTC-COMMIT-KEY-v1` | clave de commit-reveal (C13) | sí | `Quantic/commit-key` |
| `QTC-GENESIS-v1` | compromiso de la coinbase del génesis | sí | `Quantic/genesis` |
| `QTC-CKP-MSG-v1` | mensaje que firman los custodios de checkpoints | sí | `Quantic/checkpoint` |
| `QTC-CKP-v1` | contexto de las firmas de los custodios | sí | sin cambio |
| `QTC-KEM-v1` | secreto compartido híbrido ML-KEM-1024 + X25519 | no (P2P) | sin cambio |
| `QTC-P2P-v1` | derivación de llaves del transporte cifrado | no (P2P) | sin cambio |
| `QTC-P2P-REKEY-v1` | renovación de la llave del transporte | no (P2P) | `QTC-P2P-rekey` |
| `QTC-CMPCT-v1` | ids cortos de los bloques compactos | no (P2P) | sin cambio |
| `QTC-PRESYNC-v1` | muestreo de encabezados en la presincronización | no (nodo) | `Quantic/presync` |
| `QTC-WALLET-v1` | etiqueta de aplicación SLIP-0021: primer nivel de toda ruta de la cartera (`docs/cartera.md`) | no (cartera) | reemplaza a las tres etiquetas de la derivación KMAC256 propia, retirada |
| `QTC-PSBT-v1` | prefijo del formato QPSBT, la tx sin firmar para firmar fuera de línea (`docs/rpc.md`); no es una etiqueta de hash | no (cartera) | nueva |
| `QTC-L2-BATCH-v1` | raíz de 32 B de un lote L2 (SHA3-256 del encabezado, [diseño](l2/diseno-encabezado-lote.md)); para la cadena base son bytes opacos | no (L2) | nueva |

`QNTCBLK:` no es una etiqueta de hash: es el marcador AuxPoW que va una vez en la coinbase de
Bitcoin (S3, C6), y no cambia.

