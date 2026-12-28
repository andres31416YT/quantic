# Comisión de la L2 que sigue a la tarifa de la cadena base (solo diseño)

Estado: diseño elegido, la opción B (2026-12-27). No hay código. No cambia el consenso, las
firmas, el formato de las transacciones de la cadena base ni el de las de la L2, ni la regla del
estado de la L2. No debilita el límite de gasto (`federada.md` § 13).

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

### B. La tasa de los últimos lotes en la cadena (elegida)

`r` = la mediana de la tasa (tarifa / vsize) de los **últimos 5 lotes que ya están en un bloque**,
en la cadena del que calcula, sin contar los que entraron hace 5 bloques o más (ver «La opción B
en detalle»). Cambia con cada bloque: con un lote por bloque, en cada uno.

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
costó el lote. Aquí todas las carteras pagan la `C` del momento en que firman (en B, la del bloque
del lote anterior). Las de A y C se calculan lote a lote; la de B, bloque a bloque, con la altura
de cada lote en el registro del coordinador.

| | fija (1 000) | A. base | B. últimos lotes | C. momento |
|---|---|---|---|---|
| cubre lo gastado (mín.–máx. de las 20) | 18 %–24 % | 18 %–24 % | **96 %–115 %** | 122 %–165 % |
| cubre lo gastado (mediana) | 20 % | 20 % | **104 %** | 133 % |
| la calculan todos igual | sí | sí | sí | no |

**Esto supone que todas las carteras pagan la `C` del momento.** Si pagan el mínimo que admite la
ventana de tolerancia (ver abajo), B cubre mucho menos: con una ventana larga, la `C` admitida se
queda en la de antes de las subidas, y se cubre lo mismo que con la comisión fija.

Cada corrida dura 30 minutos y la tasa se multiplica por 15 en 13 minutos: es un caso duro para
cualquier comisión con retraso. C cobra de más (un tercio de media), porque usa 75 transferencias
de referencia y los lotes con tasa alta llevaron unas 94. Contando lote a lote, con 10 lotes en
vez de 5, B cubrió entre el 67 % y el 87 %; con 100 transferencias de referencia en vez de 75,
entre el 73 % y el 92 %. Los parámetros importan, y se fijan con datos de testnet antes de nada.

## La opción B en detalle

**Cálculo.** En la punta `h`, `C(h) = min(C_max, max(C_min, ⌈1,25 × r(h) × 273⌉))`. `r(h)` es la
mediana de las tasas de los 5 últimos lotes que entraron en un bloque en los últimos 5 bloques
(en `h − 4` a `h`). Si son menos de 5, los que faltan cuentan con la tarifa base del consenso de
ese bloque, que sale de la cadena. Con poco tráfico, o al arrancar, `C` baja así hacia `C_min`
en vez de quedarse con lotes viejos. Un retiro paga `C(h)` más lo que ocupa su salida en la
transacción del lote, a `1,25 × r(h)`.

**Poco tráfico con la tasa alta.** Si entran menos de 3 lotes en 5 bloques, la mitad o más de los
5 valores son la tarifa base, así que la mediana cae a ella y `C` baja a `C_min`. Pasa aunque la
tasa de la cadena base sea alta, cada lote cueste mucho y lo repartan pocas transferencias, es
decir, justo cuando cada transferencia sale más cara. El puente pone la diferencia, dentro del
límite de § 13. Es el precio de que inflar `C` cueste lo mismo con cualquier tráfico. Queda por
resolver con datos de testnet (ver «Lo que falta antes de programarla»).

**Cada cuánto cambia.** Con cada punta nueva. Si una reorganización cambia los últimos lotes,
también cambia `C`.

**Mínimo y máximo.**
- `C_min` = 1 000 quanta, lo de hoy: en reposo (`r` = 2, `C` = 683) se cobra lo mismo que
  ahora, y el sobrante crece como en § 13.
- `C_max` ≈ 21 843 quanta: lo que pide un lote a 64 (el tope de § 12) con 75 transferencias.
  Por encima, el puente pone la diferencia, y el límite de gasto de § 13 sigue acotando lo que
  sale.

