# Autorrevisión interna

Revisión propia de las crates en alcance ([`audit-scope.md`](../audit-scope.md) § 1.1) antes de la
auditoría externa. No la reemplaza.

- **Fecha:** 21-dic-2026.
- **Commit:** `f981087` (`main`). Los números de línea son de ese commit.
- **Entorno:** Linux x86_64, rustc 1.97.0, `Cargo.lock` sin cambios.
- **Qué prueba cada regla:** [`lista-verificacion.md`](lista-verificacion.md).

## 1. Hallazgos

| Hallazgo | Severidad propuesta | Dónde |
|---|---|---|
| Un cuerpo de bloque alterado con el mismo id invalidaba el bloque honesto o hacía divergir a dos nodos. Reproducido en regtest. **Corregido después de esta revisión** (C5, C8, C9, C19) | crítica | aviso `GHSA-xp3w-9qq2-x3hf`; pruebas en `cuerpo_ajeno.rs` |
| `undo_block` toma por vacío un registro de deshacer que falta, y deja mal el UTXO sin avisar. Solo con la base local dañada | media | [#107](https://github.com/andres31416YT/quantic/issues/107) |
| Carrera en la prueba `carga_red`: cuenta las conexiones antes de que el nodo suelte al atacante | baja (solo la prueba) | [#109](https://github.com/andres31416YT/quantic/issues/109) |
| Dos checkpoints válidos y distintos para la misma altura: el segundo reemplaza al primero sin aviso (`insert_checkpoint`), y `contradicts_checkpoint` no lo llama nadie. Exige que 5 de 7 custodios firmen dos veces | informativa | para el equipo auditor (C15) |
| 26 huecos en las pruebas. Los 16 de prioridad alta ya tienen prueba | — | [lista de verificación](lista-verificacion.md#huecos-antes-de-la-auditoría) |

## 2. Dependencias

`cargo deny check` (0.22.3): `advisories ok, bans ok, licenses ok, sources ok`. `deny.toml` no ignora
ningún aviso.

`cargo tree -d` sobre las cinco crates en alcance, con `dual-verify` y sin dependencias de
desarrollo: la única crate en dos versiones es `syn` (2.0.119 y 3.0.10). La usan las macros al
compilar y no llega al binario. **No hay ninguna crate criptográfica duplicada.** En el workspace
entero también se repiten `getrandom` (0.2.17 y 0.4.3), `lock_api`, `parking_lot` y
`parking_lot_core`, más `redox_syscall` y `windows-sys` según `cargo deny`.

## 3. Determinismo

- `cargo test -p quantic-testkit --test vectores`: 15 de 15.
- `bash scripts/verificar-generadores.sh`: los 12 generadores Python reproducen sus vectores **byte a
  byte**.
- Vectores sin generador que los reproduzca: `sig_cost.json`, los 20 bloques de `base_fee.json` y las
  firmas de `sighash_ext.json` (`audit-scope.md` § 2.3).

## 4. Cobertura

Con `cargo llvm-cov` 0.9.4 sobre las pruebas de las cinco crates y de `quantic-testkit`, con
`dual-verify`. No cuenta el código de pruebas. Las pruebas de `quantic-node`, `quantic-mempool` y
`quantic-ckp` no están incluidas, así que la cobertura real es algo mayor. El CI no exige ningún mínimo.

| Crate | Líneas | % | Funciones |
|---|---|---|---|
| `quantic-script` | 345/347 | 99,4 % | 31/31 |
| `quantic-crypto` | 376/384 | 97,9 % | 58/59 |
| `quantic-consensus` | 950/983 | 96,6 % | 94/97 |
| `quantic-chainstate` | 1777/1895 | 93,8 % | 195/210 |
| `quantic-primitives` | 344/372 | 92,5 % | 56/62 |

Que una línea se ejecute no quiere decir que una prueba la vigile: para eso está la lista de
verificación.

### Funciones de consenso sin cubrir

- `is_active` (`crates/quantic-consensus/src/checkpoint.rs:159`): nadie la llama. La caducidad que se
  aplica está en `conflicts_checkpoint` (hueco H20).
- `contradicts_checkpoint` (`crates/quantic-chainstate/src/chain.rs:1212`): nadie la llama.
- `clear_safe_mode` (`crates/quantic-chainstate/src/chain.rs:460`): salida manual del modo seguro.

El resto de las funciones sin cubrir son conversiones de error, clausuras de mensajes de error, dos
consultas de `ChainState` (`tip_height` y el recorrido del UTXO) y la serialización JSON de los hashes.

### Rechazos de `validation.rs` que ninguna de esas pruebas ejecuta

`BadPow` (175), tx sin entradas o sin salidas (186), `BadCommitOutput` (195), entradas repetidas
(202), bloque sin tx (216), coinbase mal formada (223), tx repetida (241), `NonFinal` al conectar (290,
ya lo exige `check_block`), doble gasto en el bloque (297) y coinbase inmadura (306). El de entradas
repetidas sí lo prueba `quantic-mempool`.

### Por archivo

| Archivo | Líneas | % | Funciones |
|---|---|---|---|
| `crates/quantic-chainstate/src/chain.rs` | 919/979 | 93,9 % | 108/121 |
| `crates/quantic-chainstate/src/index.rs` | 227/232 | 97,8 % | 29/29 |
| `crates/quantic-chainstate/src/indices.rs` | 165/170 | 97,1 % | 12/12 |
| `crates/quantic-chainstate/src/lib.rs` | 435/482 | 90,2 % | 39/41 |
| `crates/quantic-chainstate/src/vigilada.rs` | 31/32 | 96,9 % | 7/7 |
| `crates/quantic-consensus/src/auxpow.rs` | 40/41 | 97,6 % | 3/3 |
| `crates/quantic-consensus/src/blocksize.rs` | 55/55 | 100,0 % | 11/11 |
| `crates/quantic-consensus/src/checkpoint.rs` | 74/79 | 93,7 % | 10/11 |
| `crates/quantic-consensus/src/commit_reveal.rs` | 17/17 | 100,0 % | 4/4 |
| `crates/quantic-consensus/src/emission.rs` | 6/7 | 85,7 % | 1/1 |
| `crates/quantic-consensus/src/fees.rs` | 31/32 | 96,9 % | 5/5 |
| `crates/quantic-consensus/src/genesis.rs` | 88/92 | 95,7 % | 8/8 |
| `crates/quantic-consensus/src/lanzamiento/mod.rs` | 16/17 | 94,1 % | 3/3 |
| `crates/quantic-consensus/src/lanzamiento/verificacion.rs` | 151/154 | 98,1 % | 13/15 |
| `crates/quantic-consensus/src/params.rs` | 116/116 | 100,0 % | 9/9 |
| `crates/quantic-consensus/src/pow.rs` | 118/123 | 95,9 % | 9/9 |
| `crates/quantic-consensus/src/reorg.rs` | 13/13 | 100,0 % | 1/1 |
| `crates/quantic-consensus/src/timelock.rs` | 37/37 | 100,0 % | 4/4 |
| `crates/quantic-consensus/src/validation.rs` | 188/200 | 94,0 % | 13/13 |
| `crates/quantic-crypto/src/hash.rs` | 52/54 | 96,3 % | 9/9 |
| `crates/quantic-crypto/src/hybrid.rs` | 32/32 | 100,0 % | 4/4 |
| `crates/quantic-crypto/src/ids.rs` | 21/21 | 100,0 % | 6/6 |
| `crates/quantic-crypto/src/kdf.rs` | 7/7 | 100,0 % | 1/1 |
| `crates/quantic-crypto/src/kem.rs` | 77/81 | 95,1 % | 7/7 |
| `crates/quantic-crypto/src/mldsa.rs` | 69/70 | 98,6 % | 8/8 |
| `crates/quantic-crypto/src/rng.rs` | 8/8 | 100,0 % | 2/2 |
| `crates/quantic-crypto/src/schnorr.rs` | 22/22 | 100,0 % | 4/4 |
| `crates/quantic-crypto/src/slhdsa.rs` | 55/55 | 100,0 % | 10/10 |
| `crates/quantic-crypto/src/slip21.rs` | 33/34 | 97,1 % | 7/8 |
| `crates/quantic-primitives/src/amount.rs` | 12/12 | 100,0 % | 4/4 |
| `crates/quantic-primitives/src/block.rs` | 51/53 | 96,2 % | 6/6 |
| `crates/quantic-primitives/src/encode.rs` | 117/127 | 92,1 % | 22/23 |
| `crates/quantic-primitives/src/hash.rs` | 6/22 | 27,3 % | 2/7 |
| `crates/quantic-primitives/src/tx.rs` | 158/158 | 100,0 % | 22/22 |
| `crates/quantic-script/src/leaf.rs` | 168/168 | 100,0 % | 20/20 |
| `crates/quantic-script/src/sighash.rs` | 44/44 | 100,0 % | 1/1 |
| `crates/quantic-script/src/verify.rs` | 133/135 | 98,5 % | 10/10 |

## 5. Pánicos posibles

En producción se compila con `panic = "abort"`: un pánico alcanzable a distancia apaga el nodo. Se
buscó con clippy en modo estricto (`unwrap_used`, `expect_used`, `indexing_slicing`,
`arithmetic_side_effects`, `cast_possible_truncation`, `cast_sign_loss`, `cast_possible_wrap`, `panic`,
`unreachable`) y se revisó a mano cada resultado.

**Resultado:** ningún `unwrap` ni `expect` en código de producción y ningún hallazgo a corregir. Los
avisos son todos seguros, por esta razón:

| Dónde | Qué | Por qué es seguro |
|---|---|---|
| `crates/quantic-chainstate/src/chain.rs` 223 | `[..n]` | `n` es el mínimo entre el largo y 4 |
| `crates/quantic-chainstate/src/chain.rs` 393, 407, 818, 885, 1122, 1162 | altura + 1 | alturas `u64` de bloques con prueba de trabajo |
| `crates/quantic-chainstate/src/chain.rs` 402, 736, 799, 1160, 1168 | contadores | cuentan elementos que ya están en memoria |
| `crates/quantic-chainstate/src/chain.rs` 780 | `h - 1` | solo con `h > 0`: es la altura del ancla de C4 |
| `crates/quantic-chainstate/src/chain.rs` 1126–1132, 1293 | restas de trabajo y altura | contra un ancestro, que nunca tiene más |
| `crates/quantic-chainstate/src/chain.rs` 1379 | mediana + 1 | hora de bloques ya aceptados. Solo al minar |
| `crates/quantic-chainstate/src/index.rs` 139, 200, 215, 233, 235, 286, 325 | alturas y secuencia | `u64`, con la altura 0 tratada aparte |
| `crates/quantic-chainstate/src/index.rs` 305 | `len - chain.len()` | el recorrido baja de una altura en una y no pasa de `len` |
| `crates/quantic-chainstate/src/lib.rs` 419, 427, 428, 513, 514, 544; `crates/quantic-consensus/src/validation.rs` 365 | índice `as u32` | en un bloque de ≤ 8 MB no caben 2³² tx ni salidas |
| `crates/quantic-chainstate/src/lib.rs` 512, 561, 569, 630 | altura + 1 y capacidad | como arriba; la lista de commits tiene como mucho 8 |
| `crates/quantic-consensus/src/auxpow.rs` 37, 38, 54, 57 | posiciones | acotadas por la coinbase (≤ 100 000 B) y leídas con `get` |
| `crates/quantic-consensus/src/blocksize.rs` 91–94 | penalización | `size > free` ya comprobado; `u128`; el resultado se limita al subsidio |
| `crates/quantic-consensus/src/fees.rs` 32, 41, 42 | tarifa base | `i128` con una base `u64` y tamaños ≤ 8 MB, y `clamp` antes de convertir. El objetivo nunca es 0 |
| `crates/quantic-consensus/src/validation.rs` 397 | subsidio − penalizado | el penalizado nunca es mayor |
| `crates/quantic-consensus/src/pow.rs` 14–34 | `bits` ↔ objetivo | desplazamientos comprobados; un exceso da `None` |
| `crates/quantic-consensus/src/pow.rs` 54 | trabajo | `target + 1` no da la vuelta: el objetivo máximo es 2²⁵⁵ |
| `crates/quantic-consensus/src/pow.rs` 69–89, 140, 163–193 | ASERT | la hora de un bloque aceptado está entre la mediana y el reloj + 600 s, muy lejos del límite de `i64` × 65 536. Se mira `bit_len` antes de desplazar |
| `crates/quantic-consensus/src/genesis.rs` 81, 85, 187–198; `crates/quantic-consensus/src/lanzamiento/mod.rs` 45, 46 | `panic!` a propósito | datos compilados, no entradas: el nodo no arranca con un génesis o un custodio mal puesto |
| `crates/quantic-consensus/src/lanzamiento/verificacion.rs` 79–89, 157, 242 | restas y tramos | cada resta va detrás de su comparación; `[i + 1..]` con `i` del propio recorrido |
| `crates/quantic-crypto/src/hash.rs` 33 | largo de la etiqueta | limitado a 255; las etiquetas son constantes |
| `crates/quantic-crypto/src/slip21.rs` 28, 44, 58 | `unreachable!` | HMAC acepta cualquier largo y los tamaños son fijos. Fuera de alcance |
| `crates/quantic-primitives/src/encode.rs` 139–146 | `as u8`, `u16`, `u32` | cada rama del `match` ya limita el valor |
| `crates/quantic-primitives/src/tx.rs` 212 | vsize | largos de datos en memoria |
| `crates/quantic-script/src/leaf.rs` 80, 223, 255 | largos de hoja | como mucho 15 llaves |

La suma de las salidas de la coinbase (`validation.rs`, `.sum::<u64>()`) no la marca clippy: no
desborda porque `check_block` ya la limitó a `MAX_MONEY`. Quien llame a `connect_block` sin
`check_block` pierde esa garantía.

Además, `overflow-checks` está encendido en producción: un desborde no previsto apagaría el nodo en
lugar de corromper el estado.

## 6. `unsafe`

Las cinco crates en alcance declaran `#![forbid(unsafe_code)]` y no usan ninguno. En sus dependencias
criptográficas, `cargo geiger` 0.14.0 sobre `quantic-crypto` con `dual-verify` cuenta estas expresiones
`unsafe` (usadas por la compilación / total de la crate):

| Dependencia | Expresiones | Para qué se usa |
|---|---|---|
| `poly1305` 0.9.1 | 968/971 | transporte P2P (fuera de alcance) |
| `libcrux-ml-dsa` 0.0.12 | 693/693 | segunda ML-DSA (`dual-verify`) |
| `chacha20` 0.10.2 | 595/1391 | transporte P2P (fuera de alcance) |
| `curve25519-dalek` 5.1.0 | 151/802 | X25519 del transporte |
| `hybrid-array` 0.4.15 | 129/129 | arreglos de tamaño fijo de RustCrypto |
| `libcrux-intrinsics` 0.0.10 | 129/238 | instrucciones SIMD de libcrux |
| `getrandom` 0.4.3 | 64/249 | azar del sistema |
| `crypto-bigint` 0.7.11 | 52/58 | aritmética de `k256` (Schnorr) |
| `zeroize` 1.9.2 | 39/51 | borrado de secretos |
| `sha2` 0.11.3 | 20/61 | SHA-256 y SHA-512 |
| `sponge-cursor` 0.1.0 | 17/17 | esponja de SHA-3 |
| `tiny-keccak` 2.0.2 | 13/13 | Keccak |
| `subtle` 2.6.1 | 8/8 | comparaciones en tiempo constante |
| `keccak` 0.2.2 | 2/241 | SHA-3 |
| `ml-dsa` 0.1.2, `ml-kem` 0.3.4, `slh-dsa` 0.2.0, `k256` 0.14.0, `sha3` 0.12.0, `x25519-dalek` 3.0.0 | 0 | |

Es un conteo, no una revisión. `cargo geiger` terminó con código 1 por 49 avisos de archivos sin
recorrer: documentación, y el código que generan al compilar `crunchy`, `serde` y `thiserror`. Las cifras
son orientativas. **Revisar ese
`unsafe` queda para el equipo auditor**, sobre todo `libcrux-ml-dsa` y sus instrucciones SIMD, que
deciden si un bloque es válido.
