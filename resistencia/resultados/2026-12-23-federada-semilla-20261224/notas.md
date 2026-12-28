# Resistencia de la L2 federada: 3 h, semilla 20261224

Corrida en regtest local sobre una rama local de integración (`integracion/2026-12-23`). La rama no se subió. Junta main 3120ca9 con #145, #146, #144, #147 (reemplazo por tarifa) y esta rama. Participan 4 nodos (RocksDB, release), el coordinador, 15 miembros y 2 espejos, de 18:10 a 21:10 (UTC).

```sh
python3.11 resistencia/federada.py ... --horas 3 --semilla 20261224 --disco-gb 60
```

## Resultado

**No se encontró ningún fallo de seguridad. La L2 estuvo detenida unos 125 de los 180 minutos**, en dos tramos, por un problema de vivacidad que se explica abajo.

| Comprobación | Resultado |
|---|---|
| Misma punta y mismo UTXO en los 4 nodos, emisión exacta | sí, en los 9 chequeos |
| Transacciones de la L2 aceptadas que se pierden | ninguna: 4607 aceptadas, 3608 incluidas y 1000 pendientes |
| Un miembro firma dos lotes distintos con el mismo número | nunca: 107 números y 1573 versiones anotadas en los `firmados.reg` |
| Los espejos coinciden con el coordinador | sí: lote 105 en los dos, sin diferencias ni mentiras |
| El puente cubre la deuda | sí: 51,8 QTIC frente a 2,3 QTIC |
| Raíz de la L2 reconstruida desde los lotes | igual en los 9 chequeos |
| Descriptores | estables en todos los procesos |

**El único «fallo» del informe no es una pérdida.** En el chequeo final, las 1000 transacciones que seguían pendientes cuentan como «aceptadas sin lote», porque el chequeo final exige que todo esté en un lote. Las 1000 siguen en la cola del coordinador, y 3608 + 1000 ≥ 4607. No se pudieron incluir porque la L2 estaba detenida (ver abajo). Al llegar a 1000, el coordinador deja de aceptar transacciones nuevas.

### Eventos

| Evento | Veces | Detalle |
|---|---|---|
| Matar un nodo | 9 | |
| Reiniciar un nodo | 4 | |
| Reorganización | 8 | entre 3 y 8 bloques. El sorteo admitía hasta 20, pero ninguna llegó a más de 8 |
| Caída de miembros | 7 | de 1 a 4 a la vez. Con hasta 4 caídos, la L2 siguió siempre que estaba en marcha |
| Cinco miembros caídos | 1 | el lote no avanzó (79), `/armar` dio 502 dos veces, y al volver salió el lote 80 |
| Matar el coordinador | 3 | |
| Matar un espejo | 2 | |
| Subida de tasa | 2 | hasta 17 y hasta 31, la misma en los 4 nodos |

Hubo 103 lotes armados. El reemplazo por tarifa se ejercitó en la cadena: el lote 47 (tasa 15) quedó por debajo de la mínima, que era 32. El coordinador pidió la versión 2, la publicó, y esa versión quedó firme.

## Por qué la L2 se detuvo: un problema de vivacidad, no de seguridad

| Hora | Lote | Pendientes |
|---|---|---|
| 18:30 | 46 | 6 |
| 18:50 a 19:31 | 46 | 1000 |
| 19:51 | 70 | 11 |
| 20:11 | 105 | 200 |
| 20:31 a 21:10 | 105 | 1000 |

1. **Primera parada (18:30 a 19:36).**
   - La subida de tasa de las 18:11 dejó la mínima de los 4 nodos en 17. Esa mínima baja sola, con una vida media de 360 bloques.
   - A las 18:30, n1 se mató y volvió con la mempool vacía, así que su mínima volvió a 2.
   - El coordinador mira a n0 (mínima 15) y pide tasa 15. Los 7 miembros de n1 solo aceptan entre su mínima y el doble (`TASA_MAXIMA_FACTOR = 2`, de 2 a 4), y rechazan la tasa: «tasa 15 fuera de lo aceptado (2 a 4 según mi nodo)». Quedan 8 firmas de las 11 que hacen falta.
   - La L2 volvió a las 19:36, cuando otra subida de tasa igualó las mínimas de los 4 nodos (31).
2. **Segunda parada (20:10 a 21:10), la misma causa al revés.**
   - n0 se reinició a las 20:08 con mínima 2.
   - Los miembros de n1, con mínima 17, piden entre 17 y 34: «tasa 2 fuera de lo aceptado (17 a 34 según mi nodo)».

**Basta un reinicio de un nodo después de una subida de tasa** para que las mínimas de los nodos se separen más del doble. Desde ese momento ningún lote junta 11 firmas, y la L2 se detiene hasta que las mínimas se vuelven a acercar, lo que puede tardar horas. No se pierde nada, no hay dobles firmas, y el puente sigue cubriendo la deuda. Es así también en main: `TASA_MAXIMA_FACTOR` ya existía.

No cambié el código. Las salidas posibles cambian defensas o formatos, así que te tocan a ti:
- **Ensanchar `TASA_MAXIMA_FACTOR`.** Afloja el tope que impide al coordinador gastar el sobrante del puente en tarifas.
- **Conservar entre reinicios la mempool o su mínima** (como `mempool.dat` en Bitcoin Core). Es un cambio del nodo.
- **Que cada miembro acepte hasta el doble de la mayor mínima que vio en los últimos N bloques**, en vez de la de ahora.
- **Que el coordinador pida la tasa que aceptan al menos 11 miembros.** No resuelve el caso en que su nodo exige más de lo que ellos aceptan.

Para reproducirlo en minutos: `--tipos tasa,matar_nodo`.

## Recursos

Ver `informe.md`.
- **Descriptores:** estables en todos los procesos.
- **Memoria de los miembros y de los espejos:** sube a saltos, con los lotes grandes y las subidas de tasa, y luego se queda plana. Los espejos terminan en unos 170 a 190 MiB. El informe solo marca m0 y m8 como «crece», porque su salto cayó en el último cuarto. m0 terminó en 44,7 MiB, después de un pico de 120,5.
- **Memoria de los nodos:** sube despacio, de 20 a 50 MiB en 1 a 2 h por tramo, y no llega a estabilizarse en 3 h. El máximo fue de 120 MiB.
- **Memoria del coordinador:** subió de 32 a 51 MiB de mediana en su tramo más largo, con un pico de 426 MiB, y terminó en 131 MiB. No averigüé qué causó el pico. La cola llena (1000 pendientes) y los lotes grandes son candidatos, sin comprobar.

**Con 3 horas no se puede afirmar que la memoria de los nodos y del coordinador se estabilice.** Hace falta una corrida más larga sin paradas de la L2, una vez resuelto lo de arriba.

## Arreglos del guion durante las corridas cortas de prueba

- `l2-reconstruir` no sabía el valor inicial del puente. Ahora recibe `--puente-quanta`.
- Antes del primer lote, espera a que los 4 nodos vean el depósito. Si no, los miembros de un nodo atrasado no firman el barrido.
- La subida de tasa se manda a los 4 nodos, como una subida real. Con solo n0, la L2 se detenía por la misma causa de arriba.
- La tasa de una subida tiene un tope de 30, porque `generar` no puede pagar más con monedas de 200 000 quanta.
