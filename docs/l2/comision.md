# Comisión de la L2 que sigue a la tarifa de la cadena base (solo diseño)

Estado: propuesta para discutir. No hay código. No cambia el consenso, las firmas, el formato de
las transacciones de la cadena base ni el de las de la L2, ni la regla del estado de la L2. No
debilita el límite de gasto (`federada.md` § 13).

## El problema

Cada transferencia o retiro de la L2 lleva una `tarifa`, firmada por quien paga, que va a la
cuenta de tarifas de la federación. Hoy ninguna regla la exige: las carteras y las pruebas ponen
1 000 quanta. Con ese dinero se pagan, a la larga, las transacciones de los lotes en la cadena
base, que salen del sobrante del puente (P1).

La transacción de un lote mide casi siempre lo mismo, lleve las transferencias que lleve: 20 478 vB
(40 854 vB si además barre un depósito), porque la mayor parte son las 11 firmas híbridas. Lo
que cuesta cada transferencia es, por tanto, `tasa × 20 478 / transferencias del lote`.

| Mediana por lote, en las 20 corridas de frecuencia | tasa 7 | tasa 31 |
|---|---|---|
| transferencias por lote | 102 | 94 |
| costo por transferencia | 1 405 quanta | 6 753 quanta |

En reposo (tasa 2, unas 92 por lote, § 13) cuesta unas 524 quanta, y 1 000 sobra. Con la tasa
alta de las 20 corridas, la tarifa media de los lotes fue de 4 983 quanta por transferencia: con
1 000, **las comisiones cubrieron entre el 18 % y el 24 % de lo gastado**. El puente solo se
sostiene si la tasa de la cadena base es baja.

## Qué tiene que cumplir

- **Seguir a la tasa de la cadena base**, hacia arriba y hacia abajo, con un mínimo y un máximo.
- **Calculable por todos igual:** cada miembro, cada espejo y cada cartera que lo quiera tiene
  que poder rehacer la cuenta con su propio nodo, sin fiarse del coordinador.
- **Un coordinador malicioso no puede inflarla**, ni dejar pasar transferencias por debajo.
- **Nada firmado se pierde** cuando sube: como mucho se vuelve a firmar con la misma `nonce`.
- **El límite de gasto no cambia:** `limite_tarifas`, `ventana_gasto` y lo que cuenta en § 13
  siguen igual. Lo que entra por comisiones nunca sube el límite.

## Opciones

En todas, `C = acotada(k × r × V)`:
- `k` = 1,25, el margen;
- `V` = 20 478 / 75 ≈ 273 vB, la parte de un lote que paga cada transferencia, con 75 de
  referencia (entre 59 y 102 en las medianas medidas);
- `r` = la tasa de referencia, que es lo que cambia de una opción a otra;
- acotada entre `C_min` = 1 000 (lo de hoy) y `C_max` = 1,25 × 64 × 273 ≈ 21 843 quanta. 64 es el
  tope de tasa de § 12.

### A. La tarifa base del consenso

`r` = la tarifa base del próximo bloque. Sale de la cadena: todos la calculan igual, y el
coordinador no la mueve sin llenar bloques enteros.

- *Problema:* no ve las subidas de propina. En las 20 corridas, la mínima pasó a 7 y a 31 en los
  4 nodos unos 2 s después de enviar las transacciones de la subida, antes de ningún bloque: casi
  toda la subida fue de la propina mínima de la mempool. Con `r` = 1, `C` se queda en `C_min` y
  cubre lo mismo que la comisión fija (18 %–24 %). La tarifa base no se guardó en esas corridas;
  se toma la de reposo, 1.

### B. La tasa de los últimos lotes en la cadena (recomendada)

`r` = la mediana de la tasa (tarifa / vsize) de los **últimos 5 lotes que ya están en un bloque**,
en la cadena del que calcula. Cambia con cada bloque que confirma un lote: con un lote por bloque,
en cada bloque.

- Sale de la cadena y de los lotes, que tienen todos los miembros y los espejos: todos calculan
  la misma `C` en la misma punta.
- Sigue a la propina, no solo a la base: la tasa de cada lote la eligen los miembros con su
  propia mínima (§ 12).
- Tarda unos 3 lotes en seguir una subida (la mediana de 5), y mientras tanto el puente pone la
  diferencia.

### C. La tasa mínima del momento

`r` = la tasa mínima del nodo al recibir la transferencia (base + propina mínima), como la que usa
el § 12 para la tasa de cada lote.

- Reacciona enseguida.
- *Problema:* cada nodo tiene su mempool, así que no hay una sola `C`. Los miembros tendrían que
  aceptar un margen, como en § 12 (hasta el doble), y el coordinador podría cobrar hasta ese
  doble sin que nadie lo note. Una cartera no puede comprobarla sin su propio nodo.

### Con las tarifas de las 20 corridas

Para cada lote se calcula la `C` que habrían pagado sus transferencias, y se suma frente a lo que
costó el lote. En la opción C, `r` es la tasa del lote anterior, que es la mínima que había cuando
llegaron.

