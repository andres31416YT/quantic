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
- **En «lleno», la latencia que se compara es la que va desde el anuncio**, en los tres sistemas. Las etapas se conservan, pero ahí la recepción y la validación no se pueden separar bien. El proxy no ve los mensajes, porque el P2P va cifrado en Quantic y en bitcoind (transporte v2, el de Bitcoin Core 32 por defecto). Por eso la frontera se pone en el último trozo de A a B antes de la nueva punta. Cualquier otro mensaje de A que llegue mientras B valida (un ping, un anuncio, la respuesta a un pedido de transacciones que faltaban) corre esa frontera hacia adelante, y parte de la validación queda contada como recepción. Con un bloque chico la validación dura pocos milisegundos y casi no pasa; con uno lleno dura cientos y pasa a veces. Separarlas bien exigiría descifrar el tráfico o marcas de tiempo dentro de los nodos, que hoy no hay. La latencia desde el anuncio es la suma de las dos y no depende de esa frontera.
- bitcoind corre con `-checkmempool=0 -checkblockindex=0`. En regtest Bitcoin Core revisa por defecto toda la mempool después de cada transacción, una comprobación de depuración que hace cada envío O(tamaño de la mempool). Quantic no tiene nada parecido.

## Resultados del piloto (media ± desviación; mediana y p95 en la latencia)

### Escenario «igual»

| Métrica | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| bytes por transacción (= por entrada) | 7 550 ± 0 [n=5] | 327.0 ± 0 [n=5] | 205.0 ± 0 [n=5] |
| vbytes por transacción | 2 021 ± 0 [n=5] | 216.0 ± 0 [n=5] | 154.0 ± 0 [n=5] |
| envío: tx/s aceptadas por la mempool | 1 489 ± 40.1 [n=5] | 3 068 ± 156.3 [n=5] | 2 190 ± 65.1 [n=5] |
| envío: bytes/s aceptados | 11 242 482 ± 302 963 [n=5] | 1 003 208 ± 51 097 [n=5] | 448 950 ± 13 345 [n=5] |
| latencia de propagación del bloque, de punta a punta (ms) | 126.0 ± 8.4 (med. 122.3, p95 140.7) [n=5] | 31.5 ± 5.21 (med. 29.8, p95 40.7) [n=5] | 4.06 ± 0.669 (med. 3.8, p95 5.21) [n=5] |
| latencia desde el anuncio hasta la punta en B (ms) | 68.1 ± 2.4 (med. 66.9, p95 71.6) [n=5] | 14.5 ± 0.781 (med. 14.5, p95 15.6) [n=5] | 2.33 ± 0.186 (med. 2.37, p95 2.59) [n=5] |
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
| latencia de propagación del bloque, de punta a punta (ms) | 132.8 ± 5.43 (med. 130.8, p95 142.4) [n=5] | 591.8 ± 28.6 (med. 591.6, p95 633.8) [n=5] | 42.9 ± 2.39 (med. 44.1, p95 45.1) [n=5] |
| latencia desde el anuncio hasta la punta en B (ms) | 72.5 ± 2.59 (med. 72.3, p95 76.8) [n=5] | 303.7 ± 15.8 (med. 307.9, p95 325.2) [n=5] | 25.4 ± 1.73 (med. 26.0, p95 27.7) [n=5] |
| verificación del bloque, 1 hilo (ms) | 128.6 ± 6.31 [n=5] | 566.8 ± 21.5 [n=5] | 154.3 ± 2.71 [n=5] |
| verificación por entrada, 1 hilo (µs) | 246.9 ± 12.1 [n=5] | 47.1 ± 1.79 [n=5] | 23.8 ± 0.418 [n=5] |
| transacciones en el bloque | 521.0 ± 0 [n=5] | 12 032 ± 0 [n=5] | 6 480 ± 0 [n=5] |

## Etapas de la latencia (mediana; entre corchetes, mínimo y máximo), en ms

### Escenario «igual»

| Etapa | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| llamada que mina (armar y conectar el bloque en A) | 55.6 [54.3–68.8] | 15.1 [14.0–26.3] | 2.75 [2.57–3.46] |
| desde que empieza a minar hasta el primer byte de A a B | 55.5 [54.1–69.1] | 14.9 [13.9–26.6] | 1.47 [1.43–2.61] |
| desde que vuelve la llamada que mina hasta ese primer byte | -0.149 [-0.197–0.382] | -0.125 [-0.14–0.306] | -1.1 [-1.35–-0.841] |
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
| desde que vuelve la llamada que mina hasta ese primer byte | 0.121 [-0.148–0.142] | 0.118 [-0.157–0.162] | -17.1 [-17.9–-16.3] |
| del anuncio al pedido de B | 0.69 [0.326–0.853] | 0.411 [0.391–0.541] | — |
| del pedido al último byte de A | 10.2 [9.55–11.7] | 19.0 [16.9–257.6] | 0.621 [0.358–1.25] |
| del último byte a la nueva punta en B (reconstruir y validar) | 61.2 [59.1–64.4] | 274.1 [50.9–302.6] | 24.8 [23.0–27.3] |
| del anuncio a la nueva punta | 72.3 [70.0–76.8] | 307.9 [285.1–325.2] | 26.0 [23.6–27.7] |
| de punta a punta | 130.8 [129.2–142.4] | 591.6 [564.9–633.8] | 44.1 [39.7–45.1] |

