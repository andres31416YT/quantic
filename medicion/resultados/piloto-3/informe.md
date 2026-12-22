# Piloto de medición: Quantic, control solo con Schnorr y bitcoind

> **ES UN PILOTO, NO EL RESULTADO DE LA TESIS.** Sirve para probar el método y estimar cuántas repeticiones hacen falta. Pocas repeticiones, una sola máquina y regtest: las cifras de abajo no deben citarse como resultado.

## Condiciones

- Máquina: Intel(R) Core(TM) i9-14900HX, 24 núcleos; Linux-6.18.33.2-microsoft-standard-WSL2-x86_64-with-glibc2.35.
- Corridas: 30 de 30 planeadas (0 fallidas), en orden aleatorio (semilla 1462969734). Cada corrida arranca nodos regtest nuevos en 127.0.0.1 y los apaga al terminar.
- Carga de 1 minuto al empezar cada corrida: entre 0.95 y 1.50 (el piloto espera a que baje del tope antes de cada una).
- Binarios en release. bitcoind: Bitcoin Core 32.1 (hash fijado en `.github/workflows/intercambio-btc.yml`).
- Carga: transacciones de 1 entrada y 2 salidas, firmadas antes de medir. Quantic: hoja 0x01 híbrida (Schnorr + ML-DSA-87). Control: la misma hoja solo con Schnorr (rama `experimental/solo-schnorr`, no segura). bitcoind: taproot por la llave (P2TR).
- Escenarios: **igual** (el mismo número de transacciones en un bloque) y **lleno** (más de las que caben; se mide lo que entró).
- En Quantic «lleno» quiere decir unos 4 MB, no 8: el límite de bloque es adaptativo (C8) y en una cadena regtest nueva la mediana es chica, así que el límite y la zona sin penalización quedan en el mínimo, 4 MB. En bitcoind regtest el tope es el de siempre, 4 millones de unidades de peso. Por eso, en Quantic, 500 transacciones ya ocupan casi todo el bloque.

## Diferencias de método que hay que tener en cuenta

- **Verificación.** Quantic (y el control) se mide fuera del nodo, repitiendo `verify_input` (la función del consenso) sobre todas las entradas del bloque, en un hilo, mediana de 3. bitcoind se mide dentro del nodo, con la línea «Verify N txins» de `-debug=bench` en un nodo con `-blocksonly=1 -par=1`, que no tiene las transacciones en su mempool ni en su caché de firmas. No es exactamente lo mismo: lo de bitcoind incluye algo de trabajo además de los scripts.
- **Latencia.** Tiempo desde que A empieza a minar el bloque hasta que B lo tiene como punta, con B consultando cada 1 ms por RPC. B ya tiene las transacciones en su mempool: se le mandan también por RPC, sin medir, porque los dos nodos limitan los anuncios de transacciones por par (defensa contra DoS) y con bloques llenos no le llegarían todas por la red.
- **Etapas.** B se conecta a A a través de un proxy TCP en 127.0.0.1 que anota la hora, el sentido y el tamaño de cada trozo. El P2P va cifrado en los dos programas, así que las etapas se deducen del sentido y del orden del tráfico. Antes de minar se espera a que el enlace pase 2 s sin tráfico.
- **Envío.** `sendrawtransaction` de a una, por una conexión persistente sin Nagle, al nodo A sin cartera cargada. Mide la aceptación en la mempool (incluida la verificación), no la capacidad de la red.
- Con 5 repeticiones, el p95 es casi el máximo: no hay que leerlo como un percentil fino.
- bitcoind corre con `-checkmempool=0 -checkblockindex=0`. En regtest Bitcoin Core revisa por defecto toda la mempool después de cada transacción, una comprobación de depuración que hace cada envío O(tamaño de la mempool). Quantic no tiene nada parecido.

## Resultados del piloto (media ± desviación; mediana y p95 en la latencia)

### Escenario «igual»

