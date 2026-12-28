# Piloto de medición: Quantic, control solo con Schnorr y bitcoind

> **ES UN PILOTO, NO EL RESULTADO DE LA TESIS.** Sirve para probar el método y estimar cuántas repeticiones hacen falta. Pocas repeticiones, una sola máquina y regtest: las cifras de abajo no deben citarse como resultado.

## Condiciones

- Máquina: Intel(R) Core(TM) i9-14900HX, 24 núcleos; Linux-6.18.33.2-microsoft-standard-WSL2-x86_64-with-glibc2.35.
- Corridas: 30 de 30 planeadas (0 fallidas), en orden aleatorio (semilla 3677804904). Cada corrida arranca nodos regtest nuevos en 127.0.0.1 y los apaga al terminar.
- Carga de 1 minuto al empezar cada corrida: entre 0.75 y 1.41 (el piloto espera a que baje del tope antes de cada una).
- Binarios en release. bitcoind: Bitcoin Core 32.1 (hash fijado en `.github/workflows/intercambio-btc.yml`).
- Carga: transacciones de 1 entrada y 2 salidas, firmadas antes de medir. Quantic: hoja 0x01 híbrida (Schnorr + ML-DSA-87). Control: la misma hoja solo con Schnorr (rama `experimental/solo-schnorr`, no segura). bitcoind: taproot por la llave (P2TR).
- Escenarios: **igual** (el mismo número de transacciones en un bloque) y **lleno** (más de las que caben; se mide lo que entró).
- En Quantic «lleno» quiere decir unos 4 MB, no 8: el límite de bloque es adaptativo (C8) y en una cadena regtest nueva la mediana es chica, así que el límite y la zona sin penalización quedan en el mínimo, 4 MB. En bitcoind regtest el tope es el de siempre, 4 millones de unidades de peso. Por eso, en Quantic, 500 transacciones ya ocupan casi todo el bloque.

## Diferencias de método que hay que tener en cuenta

- **Verificación.** Quantic (y el control) se mide fuera del nodo, repitiendo `verify_input` (la función del consenso) sobre todas las entradas del bloque, en un hilo, mediana de 3. bitcoind se mide dentro del nodo, con la línea «Verify N txins» de `-debug=bench` en un nodo con `-blocksonly=1 -par=1`, que no tiene las transacciones en su mempool ni en su caché de firmas. No es exactamente lo mismo: lo de bitcoind incluye algo de trabajo además de los scripts.
- **Latencia.** Tiempo desde que A mina el bloque hasta que B lo tiene como punta, con B consultando cada 1 ms por RPC. B ya tiene las transacciones en su mempool: se le mandan también por RPC, sin medir, porque los dos nodos limitan los anuncios de transacciones por par (defensa contra DoS) y con bloques llenos no le llegarían todas por la red. Incluye la cadencia con que cada nodo anuncia bloques, que no es la misma en los dos programas.
- **Envío.** `sendrawtransaction` de a una, por una conexión persistente sin Nagle, al nodo A sin cartera cargada. Mide la aceptación en la mempool (incluida la verificación), no la capacidad de la red.
- Con 5 repeticiones, el p95 es casi el máximo: no hay que leerlo como un percentil fino.
- El envío a bitcoind baja mucho al crecer la mempool (unas mil tx/s con 500 transacciones y menos de cien con un bloque lleno, en el piloto y en los ensayos previos), mientras que Quantic se mantiene parejo. No se investigó la causa: antes del experimento de verdad hay que revisarla, porque puede ser un efecto del método de envío y no del nodo.

## Resultados del piloto (media ± desviación; mediana y p95 en la latencia)

### Escenario «igual»