## Piloto 3: con el anuncio inmediato (#131) y `TCP_NODELAY` con una escritura por trama (#132)

Corresponde al nodo con #131 y #132 ya fusionados en main. Se midió antes de fusionarlos, con
una rama temporal (main 28f1187 + #131 + #132), cuyo código es el mismo que el de main después de
las dos fusiones. El control es `experimental/solo-schnorr` (790d63d), que tiene los mismos dos
cambios: la firma sigue siendo la única diferencia entre `quantic` y `solo-schnorr`. bitcoind es el mismo de siempre (32.1, con `-checkmempool=0`). El
método es igual al del piloto 2: 30 corridas, 5 por escenario, en orden aleatorio y con la máquina
sin otra carga. **Es un ensayo, no un resultado de la tesis.**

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
  la validación 50,9. Por eso el CV de la validación sale alto (0,44). La sección de método del
  informe explica por qué en «lleno» no se pueden separar.

### Escenario «lleno»: latencia desde el anuncio hasta la punta en B

En «lleno» esta es la latencia que se compara, en los tres sistemas. Mediana en ms, entre
corchetes el mínimo y el máximo, y el CV.

| Sistema | Antes (piloto 2) | Después (piloto 3) | CV después |
|---|---|---|---|
| quantic | 157,0 [110,0–158,2] | 72,3 [70,0–76,8] | 0,036 |
| solo-schnorr | 332,7 [272,4–391,4] | 307,9 [285,1–325,2] | 0,052 |
| bitcoind | 21,8 [20,8–23,6] | 26,0 [23,6–27,7] | 0,068 |

Las etapas por separado quedan en el informe y en `corridas.csv`.

### Repeticiones para la tesis

Con un IC del 95 % y un margen de ±5 %, casi todo pide ahora entre 5 y 10 repeticiones (antes, la
latencia de Quantic pedía entre 109 y 145). Lo que más pide:

| Sistema y escenario | Métrica | Media | CV | Repeticiones (±5 %) |
|---|---|---|---|---|
| solo-schnorr «igual» | latencia de punta a punta | 31,5 ms | 0,165 | 43 |
| bitcoind «igual» | latencia de punta a punta | 4,1 ms | 0,165 | 42 |
| bitcoind «igual» | verificación por entrada | 24,5 µs | 0,149 | 35 |

En «lleno», la validación separada por etapas no se usa para comparar, así que su CV (0,44 en el
control) no cuenta.

**Quedan fijadas 40 repeticiones por combinación: 3 sistemas × 2 escenarios × 40 = 240 corridas**,
en una sola sesión y en orden aleatorio. Con ±5 %, 40 cubren casi todo. Las dos latencias de «igual»
que piden 42 y 43 son de pocos milisegundos: con 40, su margen queda en ±5,1 %. Las 240 corridas
todavía no se hicieron.

## Cuántas repeticiones harían falta

Para un intervalo de confianza del 95 % con un margen de ±5 % de la media: n = ⌈(1,96 · CV / 0,05)²⌉, con el coeficiente de variación (CV) del piloto. Si el CV es muy chico, alcanza con las 5 del piloto. Solo cuentan las métricas que se comparan; las etapas de la latencia son informativas. La espera desde que vuelve la llamada que mina tiene una media cerca de 0 (puede ser negativa), así que su CV no dice nada.

| Sistema | Escenario | Métrica | CV | Repeticiones | ¿Cuenta? |
|---|---|---|---|---|---|
| bitcoind | igual | bytes por transacción (= por entrada) | 0.000 | 5 | sí |
| bitcoind | igual | vbytes por transacción | 0.000 | 5 | sí |
| bitcoind | igual | envío: tx/s aceptadas por la mempool | 0.030 | 5 | sí |
| bitcoind | igual | envío: bytes/s aceptados | 0.030 | 5 | sí |
| bitcoind | igual | latencia de propagación del bloque, de punta a punta (ms) | 0.165 | 42 | sí |
| bitcoind | igual | verificación del bloque, 1 hilo (ms) | 0.149 | 35 | sí |
| bitcoind | igual | verificación por entrada, 1 hilo (µs) | 0.149 | 35 | sí |
| bitcoind | igual | llamada que mina (armar y conectar el bloque en A) | 0.123 | 24 | no (etapa) |
| bitcoind | igual | desde que vuelve la llamada que mina hasta ese primer byte | -0.173 | — | no (etapa) |
| bitcoind | igual | del pedido al último byte de A | 0.000 | 5 | no (etapa) |
| bitcoind | igual | del último byte a la nueva punta en B (reconstruir y validar) | 0.080 | 10 | no (etapa) |
| bitcoind | igual | latencia desde el anuncio hasta la punta en B (ms) | 0.080 | 10 | sí |
| bitcoind | igual | desde que empieza a minar hasta el primer byte de A a B | 0.292 | 132 | no (etapa) |
| bitcoind | lleno | bytes por transacción (= por entrada) | 0.000 | 5 | sí |
| bitcoind | lleno | vbytes por transacción | 0.000 | 5 | sí |
| bitcoind | lleno | envío: tx/s aceptadas por la mempool | 0.051 | 5 | sí |
| bitcoind | lleno | envío: bytes/s aceptados | 0.051 | 5 | sí |
| bitcoind | lleno | latencia de propagación del bloque, de punta a punta (ms) | 0.056 | 5 | sí |
| bitcoind | lleno | verificación del bloque, 1 hilo (ms) | 0.018 | 5 | sí |
| bitcoind | lleno | verificación por entrada, 1 hilo (µs) | 0.018 | 5 | sí |
| bitcoind | lleno | llamada que mina (armar y conectar el bloque en A) | 0.044 | 5 | no (etapa) |
| bitcoind | lleno | desde que vuelve la llamada que mina hasta ese primer byte | -0.035 | — | no (etapa) |
| bitcoind | lleno | del pedido al último byte de A | 0.502 | 388 | no (etapa) |
| bitcoind | lleno | del último byte a la nueva punta en B (reconstruir y validar) | 0.070 | 8 | no (etapa) |
| bitcoind | lleno | latencia desde el anuncio hasta la punta en B (ms) | 0.068 | 8 | sí |
| bitcoind | lleno | desde que empieza a minar hasta el primer byte de A a B | 0.076 | 9 | no (etapa) |
| quantic | igual | bytes por transacción (= por entrada) | 0.000 | 5 | sí |
| quantic | igual | vbytes por transacción | 0.000 | 5 | sí |
| quantic | igual | envío: tx/s aceptadas por la mempool | 0.027 | 5 | sí |
| quantic | igual | envío: bytes/s aceptados | 0.027 | 5 | sí |
| quantic | igual | latencia de propagación del bloque, de punta a punta (ms) | 0.067 | 7 | sí |
| quantic | igual | verificación del bloque, 1 hilo (ms) | 0.032 | 5 | sí |
| quantic | igual | verificación por entrada, 1 hilo (µs) | 0.032 | 5 | sí |
| quantic | igual | llamada que mina (armar y conectar el bloque en A) | 0.106 | 18 | no (etapa) |
| quantic | igual | desde que vuelve la llamada que mina hasta ese primer byte | 126.391 | — | no (etapa) |
| quantic | igual | del anuncio al pedido de B | 0.282 | 123 | no (etapa) |
| quantic | igual | del pedido al último byte de A | 0.100 | 16 | no (etapa) |
| quantic | igual | del último byte a la nueva punta en B (reconstruir y validar) | 0.038 | 5 | no (etapa) |
| quantic | igual | latencia desde el anuncio hasta la punta en B (ms) | 0.035 | 5 | sí |
| quantic | igual | desde que empieza a minar hasta el primer byte de A a B | 0.109 | 19 | no (etapa) |
| quantic | lleno | bytes por transacción (= por entrada) | 0.000 | 5 | sí |
| quantic | lleno | vbytes por transacción | 0.000 | 5 | sí |
| quantic | lleno | envío: tx/s aceptadas por la mempool | 0.054 | 5 | sí |
| quantic | lleno | envío: bytes/s aceptados | 0.054 | 5 | sí |
| quantic | lleno | latencia de propagación del bloque, de punta a punta (ms) | 0.041 | 5 | sí |
| quantic | lleno | verificación del bloque, 1 hilo (ms) | 0.049 | 5 | sí |
| quantic | lleno | verificación por entrada, 1 hilo (µs) | 0.049 | 5 | sí |
| quantic | lleno | llamada que mina (armar y conectar el bloque en A) | 0.050 | 5 | no (etapa) |
| quantic | lleno | desde que vuelve la llamada que mina hasta ese primer byte | 6.533 | — | no (etapa) |
| quantic | lleno | del anuncio al pedido de B | 0.303 | 142 | no (etapa) |
| quantic | lleno | del pedido al último byte de A | 0.080 | 10 | no (etapa) |
| quantic | lleno | del último byte a la nueva punta en B (reconstruir y validar) | 0.032 | 5 | no (etapa) |
| quantic | lleno | latencia desde el anuncio hasta la punta en B (ms) | 0.036 | 5 | sí |
| quantic | lleno | desde que empieza a minar hasta el primer byte de A a B | 0.051 | 5 | no (etapa) |
| solo-schnorr | igual | bytes por transacción (= por entrada) | 0.000 | 5 | sí |
| solo-schnorr | igual | vbytes por transacción | 0.000 | 5 | sí |
| solo-schnorr | igual | envío: tx/s aceptadas por la mempool | 0.051 | 5 | sí |
| solo-schnorr | igual | envío: bytes/s aceptados | 0.051 | 5 | sí |
| solo-schnorr | igual | latencia de propagación del bloque, de punta a punta (ms) | 0.165 | 43 | sí |
| solo-schnorr | igual | verificación del bloque, 1 hilo (ms) | 0.060 | 6 | sí |
| solo-schnorr | igual | verificación por entrada, 1 hilo (µs) | 0.060 | 6 | sí |
| solo-schnorr | igual | llamada que mina (armar y conectar el bloque en A) | 0.306 | 145 | no (etapa) |
| solo-schnorr | igual | desde que vuelve la llamada que mina hasta ese primer byte | -4.909 | — | no (etapa) |
| solo-schnorr | igual | del anuncio al pedido de B | 0.446 | 307 | no (etapa) |
| solo-schnorr | igual | del pedido al último byte de A | 0.115 | 21 | no (etapa) |
| solo-schnorr | igual | del último byte a la nueva punta en B (reconstruir y validar) | 0.069 | 8 | no (etapa) |
| solo-schnorr | igual | latencia desde el anuncio hasta la punta en B (ms) | 0.054 | 5 | sí |
| solo-schnorr | igual | desde que empieza a minar hasta el primer byte de A a B | 0.318 | 156 | no (etapa) |
| solo-schnorr | lleno | bytes por transacción (= por entrada) | 0.000 | 5 | sí |
| solo-schnorr | lleno | vbytes por transacción | 0.000 | 5 | sí |
| solo-schnorr | lleno | envío: tx/s aceptadas por la mempool | 0.055 | 5 | sí |
| solo-schnorr | lleno | envío: bytes/s aceptados | 0.055 | 5 | sí |
| solo-schnorr | lleno | latencia de propagación del bloque, de punta a punta (ms) | 0.048 | 5 | sí |
| solo-schnorr | lleno | verificación del bloque, 1 hilo (ms) | 0.038 | 5 | sí |
| solo-schnorr | lleno | verificación por entrada, 1 hilo (µs) | 0.038 | 5 | sí |
| solo-schnorr | lleno | llamada que mina (armar y conectar el bloque en A) | 0.047 | 5 | no (etapa) |
| solo-schnorr | lleno | desde que vuelve la llamada que mina hasta ese primer byte | 6.652 | — | no (etapa) |
| solo-schnorr | lleno | del anuncio al pedido de B | 0.145 | 33 | no (etapa) |
| solo-schnorr | lleno | del pedido al último byte de A | 1.596 | 3914 | no (etapa) |
| solo-schnorr | lleno | del último byte a la nueva punta en B (reconstruir y validar) | 0.443 | 302 | no (etapa) |
| solo-schnorr | lleno | latencia desde el anuncio hasta la punta en B (ms) | 0.052 | 5 | sí |
| solo-schnorr | lleno | desde que empieza a minar hasta el primer byte de A a B | 0.047 | 5 | no (etapa) |

En este ensayo, de las métricas que se comparan, la más variable es la latencia de propagación del bloque, de punta a punta (ms) (solo-schnorr, «igual»): pide 43 repeticiones. Sin contar la latencia, ninguna pide más de 35.

**Para la tesis quedan fijadas 40 repeticiones por combinación de sistema y escenario: 3 × 2 × 40 = 240 corridas, en una sola sesión y en orden aleatorio, con la máquina sin otra carga** (`piloto.py` sin `--reps`, en una carpeta nueva). La validación separada por etapas en «lleno» no se usa para comparar, por lo que explica la sección de método, así que su CV no cuenta para este número.

Este informe es de un ensayo con 5 repeticiones por combinación, no de las 240 corridas de la tesis.

## Datos

- `corridas.csv`: una fila por corrida, con todas las métricas.
- `resumen.csv`: media, desviación, CV, mediana, p95, mínimo, máximo y repeticiones necesarias por sistema, escenario y métrica.
- `plan.json`: la semilla y el orden de las corridas.
