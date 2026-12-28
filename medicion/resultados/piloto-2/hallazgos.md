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