| Métrica | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| bytes por transacción (= por entrada) | 7 550 ± 0 [n=5] | 327.0 ± 0 [n=5] | 205.0 ± 0 [n=5] |
| vbytes por transacción | 2 021 ± 0 [n=5] | 216.0 ± 0 [n=5] | 154.0 ± 0 [n=5] |
| envío: tx/s aceptadas por la mempool | 1 478 ± 31.7 [n=5] | 3 128 ± 167.0 [n=5] | 955.0 ± 24.1 [n=5] |
| envío: bytes/s aceptados | 11 157 948 ± 238 991 [n=5] | 1 022 876 ± 54 609 [n=5] | 195 777 ± 4 936 [n=5] |
| latencia de propagación del bloque (ms) | 286.5 ± 88.9 (med. 306.7, p95 350.1) [n=5] | 172.2 ± 80.1 (med. 140.4, p95 272.3) [n=5] | 4.61 ± 1.16 (med. 4.39, p95 6.56) [n=5] |
| verificación del bloque, 1 hilo (ms) | 119.3 ± 3.39 [n=5] | 22.2 ± 0.0452 [n=5] | 11.5 ± 0.266 [n=5] |
| verificación por entrada, 1 hilo (µs) | 238.5 ± 6.78 [n=5] | 44.4 ± 0.0905 [n=5] | 22.9 ± 0.531 [n=5] |
| transacciones en el bloque | 500.0 ± 0 [n=5] | 500.0 ± 0 [n=5] | 500.0 ± 0 [n=5] |

### Escenario «lleno»

| Métrica | quantic | solo-schnorr | bitcoind |
|---|---|---|---|
| bytes por transacción (= por entrada) | 7 550 ± 0 [n=5] | 327.0 ± 0 [n=5] | 205.0 ± 0 [n=5] |
| vbytes por transacción | 2 021 ± 0 [n=5] | 216.0 ± 0 [n=5] | 154.0 ± 0 [n=5] |
| envío: tx/s aceptadas por la mempool | 1 486 ± 23.2 [n=5] | 3 063 ± 59.3 [n=5] | 86.1 ± 0.678 [n=5] |
| envío: bytes/s aceptados | 11 217 769 ± 175 226 [n=5] | 1 001 603 ± 19 398 [n=5] | 17 650 ± 138.9 [n=5] |
| latencia de propagación del bloque (ms) | 260.6 ± 83.7 (med. 283.9, p95 358.5) [n=5] | 614.6 ± 36.0 (med. 604.6, p95 675.0) [n=5] | 43.3 ± 1.15 (med. 43.3, p95 44.8) [n=5] |
| verificación del bloque, 1 hilo (ms) | 124.2 ± 1.59 [n=5] | 545.7 ± 6.96 [n=5] | 149.9 ± 3.48 [n=5] |
| verificación por entrada, 1 hilo (µs) | 238.4 ± 3.05 [n=5] | 45.4 ± 0.579 [n=5] | 23.1 ± 0.536 [n=5] |
| transacciones en el bloque | 521.0 ± 0 [n=5] | 12 032 ± 0 [n=5] | 6 480 ± 0 [n=5] |

## Cuántas repeticiones harían falta

Para un intervalo de confianza del 95 % con un margen de ±5 % de la media: n = ⌈(1,96 · CV / 0,05)²⌉, con el coeficiente de variación (CV) del piloto. Si el CV es muy chico, alcanza con las 5 del piloto.