**La ventana de tolerancia.** La `tarifa` va firmada y nadie puede cambiarla, así que una
transferencia firmada justo antes de una subida tiene que poder entrar. Vale para un lote en `h`
si su tarifa es al menos **el mínimo de `C` en los últimos `G` bloques**. Una cartera honrada paga
la `C` del momento; el mínimo de la ventana es solo la tolerancia. Pero una cartera puede pagar
ese mínimo a propósito, y con una ventana larga la comisión se queda en la de antes de subir.

Con los 461 lotes de las 20 corridas (33 643 transferencias):

| Ventana `G` | si pagan la `C` del momento: cubre (mín.–máx., mediana) | vencen | si pagan el mínimo admitido: cubre | vencen |
|---|---|---|---|---|
| 1 bloque (sin tolerancia) | 104 %–123 %, 114 % | 11,3 % | 104 %–123 %, 114 % | 0–11,3 % |
| 2 bloques | 96 %–121 %, 104 % | 1,1 % | 96 %–121 %, 104 % | 0–12,1 % |
| **3 bloques** | **96 %–115 %, 104 %** | **0** | **80 %–104 %, 95 %** | 0–10,7 % |
| 5 bloques | 96 %–115 %, 104 % | 0 | 61 %–86 %, 73 % | 0–12,9 % |
| 10 bloques | 96 %–115 %, 104 % | 0 | 29 %–36 %, 32 % | 0–4,7 % |
| 30 bloques | 96 %–115 %, 104 % | 0 | 18 %–24 %, 20 % | 0 |

- «Vencen» son las transferencias que, al llegar su lote, pagan menos que el mínimo admitido.
  En la realidad se volverían a firmar y entrarían en un lote siguiente. Aquí cuentan con la
  `C` nueva.
- No se sabe en qué bloque se firmó cada transferencia. Las cifras suponen que todas las del lote
  `i` se firmaron en el bloque del lote `i − 1`, lo peor. Con la otra punta (firmadas en el bloque
  de su propio lote) no vence ninguna: de ahí los rangos «0–…».
- **Los datos no alcanzan para las ventanas largas.** Cada corrida tiene unos 15 bloques de
  tráfico más los del cierre, así que una ventana de 10 o 30 bloques abarca casi toda la corrida,
  también lo de antes de las subidas. En las corridas todo entró en el lote siguiente: tampoco se
  vio qué pasa si una transferencia espera varios lotes.

**Ventana recomendada: 3 bloques** (unos 6 minutos). Con carteras honradas no vence ninguna
transferencia en estos datos. Si todas pagan el mínimo, B sigue cubriendo entre el 80 % y el
104 %, cuatro veces lo de la comisión fija. Con 2 bloques se cubre algo más, pero vencen el
1,1 % de las honradas. Se revisa en testnet con transferencias que esperen varios lotes.

**Transacciones ya firmadas cuando sube.**
- Si su tarifa queda por debajo del mínimo de la ventana, el coordinador la saca de las
  pendientes y la devuelve como «comisión vencida», con la `C` nueva. No se pierde nada: la
  `nonce` no se gastó, así que la cartera la vuelve a firmar con la misma `nonce`. Las siguientes
  de esa cuenta esperan a esa, como hoy.
- Lo que ya está en un lote no cambia. Cuando `C` baja, lo pagado de más no se devuelve.

**Cómo la comprueban los miembros.**
1. **Contra el fraude por abajo.** Al rehacer un lote antes de firmarlo, cada miembro calcula `C`
   con su propio nodo y no firma si alguna transferencia o retiro paga menos que el mínimo de la
   ventana. Así el coordinador tampoco puede dejar pasar transferencias gratis pagadas con el
   sobrante. Es una regla de firma, como las de § 12, no del estado: los lotes ya publicados no
   cambian.
2. **Contra el inflado.** `C` sale de la cadena y de los lotes, así que no depende de lo que diga
   el coordinador. Cada miembro y cada espejo la publica en su `/estado`, con la altura y el hash
   del bloque en que la calculó, y las `C` de los últimos `G` bloques.
