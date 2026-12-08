# QIP-0001: Registro de versiones de hoja

- Autor: equipo de Quantic
- Tipo: consenso (registro; no activa reglas)
- Estado: vigente

## Motivación

Quantic no tiene lenguaje de contratos: cada salida compromete un árbol Merkle de **hojas
tipadas y versionadas** (`quantic-script`). Las capacidades nuevas (multifirma, covenants,
firmas nuevas) entran como versiones de hoja nuevas, por **soft fork**. Para que eso funcione:

1. una versión desconocida tiene que ser válida en consenso con **cualquier** testigo (desde el
   PR L2-2; antes se exigían exactamente 3 elementos, y una versión con otro testigo habría
   sido un hard fork);
2. las versiones se asignan aquí, sin repetirse.

## Especificación

El testigo de una entrada es `[hoja, prueba, …]`: el primer elemento es la hoja codificada
(`versión ‖ datos`) y el segundo, la prueba Merkle (hashes hermanos de 48 bytes; vacía si falta).
La hoja se decodifica **antes** de exigir una forma.

| Versión | Nombre | Testigo | Estado |
| --- | --- | --- | --- |
| `0x00` | Reservada | — | No se asigna nunca. Hoy es "desconocida": válida en consenso, no estándar |
| `0x01` | Híbrida: Schnorr + ML-DSA-87 (C11) | exactamente `[hoja, prueba, σ_schnorr ‖ σ_mldsa]` | Activa |
| `0x02` | Recuperación SLH-DSA (C12) | exactamente `[hoja, prueba, σ_slh]` | Activa solo con la válvula de emergencia |
| `0x03` | Política: multifirma híbrida k-de-n + bloqueos + hashlock | `[hoja, prueba, preimagen_o_vacío, selector, firma_1 … firma_k]` | Asignada al PR L2-3 |
| `0x04`–`0xFE` | Libres | Los define su QIP | Se asignan por QIP, en orden |
| `0xFF` | Versión extendida | El siguiente byte de la hoja es la versión real | Reservada para cuando se acaben las de un byte |

**Versión desconocida (hoy `0x00`, `0x04`–`0xFF`).**
- En consenso es válida con cualquier número de elementos de testigo, siempre que la hoja esté
  en el compromiso de la salida.
- Los topes **no cambian**: `MAX_WITNESS_ITEMS` = 16 y `MAX_WITNESS_ITEM_BYTES` = 32 KiB, que
  aplica la decodificación; `verify_input` repite el tope de 16 por si el testigo se armó en
  memoria.
- La prueba Merkle sigue limitada a 8 niveles.
- En política (mempool y retransmisión) se rechaza con `NonStandardLeaf`, sin castigar al par.
- Una salida así es gastable por cualquiera que conozca la hoja **hasta** que un soft fork le dé
  reglas. Nadie debe recibir fondos en una versión que no esté activa.

**Lo que tiene que definir cada QIP que asigne una versión:**
1. la codificación exacta y canónica de la hoja (largos fijos, sin bytes sobrantes);
2. el testigo exacto (número y largo de cada elemento);
3. el sighash: hoy solo existe el modo "todo" (`sighash.rs`), que ya incluye el hash de la hoja.
   Un modo nuevo (ANYONECANPAY, ANYPREVOUT…) solo entra con una versión de hoja nueva;
4. el costo de verificación por byte de testigo, comparado con la hoja `0x01`, para que el
   presupuesto de firmas por bloque no crezca;
5. si la hoja publica llaves híbridas al gastarse: entonces `Leaf::needs_commit_reveal()` tiene
   que devolver `true` para ella, y queda sujeta al commit-reveal bajo la válvula de emergencia
   (C13) igual que la `0x01`;
6. vectores en `spec/vectors/` y un objetivo de fuzzing para su decodificador.

## ¿Baja la seguridad?

No. Las hojas `0x01` y `0x02` quedan idénticas (misma forma, mismos largos, mismas firmas). Lo
único que cambia es el espacio reservado para soft forks: una versión desconocida ya era válida
en consenso con 3 elementos; ahora lo es con cualquier forma. El commit-reveal se decide con
`Leaf::needs_commit_reveal()` en lugar de nombrar la `0x01`, para que ninguna hoja nueva con
llaves híbridas se lo salte.

## Activación

No activa reglas: es un registro. Cada versión nueva se activa con su propio QIP.

## Vectores de prueba

`spec/vectors/leaf_versions.json`: formas válidas e inválidas de hojas desconocidas y conocidas,
con el resultado en consenso y en política.

## Implementación de referencia

`crates/quantic-script/src/verify.rs` (`verify_input`), `crates/quantic-script/src/leaf.rs`
(`Leaf::needs_commit_reveal`), `crates/quantic-consensus/src/validation.rs` (commit-reveal).
