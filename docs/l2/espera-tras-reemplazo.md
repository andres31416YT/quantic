# Acortar la espera tras un reemplazo por tarifa (solo diseño)

Estado: diseño, sin código. Nada de esto cambia el consenso, las firmas ni el formato de las
transacciones de la cadena base. **Decisión (2026-12-27): la regla de los 21 bloques se queda**,
tras medir con qué frecuencia hace falta esperar (ver «Medición»).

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
  reemplazarlo. Con un lote por bloque, la cadena se queda corta. Con tasa alta y un lote por bloque
  no hubo reemplazos en 20 corridas (ver «Medición»).
- Publicar con margen sobre la tasa mínima. Paga más tarifa siempre, cuenta para el límite de
  gasto, y una subida mayor que el margen sigue obligando a reemplazar. No la recomiendo.

## Medición (2026-12-27)

20 corridas en regtest, con los binarios de main a1168d1 y `lotes_por_bloque = 1`. Cada una:
30 minutos de tráfico (≈ 0,95 transferencias por segundo), bloques cada 100–140 s y dos subidas
de tasa que llenan las mempools de los 4 nodos, a 7 y a 31 quanta/vB, al minuto 1 y unos 13
minutos después. Las semillas 1 a 20 cambian la carga, los bloques y la hora de las subidas, no
su tamaño.

**Criterio, acordado antes de correr:** con reemplazo en 0 o 1 de las 20, la regla se queda; en
2 o 3, no se decide y se mide más; en 4 o más, se propone la opción 1. Una parada solo cuenta
como anormal si la L2 sigue sin lote más de 2 bloques después de cumplirse los 21.

**Resultado: 0 de 20 corridas con reemplazo** (intervalo de Wilson al 95 %: de 0 a 16,1 %). Las 20
tuvieron las dos subidas y los 15 miembros en todos los lotes, sin fallos, sin transacciones
perdidas y con los 4 nodos en la misma punta. La racha más larga sin lote fue de 3 bloques
(unos 2 minutos), sin contar los que se minan deprisa al cerrar cada corrida.

**Límites.**
- Solo subidas a 7 y a 31, y solo con un lote por bloque. No dice nada de subidas de otro tamaño,
  del ritmo de antes (`lotes_por_bloque = 0`) ni de bloques más rápidos o más lentos.
- Con 20 corridas, una frecuencia de hasta un 16 % es compatible con el resultado: el «0» no
  quiere decir «nunca».
- **La espera tras un reemplazo no se midió**, porque no hubo ninguno. Las cifras de la espera
  (21 bloques, unos 42 minutos) siguen saliendo de la regla y de la corrida del § 13.
- *Hipótesis, sin verificar:* con un lote por bloque, el lote en vuelo entra en el bloque
  siguiente antes de que el coordinador vea la mínima nueva, así que nunca queda por debajo de
  ella sin estar en un bloque. En el ritmo de antes la cadena de lotes sin confirmar era larga,
  y uno se quedó fuera de la mempool (§ 13).

Resultados y scripts: fuera del repositorio público, con el resto de las mediciones.

## Recomendación

1. **No cambiar la regla** (decidido el 2026-12-27). La espera cuesta continuidad, no seguridad ni
   transacciones, y con `lotes_por_bloque = 1` no apareció en 20 corridas con tasa alta.
2. **Si en testnet la espera resulta frecuente**, programar la opción 1 en regtest,
   en un PR propio. Que lleve la regla nueva del miembro, la línea nueva de `firmados.reg`, una
   prueba de mutación de la doble firma y pruebas con una reorganización que cambie la versión
   del `n`. Para testnet hay que decidirlo aparte, con una revisión propia de ese cambio y la
   autorización explícita del responsable, porque toca la regla de la doble firma. Antes de usarlo
   en mainnet tiene que pasar por la auditoría externa
   ([ADR 0010](../adr/0010-auditoria-puerta-mainnet.md)).
3. **La opción 2** queda como complemento para cuando el nodo acepte paquetes. Evita reemplazos,
   pero no cubre el caso del límite de ancestros.
4. **La opción 3 queda descartada.**
