# Pruebas de red: carga y spam

Cuatro nodos regtest en 127.0.0.1, en el anillo de [`regtest.md`](regtest.md), bajo carga sostenida,
spam, transacciones inválidas y una mempool llena. No usa ninguna red pública y los datos son de
prueba. Las particiones y reorganizaciones están en [`regtest.md`](regtest.md).

## Cómo repetirlo

```bash
cargo build --release -p quantic-node --features quantic-crypto/dual-verify
cargo run -p quantic-testkit --example carga -- quantic target/release/quanticd     # unos 5 min
cargo run -p quantic-testkit --example carga -- bitcoin /ruta/a/bitcoind            # la misma carga
```

- El generador (`quantic_testkit::carga`) va fuera del nodo y solo usa su RPC y su puerto P2P. Corre
  sin `--release` a propósito: ese perfil aborta en un pánico sin parar los nodos. Los nodos, que es
  lo que se mide, sí son de release.
- La semilla (`--semilla N`, por defecto 1) fija el plan: cuántas entradas, salidas y qué tarifa lleva
  cada transacción. El plan no depende de la cadena, así que sirve para comparar con `bitcoind`.
- `--corta` corre la versión de CI (trabajo `pruebas-red`, un minuto). Comprueba que los escenarios se
  cumplen; sus números no sirven como medida.

## Parámetros

| Escenario | Carga | Bloques |
|---|---|---|
| Carga sostenida | 3 600 pagos a 30 tx/s; 1 a 3 entradas (70, 20 y 10 %), 2 salidas, 30 a 90 quanta/vB | cada 15 s |
| Spam con tarifa mínima | 1 200 tx a 60 tx/s; 1 entrada, 2 salidas, 2 quanta/vB (base 1 + propina 1) | cada 10 s |
| Muchas firmas | 24 tx a 2 tx/s; 50 entradas, cerca del máximo estándar; 30 quanta/vB | cada 6 s |
| Tx inválidas | 20 conexiones seguidas de un par; 5 tx con la firma ML-DSA-87 alterada en cada una | – |
| Mempool llena | tope de 5 MB; 900 tx a 20 quanta/vB y después 200 a 60 | 1 al final |

Las tx se reparten entre los 4 nodos, que minan por turnos. Los bloques van más rápido que los 120 s
reales para que la prueba dure minutos.

**Máquina:** Intel Core i9-14900HX (24 hilos), 23 GB de RAM, WSL2 (Linux 6.18), 19 de diciembre de
2026. Los 4 nodos, el generador y la red comparten la máquina. `quanticd` en release con verificación
doble de ML-DSA y la cadena en memoria (sin RocksDB).

## Resultados

| Escenario | Aceptadas | Tx/s aceptadas | Tx/s confirmadas | Bloque mayor | Mempool máx. | Propagación de tx, p50 / p95 | Propagación de bloque, media / máx. | CPU de los 4 nodos | Memoria máx. por nodo |
|---|---|---|---|---|---|---|---|---|---|
| Carga sostenida | 3 600 de 3 600 | 30,0 | 21,8 | 3 931 861 B | 967 tx, 10,15 MB | 4,0 / 8,1 s | 385 / 484 ms | 24,4 s en 165 s | 107 MB |
| Spam con tarifa mínima | 614 de 1 200 | 30,7 | 12,3 | 3 488 391 B | 521 tx, 3,93 MB | 3,9 / 6,5 s | 479 / 579 ms | 3,0 s en 50 s | 49 MB |
| Muchas firmas | 24 de 24 | 2,1 | 1,0 | 3 714 949 B | 12 tx, 4,46 MB | 3,3 / 5,8 s | 397 / 457 ms | 5,8 s en 24 s | 61 MB |

- **Propagación de tx:** del envío a verla en las 4 mempool, mirando cada 250 ms. Solo cuenta las que
  se vieron en las 4 antes de minarse (3 305, 386 y 15). Casi todo es el retraso de anuncio, que es a
  propósito: 2 s de media por enlace saliente y 5 s por entrante, para no revelar el origen.
- **Propagación de bloque:** desde que el RPC lo devuelve en el nodo que lo mina hasta que es la punta
  de los 4.

**Carga sostenida.** Ocho bloques seguidos salieron llenos, con 3,93 MB: el límite de 4 MB menos el
margen de 64 KB que deja `generatetoaddress`. Entran unas 375 tx por bloque, o **3,1 tx/s con bloques
cada 120 s**. La tarifa base subió de 1 a 10. Armar y conectar un bloque tardó 65 ms de media.

**Spam con tarifa mínima.** El primer bloque de spam subió la base de 1 a 2 y con eso la mínima pasó a
3: el nodo rechazó 586 de las 1 200 tx («propina por debajo de la mínima»). El spam que ya estaba
dentro se minó en 4 bloques. Después, un pago corriente entró en el bloque siguiente, aunque para
entonces ya no quedaba spam en las mempool.

**Muchas firmas.** Un bloque lleva 10 tx de 50 firmas (3,71 MB) y tarda lo mismo en propagarse que uno
de pagos. No hay una forma barata de forzar más verificación: cada firma ocupa su sitio en el bloque.

**Tx inválidas.** El nodo cortó las 20 conexiones, con 2 ms de mediana (4 ms como máximo) desde la
primera tx inválida. Gastó 0,01 s de CPU en total. Ninguna entró en la mempool y los demás pares
siguieron conectados. En regtest solo corta, porque todos comparten 127.0.0.1; en las demás redes
además banea la IP 24 h.

**Mempool llena.** Ocupó 5 239 700 B de 5 242 880. Las 200 caras entraron todas y, de las 900 baratas,
quedaron 494. Una barata más se rechazó. Las 200 caras salieron en el bloque siguiente.

