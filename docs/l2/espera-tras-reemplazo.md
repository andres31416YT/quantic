# Acortar la espera tras un reemplazo por tarifa (solo diseño)

Estado: propuesta para discutir. No hay código, y nada de esto cambia el consenso, las firmas ni
el formato de las transacciones de la cadena base.

## El problema

Tras reemplazar el lote `n` por tarifa (`federada.md` § 11, salida D), el `n + 1` espera a que la
versión del `n` que está en la cadena tenga más de `MAX_REORG` confirmaciones: 21 bloques desde
que entra en uno, unos 42 minutos con bloques de 120 s. Mientras tanto no sale ningún lote. No se
pierde nada, pero la L2 se para.

La espera existe porque cada versión del `n` crea una salida puente distinta (cambia su txid), y
el `n + 1` gasta una de ellas. Si una reorganización confirma otra versión, el `n + 1` firmado ya
no vale. Además, los miembros que lo firmaron no pueden firmar otro `n + 1`, porque su huella
incluye la salida que gasta. Si fueron `n − k + 1` o más, la L2 se detendría.

Cualquier opción tiene que mantener tres cosas:
- **un solo lote de la L2 por número:** mismo contenido y misma raíz, aunque haya varias
  transacciones de la cadena base que lo lleven;
- **ninguna transacción perdida**, con cualquier reorganización de hasta `MAX_REORG` bloques;
- **ningún miembro firma algo que no comprobó con su propio nodo.**

## Opciones

### 1. Firmar el `n + 1` sobre cada versión del `n`

Mientras el `n` no sea firme, el coordinador pide a los miembros el **mismo** lote `n + 1`
(mismas transacciones, misma raíz) en una variante por cada versión del `n`. Cada variante gasta
la salida puente de su versión. Como todas las versiones del `n` gastan la misma salida puente
anterior, solo una puede confirmarse, y por tanto solo una variante del `n + 1`. Si una
reorganización cambia la versión del `n`, la variante que corresponde ya está firmada y se
publica.

Lo que cambia en el miembro: hoy firma un solo `n + 1`. Con esta opción firmaría una variante por
versión, solo si:
- el lote de la L2 es idéntico (mismo número, misma raíz y mismas transacciones) al de las
  variantes que ya firmó;
- la salida que gasta es la de una versión del `n` cuya huella comprueba él mismo, con la
  transacción completa que le manda el coordinador, y que es la del `n` que firmó o sigue;
- no pasa de `MAX_VERSIONES` variantes, ni el `n + 1` tiene reemplazos propios mientras el `n` no
  sea firme (si hace falta uno, se espera como hoy).

Los lotes siguientes (`n + 2`…) tendrían también una variante por versión del `n`, hasta que el
`n` sea firme. Son como mucho `MAX_VERSIONES` (4) por lote, no una por cada combinación.

- *Riesgos:*
  - Toca la regla de la doble firma, que es la defensa central de los miembros. Un error que
    deje firmar dos lotes de la L2 distintos con el mismo número sería grave. Necesita su propia
    prueba de mutación y revisión aparte.
  - `firmados.reg` necesita una línea nueva (la variante y la salida que gasta), con migración.
    Las líneas viejas se seguirían leyendo como hoy: un solo `n + 1`.
  - Más firmas: unas `|versiones| − 1` por lote durante la espera, y más estado en el
    coordinador (`versiones.json` por lote).
  - El límite de gasto no cambia: cada lote cuenta una vez, con la tarifa mayor.
- *Gana:* la espera desaparece, con o sin reorganización.

### 2. No reemplazar: pagar con el lote siguiente (CPFP)

Es la salida C de § 11. En vez de una versión nueva del `n`, el `n + 1` paga con su tarifa la de
los dos, como un paquete. Sin versiones no hay espera.

- *Riesgos:* hoy un miembro solo firma sobre un lote que su nodo tiene en la mempool o en un
  bloque. Con CPFP tendría que comprobar el paquete entero (`submitpackage`), y el nodo tendría
  que aceptarlo. Si la tasa sigue subiendo, el `n + 1` también puede quedar corto. No sirve
  cuando el `n` ya no cabe en la mempool por el límite de ancestros, que fue lo que pasó en la
  corrida del § 13.
- *Gana:* no hay versiones ni espera en el caso más común (una subida de tasa).

### 3. Esperar menos confirmaciones

Que el `n + 1` salga cuando la versión del `n` tenga, por ejemplo, 1 o 6 confirmaciones.

- *Descartada.* Una reorganización de hasta 20 bloques, que la cadena admite, podría confirmar
  otra versión. El `n + 1` firmado ya no valdría, y los miembros que lo firmaron no podrían firmar
  otro: la L2 se detendría. Es justo lo que la regla evita, y rebaja una garantía que se apoya
  en `MAX_REORG`.

### 4. Que haga falta reemplazar menos

No acorta la espera: hace menos probable que haya que esperar.
- Mantener `lotes_por_bloque = 1`, el valor por defecto. Con el ritmo de antes, la cadena de
  lotes sin confirmar llegó al límite de ancestros, el lote 33 salió de la mempool y hubo que
  reemplazarlo. Con un lote por bloque, la cadena se queda corta. La única corrida con tasa alta
  y un lote por bloque no tuvo reemplazos, pero es una sola muestra.
- Publicar con margen sobre la tasa mínima. Paga más tarifa siempre, cuenta para el límite de
  gasto, y una subida mayor que el margen sigue obligando a reemplazar. No la recomiendo.

## Recomendación

1. **Por ahora, no cambiar la regla.** La espera cuesta continuidad, no seguridad ni
   transacciones, y con `lotes_por_bloque = 1` debería ser rara. Hay que medirlo: varias corridas
   con tasa alta de cada ritmo, contando los reemplazos y el tiempo parado.
2. **Si las mediciones muestran que la espera pasa a menudo**, programar la opción 1 en regtest,
   en un PR propio. Que lleve la regla nueva del miembro, la línea nueva de `firmados.reg`, una
   prueba de mutación de la doble firma y pruebas con una reorganización que cambie la versión
   del `n`. Para testnet hay que decidirlo aparte y pasarlo por la auditoría, porque toca la
   regla de la doble firma.
3. **La opción 2** queda como complemento para cuando el nodo acepte paquetes. Evita reemplazos,
   pero no cubre el caso del límite de ancestros.
4. **La opción 3 queda descartada.**
