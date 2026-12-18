# QIP-0002: Extensiones de transacción

- Autor: equipo de Quantic
- Tipo: consenso (registro de clases; el formato entra con L2-5, C24)
- Estado: vigente (formato); clase activa: `0x0002` (solo política, [QIP-0003](0003-compromiso-l2.md))

## Motivación

Las hojas tipadas (QIP-0001) extienden **cómo se gasta** una salida. Algunas capacidades
necesitan datos de la transacción entera que no son ni entradas ni salidas: activos nativos,
anclas de cadenas laterales o compromisos de protocolos L2. Sin un lugar previsto, cada una
pediría un hard fork del formato de transacción. Con L2-5, el formato ya lo tiene, y una clase
nueva entra por **soft fork**: se le dan reglas a una clase que hoy se ignora.

## Especificación

- Una transacción de `version ≥ 2` lleva, después de `lock_time` y antes de los testigos:
  `varint n` y `n` extensiones `kind: u16 LE ‖ varint len ‖ data`.
- Topes (C24, en el decodificador y en el consenso): `n ≤ 8`, `kind ≠ 0` y estrictamente
  creciente, `Σ len ≤ 4 096` bytes. Una tx de versión 1 no tiene extensiones. Su codificación,
  su txid y su sighash no cambian.
- Las extensiones van en el **txid** y en la **firma**. Con `version ≥ 2`, el sighash usa la
  etiqueta `QTC-SH-EXT-v1` (versión 1: `QTC-SIGHASH-v1`, sin cambios) y termina con la misma
  codificación de las extensiones. Nadie puede cambiarlas sin invalidar las firmas, y una
  firma de un dominio nunca vale en el otro.
- Una clase **desconocida se ignora** en consenso, pero pesa **completa** en vsize y en el
  tamaño del bloque: sin el descuento de 1/4 del testigo. Así, guardar datos en una extensión
  nunca es más barato que en una salida.
- **Política:** una tx de `version ≥ 2` o con extensiones no se retransmite ni va a
  plantillas. Para que una clase se retransmita hace falta un QIP que la active. Hoy la única
  forma activa es la de [QIP-0003](0003-compromiso-l2.md): versión 2 con una sola extensión
  `0x0002` de exactamente 32 B.

## Registro de clases

| `kind` | Nombre | Estado | QIP |
|---|---|---|---|
| `0x0000` | — | inválida (nunca se asigna) | — |
| `0x0001` | activos nativos | **borrador, no activo** | [esbozo abajo](#esbozo-activos-nativos-kind-0x0001) |
| `0x0002` | compromiso L2: exactamente 32 B, el hash del encabezado de un lote de una L2 | **activa en política** (regtest, testnet y mainnet desde el génesis); el consenso la ignora | [QIP-0003](0003-compromiso-l2.md) |
| `0x0003`–`0xFFFF` | libres | — | — |

Una clase se asigna aquí, sin repetirse, antes de activarse. **Una clase asignada no cambia de
formato:** si la L2 necesita otro (otro largo, varios compromisos, datos extra), `0x0002` no se
modifica y se registra una clase nueva (por ejemplo `0x0003`) con su propio QIP.

## ¿Baja la seguridad?

No:
- La versión 1 queda igual byte a byte (`spec/vectors/hashes.json` no cambia).
- Lo nuevo pesa completo, tiene topes duros y está firmado.
- Al lanzamiento solo se retransmite la forma mínima de QIP-0003 (36 vB, sin descuento).
- El único costo es que un minero puede meter hasta 4 096 B por tx de datos que el consenso
  ignora. Los paga a tarifa completa y entran en el límite de bytes y de costo del bloque,
  igual que cualquier otro byte.

## Activación

El formato es consenso desde L2-5, antes del génesis: no hay activación. Cada clase define la
suya (bits de versión, altura y umbral) en su propio QIP.

## Vectores de prueba

- `spec/vectors/tx_extensions.json`: 16 casos de codificación, txid, wtxid y vsize, de
  `spec/vectors/generadores/tx_extensions.py`.
- `spec/vectors/sighash_ext.json`: 5 sighash de `spec/vectors/generadores/sighash_ext.py` y 7
  casos con firmas reales que muestran que una firma v1 no vale como v2 ni al revés.

## Implementación de referencia

`quantic_primitives::tx::{Extension, Transaction::extensions_well_formed}`,
`quantic_script::sighash`, `quantic_consensus::validation::check_tx_basic`.

---

## Esbozo: activos nativos (kind 0x0001)

> **Borrador, no activo.** Una página para fijar la idea, no una especificación. Hoy esta
> clase se ignora en consenso.

**Idea.** Tokens con conservación verificada por consenso, sin contratos. El QTIC sigue pagando
las tarifas, y cada salida sigue llevando QTIC (≥ el mínimo) además del token.

**Datos de la extensión.**
- Una lista `(asset_id: Hash48, [(vout: u32, amount: u64)])` que asigna cantidades a salidas.
- `asset_id = tagged("QTC-ASSET-v1", outpoint de emisión)`. Esa etiqueta todavía **no existe**:
  se aprobaría con este QIP.

**Reglas (si se activa).**
1. Para cada `asset_id`: Σ entradas ≥ Σ salidas. Lo que falta se quema; nunca se crea, salvo
   en la emisión.
2. Emisión: la tx que gasta el outpoint fijado por `asset_id` puede crear una cantidad
   arbitraria, una sola vez. La reemisión exige una hoja de autoridad del emisor.
3. Las cantidades de token de cada moneda se guardan en el UTXO junto a ella. Un nodo que no
   conoce la clase las ignora (soft fork). Un nodo que sí la conoce rechaza las tx que crean
   token de la nada.
4. Gastar una salida con token desde un nodo viejo sin la extensión quema el token (regla 1):
   las carteras no deben hacerlo.

**Preguntas abiertas.**
- Tamaño del registro de UTXO y su efecto en la sincronización.
- Cómo verían las cadenas laterales (federación 11-de-15) un activo.
- Cómo encajarían los activos en los canales L2 (HTLC con token).
- Si conviene un tope de activos distintos por tx, para limitar la validación.