| Sistema | Escenario | Métrica | CV | Repeticiones |
|---|---|---|---|---|
| bitcoind | igual | bytes por transacción (= por entrada) | 0.000 | 5 |
| bitcoind | igual | vbytes por transacción | 0.000 | 5 |
| bitcoind | igual | envío: tx/s aceptadas por la mempool | 0.025 | 5 |
| bitcoind | igual | envío: bytes/s aceptados | 0.025 | 5 |
| bitcoind | igual | latencia de propagación del bloque (ms) | 0.252 | 98 |
| bitcoind | igual | verificación del bloque, 1 hilo (ms) | 0.023 | 5 |
| bitcoind | igual | verificación por entrada, 1 hilo (µs) | 0.023 | 5 |
| bitcoind | lleno | bytes por transacción (= por entrada) | 0.000 | 5 |
| bitcoind | lleno | vbytes por transacción | 0.000 | 5 |
| bitcoind | lleno | envío: tx/s aceptadas por la mempool | 0.008 | 5 |
| bitcoind | lleno | envío: bytes/s aceptados | 0.008 | 5 |
| bitcoind | lleno | latencia de propagación del bloque (ms) | 0.027 | 5 |
| bitcoind | lleno | verificación del bloque, 1 hilo (ms) | 0.023 | 5 |
| bitcoind | lleno | verificación por entrada, 1 hilo (µs) | 0.023 | 5 |
| quantic | igual | bytes por transacción (= por entrada) | 0.000 | 5 |
| quantic | igual | vbytes por transacción | 0.000 | 5 |
| quantic | igual | envío: tx/s aceptadas por la mempool | 0.021 | 5 |
| quantic | igual | envío: bytes/s aceptados | 0.021 | 5 |
| quantic | igual | latencia de propagación del bloque (ms) | 0.310 | 149 |
| quantic | igual | verificación del bloque, 1 hilo (ms) | 0.028 | 5 |
| quantic | igual | verificación por entrada, 1 hilo (µs) | 0.028 | 5 |
| quantic | lleno | bytes por transacción (= por entrada) | 0.000 | 5 |
| quantic | lleno | vbytes por transacción | 0.000 | 5 |
| quantic | lleno | envío: tx/s aceptadas por la mempool | 0.016 | 5 |
| quantic | lleno | envío: bytes/s aceptados | 0.016 | 5 |
| quantic | lleno | latencia de propagación del bloque (ms) | 0.321 | 159 |
| quantic | lleno | verificación del bloque, 1 hilo (ms) | 0.013 | 5 |
| quantic | lleno | verificación por entrada, 1 hilo (µs) | 0.013 | 5 |
| solo-schnorr | igual | bytes por transacción (= por entrada) | 0.000 | 5 |
| solo-schnorr | igual | vbytes por transacción | 0.000 | 5 |
| solo-schnorr | igual | envío: tx/s aceptadas por la mempool | 0.053 | 5 |
| solo-schnorr | igual | envío: bytes/s aceptados | 0.053 | 5 |
| solo-schnorr | igual | latencia de propagación del bloque (ms) | 0.465 | 333 |
| solo-schnorr | igual | verificación del bloque, 1 hilo (ms) | 0.002 | 5 |
| solo-schnorr | igual | verificación por entrada, 1 hilo (µs) | 0.002 | 5 |
| solo-schnorr | lleno | bytes por transacción (= por entrada) | 0.000 | 5 |
| solo-schnorr | lleno | vbytes por transacción | 0.000 | 5 |
| solo-schnorr | lleno | envío: tx/s aceptadas por la mempool | 0.019 | 5 |
| solo-schnorr | lleno | envío: bytes/s aceptados | 0.019 | 5 |
| solo-schnorr | lleno | latencia de propagación del bloque (ms) | 0.059 | 6 |
| solo-schnorr | lleno | verificación del bloque, 1 hilo (ms) | 0.013 | 5 |
| solo-schnorr | lleno | verificación por entrada, 1 hilo (µs) | 0.013 | 5 |

**La métrica más variable es la latencia de propagación del bloque (ms) (solo-schnorr, «igual»): pide 333 repeticiones.** Sin contar la latencia, ninguna métrica pide más de 5. Antes de fijar el número para la tesis conviene ver de dónde sale la dispersión de la latencia (por ejemplo, con marcas de tiempo en los registros de los dos nodos): si es del método de medición y se puede reducir, harán falta muchas menos repeticiones; si no, hay que planear al menos ese número por escenario, con el orden aleatorio y la máquina sin otra carga.

## Datos

- `corridas.csv`: una fila por corrida, con todas las métricas.
- `resumen.csv`: media, desviación, CV, mediana, p95, mínimo, máximo y repeticiones necesarias por sistema, escenario y métrica.
- `plan.json`: la semilla y el orden de las corridas.
