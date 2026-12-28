# Comparación L1 / L2 en regtest

> **ES UN ENSAYO, NO UN RESULTADO DE LA TESIS.** Sirve para probar el método. Pocas repeticiones, una sola máquina y regtest.

> **La L2 no tiene la seguridad de la L1.** Es una L2 **federada, 11 de 15**: si 11 miembros se ponen de acuerdo, pueden robar los fondos. **No tiene salida unilateral** para el saldo de la L2: lo único que un usuario recupera sin pedir permiso es un depósito que todavía no se barrió (`docs/l2/federada.md`). En esta prueba la federación entera corre en **una sola máquina, con llaves de PRUEBA**, y los datos de las transacciones de la L2 no se publican en la L1: solo su raíz.

## Condiciones

- Máquina: Intel(R) Core(TM) i9-14900HX, 24 núcleos; Linux-6.18.33.2-microsoft-standard-WSL2-x86_64-with-glibc2.35.
- Corridas: 25 de 25 planeadas (0 fallidas), en orden aleatorio y en una sola sesión (semilla 2285053276), 5 por sistema. Cada una arranca un nodo regtest nuevo en 127.0.0.1 (y el servicio de la L2) y los apaga al terminar.
- Tasa usada en la L1 y en los lotes: **2 quanta/vB**, la mínima del nodo (tarifa base más propina mínima). La transferencia de la L1 es de 1 entrada y 2 salidas (pago y cambio) con la hoja 0x01 híbrida; la de la L2 es un pago de una cuenta a otra, firmado con la misma firma híbrida (Schnorr + ML-DSA-87).
- L1: 500 transferencias por corrida. L2: lotes de 1, 10, 100, 1000 transferencias, una sola cuenta que paga con nonces seguidos.
- La API del servicio tiene un tope de **1000 peticiones por minuto por IP** (el máximo que acepta su configuración). No se cambió ni se esquivó: el cliente espacia las peticiones (como mucho 990 por minuto), esa espera no cuenta como latencia y un rechazo por el tope (429) se anota. El lote de 1 000 coincide con `MAX_PENDIENTES`.
- Los bloques de regtest se minan a pedido. Los tiempos con bloques de 120 s (el intervalo de mainnet y testnet) son **cálculos**, no mediciones.

## Medido en regtest

Mediana; entre corchetes, mínimo y máximo de las repeticiones.

### Transacciones en la L1

| Transacción | Bytes | vB | Costo (C23) | Tarifa (quanta) |
|---|---|---|---|---|
| Transferencia en la L1 | 7 550 | 2 021 | 7 550 | 4 042 |
| Depósito (tx del usuario a su dirección de depósito) | 7 550 | 2 021 | — | 4 042 |
| Lote que barre un depósito | 162 772 | 40 854 | — | 81 708 |
| Lote base (solo acredita el depósito) | 81 437 | 20 478 | 81 437 | 40 956 |
| Lote con 1 transferencia | 81 437 | 20 478 | 81 437 | 40 956 |
| Lote con 10 transferencias | 81 437 | 20 478 | 81 437 | 40 956 |
| Lote con 100 transferencias | 81 437 | 20 478 | 81 437 | 40 956 |
| Lote con 1000 transferencias | 81 437 | 20 478 | 81 437 | 40 956 |
| Lote que paga un retiro | 81 493 | 20 534 | — | 41 068 |

Cada lote lleva 11 firmas ML-DSA-87 (las 11 de la federación): por eso mide unos 81 KB, y por eso no crece con las transferencias, que no se publican en la L1. La tarifa de cada lote la paga la federación con el sobrante del puente, nunca con el saldo de los usuarios.

### Rendimiento y latencia

| Sistema | tx/s | Latencia de aceptación (ms) | Hasta que está en un bloque minado a pedido (ms) |
|---|---|---|---|
| L1: `sendrawtransaction` de a una | 1 524 [1 337–1 548] (mempool) | 0.64 [0.634–0.724] | 62.6 [55.1–64.1] |
| L2, lote de 1: por la API | 133.8 [44.3–148.5] (**una sola petición, no es un ritmo**) | 7.26 [6.72–22.6] | 90.8 [87.0–93.3] |
| L2, lote de 10: por la API | 18.0 [17.1–18.0] (**mide el tope**) | 9.67 [8.44–34.8] | 96.8 [89.9–161.6] |
| L2, lote de 100: por la API | 16.5 [15.2–16.6] (**mide el tope**) | 21.4 [19.8–27.1] | 119.4 [117.2–125.5] |
| L2, lote de 1000: por la API | 7.56 [7.49–7.66] (**lo limita la latencia del servicio, por debajo del tope**) | 127.9 [120.5–131.6] | 594.6 [558.1–632.4] |