3. **Contra subir `r` a propósito.** Para mantener `C` en `C_max`, al coordinador le basta con que
   3 de cada 5 lotes vayan a 64. Con un lote por bloque son 432 lotes al día: **unos 5,7 QTIC al
   día** (432 × 64 × 20 478 quanta), por debajo del límite de 12 de § 13. Sin la regla de los
   5 bloques, con poco tráfico costaría mucho menos: con 10 lotes al día, unos 6 a 64 (≈ 0,08
   QTIC), y `C` se quedaría en `C_max` entre lote y lote, horas si hace falta. Con la regla, los
   lotes de hace 5 bloques o más no cuentan y los que faltan van con la tarifa base. Así hacen
   falta 3 lotes a 64 en cada 5 bloques, con cualquier tráfico: 5,7 QTIC al día como mínimo. Cada
   uno de esos lotes, además, necesita al menos una transferencia (los miembros no firman lotes
   vacíos), que paga la `C` inflada.
   - Lo paga del sobrante, cuenta en § 13 y queda en la cadena y en `firmados.reg` de cada
     miembro. Lo cobrado de más va a la cuenta de tarifas de la federación, no al coordinador,
     así que no gana nada.
   - § 13 no lo detiene, porque cabe en el límite. Por eso los miembros tienen que verlo: se
     propone que cada uno anote un `AVISO` cuando firma un lote a más de 1,5 veces su propia
     mínima, y otro cuando `C` está en `C_max` con su mínima por debajo de 32.
   - Los usuarios pagan como mucho `C_max`, que va atado al tope de 64.

**Qué hace la cartera.**
- Pide la `C` al coordinador y al menos a dos fuentes más (miembros o espejos). Cada una da su
  altura, el hash de su punta y las `C` de los últimos `G` bloques.
- **Si las fuentes están en bloques distintos,** compara la `C` del coordinador con la que cada
  fuente dio para esa misma altura y hash. Si una fuente va atrasada y todavía no la tiene, espera
  un bloque y pregunta de nuevo. Si va por otra rama (otro hash en esa altura), no cuenta.
- **Si la del coordinador pasa de `C_max`, no firma.** Por debajo, firma si al menos una fuente da
  la misma `C`, o una mayor, para esa altura.
- **Si un espejo miente con una cifra muy baja,** la cartera no la usa para pagar. Paga siempre la
  `C` del coordinador si alguien la confirma. Una fuente que da menos que el coordinador y que
  todas las demás se anota como discordante y se le pregunta menos. Si nadie confirma la del
  coordinador, la cartera no firma sola: enseña las cifras y deja decidir al usuario. Una fuente
  que miente hacia abajo puede hacer esperar, pero no perder dinero. Si paga de menos, los
  miembros no firman el lote y la transferencia vuelve como «comisión vencida».
- **Si el coordinador y una fuente mienten juntos hacia arriba,** el usuario paga como mucho
  `C_max`, y cualquiera con su propio nodo puede ver que la cifra no es la de la regla.

**El límite de gasto no cambia.** § 13 cuenta solo las tarifas de los lotes en la cadena base, con
los mismos valores por defecto. Lo que entra por comisiones no lo amplía ni se descuenta de él.

## Lo que falta antes de programarla

- Medir en testnet: transferencias por lote, la tarifa base y la propina por separado, y cuántas
  transferencias vencen con la ventana de 3 bloques, sobre todo las que esperan varios lotes.
- Decidir `k`, `V`, los 5 lotes, los 5 bloques, la ventana `G`, `C_min` y `C_max` con esos datos.
- Resolver el caso de poco tráfico con la tasa alta (menos de 3 lotes en 5 bloques: `C` cae a
  `C_min` y el puente pone la diferencia). Hay que ver con datos de testnet cuánto tiempo pasa así
  y cuánto le cuesta al puente, y si hace falta otro relleno que no sea la tarifa base.
- `/estado` con `comision`, en el coordinador, los miembros y los espejos, y la comprobación en las
  carteras.
- La regla de firma nueva del miembro, con su prueba de mutación (una transferencia por debajo del
  mínimo hace que no firme) y pruebas con una reorganización que cambie `C`.
