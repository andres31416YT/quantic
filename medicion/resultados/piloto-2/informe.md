# Piloto de medición: Quantic, control solo con Schnorr y bitcoind

> **ES UN PILOTO, NO EL RESULTADO DE LA TESIS.** Sirve para probar el método y estimar cuántas repeticiones hacen falta. Pocas repeticiones, una sola máquina y regtest: las cifras de abajo no deben citarse como resultado.

## Condiciones

- Máquina: Intel(R) Core(TM) i9-14900HX, 24 núcleos; Linux-6.18.33.2-microsoft-standard-WSL2-x86_64-with-glibc2.35.
- Corridas: 30 de 30 planeadas (0 fallidas), en orden aleatorio (semilla 3460624385). Cada corrida arranca nodos regtest nuevos en 127.0.0.1 y los apaga al terminar.
- Carga de 1 minuto al empezar cada corrida: entre 0.31 y 1.50 (el piloto espera a que baje del tope antes de cada una).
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
| envío: tx/s aceptadas por la mempool | 1 508 ± 40.2 [n=5] | 3 182 ± 341.7 [n=5] | 2 330 ± 121.1 [n=5] |
| envío: bytes/s aceptados | 11 387 233 ± 303 792 [n=5] | 1 040 536 ± 111 729 [n=5] | 477 622 ± 24 824 [n=5] |
| latencia de propagación del bloque (ms) | 230.8 ± 61.2 (med. 212.9, p95 327.3) [n=5] | 183.6 ± 78.6 (med. 148.4, p95 278.2) [n=5] | 4.1 ± 0.711 (med. 3.85, p95 5.36) [n=5] |
| verificación del bloque, 1 hilo (ms) | 117.0 ± 1.7 [n=5] | 21.9 ± 0.381 [n=5] | 11.1 ± 0.137 [n=5] |
| verificación por entrada, 1 hilo (µs) | 234.0 ± 3.41 [n=5] | 43.9 ± 0.762 [n=5] | 22.2 ± 0.274 [n=5] |
| transacciones en el bloque | 500.0 ± 0 [n=5] | 500.0 ± 0 [n=5] | 500.0 ± 0 [n=5] |

### Escenario «lleno»

| Métrica | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| bytes por transacción (= por entrada) | 7 550 ± 0 [n=5] | 327.0 ± 0 [n=5] | 205.0 ± 0 [n=5] |
| vbytes por transacción | 2 021 ± 0 [n=5] | 216.0 ± 0 [n=5] | 154.0 ± 0 [n=5] |
| envío: tx/s aceptadas por la mempool | 1 481 ± 32.9 [n=5] | 3 201 ± 62.0 [n=5] | 2 329 ± 48.3 [n=5] |
| envío: bytes/s aceptados | 11 182 951 ± 248 495 [n=5] | 1 046 816 ± 20 266 [n=5] | 477 407 ± 9 903 [n=5] |
| latencia de propagación del bloque (ms) | 224.7 ± 27.4 (med. 221.5, p95 259.7) [n=5] | 625.5 ± 55.1 (med. 609.0, p95 685.1) [n=5] | 37.6 ± 1.13 (med. 38.0, p95 38.6) [n=5] |
| verificación del bloque, 1 hilo (ms) | 121.7 ± 3.49 [n=5] | 545.4 ± 13.5 [n=5] | 145.1 ± 2.38 [n=5] |
| verificación por entrada, 1 hilo (µs) | 233.6 ± 6.71 [n=5] | 45.3 ± 1.12 [n=5] | 22.4 ± 0.367 [n=5] |
| transacciones en el bloque | 521.0 ± 0 [n=5] | 12 032 ± 0 [n=5] | 6 480 ± 0 [n=5] |

## Etapas de la latencia (mediana; entre corchetes, mínimo y máximo), en ms

### Escenario «igual»