**Las tx/s por la API no son la capacidad de la L2.** Las limita el tope de peticiones por minuto: el espaciado las deja en unas 16.5 tx/s (algo más con lotes chicos, porque la primera petición no espera). Con un lote de 1 es una sola petición. Si la latencia de cada petición pasa del espaciado, el ritmo queda por debajo del tope y lo limita el propio servicio (la tabla siguiente muestra por qué). La capacidad del motor está más abajo.

| Lote | Latencia de `POST /tx` (ms): mediana | p95 | máx. | primer décimo | último décimo | Espera por el tope (s) | Rechazos 429 | Otros rechazos | `POST /armar` (ms) |
|---|---|---|---|---|---|---|---|---|---|
| 1 | 7.26 [6.72–22.6] | 7.26 [6.72–22.6] | 7.26 [6.72–22.6] | 7.26 [6.72–22.6] | 7.26 [6.72–22.6] | 0.166 [0.111–0.171] | 0 | 0 | 32.9 [29.7–51.2] |
| 10 | 9.67 [8.44–34.8] | 53.0 [9.53–91.0] | 53.0 [9.53–91.0] | 33.6 [7.67–91.0] | 9.62 [6.65–10.7] | 0.577 [0.323–0.63] | 0 | 0 | 41.8 [35.5–103.1] |
| 100 | 21.4 [19.8–27.1] | 34.1 [30.9–103.2] | 56.1 [33.8–123.4] | 28.0 [9.07–33.0] | 30.9 [29.1–32.3] | 3.89 [2.96–4.13] | 0 | 0 | 86.9 [83.6–92.9] |
| 1000 | 127.9 [120.5–131.6] | 233.0 [229.8–236.5] | 251.3 [247.4–268.2] | 20.2 [18.7–21.1] | 232.7 [229.8–236.4] | 6.01 [5.69–6.76] | 0 | 0 | 589.1 [554.0–627.1] |

`POST /tx` vuelve a aplicar todas las pendientes antes de aceptar una nueva, y las guarda en disco: su latencia crece con las pendientes (compárese el primer décimo con el último). Con muchas pendientes, eso limita el ritmo de la API más que el tope. Es así en el servicio; no se cambió.

### Motor de la L2, sin HTTP

`quantic-medicion l2-motor`: llama a `quantic-l2-federada` en el mismo proceso, en un hilo, con las transferencias ya firmadas (mediana de 3). Incluye verificar cada firma híbrida. No incluye la API, el disco, la firma del lote con 11 llaves ni la L1.

| Lote | Aplicar (tx/s) | Armar el lote (tx/s) | Verificar el lote (tx/s) |
|---|---|---|---|
| 1 | 4 363 [4 128–4 568] | 4 021 [3 846–4 244] | 4 059 [4 001–4 299] |
| 10 | 4 289 [4 017–4 385] | 4 119 [4 035–4 196] | 4 048 [3 939–4 135] |
| 100 | 4 120 [3 953–4 356] | 3 984 [3 674–4 132] | 3 986 [3 752–4 019] |
| 1000 | 4 295 [4 015–4 442] | 4 011 [3 767–4 085] | 3 995 [3 740–4 104] |

### Datos fuera de la L1

| Lote | Publicación del lote que guarda la federación (`GET /lote`), bytes | Por transferencia |
|---|---|---|
| 1 | 89 078 | 89 078 |
| 10 | 156 011 | 15 601 |
| 100 | 825 341 | 8 253 |
| 1000 | 7 518 641 | 7 519 |

Una transferencia firmada de la L2 mide 7 437 bytes (llave y firma híbridas). Esos datos los guarda la federación; en la L1 solo queda la raíz del lote. Sin ellos, nadie puede reconstruir el estado de la L2.

## Calculado a partir de lo medido

### Tabla L1 / L2

Por transferencia. Tiempos con bloques de 120 s. «M» es medido y «C» es calculado.

| Sistema | tx/s (M) | Bytes en la L1 (M en la L1; C en la L2) | vB en la L1 | Tarifa de la L1 en quanta | Aceptación (M) | Primera confirmación (C) | Definitiva, 21 conf. (C) |
|---|---|---|---|---|---|---|---|
| L1 | 1 524 aceptadas en la mempool, **no confirmadas**; capacidad por bloque (C): **4.41 tx/s con 4 MB y 8.82 con 8 MB** | 7 550 | 2 021 | 4 042 | 0.64 ms | ~2 min | ~42 min |
| L2, lote de 1 | API 133.8 (una sola petición, no es un ritmo); motor 4 363 | 81 437 | 20 478 | 40 956 | 7.26 ms (la federación) | ~2 min + espera del lote | ~42 min + espera del lote |
| L2, lote de 10 | API 18.0 (mide el tope); motor 4 289 | 8 144 | 2 048 | 4 096 | 9.67 ms (la federación) | ~2 min + espera del lote | ~42 min + espera del lote |
| L2, lote de 100 | API 16.5 (mide el tope); motor 4 120 | 814.4 | 204.8 | 409.6 | 21.4 ms (la federación) | ~2 min + espera del lote | ~42 min + espera del lote |
| L2, lote de 1000 | API 7.56 (lo limita la latencia del servicio, por debajo del tope); motor 4 295 | 81.4 | 20.5 | 41.0 | 127.9 ms (la federación) | ~2 min + espera del lote | ~42 min + espera del lote |

