# Prueba de resistencia: semilla 20261223

- Duración: 3.00 h (3.0 h de tráfico); terminó por horas cumplidas
- Repetir: `python3.11 resistencia/resistencia.py --quanticd <quanticd --features production> --medicion <quantic-medicion> --servicio <quantic-l2-servicio> --horas 3.0 --margen-min 45.0 --disco-gb 20.0 --chequeo-min 20.0 --evento-min 4.0 --evento-max 10.0 --semilla 20261223 --salida <carpeta>`
- **Fallos: 878**
  - 07:09:49 /tx nonce 9090: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:50 /tx nonce 9091: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:51 /tx nonce 9092: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:52 /tx nonce 9093: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:53 /tx nonce 9094: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:54 /tx nonce 9095: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:55 /tx nonce 9096: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:55 /tx nonce 9097: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:56 /tx nonce 9098: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:58 /tx nonce 9099: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:58 /tx nonce 9100: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:09:59 /tx nonce 9101: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:10:00 /tx nonce 9102: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:10:01 /tx nonce 9103: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:10:02 /tx nonce 9104: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:10:04 /tx nonce 9105: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:10:05 /tx nonce 9106: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:10:06 /tx nonce 9107: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:10:07 /tx nonce 9108: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}
  - 07:10:07 /tx nonce 9109: 400 {'error': 'la transacción no vale sobre el estado y las pendientes'}

## Eventos

| Tipo | Veces |
| --- | --- |
| matar_nodo | 9 |
| matar_servicio | 4 |
| reiniciar_nodo | 3 |
| reorg | 8 |

Reorganizaciones: 8, de 3 a 17 bloques (media 12.1).

## Chequeos

| Hora | Final | Misma punta | Altura | UTXO | Diferencias | Emisión | Lote L2 | Aceptadas | Incluidas | Pendientes | Perdidas | Raíz L2 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 04:45:08 |  | sí | 260 | 1320 | 0 | bien | 47 | 1153 | 1143 | 11 | 0 | igual |
| 05:05:17 |  | sí | 396 | 2323 | 0 | bien | 94 | 2283 | 2281 | 3 | 0 | igual |
| 05:25:24 |  | sí | 489 | 3275 | 0 | bien | 138 | 3402 | 3387 | 16 | 0 | igual |
| 05:45:36 |  | sí | 617 | 4452 | 0 | bien | 183 | 4472 | 4455 | 18 | 0 | igual |
| 06:05:55 |  | sí | 718 | 5402 | 0 | bien | 228 | 5570 | 5564 | 7 | 0 | igual |
| 06:26:06 |  | sí | 815 | 6350 | 0 | bien | 272 | 6674 | 6669 | 6 | 0 | igual |
| 06:46:20 |  | sí | 907 | 7291 | 0 | bien | 316 | 7792 | 7780 | 13 | 0 | igual |
| 07:06:34 |  | sí | 1003 | 8449 | 0 | bien | 361 | 8922 | 8910 | 13 | 0 | igual |
| 07:24:59 | sí | sí | 1135 | 9423 | 0 | bien | 368 | 9090 | 9091 | 0 | 0 | igual |

«Incluidas» cuenta todas las transacciones de los lotes reconstruidos, también los créditos de depósito, que no entran por `POST /tx`; por eso puede pasar a «Aceptadas». «Perdidas» son las aceptadas que no están ni en un lote ni pendientes.

Al final: coinbase total 681000000000 = subsidio teórico 681000000000; UTXO 680967765816 = coinbase − tarifas quemadas (32234184).

## Tráfico

- L2: 9090 aceptadas, 0 dudosas (sin respuesta por un corte), 878 rechazos inesperados, 360 lotes armados.
- L1: 4090 enviadas, 8 rechazadas.
- Arranques: nodos [6, 3, 4, 3], servicio 5.

## Recursos

Memoria y descriptores en el tramo más largo sin reinicio de cada proceso; disco en toda la corrida. «Crece» = la mediana sube en los 4 cuartos del tramo y el último supera al primero en más de 10% (tramos de al menos 30 min).

| Rol | Reinicios | Tramo (min) | RSS MiB mín/máx/final | RSS MiB/h | RSS cuartos | ¿Crece? | fds mín/máx/final | fds/h | ¿Crece? | Disco MiB inicio → final | Disco MiB/h |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| n0 | 5 | 58 | 20.4/161.8/161.8 | 25.59 | [33.0, 38.3, 45.2, 51.3] | **sí** | 25/41/34 | 0.29 | no | 0.7 → 55.3 | 18.06 |
| n1 | 2 | 112 | 23.8/65.3/45.3 | 18.91 | [34.3, 44.8, 53.5, 60.4] | **sí** | 26/32/32 | 0.0 | no | 0.7 → 56.2 | 17.99 |
| n2 | 3 | 91 | 23.8/58.4/29.6 | 16.81 | [35.0, 41.7, 44.9, 53.6] | **sí** | 26/38/38 | 0.0 | no | 0.7 → 54.1 | 18.3 |
| n3 | 2 | 106 | 24.9/62.6/43.7 | 19.13 | [33.9, 42.8, 53.0, 58.0] | **sí** | 26/32/32 | -0.06 | no | 0.7 → 55.5 | 17.81 |
| servicio | 4 | 68 | 11.4/117.8/117.8 | 40.04 | [51.7, 64.4, 75.9, 87.0] | **sí** | 11/14/12 | -0.21 | no | 0.3 → 93.4 | 32.89 |

**Crece sin parar:** memoria de n0, memoria de n1, memoria de n2, memoria de n3, memoria de servicio
