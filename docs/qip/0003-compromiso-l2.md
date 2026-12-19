# QIP-0003: compromiso L2 (clase de extensión 0x0002)

- Autor: equipo de Quantic
- Tipo: política (mempool y retransmisión). **No cambia el consenso.**
- Estado: vigente en regtest, testnet y mainnet desde el génesis
- Requiere: [QIP-0002](0002-extensiones.md) (formato de extensiones, C24)

## Motivación

Una L2 (rollup, cadena lateral, canal agregado) necesita anclar cada lote en la cadena base:
publicar el hash de su encabezado para que cualquiera pueda probar después que ese lote existía
en ese momento y en ese orden. Hoy eso solo se puede hacer escondiendo el hash en una salida (un
compromiso falso que nadie puede gastar), lo que ensucia el conjunto de UTXO para siempre.

La ranura de extensiones (QIP-0002) es el lugar previsto: va en el txid y en la firma, pesa
completa y no entra en el conjunto de UTXO. Pero ninguna clase se retransmite. Este QIP activa
**una sola forma**, la mínima que necesita una L2, y solo en política.

## Especificación

- Clase `kind = 0x0002`, nombre **«compromiso L2»**.
- Datos: **exactamente 32 bytes**, el hash del encabezado de un lote de la L2. Cómo se calcula
  ese hash lo define la L2; la cadena base no lo interpreta ni lo valida. El diseño de
  referencia es [`docs/l2/diseno-encabezado-lote.md`](../l2/diseno-encabezado-lote.md), con
  vectores en `spec/vectors/lote_l2.json`.
- **Forma estándar** (`quantic_mempool::forma_estandar`). La mempool acepta, retransmite y
  pone en plantillas una tx de versión 2 solo si trae **una única** extensión, de clase
  `0x0002` y de exactamente 32 B. Todo lo demás sigue siendo `NonStandard`, como antes:
  - versión 2 sin extensiones, con otra clase, con 31, 33 o 0 B, o con dos o más extensiones;
  - versión 0, o versión 3 o mayor, con lo que sea;
  - versión 1 con extensiones (ya es inválida en consenso).
- **Sin descuento.** La extensión pesa completa en vsize y en el costo del bloque (C24): 36 vB
  (1 B de cantidad, 2 B de clase, 1 B de largo y 32 B de datos) que pagan la base y la propina
  como cualquier otro byte. Publicar una raíz nunca es más barato que una salida.
- **Firmada.** Con versión 2, el sighash es `QTC-SH-EXT-v1` y cubre las extensiones: cambiar un
  solo byte de la raíz invalida todas las firmas (prueba `compromiso_l2_esta_firmado`).
- Igual en las tres redes. No hay parámetro por red: la regla vive en la mempool, no en
  `ChainParams`.

### Si la L2 necesita otro formato

La clase `0x0002` **no se modifica nunca**: ni otro largo, ni varios compromisos, ni datos
extra. Si una L2 necesita otra cosa (por ejemplo 48 B, o un hash más un número de lote), se
registra **una clase nueva** (por ejemplo `0x0003`) con su propio QIP. Así una tx que hoy es
estándar lo sigue siendo, y un nodo viejo nunca malinterpreta un formato nuevo.

## ¿Baja la seguridad?

No:

- **Consenso intacto.** El consenso ya aceptaba estas tx (QIP-0002: una clase desconocida se
  ignora). Ninguna regla de bloque cambia, ni la forma, ni los topes, ni las firmas, ni las
  tarifas mínimas. `extension_desconocida_valida_en_consenso_pero_no_estandar` sigue igual.
- **Política más estrecha que el consenso.** Solo se abre una forma de 36 vB. El resto de la
  ranura (hasta 8 extensiones y 4 096 B) sigue sin retransmitirse.
- **Sin descuento** de tarifa (C24 se mantiene). Un compromiso cuesta lo mismo que 36 B de
  cualquier otra cosa.
- **Firmado.** Nadie puede cambiar la raíz en tránsito.
- **Firmante fuera de línea.** `quantic-cli firmar` no muestra extensiones, así que ahora se
  niega a firmar un QPSBT de versión distinta de 1 o con extensiones: un nodo vigilante no
  puede colar un compromiso.
- **UTXO.** El compromiso no crea salidas: el conjunto de UTXO no crece por publicar raíces.

## Activación

Ninguna: es política y la ranura ya es consenso desde L2-5, antes del génesis. Vale en regtest,
testnet y mainnet desde el primer bloque. Un nodo que no conoce este QIP simplemente no
retransmite estas tx (igual que hoy); los bloques que las traen son válidos para todos.

## Vectores de prueba

En `crates/quantic-testkit/tests/extensiones.rs`, sobre la cadena real:

- `compromiso_l2_estandar_entra_en_plantilla`: se acepta, entra en la plantilla y en el bloque;
  mide exactamente 36 vB más que la misma tx en versión 1.
- `compromiso_l2_otras_formas_no_estandar`: otra clase, 31/33/0 B, dos extensiones, versión 2
  sin extensiones, versión 3 y `u32::MAX` → `NonStandard`, pero válidas en consenso.
- `compromiso_l2_esta_firmado`: cambiar un byte de la raíz invalida la firma.

De punta a punta, `crates/quantic-node/tests/cartera_regtest.rs`,
`compromiso_l2_publicar_y_leer`: un `quanticd` regtest acepta la tx de la cartera, la mina, y
`getrawtransaction` muestra `extensions` en la mempool y en el bloque.

## Implementación de referencia

`quantic_primitives::tx::{EXT_COMPROMISO_L2, COMPROMISO_L2_BYTES, Extension::compromiso_l2}`,
`quantic_mempool::forma_estandar`, `quantic_cli::cartera::Cartera::preparar_envio_con_compromiso_l2`
y el campo `extensions` de `getrawtransaction` / `decoderawtransaction` / `getblock 2`.
