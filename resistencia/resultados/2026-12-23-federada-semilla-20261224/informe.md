# Prueba de resistencia: semilla 20261224

- Duración: 3.01 h (3.0 h de tráfico); terminó por horas cumplidas
- Repetir: `python3.11 resistencia/resistencia.py --quanticd <quanticd --features production> --medicion <quantic-medicion> --servicio <quantic-l2-servicio> --horas 3.0 --margen-min 45.0 --disco-gb 60.0 --chequeo-min 20.0 --evento-min 3.0 --evento-max 7.0 --semilla 20261224 --salida <carpeta>`
- **Fallos: 1**
  - 21:10:39 L2: 1000 transacciones aceptadas que no están ni en un lote ni pendientes (1000 sin lote, 1000 pendientes)

## Eventos

| Tipo | Veces |
| --- | --- |
| cinco_caidos | 1 |
| espejo | 2 |
| matar_nodo | 9 |
| matar_servicio | 3 |
| miembros | 7 |
| reiniciar_nodo | 4 |
| reorg | 8 |
| tasa | 2 |

Reorganizaciones: 8, de 3 a 8 bloques (media 5.4).

## Chequeos

| Hora | Final | Misma punta | Altura | UTXO | Diferencias | Emisión | Lote L2 | Aceptadas | Incluidas | Pendientes | Perdidas | Raíz L2 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 18:30:51 |  | sí | 271 | 1829 | 0 | bien | 46 | 1116 | 1111 | 6 | 0 | igual |
| 18:50:56 |  | sí | 364 | 2759 | 0 | bien | 46 | 2110 | 1111 | 1000 | 0 | igual |
| 19:11:01 |  | sí | 469 | 3707 | 0 | bien | 46 | 2110 | 1111 | 1000 | 0 | igual |
| 19:31:06 |  | sí | 576 | 4883 | 0 | bien | 46 | 2110 | 1111 | 1000 | 0 | igual |
| 19:51:13 |  | sí | 676 | 6442 | 0 | bien | 70 | 2697 | 2687 | 11 | 0 | igual |
| 20:11:25 |  | sí | 778 | 7404 | 0 | bien | 105 | 3807 | 3608 | 200 | 0 | igual |
| 20:31:38 |  | sí | 887 | 8278 | 0 | bien | 105 | 4607 | 3608 | 1000 | 0 | igual |
| 20:51:51 |  | sí | 1001 | 9351 | 0 | bien | 105 | 4607 | 3608 | 1000 | 0 | igual |
| 21:10:25 | sí | sí | 1139 | 10202 | 0 | bien | 105 | 4607 | 3608 | 1000 | 1000 | igual |

«Incluidas» cuenta todas las transacciones de los lotes reconstruidos, también los créditos de depósito, que no entran por `POST /tx`; por eso puede pasar a «Aceptadas». «Perdidas» son las aceptadas que no están ni en un lote ni pendientes.

Al final: coinbase total 683400000000 = subsidio teórico 683400000000; UTXO 683233159730 = coinbase − tarifas quemadas (166840270).

## Tráfico

- L2: 4607 aceptadas, 0 dudosas (sin respuesta por un corte), 0 rechazos inesperados, 103 lotes armados.
- L1: 3515 enviadas, 566 rechazadas.
- Arranques: nodos [4, 3, 3, 7], servicio 4.

## Recursos

Memoria y descriptores en el tramo más largo sin reinicio de cada proceso; disco en toda la corrida. «Crece» = la mediana sube en los 4 cuartos del tramo y el último supera al primero en más de 10% (tramos de al menos 30 min).