| Etapa | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| llamada que mina (armar y conectar el bloque en A) | 55.4 [52.6–60.9] | 13.3 [12.9–20.0] | 2.72 [2.62–3.9] |
| desde que empieza a minar hasta el primer byte de A a B | 61.1 [53.8–177.4] | 48.4 [30.0–218.8] | 1.73 [1.52–1.86] |
| del anuncio al pedido de B | 41.1 [0.695–46.4] | 0.574 [0.375–43.7] | — |
| del pedido al último byte de A | 53.2 [9.78–56.0] | 44.8 [41.3–45.4] | 0 [0–0] |
| del último byte a la nueva punta en B (reconstruir y validar) | 53.2 [50.3–62.1] | 13.6 [12.7–14.3] | 2.11 [1.96–3.63] |
| del anuncio a la nueva punta | 147.5 [66.0–157.3] | 59.5 [55.0–103.4] | 2.11 [1.96–3.63] |
| de punta a punta | 212.9 [162.1–327.3] | 148.4 [101.6–278.2] | 3.85 [3.63–5.36] |

### Escenario «lleno»

| Etapa | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| llamada que mina (armar y conectar el bloque en A) | 62.4 [56.0–66.4] | 287.7 [276.2–293.6] | 30.4 [30.3–31.8] |
| desde que empieza a minar hasta el primer byte de A a B | 76.3 [58.8–107.8] | 287.5 [276.3–293.7] | 15.3 [15.0–16.3] |
| del anuncio al pedido de B | 41.6 [40.9–43.8] | 24.5 [0.339–42.8] | — |
| del pedido al último byte de A | 53.9 [10.7–54.8] | 64.2 [21.5–170.9] | 0.473 [0.237–0.52] |
| del último byte a la nueva punta en B (reconstruir y validar) | 59.0 [57.1–62.6] | 268.1 [100.8–282.8] | 21.4 [20.3–23.2] |
| del anuncio a la nueva punta | 157.0 [110.0–158.2] | 332.7 [272.4–391.4] | 21.8 [20.8–23.6] |
| de punta a punta | 221.5 [186.3–259.7] | 609.0 [559.9–685.1] | 38.0 [35.9–38.6] |

## Qué explica las dos dudas del primer piloto

### 1. El envío a bitcoind bajaba de ~955 a ~86 tx/s: era el método (la configuración de regtest)

Se midió cada `sendrawtransaction` por separado, con 7 000 transacciones (`inv/envio_btc.py`, fuera
del repositorio):

| Variante | tx/s | ms por llamada (primeras 500 → últimas 500) |
|---|---|---|
| con pares, sin cartera (como el primer piloto) | 72 | 1,06 → 30,1 |
| sin pares, sin cartera | 77 | 1,05 → 27,8 |
| con pares, sin cartera, `-checkmempool=0` | 2 228 | 0,49 → 0,45 |

El costo de cada llamada crecía en línea recta con el tamaño de la mempool, con y sin pares. En
regtest, Bitcoin Core activa por defecto `-checkmempool=1`: después de cada transacción revisa toda
la mempool. Es una comprobación de depuración, no parte de la validación, y Quantic no tiene nada
parecido. Con `-checkmempool=0`, el envío queda parejo (0,45 ms por llamada). El script lo pasa
ahora a los nodos bitcoind, y en este piloto bitcoind acepta unas 2 300 tx/s en los dos
escenarios.

### 2. La dispersión de la latencia de Quantic: dos esperas del nodo, no del script

Las etapas muestran dos esperas que aparecen en unas corridas y en otras no:

- **Espera hasta el anuncio (hasta ~250 ms).** En «igual», el primer byte hacia B salió junto con el
  final de la llamada que mina en 3 corridas, y 119 y 125 ms después en las otras 2. En el control
  solo con Schnorr, entre 10 y 203 ms después. El bucle de sincronización del nodo
  (`crates/quantic-node/src/sync.rs`) anuncia la punta nueva al final de cada vuelta, y una vuelta
  la despierta un mensaje de un par o el temporizador `tick` de 250 ms. `generatetoaddress` conecta
  el bloque directamente (`process_block`) y no despierta ese bucle: el anuncio sale en la vuelta
  siguiente, que suele ser el próximo `tick`.
