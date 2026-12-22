# Explorador de bloques

`explorador/` es un explorador de bloques web de **solo lectura**: páginas HTML armadas en el
servidor con lo que responde un `quanticd`. No envía transacciones, no guarda nada y no anota quién
consultó qué. Como el faucet y la cartera web, **por ahora solo funciona en testnet y regtest**; en
mainnet no arranca. Testnet todavía no está lanzada, así que hoy solo se puede usar en regtest.

## Qué muestra

| Página | Ruta | Qué tiene |
|---|---|---|
| Inicio | `/` | Red, altura, dificultad, tarifa base del próximo bloque, transacciones pendientes, si el nodo tiene `txindex` y los últimos 10 bloques |
| Bloque | `/bloque/<hash>` | Encabezado, confirmaciones, tamaño, peso (vB), comisiones, minería fusionada (AuxPoW), bytes de firma y la lista de transacciones, de a 25 por página (`?pagina=N`) |
| Altura | `/altura/<n>` | Lleva al bloque de esa altura en la cadena activa |
| Transacción | `/tx/<txid>` | Entradas, salidas, comisión, confirmaciones, tamaño, peso y cuánto ocupan las firmas: Schnorr, ML-DSA-87 y SLH-DSA por separado |
| Dirección | `/direccion/<dirección>` | Saldo confirmado, la parte de coinbase sin madurar, total recibido e historial, de a 25 por página (`?pagina=N`). Necesita `addrindex` |
| Compromisos L2 | `/l2` | Raíces de lotes de una L2 (extensión de clase 0x0002) y su bloque, de a 20 bloques (`?hasta=<altura>`) |
| Buscador | `/buscar?q=` | Una altura, un hash de bloque, un txid (96 caracteres hexadecimales) o una dirección de la red |

Un bloque que quedó fuera de la cadena activa en una reorganización se sigue mostrando, con el aviso
de que no está en la cadena activa. La red se ve siempre en la cabecera y, fuera de mainnet, cada
página avisa que las monedas no tienen valor.

### Direcciones

Con `addrindex = true` en el nodo, la página de una dirección muestra lo que dan `getaddressbalance` y
`getaddresstxids`: solo lo confirmado en la cadena activa, sin la mempool. Sin `addrindex`, muestra un
aviso claro de que el nodo no tiene ese índice, y nada más. Una dirección de otra red se rechaza
diciendo de cuál es.

`getaddresstxids` no pagina: el explorador recibe la lista entera de la dirección y la muestra de a
25, de lo más reciente a lo más antiguo.

### Compromisos de la L2

Una L2 (por ejemplo, la federada de [`l2/federada.md`](l2/federada.md)) publica la raíz de cada lote
en una extensión de clase 0x0002 (QIP-0003, 32 bytes). **El explorador solo ve esa raíz**: no ve las
transacciones de la L2 ni puede saber si un lote es válido, y el consenso de Quantic tampoco lo
comprueba. La página lo dice siempre.

El nodo no tiene un índice de extensiones, así que la página lee los bloques enteros, de a 20 por
página. Con `?hasta=<altura>` se va hacia atrás; una altura mayor que la punta se corta en la punta.
Solo cuenta lo confirmado.

### Lo que sale de otra forma o no sale

El explorador usa el RPC tal como está, sin métodos ni campos nuevos.

- **Minería fusionada.** El JSON de `getblock` no la trae: el explorador pide el bloque crudo
  (`getblock <hash> 0`) y lee la AuxPoW guardada en él. No consulta Bitcoin.
- **Comisión de una transacción.** El RPC no la da: se calcula con las salidas que gasta, que se
  piden con `getrawtransaction`. Para eso el nodo tiene que tenerlas en la mempool o tener
  `txindex = true`. Si gasta salidas de más de 25 transacciones, no se calcula.
- **Comisiones de un bloque.** Se muestran lo que cobró la coinbase, el subsidio y la diferencia
  (las propinas). Lo quemado (tarifa base × vsize, C10) **no se muestra**: el RPC no da la tarifa base
  de un bloque pasado.
- **Dificultad.** Se calcula con los `bits` del encabezado y el límite de la red (`pow_limit_bits`,
  dificultad 1). Es solo para mostrar.
- **Peso.** Quantic no tiene unidades de peso aparte: se muestra el tamaño virtual en vB (bytes base
  + testigo ÷ 4), el mismo que usan las tarifas.
- **Sin `txindex`.** Una transacción confirmada solo se encuentra desde la página de su bloque (los
  enlaces llevan `?bloque=`). Buscar su txid solo encuentra las que están en la mempool, y la página
  lo dice.

### Mejoras futuras (decididas para más adelante)

El dueño decidió dejar el explorador como está (2026-12-22). Quedan anotadas para más adelante, sin
plazo, y cualquiera de las tres necesita su propio PR:

- **Índice de extensiones en el nodo.** La página de compromisos de la L2 podría consultarlo en vez
  de leer los bloques enteros de a 20.