Las 1 524 tx/s de la L1 son transacciones que la mempool acepta por segundo, no confirmaciones. Lo que la L1 puede confirmar lo limita el espacio: 4.41 tx/s con bloques de 4 MB y 8.82 con 8 MB (sección «Capacidad por espacio en la L1» del informe).

- En la L2, «bytes en la L1» y «tarifa de la L1» son los del lote divididos entre sus transferencias. La tarifa la paga la federación; además, cada transferencia paga a la federación una tarifa de la L2 (en este ensayo, un parámetro: 1 000 quanta). Para cubrir lo que paga en la L1, la federación necesita cobrar por lo menos la tarifa del lote dividida entre sus transferencias.
- «Aceptación» en la L2 es que la federación la tomó como pendiente: es una promesa de la federación, no una confirmación. La transferencia queda en la L1 recién cuando el lote se confirma, y es definitiva a las 21 confirmaciones (reorganización máxima de 20, C16). «Espera del lote»: lo que tarde la federación en armar el próximo lote (`intervalo_lote_s`; en el ensayo, a pedido).
- La primera confirmación tarda en promedio un intervalo de bloque desde que la transacción llega a la mempool, si entra en el bloque siguiente.

### Capacidad por espacio en la L1

| | Por bloque de 4 MB (mínimo, C8) | tx/s con 4 MB | Por bloque de 8 MB (máximo) | tx/s con 8 MB |
|---|---|---|---|---|
| L1 (costo 7 550 por transferencia) | 529 | 4.41 | 1059 | 8.82 |
| L2 con lotes de 1000 (costo 81 437 por lote) | 49000 (49 lotes) | 408 | 98000 (98 lotes) | 817 |

Para la L2 es un techo solo por espacio en la L1: no cuenta el motor, la API, el tope de pendientes por lote ni que la federación sea una sola. El límite real lo pone lo más lento de todo eso.

### Depósito y retiro

| | Bytes en la L1 | Tarifa en quanta | Cómo se calcula |
|---|---|---|---|
| Depósito (D) | 7 550 | 4 042 | medido: la tx del usuario |
| Barrido (S) | 81 335 | 40 752 | lote que barre − lote base |
| Retiro (W) | 56.0 | 112.0 | lote que paga el retiro − lote base |
| **Total D + S + W** | **88 941** | **44 906** | |

Tiempos, con bloques de 120 s (calculados): un depósito se acredita después de que su tx tenga una confirmación, la federación lo barra y el barrido tenga 30 confirmaciones (D4): unos 62 min más dos esperas de lote. Un retiro sale en el próximo lote y es definitivo a las 21 confirmaciones: unos 42 min más la espera del lote.

### Cuándo compensa usar la L2

Se compara lo que se paga en la L1 por `n` transferencias:

- directas en la L1: `n · f₁`;
- por la L2, con lotes de `N`: `D + S + W + n · F_N / N`, donde `F_N` es la tarifa del lote con `N` transferencias, repartida entre ellas.

Compensa desde `n* = ⌈(D + S + W) / (f₁ − F_N / N)⌉`, si `f₁ > F_N / N`; si no, nunca. Lo mismo con bytes en vez de tarifas. No incluye la tarifa de la L2, que es un pago a la federación dentro de la L2, ni lo que vale confiar en ella.

| Lote N | F_N / N (quanta) | f₁ (quanta) | n* por tarifa | n* por bytes en la L1 |
|---|---|---|---|---|
| 1 | 40 956 | 4 042 | nunca | nunca |
| 10 | 4 096 | 4 042 | nunca | nunca |
| 100 | 409.6 | 4 042 | 13 | 14 |
| 1000 | 41.0 | 4 042 | 12 | 12 |

### Dispersión

CV (desviación / media) de lo que más varía. Los bytes y las tarifas no varían entre repeticiones: las firmas tienen largo fijo.

| Métrica | L1 | L2-1 | L2-10 | L2-100 | L2-1000 |
|---|---|---|---|---|---|
| tx/s (L1 mempool; L2 API) | 0.058 | 0.359 | 0.026 | 0.036 | 0.010 |
| latencia de aceptación | 0.057 | 0.680 | 0.706 | 0.127 | 0.034 |
| hasta el bloque a pedido | 0.062 | 0.028 | 0.282 | 0.028 | 0.047 |
| motor: aplicar | — | 0.040 | 0.033 | 0.042 | 0.038 |

## Datos

- `corridas.csv`: una fila por corrida, con todo lo medido.
- `plan.json`: la semilla, el orden y el tope; `parametros.json`: límites de bloque e intervalo, de `ChainParams`.