- **Unos 40 ms extra en el pedido y en la recepción.** Del anuncio al pedido de B hubo ~0,5 ms o
  ~41–46 ms, y del pedido al final de la recepción ~10 ms o ~53 ms, en los dos sistemas Quantic.
  40 ms es el mínimo del ACK diferido de Linux. El P2P de Quantic no activa `TCP_NODELAY`, y cada
  mensaje cifrado sale en dos escrituras (20 bytes de cabecera y después el cuerpo). Con el
  algoritmo de Nagle, la segunda escritura puede esperar al ACK de la primera. Bitcoin Core activa
  `TCP_NODELAY` y, en modo compacto de alto ancho de banda, manda el bloque sin esperar un pedido:
  en bitcoind no hubo ninguna ida y vuelta.

La validación en B en sí varía poco: en Quantic, la mediana es de 53 ms en «igual» y 59 ms en
«lleno», con CV de 0,085 y 0,038.

El script no se puede arreglar para quitar las dos esperas: están en el nodo de Quantic, y no se
tocó. Las opciones son del dueño del proyecto:

1. **Dejar el nodo como está** y, en la tesis, informar la latencia por etapas. Para comparar,
   usar la validación y la latencia desde el anuncio, y la latencia de punta a punta solo con
   mediana y p95 y muchas repeticiones.
2. **Despertar el bucle de sincronización cuando se conecta un bloque propio** (RPC de minado o
   `submitauxblock`), para anunciarlo enseguida. Es un cambio del nodo, no del consenso. También
   afecta a la red real: hoy un bloque minado puede tardar hasta 250 ms más en salir.
3. **Activar `TCP_NODELAY` en el P2P** (o mandar cabecera y cuerpo en una sola escritura). También
   es un cambio del nodo, no del consenso.

Con 2 y 3 habría que repetir el piloto y recalcular las repeticiones.

### Cuántas repeticiones proponer para la tesis

Margen de ±5 % con un IC del 95 %, salvo donde se dice otra cosa:

- **Bytes, verificación por entrada y por bloque, y tx/s:** el piloto pide 5 o menos (CV ≤ 3 %),
  salvo el envío del control solo con Schnorr en «igual», que pide 18 (CV 0,107). Se proponen **20
  por escenario**: cubre ese caso y deja margen, porque un CV estimado con 5 corridas es poco
  preciso.
- **Validación en B:** en Quantic pide hasta 12. En bitcoind «igual» pide 133, pero su media es de
  2,4 ms: un margen relativo de ±5 % sobre 2 ms no tiene sentido y conviene fijarlo en absoluto
  (por ejemplo, ±0,5 ms). Con 20 por escenario alcanza para Quantic.
- **Latencia de punta a punta,** mientras el nodo siga con las dos esperas: su CV llega a 0,27 en
  Quantic y a 0,43 en el control, y para ±5 % pide entre 109 y 282. Se propone fijar el margen en
  **±10 %**, que con CV de 0,31 da **40 repeticiones por escenario**, e informar mediana y p95. Si
  se elige la opción 2 o la 3, hay que volver a calcularlo.

En resumen: **20 repeticiones por escenario para todas las métricas, y 40 en los escenarios donde
se informe la latencia de punta a punta** (o recalcular después de cambiar el nodo). Siempre en
orden aleatorio y con la máquina sin otra carga.

En el control solo con Schnorr «lleno», una corrida (validación de 101 ms, con 4 idas y vueltas)
mezcló recepción y validación: con cuatro idas y vueltas, la regla que separa etapas por el último
byte de A no acierta. La mediana no cambia.

## Cuántas repeticiones harían falta

Para un intervalo de confianza del 95 % con un margen de ±5 % de la media: n = ⌈(1,96 · CV / 0,05)²⌉, con el coeficiente de variación (CV) del piloto. Si el CV es muy chico, alcanza con las 5 del piloto.