- **Paginación en el RPC.** Por ejemplo, en `getaddresstxids`, para no recibir la lista entera de
  una dirección.
- **Lo quemado por bloque** (tarifa base × vsize, C10). Necesitaría que el RPC dé la tarifa base de
  un bloque pasado.

El explorador **no se abre a mainnet**: sigue sin arrancar allí.

## Ponerlo en marcha

1. En el nodo, un usuario de `rpcauth` propio con **exactamente** estos métodos:

   ```sh
   quantic-cli rpcauth explorador --contrasena-archivo /etc/quantic-explorador/rpc   # archivo nuevo 0600
   ```

   ```toml
   rpcauth = ["explorador:…$…"]
   rpcwhitelist = ["explorador:getblockchaininfo,getmempoolinfo,getindexinfo,getblockhash,getblockheader,getblock,getrawtransaction,getaddressbalance,getaddresstxids"]
   txindex = true     # recomendado: comisiones y búsqueda de transacciones confirmadas
   addrindex = true   # para la página de direcciones; sin él, la página lo avisa
   ```

2. La configuración del explorador (ver `explorador/explorador.testnet.toml.example`):

   ```sh
   cargo build --release -p quantic-explorador
   target/release/quantic-explorador --config explorador.toml
   ```

Al arrancar comprueba que el nodo sea de la red configurada y no esté en modo seguro, que el usuario
pueda llamar a cada método de la lista y que **no pueda llamar a ningún otro**. Si el usuario no
tiene `rpcwhitelist`, o tiene un método de más, no arranca.

## Seguridad

- **Solo lectura.** Los métodos que llama están fijos en el código (`METODOS`); cualquier otro no se
  pide. El nodo, con la `rpcwhitelist`, rechaza los demás.
- **Credenciales.** La contraseña se lee de un archivo 0600 y solo va en la cabecera de cada consulta
  al nodo. No llega al navegador ni a los registros, que tampoco anotan lo que se busca.
- **Dónde escucha.** En `127.0.0.1:8080` por defecto. Habla HTTP sin cifrar: para publicarlo, póngalo
  detrás de un proxy con TLS en la misma máquina (como el faucet, [`faucet.md`](faucet.md)).
- **Escapado y CSP.** Todo lo que viene de la cadena, del nodo o del visitante se escapa antes de
  entrar en una página. La política es `default-src 'none'; style-src 'self'; form-action 'self';
  base-uri 'none'; frame-ancestors 'none'`: ningún script, ninguna imagen, nada de otros sitios.
  Además `X-Frame-Options: DENY`, `nosniff`, `no-referrer` y `Cache-Control: no-store`.
- **Entradas.** Un hash o un txid son exactamente 96 cifras hexadecimales; una altura, de 1 a 20 cifras
  decimales. El buscador acepta hasta 200 caracteres. Lo demás se rechaza con 400 antes de consultar
  al nodo.
- **Topes**, para que nadie sobrecargue el nodo a través del explorador:

  | Tope | Valor | Al pasarlo |
  |---|---|---|
  | Peticiones por IP | 120 por minuto (`peticiones_por_minuto`, de 1 a 1 000) | 429 |
  | Páginas armándose a la vez | 8 | 503, sin esperar |
  | Cada consulta al nodo | 10 s | 502 |
  | Una página entera | 30 s | 504 |
  | Transacciones por página de un bloque | 25 | 404 si la página no existe |
  | Entradas o salidas listadas de una transacción | 200 (las demás se cuentan) | — |
  | Transacciones previas para una comisión | 25 | «no calculada» |
  | Métodos HTTP | solo GET | 405 |

## Si algo no funciona

| Mensaje | Qué pasa |
|---|---|
| `puede llamar a métodos que no necesita` | El usuario no tiene `rpcwhitelist`, o tiene métodos de más |
| `no puede llamar a <método>` | Falta ese método en su `rpcwhitelist` |
| `el nodo es de … y la configuración de …` | `red` no coincide con la del nodo |
| «El nodo no responde» (502) | El nodo está apagado o no contesta; el explorador sigue encendido |

## Capturas (regtest)

Tomadas en regtest con un nodo efímero y datos PRUEBA-NO-USAR.

![Inicio](img/explorador/inicio.png)

![Bloque](img/explorador/bloque.png)

![Transacción: firmas Schnorr, ML-DSA-87 y SLH-DSA por separado](img/explorador/transaccion.png)

![Dirección](img/explorador/direccion.png)

![Compromisos L2](img/explorador/compromisos-l2.png)

![Búsqueda con texto malicioso: se muestra como texto](img/explorador/busqueda-maliciosa.png)

## Pruebas

`cargo test -p quantic-explorador`. Las de `explorador/tests/regtest.rs` arrancan nodos regtest
efímeros (solo 127.0.0.1, carpetas temporales, todo se apaga al terminar) y prueban páginas,
buscador, direcciones (con y sin `addrindex`), compromisos L2, entradas inválidas y texto malicioso,
el límite por IP, el nodo apagado, una reorganización y los permisos del usuario RPC. Necesitan `quanticd` compilado.
