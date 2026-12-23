# Notas de la corrida del 2026-12-23 (semilla 20261223)

3 h en regtest, con 4 nodos `quanticd` (`--features production`, RocksDB) y el servicio de la
L2. Los binarios se compilaron desde `0932ea1`, la punta de #135, que es lo que se fusionó en
main como `a1562c4`. El informe automático está en `informe.md`, y los datos en `resumen.json`,
`recursos.csv` y `bitacora.txt`.

## Resultado

**Ningún fallo de la cadena ni de la L2.** Hubo 9 chequeos: 8 cada 20 minutos y el final. En
todos se cumplió lo siguiente:
- la misma punta en los 4 nodos; la altura final fue 1135;
- el mismo UTXO en los 4, con 0 diferencias; al final eran 9423 salidas;
- la emisión exacta: coinbase total 6 810,00000000 QTIC, igual al subsidio teórico; el UTXO es
  la coinbase menos los 32 234 184 quanta de tarifas quemadas;
- ninguna transacción aceptada por la L2 se perdió: 9090 aceptadas, 0 perdidas y 0 dudosas;
- la raíz de la L2 igual a la reconstruida desde los lotes publicados, en los 368 lotes.

Eventos: 9 nodos matados con SIGKILL, 4 veces el servicio, 3 reinicios con SIGTERM y 8
reorganizaciones de 3 a 17 bloques (media 12,1). Además se mandaron 4090 transacciones de la L1
(8 rechazadas; el script no guarda el motivo, pero las causas esperables son un nodo que
cayó en ese momento o una entrada que una reorganización dejó gastada) y se armaron 360 lotes.

## Los 878 «fallos» del informe no son fallos

Todos son la misma respuesta, `400 la transacción no vale sobre el estado y las pendientes`,
desde el nonce 9090 (07:09:49) hasta el final. El depósito de prueba de `l2-preparar` es de
1 QTIC y cada transferencia cuesta 10 000 + 1 000 quanta. 100 000 000 / 11 000 = 9 090,9, así
que la transferencia 9 091 ya no tenía saldo, y el servicio hizo bien en rechazarla. El script
de esta corrida no lo preveía. El de este PR deja de mandar `/tx` al agotarse el saldo, lo anota
en `l2_saldo_agotado_en` y no lo cuenta como fallo. Los últimos 15 minutos no tuvieron tráfico de
la L2, pero sí eventos y chequeos.

## Memoria: qué crece y por qué

`informe.md` marca «crece sin parar» la memoria de los 4 nodos y la del servicio. Los
descriptores abiertos no crecen en ningún proceso: se mantienen entre 11 y 41.

- **Servicio de la L2: era un problema real.** Guardaba en memoria todos los lotes publicados y,
  cada 10 s, preguntaba al nodo por cada uno. La memoria (la mediana pasó de 52 a 87 MiB en 68
  minutos) y el trabajo crecían con toda la historia de la L2. El arreglo va en un PR aparte
  (`l2/publicadas-acotadas`): olvida los lotes con más de `MAX_REORG` confirmaciones, que siguen
  en disco.
- **Nodos: probablemente no es una fuga, pero no está comprobado.** Cada nodo creció entre 17 y
  26 MiB/h, más o menos lo mismo que su carpeta en disco (unos 18 MiB/h). RocksDB tiene 11
  familias de columnas con el búfer de escritura por defecto, de 64 MiB cada una, y en 3 h cada
  nodo escribió unos 55 MiB. Lo más probable es que los búferes nunca se llenaran ni se volcaran,
  y que la memoria siguiera a lo escrito. Si es así, se estabiliza al primer volcado, pero el
  techo es alto: unos 700 MiB por nodo, más con dos búferes por familia. Para confirmarlo hace
  falta una corrida más larga o un tope explícito
  (`set_write_buffer_size` o `set_db_write_buffer_size`). Queda como pendiente. No se tocó la
  configuración de RocksDB.

## Repetirla

Esta corrida usó el script del commit `70228ff`, con un solo generador para el tráfico y los
eventos. Este PR separa los eventos en un generador propio (`{semilla}-eventos`) para que el
orden de los eventos no dependa del tráfico. Por eso, con la misma semilla, el script actual da
otra secuencia de eventos. Para repetir exactamente esta corrida:

```sh
git checkout 70228ff
python3.11 resistencia/resistencia.py --quanticd <quanticd --features production> \
  --medicion <quantic-medicion> --servicio <quantic-l2-servicio> --horas 3.0 --margen-min 45.0 \
  --disco-gb 20.0 --chequeo-min 20.0 --evento-min 4.0 --evento-max 10.0 --semilla 20261223 \
  --salida <carpeta>
```

Incluso así, los tiempos de los procesos hacen que no sea idéntica byte a byte. La secuencia de
eventos y del tráfico sí sale de la semilla.