| Sistema | Escenario | Métrica | CV | Repeticiones |
|---|---|---|---|---|
| bitcoind | igual | bytes por transacción (= por entrada) | 0.000 | 5 |
| bitcoind | igual | vbytes por transacción | 0.000 | 5 |
| bitcoind | igual | envío: tx/s aceptadas por la mempool | 0.052 | 5 |
| bitcoind | igual | envío: bytes/s aceptados | 0.052 | 5 |
| bitcoind | igual | latencia de propagación del bloque (ms) | 0.173 | 47 |
| bitcoind | igual | verificación del bloque, 1 hilo (ms) | 0.012 | 5 |
| bitcoind | igual | verificación por entrada, 1 hilo (µs) | 0.012 | 5 |
| bitcoind | igual | minado_ms | 0.183 | 52 |
| bitcoind | igual | espera_anuncio_ms | -0.434 | 290 |
| bitcoind | igual | recepcion_ms | 0.000 | 5 |
| bitcoind | igual | validacion_ms | 0.294 | 133 |
| bitcoind | igual | latencia_desde_anuncio_ms | 0.294 | 133 |
| bitcoind | igual | hasta_anuncio_ms | 0.072 | 8 |
| bitcoind | lleno | bytes por transacción (= por entrada) | 0.000 | 5 |
| bitcoind | lleno | vbytes por transacción | 0.000 | 5 |
| bitcoind | lleno | envío: tx/s aceptadas por la mempool | 0.021 | 5 |
| bitcoind | lleno | envío: bytes/s aceptados | 0.021 | 5 |
| bitcoind | lleno | latencia de propagación del bloque (ms) | 0.030 | 5 |
| bitcoind | lleno | verificación del bloque, 1 hilo (ms) | 0.016 | 5 |
| bitcoind | lleno | verificación por entrada, 1 hilo (µs) | 0.016 | 5 |
| bitcoind | lleno | minado_ms | 0.021 | 5 |
| bitcoind | lleno | espera_anuncio_ms | -0.057 | 6 |
| bitcoind | lleno | recepcion_ms | 0.278 | 119 |
| bitcoind | lleno | validacion_ms | 0.051 | 5 |
| bitcoind | lleno | latencia_desde_anuncio_ms | 0.050 | 5 |
| bitcoind | lleno | hasta_anuncio_ms | 0.035 | 5 |
| quantic | igual | bytes por transacción (= por entrada) | 0.000 | 5 |
| quantic | igual | vbytes por transacción | 0.000 | 5 |
| quantic | igual | envío: tx/s aceptadas por la mempool | 0.027 | 5 |
| quantic | igual | envío: bytes/s aceptados | 0.027 | 5 |
| quantic | igual | latencia de propagación del bloque (ms) | 0.265 | 109 |
| quantic | igual | verificación del bloque, 1 hilo (ms) | 0.015 | 5 |
| quantic | igual | verificación por entrada, 1 hilo (µs) | 0.015 | 5 |
| quantic | igual | minado_ms | 0.061 | 6 |
| quantic | igual | espera_anuncio_ms | 1.365 | 2865 |
| quantic | igual | anuncio_a_pedido_ms | 0.890 | 1217 |
| quantic | igual | recepcion_ms | 0.439 | 296 |
| quantic | igual | validacion_ms | 0.085 | 12 |
| quantic | igual | latencia_desde_anuncio_ms | 0.306 | 145 |
| quantic | igual | hasta_anuncio_ms | 0.629 | 608 |
| quantic | lleno | bytes por transacción (= por entrada) | 0.000 | 5 |
| quantic | lleno | vbytes por transacción | 0.000 | 5 |
| quantic | lleno | envío: tx/s aceptadas por la mempool | 0.022 | 5 |
| quantic | lleno | envío: bytes/s aceptados | 0.022 | 5 |
| quantic | lleno | latencia de propagación del bloque (ms) | 0.122 | 23 |
| quantic | lleno | verificación del bloque, 1 hilo (ms) | 0.029 | 5 |
| quantic | lleno | verificación por entrada, 1 hilo (µs) | 0.029 | 5 |
| quantic | lleno | minado_ms | 0.068 | 8 |
| quantic | lleno | espera_anuncio_ms | 1.313 | 2650 |
| quantic | lleno | anuncio_a_pedido_ms | 0.027 | 5 |
| quantic | lleno | recepcion_ms | 0.427 | 281 |
| quantic | lleno | validacion_ms | 0.038 | 5 |
| quantic | lleno | latencia_desde_anuncio_ms | 0.142 | 31 |
| quantic | lleno | hasta_anuncio_ms | 0.245 | 93 |
| solo-schnorr | igual | bytes por transacción (= por entrada) | 0.000 | 5 |
| solo-schnorr | igual | vbytes por transacción | 0.000 | 5 |
| solo-schnorr | igual | envío: tx/s aceptadas por la mempool | 0.107 | 18 |
| solo-schnorr | igual | envío: bytes/s aceptados | 0.107 | 18 |
| solo-schnorr | igual | latencia de propagación del bloque (ms) | 0.428 | 282 |
| solo-schnorr | igual | verificación del bloque, 1 hilo (ms) | 0.017 | 5 |
| solo-schnorr | igual | verificación por entrada, 1 hilo (µs) | 0.017 | 5 |
| solo-schnorr | igual | minado_ms | 0.202 | 63 |
| solo-schnorr | igual | espera_anuncio_ms | 1.008 | 1561 |
| solo-schnorr | igual | anuncio_a_pedido_ms | 1.334 | 2736 |
| solo-schnorr | igual | recepcion_ms | 0.038 | 5 |
| solo-schnorr | igual | validacion_ms | 0.046 | 5 |
| solo-schnorr | igual | latencia_desde_anuncio_ms | 0.322 | 160 |
| solo-schnorr | igual | hasta_anuncio_ms | 0.861 | 1139 |
| solo-schnorr | lleno | bytes por transacción (= por entrada) | 0.000 | 5 |
| solo-schnorr | lleno | vbytes por transacción | 0.000 | 5 |
| solo-schnorr | lleno | envío: tx/s aceptadas por la mempool | 0.019 | 5 |
| solo-schnorr | lleno | envío: bytes/s aceptados | 0.019 | 5 |
| solo-schnorr | lleno | latencia de propagación del bloque (ms) | 0.088 | 12 |
| solo-schnorr | lleno | verificación del bloque, 1 hilo (ms) | 0.025 | 5 |
| solo-schnorr | lleno | verificación por entrada, 1 hilo (µs) | 0.025 | 5 |
| solo-schnorr | lleno | minado_ms | 0.026 | 5 |
| solo-schnorr | lleno | espera_anuncio_ms | 1.699 | 4438 |
| solo-schnorr | lleno | anuncio_a_pedido_ms | 0.952 | 1392 |
| solo-schnorr | lleno | recepcion_ms | 0.717 | 790 |
| solo-schnorr | lleno | validacion_ms | 0.326 | 164 |
| solo-schnorr | lleno | latencia_desde_anuncio_ms | 0.150 | 35 |
| solo-schnorr | lleno | hasta_anuncio_ms | 0.026 | 5 |

**La métrica más variable es la espera_anuncio_ms (solo-schnorr, «lleno»): pide 4438 repeticiones.** Sin contar la latencia, ninguna métrica pide más de 4438. Antes de fijar el número para la tesis conviene ver de dónde sale la dispersión de la latencia (por ejemplo, con marcas de tiempo en los registros de los dos nodos): si es del método de medición y se puede reducir, harán falta muchas menos repeticiones; si no, hay que planear al menos ese número por escenario, con el orden aleatorio y la máquina sin otra carga.

## Datos

- `corridas.csv`: una fila por corrida, con todas las métricas.
- `resumen.csv`: media, desviación, CV, mediana, p95, mínimo, máximo y repeticiones necesarias por sistema, escenario y métrica.
- `plan.json`: la semilla y el orden de las corridas.