### La misma carga en Bitcoin Core 32.1

| Escenario | Aceptadas | Tx/s confirmadas | Bloque mayor | Propagación de tx, p50 / p95 | Propagación de bloque, media / máx. | CPU de los 4 nodos | Memoria máx. por nodo |
|---|---|---|---|---|---|---|---|
| Carga sostenida | 3 600 de 3 600 | 24,0 | 154 536 B | 7,2 / 14,4 s | 15 / 55 ms | 8,9 s en 150 s | 83 MB |
| Spam con tarifa mínima (1 sat/vB) | 1 200 de 1 200 | 24,0 | 112 800 B | 6,0 / 15,0 s | 28 / 53 ms | 2,4 s en 50 s | 67 MB |
| Muchas firmas | 24 de 24 | 0,8 | 97 005 B | 5,5 / 7,6 s | 16 / 46 ms | 0,4 s en 30 s | 68 MB |

Con la mempool llena (tope de 5 MB, 6 000 baratas y 500 caras) quedaron 3 532 baratas y las 500 caras.

Es el mismo plan, no el mismo peso: una entrada P2WPKH ocupa unas 50 veces menos que una híbrida, así
que esta carga no llena los bloques de Bitcoin ni mide su capacidad. `bitcoind` guarda la cadena en
disco y este `quanticd`, en memoria. El escenario de tx inválidas usa el protocolo P2P de Quantic y no
se corre contra Bitcoin.

## Por qué la red no llega a 8 MB

El límite es `1,25 × mediana` de los últimos 720 bloques, entre 4 y 8 MB. Para que pase de 4 MB, más de
la mitad de esa ventana tiene que superar 3,2 MB. Una red recién creada empieza además con unos 100
bloques casi vacíos, los que pide la madurez de la coinbase.

`simulacion-red/limite_bloque_regtest.py` aplica las reglas a esa cadena (es un cálculo, no una medida
en la red):

| Estrategia | Límite | Bloques con carga o vacíos | Datos por nodo | Tarifas | Minado hasta ahí |
|---|---|---|---|---|---|
| Bloques siempre llenos | 4,5 MB | 102 | 0,4 GB | unos 21 800 QTIC | 1 224 QTIC |
| Solo cuando la base es ≤ 10 | 4,5 MB | 710 | 1,4 GB | 42 QTIC | 4 872 QTIC |
| Solo cuando la base es ≤ 10 | 8 MB | 2 870 | 8,0 GB | 237 QTIC | 17 832 QTIC |

1. **Mediana de 720 bloques.** Es lenta a propósito: llegar a 8 MB pide unos 2 900 bloques.
2. **Tarifa base.** Con bloques siempre llenos sube 1/8 por bloque. Pasar de 4 MB costaría unas 18 veces
   todo lo minado hasta entonces. Hay que alternar con bloques vacíos para que baje.
3. **Memoria.** Alternando sí alcanza el dinero, pero son 8 GB por nodo y 32 GB entre los cuatro. Sin
   RocksDB la cadena vive en memoria, y esta máquina tiene 23 GB.

Además, `generatetoaddress` llena los bloques solo hasta la zona sin penalización, así que no sirve
para subir el límite
([#103](https://github.com/andres31416YT/quantic/issues/103), solo regtest).

### Lo que sí se sabe de 8 MB

[`benchmarks.md`](benchmarks.md) mide un bloque de 8 MB: 405 ms con 1 hilo, 132 ms con 4 y 66 ms con
24, con verificación doble. **Mide solo la verificación en un nodo, con el UTXO en memoria: no hay red
ni propagación.** La propagación de bloques de 8 MB entre nodos no está medida.

## Límites de esta medida

- Todo corre en una máquina: no hay latencia ni ancho de banda reales, y los nodos se reparten la CPU.
- Es una sola corrida por cadena. Los tiempos cambian entre corridas; el plan, no.

## Resistencia: horas con cortes y reorganizaciones

`resistencia/resistencia.py` corre durante horas 4 nodos regtest y el servicio de la L2, con tráfico
constante de la L1 y de la L2. Mata nodos y el servicio con SIGKILL, reinicia nodos y fuerza
reorganizaciones de hasta 20 bloques. Cada 20 minutos comprueba:
- la misma punta en los 4 nodos;
- el UTXO entero en los 4;
- la emisión exacta;
- que ninguna transacción que la L2 aceptó se perdió, con la raíz de la L2 igual a la reconstruida
  desde los lotes.

Cada minuto anota la memoria, los descriptores y el disco de cada proceso. `resistencia/informe.py`
dice si algo crece sin parar.

`resistencia/federada.py` hace lo mismo con la L2 federada completa: el coordinador, 15 miembros
con una llave cada uno y 2 espejos. Además tumba miembros (de 1 a 4, y 5 a la vez), espejos, y llena
las mempools para subir la tasa. Comprueba también que ningún miembro firma dos lotes distintos
con el mismo número, que los espejos coinciden con el coordinador y que el puente cubre la deuda.

Las corridas de 3 h, con su semilla, su informe y sus notas, están en `resistencia/resultados/`:
- `2026-12-23-semilla-20261223` (`resistencia.py`): no encontró fallos de la cadena ni de la L2. Su
  `informe.md` cuenta 878 «fallos», y `notas.md` explica por qué no lo son.
- `2026-12-23-federada-semilla-20261224` (`federada.py`): no encontró fallos de seguridad, pero la
  L2 estuvo detenida unos 125 de los 180 minutos porque los miembros comparaban la tasa con la
  mínima de su propio nodo. #153 lo arregla; repetida con la misma semilla, la L2 no se detuvo
  (los detalles están en #153).

Cómo repetirlas está en [`resistencia/README.md`](../resistencia/README.md).