| Métrica | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| bytes por transacción (= por entrada) | 7 550 ± 0 [n=5] | 327.0 ± 0 [n=5] | 205.0 ± 0 [n=5] |
| vbytes por transacción | 2 021 ± 0 [n=5] | 216.0 ± 0 [n=5] | 154.0 ± 0 [n=5] |
| envío: tx/s aceptadas por la mempool | 1 489 ± 40.1 [n=5] | 3 068 ± 156.3 [n=5] | 2 190 ± 65.1 [n=5] |
| envío: bytes/s aceptados | 11 242 482 ± 302 963 [n=5] | 1 003 208 ± 51 097 [n=5] | 448 950 ± 13 345 [n=5] |
| latencia de propagación del bloque (ms) | 126.0 ± 8.4 (med. 122.3, p95 140.7) [n=5] | 31.5 ± 5.21 (med. 29.8, p95 40.7) [n=5] | 4.06 ± 0.669 (med. 3.8, p95 5.21) [n=5] |
| verificación del bloque, 1 hilo (ms) | 120.6 ± 3.88 [n=5] | 23.6 ± 1.42 [n=5] | 12.3 ± 1.83 [n=5] |
| verificación por entrada, 1 hilo (µs) | 241.3 ± 7.76 [n=5] | 47.3 ± 2.85 [n=5] | 24.5 ± 3.66 [n=5] |
| transacciones en el bloque | 500.0 ± 0 [n=5] | 500.0 ± 0 [n=5] | 500.0 ± 0 [n=5] |

### Escenario «lleno»

| Métrica | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| bytes por transacción (= por entrada) | 7 550 ± 0 [n=5] | 327.0 ± 0 [n=5] | 205.0 ± 0 [n=5] |
| vbytes por transacción | 2 021 ± 0 [n=5] | 216.0 ± 0 [n=5] | 154.0 ± 0 [n=5] |
| envío: tx/s aceptadas por la mempool | 1 423 ± 77.1 [n=5] | 3 083 ± 168.8 [n=5] | 2 195 ± 112.9 [n=5] |
| envío: bytes/s aceptados | 10 741 617 ± 582 222 [n=5] | 1 008 258 ± 55 210 [n=5] | 449 894 ± 23 138 [n=5] |
| latencia de propagación del bloque (ms) | 132.8 ± 5.43 (med. 130.8, p95 142.4) [n=5] | 591.8 ± 28.6 (med. 591.6, p95 633.8) [n=5] | 42.9 ± 2.39 (med. 44.1, p95 45.1) [n=5] |
| verificación del bloque, 1 hilo (ms) | 128.6 ± 6.31 [n=5] | 566.8 ± 21.5 [n=5] | 154.3 ± 2.71 [n=5] |
| verificación por entrada, 1 hilo (µs) | 246.9 ± 12.1 [n=5] | 47.1 ± 1.79 [n=5] | 23.8 ± 0.418 [n=5] |
| transacciones en el bloque | 521.0 ± 0 [n=5] | 12 032 ± 0 [n=5] | 6 480 ± 0 [n=5] |

## Etapas de la latencia (mediana; entre corchetes, mínimo y máximo), en ms

### Escenario «igual»

| Etapa | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| llamada que mina (armar y conectar el bloque en A) | 55.6 [54.3–68.8] | 15.1 [14.0–26.3] | 2.75 [2.57–3.46] |
| desde que empieza a minar hasta el primer byte de A a B | 55.5 [54.1–69.1] | 14.9 [13.9–26.6] | 1.47 [1.43–2.61] |
| del anuncio al pedido de B | 0.431 [0.354–0.706] | 0.413 [0.312–0.883] | — |
| del pedido al último byte de A | 10.3 [8.96–11.8] | 1.09 [1.02–1.33] | 0 [0–0] |
| del último byte a la nueva punta en B (reconstruir y validar) | 56.3 [55.2–60.1] | 12.4 [12.1–14.0] | 2.37 [2.11–2.59] |
| del anuncio a la nueva punta | 66.9 [66.1–71.6] | 14.5 [13.6–15.6] | 2.37 [2.11–2.59] |
| de punta a punta | 122.3 [120.9–140.7] | 29.8 [27.5–40.7] | 3.8 [3.58–5.21] |

### Escenario «lleno»

| Etapa | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| llamada que mina (armar y conectar el bloque en A) | 58.9 [58.3–65.5] | 283.9 [273.7–308.5] | 34.4 [32.2–36.3] |
| desde que empieza a minar hasta el primer byte de A a B | 59.1 [58.2–65.6] | 283.8 [273.5–308.6] | 17.4 [15.9–19.0] |
| del anuncio al pedido de B | 0.69 [0.326–0.853] | 0.411 [0.391–0.541] | — |
| del pedido al último byte de A | 10.2 [9.55–11.7] | 19.0 [16.9–257.6] | 0.621 [0.358–1.25] |
| del último byte a la nueva punta en B (reconstruir y validar) | 61.2 [59.1–64.4] | 274.1 [50.9–302.6] | 24.8 [23.0–27.3] |
| del anuncio a la nueva punta | 72.3 [70.0–76.8] | 307.9 [285.1–325.2] | 26.0 [23.6–27.7] |
| de punta a punta | 130.8 [129.2–142.4] | 591.6 [564.9–633.8] | 44.1 [39.7–45.1] |