| | fija (1 000) | A. base | B. últimos lotes | C. momento |
|---|---|---|---|---|
| cubre lo gastado (mín.–máx. de las 20) | 18 %–24 % | 18 %–24 % | **96 %–121 %** | 122 %–165 % |
| cubre lo gastado (mediana) | 20 % | 20 % | **104 %** | 133 % |
| comisión por transferencia (mediana) | 1 000 | 1 000 | 2 389 | 10 580 |
| comisión por transferencia (p90 y máx.) | 1 000 | 1 000 | 10 580 | 10 580 y 10 922 |
| la calculan todos igual | sí | sí | sí | no |

Cada corrida dura 30 minutos y la tasa se multiplica por 15 en 13 minutos: es un caso duro para
cualquier comisión con retraso. B cubre menos del 100 % en una sola de las 20 (96 %). C cobra de
más (un tercio de media), porque usa 75 transferencias de referencia y los lotes con tasa alta
llevaron unas 94. Con 10 lotes en vez de 5, B cubrió entre el 67 % y el 87 %. Con 100
transferencias de referencia en vez de 75, entre el 73 % y el 92 %. Los parámetros importan, y se
fijan con datos de testnet antes de nada.

## La opción B en detalle

**Cálculo.** En la punta `h`, `C(h) = min(C_max, max(C_min, ⌈1,25 × r(h) × 273⌉))`, con `r(h)` la
mediana de las tasas de los 5 últimos lotes con al menos una confirmación en `h`. Con menos de 5
(al arrancar), `C(h) = C_min`. Un retiro paga `C(h)` más lo que ocupa su salida en la transacción
del lote, a `1,25 × r(h)`.

**Cada cuánto cambia.** Con cada punta nueva. Si una reorganización cambia los últimos lotes,
también cambia `C`.

**Mínimo y máximo.**
- `C_min` = 1 000 quanta, lo de hoy: en reposo (`r` = 2, `C` = 683) se cobra lo mismo que
  ahora, y el sobrante crece como en § 13.
- `C_max` ≈ 21 843 quanta: lo que pide un lote a 64 (el tope de § 12) con 75 transferencias.
  Por encima, el puente pone la diferencia, y el límite de gasto de § 13 sigue acotando lo que
  sale.

**Transacciones ya firmadas cuando sube.** La `tarifa` va firmada y nadie puede cambiarla.
- Una transferencia vale para un lote en `h` si su tarifa es al menos el **mínimo de `C` en los
  últimos 30 bloques** (una hora): lo firmado con la `C` de hace un rato sigue entrando.
- Si pasan 30 bloques y sigue por debajo, el coordinador la saca de las pendientes y la marca
  como «comisión vencida». No se pierde nada: la `nonce` no se gastó, así que la cartera la
  vuelve a firmar con la misma `nonce` y la `C` nueva. Las siguientes de esa cuenta esperan a esa,
  como hoy.
- Lo que ya está en un lote no cambia. Cuando `C` baja, lo pagado de más no se devuelve.

**Cómo la comprueban los miembros.**
1. **Contra el fraude por abajo.** Al rehacer un lote antes de firmarlo, cada miembro calcula `C`
   con su propio nodo y no firma si alguna transferencia o retiro paga menos que el mínimo de la
   ventana de 30 bloques. Así el coordinador tampoco puede dejar pasar transferencias gratis
   pagadas con el sobrante. Es una regla de firma, como las de § 12, no del estado: los lotes ya
   publicados no cambian.
2. **Contra el inflado.** `C` sale de la cadena y de los lotes, así que no depende de lo que diga
   el coordinador. Cada miembro y cada espejo la publica en su `/estado` (`comision`). Las carteras
   la piden a dos fuentes o más: no firman si la del coordinador pasa de la menor de las otras, ni
   si pasa de `C_max`. Es lo mismo que ya hace `cartera-web` con la tasa de la cadena base que le
   pide el servidor.
3. **Contra subir `r` a propósito.** Para que la mediana suba, el coordinador tendría que publicar
   3 de cada 5 lotes a una tasa alta. Los miembros no firman por encima de `max(2·m, 64)` (§ 12),
   lo pagan del sobrante, cuenta en el límite de § 13 y queda en la cadena y en `firmados.reg` de
   cada miembro. Lo cobrado de más va a la cuenta de tarifas de la federación, no al
   coordinador, así que no gana nada. En el peor caso, mantener `C` en `C_max` un día entero le
   costaría unos 9,4 QTIC (720 lotes a 64), por debajo del límite de 12, y los usuarios pagarían
   como mucho `C_max`. Por eso `C_max` va atado al tope de 64. Se propone además que un miembro
   anote un `AVISO` cuando firma un lote a más de 1,5 veces su propia mínima.

**El límite de gasto no cambia.** § 13 cuenta solo las tarifas de los lotes en la cadena base, con
los mismos valores por defecto. Lo que entra por comisiones no lo amplía ni se descuenta de él.

## Lo que falta antes de programarla

- Medir en testnet: transferencias por lote, la tarifa base y la propina por separado, y cuántas
  transferencias vencen con la ventana de 30 bloques.
- Decidir `k`, `V`, la ventana de 5 lotes, la de 30 bloques, `C_min` y `C_max` con esos datos.
- `/estado` con `comision`, en el coordinador, los miembros y los espejos, y la comprobación en las
  carteras.
- La regla de firma nueva del miembro, con su prueba de mutación (una transferencia por debajo del
  mínimo hace que no firme) y pruebas con una reorganización que cambie `C`.