| Rol | Reinicios | Tramo (min) | RSS MiB mín/máx/final | RSS MiB/h | RSS cuartos | ¿Crece? | fds mín/máx/final | fds/h | ¿Crece? | Disco MiB inicio → final | Disco MiB/h |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| espejo0 | 1 | 140 | 5.3/190.6/190.6 | 100.35 | [21.9, 152.5, 190.6, 190.6] | no | 13/14/13 | -0.1 | no | 0.0 → 33.9 | 12.08 |
| espejo1 | 1 | 135 | 5.3/168.9/168.9 | 89.1 | [21.9, 135.4, 168.9, 168.9] | no | 12/14/12 | -0.22 | no | 0.0 → 33.9 | 12.08 |
| m0 | 1 | 105 | 9.4/120.5/44.7 | 44.66 | [15.1, 15.8, 15.9, 119.9] | **sí** | 12/14/14 | -0.05 | no | 0.2 → 33.9 | 12.06 |
| m1 | 2 | 105 | 9.0/79.0/43.9 | 27.23 | [16.1, 18.0, 18.0, 79.0] | no | 12/14/14 | -0.02 | no | 0.2 → 33.6 | 12.04 |
| m10 | 1 | 95 | 9.9/67.5/67.5 | 11.11 | [64.8, 67.5, 67.5, 67.5] | no | 11/13/13 | 0.07 | no | 0.2 → 33.9 | 12.06 |
| m11 | 0 | 180 | 10.0/74.5/74.5 | 28.94 | [16.6, 16.6, 74.5, 74.5] | no | 11/13/13 | 0.02 | no | 0.2 → 33.6 | 12.04 |
| m12 | 0 | 180 | 9.2/48.5/48.5 | 17.89 | [12.0, 12.0, 48.5, 48.5] | no | 11/13/13 | 0.01 | no | 0.2 → 33.9 | 12.06 |
| m13 | 3 | 80 | 7.8/48.7/44.3 | -0.71 | [13.5, 12.0, 12.0, 12.0] | no | 11/13/13 | 0.06 | no | 0.2 → 33.6 | 12.04 |
| m14 | 5 | 64 | 8.9/65.6/44.9 | 0.47 | [21.1, 21.1, 21.1, 21.1] | no | 11/13/13 | 0.14 | no | 0.2 → 33.9 | 12.08 |
| m2 | 1 | 110 | 8.9/45.7/45.7 | 12.34 | [12.1, 12.1, 12.1, 37.5] | no | 11/13/13 | -0.04 | no | 0.2 → 33.9 | 12.05 |
| m3 | 0 | 180 | 9.0/65.5/32.1 | 9.42 | [12.9, 12.9, 32.1, 32.1] | no | 11/13/13 | 0.02 | no | 0.2 → 33.6 | 12.04 |
| m4 | 2 | 93 | 8.9/43.6/43.6 | 12.67 | [17.1, 17.1, 17.1, 41.5] | no | 11/13/13 | 0.01 | no | 0.2 → 33.9 | 12.09 |
| m5 | 0 | 180 | 9.3/67.2/67.2 | 26.21 | [14.1, 14.1, 67.2, 67.2] | no | 11/13/13 | 0.02 | no | 0.2 → 33.6 | 12.04 |
| m6 | 0 | 177 | 9.7/44.5/44.5 | 15.94 | [12.6, 12.6, 44.2, 44.5] | no | 11/13/13 | 0.01 | no | 0.2 → 33.9 | 12.06 |
| m7 | 3 | 94 | 9.6/79.8/43.2 | 35.5 | [20.0, 20.0, 20.0, 79.8] | no | 11/13/13 | 0.07 | no | 0.2 → 33.6 | 12.06 |
| m8 | 2 | 89 | 9.9/61.9/43.4 | 24.23 | [18.9, 18.9, 18.9, 61.1] | **sí** | 11/13/13 | -0.01 | no | 0.2 → 33.9 | 12.08 |
| m9 | 0 | 180 | 9.7/78.9/78.9 | 31.63 | [16.0, 16.0, 78.9, 78.9] | no | 11/13/13 | 0.02 | no | 0.2 → 33.6 | 12.04 |
| n0 | 3 | 117 | 23.9/119.7/65.3 | 23.11 | [63.3, 79.0, 80.1, 106.7] | **sí** | 32/47/46 | -0.2 | no | 0.8 → 32.0 | 9.84 |
| n1 | 2 | 149 | 19.5/77.8/77.8 | 25.54 | [30.0, 48.8, 71.8, 75.8] | **sí** | 25/39/38 | 0.04 | no | 0.8 → 40.9 | 13.64 |
| n2 | 2 | 66 | 23.1/73.4/54.3 | 11.98 | [43.8, 46.2, 50.1, 53.3] | **sí** | 25/33/32 | -0.47 | no | 0.8 → 35.0 | 10.45 |
| n3 | 6 | 46 | 21.7/48.0/36.8 | 16.22 | [26.1, 31.1, 33.6, 36.1] | **sí** | 26/39/38 | 0.16 | no | 0.8 → 34.6 | 10.71 |
| servicio | 3 | 69 | 12.6/426.0/131.0 | 168.06 | [32.5, 41.2, 44.4, 50.6] | **sí** | 15/32/27 | 0.05 | no | 0.2 → 41.2 | 13.47 |

**Crece sin parar:** memoria de m0, memoria de m8, memoria de n0, memoria de n1, memoria de n2, memoria de n3, memoria de servicio