## Piloto 3: con el anuncio inmediato (#131) y `TCP_NODELAY` con una escritura por trama (#132)

Binarios de una rama temporal (main 28f1187 + #131 + #132) y de `experimental/solo-schnorr`
(790d63d), que tiene los mismos dos cambios. La firma sigue siendo la única diferencia entre
`quantic` y `solo-schnorr`. bitcoind es el mismo de siempre (32.1, con `-checkmempool=0`). El
método es igual al del piloto 2: 30 corridas, 5 por escenario, en orden aleatorio y con la máquina
sin otra carga. **Sigue siendo un piloto, no el resultado de la tesis.**

### Latencia por etapas, antes (piloto 2) y después (piloto 3)

Mediana en ms, y entre corchetes el mínimo y el máximo.

| Quantic, «igual» | Antes | Después |
|---|---|---|
| desde que empieza a minar hasta el anuncio | 61,1 [53,8–177,4] | 55,5 [54,1–69,1] |
| del anuncio al pedido de B | 41,1 [0,7–46,4] | 0,4 [0,4–0,7] |
| del pedido al último byte de A | 53,2 [9,8–56,0] | 10,3 [9,0–11,8] |
| del último byte a la punta en B (validar) | 53,2 [50,3–62,1] | 56,3 [55,2–60,1] |
| del anuncio a la punta | 147,5 [66,0–157,3] | 66,9 [66,1–71,6] |
| **de punta a punta** | **212,9 [162,1–327,3]** | **122,3 [120,9–140,7]** |

| De punta a punta (mediana, ms) | Antes | Después |
|---|---|---|
| quantic «igual» | 212,9 | 122,3 |
| quantic «lleno» | 221,5 | 130,8 |
| solo-schnorr «igual» | 148,4 | 29,8 |
| solo-schnorr «lleno» | 609,0 | 591,6 |
| bitcoind «igual» | 3,9 | 3,8 |
| bitcoind «lleno» | 38,0 | 44,1 |

- **La espera hasta el anuncio desapareció.** Desde que vuelve la llamada que mina, el anuncio
  sale en menos de 0,4 ms en todas las corridas de Quantic (antes, hasta 125 ms).
- **Las esperas de ~40 ms desaparecieron.** Del anuncio al pedido, 0,3–0,9 ms; la recepción en
  Quantic pasa de ~53 a ~10 ms.
- **La validación no cambia** (Quantic «igual»: de 53 a 56 ms), como se esperaba: ninguno de los
  dos cambios toca la verificación.
- En «lleno» del control solo con Schnorr manda el tiempo de minar (~284 ms) y el de validar 12 032
  entradas, así que la mejora casi no se ve.
- bitcoind no cambió, y en «lleno» dio unos 6 ms más que en el piloto 2: los dos pilotos se
  corrieron en sesiones distintas. **Solo se deben comparar sistemas medidos en la misma sesión**,
  con el orden aleatorio, como hace el piloto.
- En «lleno» del control, una corrida mezcló recepción y validación: la recepción dio 257,6 ms y
  la validación 50,9. Con un bloque compacto grande, la regla que separa las etapas por el último
  byte de A no siempre acierta, y por eso el CV de la validación sale alto (0,44). La latencia
  desde el anuncio, que no depende de esa separación, tiene un CV de 0,052.

### Repeticiones propuestas para la tesis (recalculadas)

Con un IC del 95 % y un margen de ±5 %, ahora casi todo pide 5–10 repeticiones (antes, la latencia
de Quantic pedía 109–145). Lo que sigue pidiendo más:

| Sistema y escenario | Métrica | Media | CV | Repeticiones (±5 %) |
|---|---|---|---|---|
| solo-schnorr «igual» | latencia de punta a punta | 31,5 ms | 0,165 | 43 |
| bitcoind «igual» | latencia de punta a punta | 4,1 ms | 0,165 | 42 |
| bitcoind «igual» | verificación por entrada | 24,5 µs | 0,149 | 35 |
| solo-schnorr «lleno» | validación (separada por etapas) | 236 ms | 0,443 | 302, por el problema del método descrito arriba |

Propuesta: **40 repeticiones por escenario para todas las métricas**, que cubren los tres primeros
casos con ±5 %.

- Si se acepta un margen **absoluto** para lo que mide pocos milisegundos (por ejemplo, ±0,5 ms en
  la latencia de bitcoind «igual»), alcanza con menos.
- Para la validación en «lleno» del control conviene informar la latencia desde el anuncio, o
  mejorar la regla que separa las etapas, en vez de subir las repeticiones.
- Esto reemplaza la propuesta provisional de 20 y 40. Vale con #131 y #132 en el nodo: si no se
  fusionan, vuelve a valer lo del piloto 2.

## Cuántas repeticiones harían falta

Para un intervalo de confianza del 95 % con un margen de ±5 % de la media: n = ⌈(1,96 · CV / 0,05)²⌉, con el coeficiente de variación (CV) del piloto. Si el CV es muy chico, alcanza con las 5 del piloto.

| Sistema | Escenario | Métrica | CV | Repeticiones |
|---|---|---|---|---|
| bitcoind | igual | bytes por transacción (= por entrada) | 0.000 | 5 |
| bitcoind | igual | vbytes por transacción | 0.000 | 5 |
| bitcoind | igual | envío: tx/s aceptadas por la mempool | 0.030 | 5 |
| bitcoind | igual | envío: bytes/s aceptados | 0.030 | 5 |
| bitcoind | igual | latencia de propagación del bloque (ms) | 0.165 | 42 |
| bitcoind | igual | verificación del bloque, 1 hilo (ms) | 0.149 | 35 |
| bitcoind | igual | verificación por entrada, 1 hilo (µs) | 0.149 | 35 |
| bitcoind | igual | minado_ms | 0.123 | 24 |
| bitcoind | igual | espera_anuncio_ms | -0.173 | 47 |
| bitcoind | igual | recepcion_ms | 0.000 | 5 |
| bitcoind | igual | validacion_ms | 0.080 | 10 |
| bitcoind | igual | latencia_desde_anuncio_ms | 0.080 | 10 |
| bitcoind | igual | hasta_anuncio_ms | 0.292 | 132 |
| bitcoind | lleno | bytes por transacción (= por entrada) | 0.000 | 5 |
| bitcoind | lleno | vbytes por transacción | 0.000 | 5 |
| bitcoind | lleno | envío: tx/s aceptadas por la mempool | 0.051 | 5 |
| bitcoind | lleno | envío: bytes/s aceptados | 0.051 | 5 |
| bitcoind | lleno | latencia de propagación del bloque (ms) | 0.056 | 5 |
| bitcoind | lleno | verificación del bloque, 1 hilo (ms) | 0.018 | 5 |
| bitcoind | lleno | verificación por entrada, 1 hilo (µs) | 0.018 | 5 |
| bitcoind | lleno | minado_ms | 0.044 | 5 |
| bitcoind | lleno | espera_anuncio_ms | -0.035 | 5 |
| bitcoind | lleno | recepcion_ms | 0.502 | 388 |
| bitcoind | lleno | validacion_ms | 0.070 | 8 |
| bitcoind | lleno | latencia_desde_anuncio_ms | 0.068 | 8 |
| bitcoind | lleno | hasta_anuncio_ms | 0.076 | 9 |
| quantic | igual | bytes por transacción (= por entrada) | 0.000 | 5 |
| quantic | igual | vbytes por transacción | 0.000 | 5 |
| quantic | igual | envío: tx/s aceptadas por la mempool | 0.027 | 5 |
| quantic | igual | envío: bytes/s aceptados | 0.027 | 5 |
| quantic | igual | latencia de propagación del bloque (ms) | 0.067 | 7 |
| quantic | igual | verificación del bloque, 1 hilo (ms) | 0.032 | 5 |
| quantic | igual | verificación por entrada, 1 hilo (µs) | 0.032 | 5 |
| quantic | igual | minado_ms | 0.106 | 18 |
| quantic | igual | espera_anuncio_ms | 126.391 | 24547525 |
| quantic | igual | anuncio_a_pedido_ms | 0.282 | 123 |
| quantic | igual | recepcion_ms | 0.100 | 16 |
| quantic | igual | validacion_ms | 0.038 | 5 |
| quantic | igual | latencia_desde_anuncio_ms | 0.035 | 5 |
| quantic | igual | hasta_anuncio_ms | 0.109 | 19 |
| quantic | lleno | bytes por transacción (= por entrada) | 0.000 | 5 |
| quantic | lleno | vbytes por transacción | 0.000 | 5 |
| quantic | lleno | envío: tx/s aceptadas por la mempool | 0.054 | 5 |
| quantic | lleno | envío: bytes/s aceptados | 0.054 | 5 |
| quantic | lleno | latencia de propagación del bloque (ms) | 0.041 | 5 |
| quantic | lleno | verificación del bloque, 1 hilo (ms) | 0.049 | 5 |
| quantic | lleno | verificación por entrada, 1 hilo (µs) | 0.049 | 5 |
| quantic | lleno | minado_ms | 0.050 | 5 |
| quantic | lleno | espera_anuncio_ms | 6.533 | 65593 |
| quantic | lleno | anuncio_a_pedido_ms | 0.303 | 142 |
| quantic | lleno | recepcion_ms | 0.080 | 10 |
| quantic | lleno | validacion_ms | 0.032 | 5 |
| quantic | lleno | latencia_desde_anuncio_ms | 0.036 | 5 |
| quantic | lleno | hasta_anuncio_ms | 0.051 | 5 |
| solo-schnorr | igual | bytes por transacción (= por entrada) | 0.000 | 5 |
| solo-schnorr | igual | vbytes por transacción | 0.000 | 5 |
| solo-schnorr | igual | envío: tx/s aceptadas por la mempool | 0.051 | 5 |
| solo-schnorr | igual | envío: bytes/s aceptados | 0.051 | 5 |
| solo-schnorr | igual | latencia de propagación del bloque (ms) | 0.165 | 43 |
| solo-schnorr | igual | verificación del bloque, 1 hilo (ms) | 0.060 | 6 |
| solo-schnorr | igual | verificación por entrada, 1 hilo (µs) | 0.060 | 6 |
| solo-schnorr | igual | minado_ms | 0.306 | 145 |
| solo-schnorr | igual | espera_anuncio_ms | -4.909 | 37035 |
| solo-schnorr | igual | anuncio_a_pedido_ms | 0.446 | 307 |
| solo-schnorr | igual | recepcion_ms | 0.115 | 21 |
| solo-schnorr | igual | validacion_ms | 0.069 | 8 |
| solo-schnorr | igual | latencia_desde_anuncio_ms | 0.054 | 5 |
| solo-schnorr | igual | hasta_anuncio_ms | 0.318 | 156 |
| solo-schnorr | lleno | bytes por transacción (= por entrada) | 0.000 | 5 |
| solo-schnorr | lleno | vbytes por transacción | 0.000 | 5 |
| solo-schnorr | lleno | envío: tx/s aceptadas por la mempool | 0.055 | 5 |
| solo-schnorr | lleno | envío: bytes/s aceptados | 0.055 | 5 |
| solo-schnorr | lleno | latencia de propagación del bloque (ms) | 0.048 | 5 |
| solo-schnorr | lleno | verificación del bloque, 1 hilo (ms) | 0.038 | 5 |
| solo-schnorr | lleno | verificación por entrada, 1 hilo (µs) | 0.038 | 5 |
| solo-schnorr | lleno | minado_ms | 0.047 | 5 |
| solo-schnorr | lleno | espera_anuncio_ms | 6.652 | 67991 |
| solo-schnorr | lleno | anuncio_a_pedido_ms | 0.145 | 33 |
| solo-schnorr | lleno | recepcion_ms | 1.596 | 3914 |
| solo-schnorr | lleno | validacion_ms | 0.443 | 302 |
| solo-schnorr | lleno | latencia_desde_anuncio_ms | 0.052 | 5 |
| solo-schnorr | lleno | hasta_anuncio_ms | 0.047 | 5 |

**La métrica más variable es la espera_anuncio_ms (quantic, «igual»): pide 24547525 repeticiones.** Sin contar la latencia, ninguna métrica pide más de 24547525. Antes de fijar el número para la tesis conviene ver de dónde sale la dispersión de la latencia (por ejemplo, con marcas de tiempo en los registros de los dos nodos): si es del método de medición y se puede reducir, harán falta muchas menos repeticiones; si no, hay que planear al menos ese número por escenario, con el orden aleatorio y la máquina sin otra carga.

## Datos

- `corridas.csv`: una fila por corrida, con todas las métricas.
- `resumen.csv`: media, desviación, CV, mediana, p95, mínimo, máximo y repeticiones necesarias por sistema, escenario y métrica.
- `plan.json`: la semilla y el orden de las corridas.
