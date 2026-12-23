# API JSON-RPC

Guía de integración para exchanges (depósitos, retiros, confirmaciones): [exchanges.md](exchanges.md).

`POST /` con `Authorization: Bearer <token>`; el token está en la cookie de la red:
`<datadir>/.cookie` en mainnet, `<datadir>/testnet/.cookie` y `<datadir>/regtest/.cookie` en
las redes de prueba. `quantic-cli --network <red>` la lee sola y apunta al puerto RPC de la red
(9734, 19734 o 29734, siempre en 127.0.0.1 salvo `rpc_allow_remote = true`). Otros usuarios,
con su lista de métodos, en [Acceso](#acceso). Admite lotes (un arreglo de peticiones).

| Método | Parámetros | Devuelve |
| --- | --- | --- |
| `getblockchaininfo` | – | red, altura (`blocks`), punta, trabajo acumulado, `headers` (altura del mejor encabezado válido: igual a `blocks` si está sincronizado, mayor mientras faltan cuerpos), modo seguro, tarifa base, `pruned`, `pruneheight` (0 = nada podado), `size_on_disk` (bytes de bloques guardados) |
| `pruneblockchain` | altura | poda a mano hasta esa altura, como mucho la punta menos 1.440; devuelve la altura podada. Solo con `prune_mb` > 0. Ver [poda.md](poda.md) |
| `getbestblockhash` | – | id de la punta activa |
| `waitfornewblock` | [plazo en ms; 0 o nada = 10 min, el máximo] | `hash` y `height` de la punta cuando cambia, o la de ahora si vence el plazo. Espera sin bloquear el servidor; hasta 32 esperas a la vez |
| `waitforblockheight` | altura, [plazo en ms] | `hash` y `height` en cuanto la punta llega a esa altura (enseguida si ya llegó), o la de ahora si vence el plazo |
| `getblockhash` | altura | id en la cadena activa |
| `getblockheader` | id | encabezado, altura, confirmaciones (−1 fuera de la cadena activa), trabajo acumulado, estado |
| `getchaintips` | – | puntas de todas las ramas: `active`, `valid-fork`, `headers-only`, `invalid` |
| `generatetoaddress` | n (≤ 1.000), dirección | ids de los bloques minados, llenos como mucho hasta la zona sin penalización por tamaño. Error si el nodo no acepta como punta un bloque que minó (los anteriores de esa llamada quedan). **Solo regtest** |
| `getblock` | id, [verbosidad 0/1/2, por defecto 1] | 0: el bloque en hex. 1: encabezado (como `getblockheader`) más `size`, `vsize`, `ntx`, `tx` (txids) y `nextblockhash`. 2: igual, con cada tx entera (como `getrawtransaction` detallado). Error claro si el bloque está podado o solo tenemos su encabezado |
| `getrawtransaction` | txid, [detallado: `true`/`false` o 1/0], [id de bloque] | tx en hex; detallado: `txid`, `wtxid`, `size`, `vsize`, `vin` (con testigos en hex), `vout` (valor en quanta, `commitment`, `reveal` si es un commit), `extensions` (solo si hay: `kind` y `data` en hex; [QIP-0003](qip/0003-compromiso-l2.md)), `hex`, y `blockhash`/`confirmations` o `in_mempool`. Una tx confirmada se encuentra sin el id del bloque solo con `txindex = true`; sin él, hay que darlo |
| `getrawmempool` | [detallado] | txids; detallado: por txid, `wtxid`, `vsize`, `fee`, `tip`, `height` |
| `gettxout` | txid, n, [con mempool, por defecto `true`] | salida sin gastar: `value`, `commitment`, `coinbase`, `height`, `confirmations`, `bestblock`; `null` si no existe, ya se gastó o (con mempool) la gasta una tx de la mempool. Solo salidas confirmadas |
| `sendrawtransaction` | tx en hex | txid |
| `submitpackage` | padre en hex, hijo en hex | `[txid del padre, txid del hijo]`. El par entra junto (paquete 1+1): el padre puede pagar menos que la tarifa base si el hijo paga la diferencia (CPFP, ver `quantic-mempool`) |
| `validateaddress` | dirección | `isvalid`, `address`, `commitment` y `network`; si no es válida en esta red, `isvalid: false` y `error` (dice si es de otra red) |
| `decoderawtransaction` | tx en hex | la tx como en `getrawtransaction` detallado (lectura estricta: sin bytes de más) |
| `createrawtransaction` | `[{"txid", "vout", "sequence"?}, …]`, salidas, [locktime] | tx sin firmar en hex (versión 1). Salidas: `[{"dirección": quanta}, …]` (en ese orden) o `{"dirección": quanta, …}` (en orden alfabético de dirección). Montos en quanta, enteros y mayores que 0; direcciones de la red del nodo; hasta 1000 entradas y 1000 salidas, sin entradas repetidas. No comprueba fondos |
| `createqpsbt` | los de `createrawtransaction` | QPSBT en hex para firmar fuera (`quantic-cli firmar`). Cada entrada tiene que estar en el UTXO o en la mempool, con su bloque guardado (no podado). Las salidas no pueden sumar más que las entradas; lo que sobra es la tarifa |
| `decodeqpsbt` | QPSBT en hex | `tx`, `inputs` (txid, vout, valor, dirección, compromiso; ruta, hoja y prueba si vienen), `outputs`, `total_in`, `total_out`, `fee`, `size_estimated`, `vsize_estimated` y `feerate_estimated` de la tx ya firmada |
| `importaddresses` | direcciones, [etiqueta], [reescanear: `true`] | agrega direcciones a la cartera vigilada (sin llaves): una lista (textos u objetos `{"address", "change", "index", "account"}`), el objeto de `quantic-cli address --exportar` o la ruta absoluta de ese archivo en la máquina del nodo; hasta 100 000 por llamada. Las ya vigiladas no cambian. Reescanear recorre la cadena (rápido con `addrindex`); con poda, falla si faltan bloques. Devuelve `imported`, `already_watched`, `rescanned` y `watched` |
| `getnewaddress` | [etiqueta] | la próxima dirección de recepción importada que no se entregó ni recibió nada (y la marca entregada). Error si no queda ninguna; con menos del 10 % libres, aviso en el registro y en `getwalletinfo` |
| `getwalletinfo` | – | `watch_only: true`, `private_keys: false`, `addresses`, `receive_addresses`, `receive_free`, `given` y `warning` si quedan pocas libres |
| `getbalance` | [minconf: 1] | saldo en quanta: salidas maduras sin gastar (ni en la cadena ni en la mempool) con al menos `minconf` confirmaciones (0 = también las de la mempool). Las coinbase inmaduras no cuentan |
| `listunspent` | [minconf: 1], [maxconf: 9999999] | salidas sin gastar: `txid`, `vout`, `address`, `label`, `amount`, `confirmations`, `coinbase`, `spendable` (madura) y `path` si se sabe |
| `getreceivedbyaddress` | dirección, [minconf: 1] | lo recibido por una dirección vigilada (sin coinbase inmaduras) |
| `listreceivedbyaddress` | [minconf: 1], [incluir vacías: `false`] | por dirección: `address`, `label`, `amount`, `confirmations` y `txids` |
| `gettransaction` | txid | una tx de la cartera: `amount` (neto, sin la tarifa), `fee` (si todas las entradas son de la cartera), `confirmations`, `blockhash`, `blockheight`, `blockindex`, `in_mempool`, `details` y `hex` |
| `listtransactions` | [etiqueta: `"*"`], [cantidad: 10], [salto: 0] | las filas más recientes, de la más vieja a la más nueva: `category` (`receive`, `send`, `generate`, `immature`), `amount`, `address`, `label`, `vout`, `confirmations`, `blockhash`… |
| `listsinceblock` | [id de bloque], [confirmaciones objetivo: 1] | `transactions` (en bloques después de ese en la cadena activa, y en la mempool), `removed` (de bloques de una rama abandonada entre ese bloque y la cadena activa), `lastblock` (para la próxima llamada) y `safemode` |
| `walletcreatefundedqpsbt` | salidas (como en `createrawtransaction`), [opciones] | QPSBT que paga las salidas con monedas de la cartera vigilada, listo para `quantic-cli firmar` (con la ruta de cada entrada): `qpsbt`, `fee`, `feerate`, `vsize_estimated`, `size_estimated`, `inputs`, `changepos` (−1 sin cambio) y `change_address`. Opciones: `feerate` (quanta/vB; por defecto la de `estimatefee 6`, nunca menos que la mínima), `minconf` (1), `change_address` (vigilada; por defecto la primera libre de la rama de cambio, que queda entregada) y `consolidar` (false). Elige de la moneda más grande a la más chica, para usar las menos entradas; un cambio de menos de 1000 quanta va a la tarifa. Error si haría falta pasar los 100 000 vB |
| `scanutxos` | lista de compromisos (hex de 48 B, hasta 1.000) | `height`, `coinbase_maturity`, `confirmed` (por moneda: `txid`, `vout`, `value`, `commitment`, `height`, `confirmations`, `coinbase`, `mature`, `spent_in_mempool`) y `unconfirmed` (salidas de la mempool que les pagan). Sin `addrindex` recorre todo el UTXO; con él, solo esos compromisos. Para la cartera de `quantic-cli` |
| `scanhistory` | lista de compromisos (hex de 48 B, hasta 1.000) | `height`, `transactions` (`txid`, `height` o `null` en la mempool, `blockhash`, `confirmations`, `coinbase`, `received`, `sent`) y `used` (compromisos que recibieron algo). Sin `addrindex` recorre todos los bloques de la cadena activa (en un nodo podado falla si falta alguno); con él, solo los registros de esos compromisos, con la misma respuesta |
| `getaddressutxos` | lista de direcciones de la red (hasta 1.000) | monedas confirmadas sin gastar, en orden de la cadena: `address`, `txid`, `vout`, `value`, `height`, `confirmations`, `coinbase`, `mature`. Necesita `addrindex` |
| `getaddresstxids` | lista de direcciones, [desde], [hasta] (alturas inclusivas) | txids confirmados que les pagan o gastan sus monedas, sin repetir, en orden de la cadena. Necesita `addrindex` |
| `getaddressbalance` | lista de direcciones | `balance` (confirmado sin gastar, en quanta), `immature` (la parte de coinbase inmadura), `received` (total recibido), `height`. Necesita `addrindex` |
| `getindexinfo` | – | por índice encendido (`txindex`, `addrindex`): `synced` y `best_block_height`. `{}` sin índices |
| `estimatefee` | bloques objetivo | base + propina sugerida (quanta/vB) |
| `getmempoolinfo` | – | tamaño, bytes |
| `getpeerinfo` | – | por par: dirección, entrante/saliente, tipo (`inbound`, `outbound-full`, `block-relay`, `manual`, `feeler`), versión, altura inicial, servicios (`1` completo, `1024` podado), puntaje de mal comportamiento, bytes enviados/recibidos, latencia |
| `getconnectioncount` | – | conexiones listas |
| `addnode` | `ip:puerto`, `add` \| `remove` \| `onetry` | – (las manuales no cuentan en el límite de salientes) |
| `setban` | ip, `add` \| `remove`, [segundos] | – (al banear se cortan sus conexiones; 24 h por defecto) |
| `listbanned` | – | ip y fin del baneo |
| `clearbanned` | – | – |
| `getcheckpointstatus` | – | custodios cargados, umbral, intervalo, validez y el último checkpoint (altura, id, quiénes firmaron, altura de caducidad, si está en la cadena activa) |
| `submitcheckpoint` | checkpoint firmado en hex (`quantic-cli rpc submitcheckpoint @ckp.hex`) | `true` si es nuevo, `false` si ya estaba; error si no alcanzan las firmas. Ver [checkpoints.md](checkpoints.md) |
| `getauxblock` | [dirección] (sin ella, `mining_address`); con 2 parámetros (id, auxpow) entrega, como en Namecoin | `hash`, `previousblockhash`, `height`, `bits`, `target` (hex big-endian), `coinbasevalue`, `commitment` (bytes a poner en la coinbase de Bitcoin), `transactions`. Ver [mineria-fusionada.md](mineria-fusionada.md) |
| `createauxblock` | dirección | Igual que `getauxblock` |
| `submitauxblock` | id, auxpow en hex | `true`, o error con el motivo (plantilla vencida u obsoleta, compromiso, rama Merkle, trabajo, validación del bloque) |
| `getsafemode` | – | `false`, o la altura de la bifurcación, la profundidad y la punta que no se siguió |

## Índices opcionales

`txindex = true` y `addrindex = true` en el TOML (apagados por defecto) mantienen un índice de
transacciones (txid → bloque) y otro de direcciones (compromiso → salidas que le pagan y sus
gastos). Se escriben en el mismo lote atómico que el UTXO al conectar y al deshacer cada bloque:
una reorganización los corrige y un corte de luz no los deja a medias. Al encenderlos en una
base que ya tiene cadena se reconstruyen al arrancar, desde los bloques y sus datos de deshacer;
al apagarlos se olvidan y se reconstruyen al volver a encenderlos. Necesitan todos los bloques:
con `prune_mb` el nodo no arranca, y con índices no se poda. Las direcciones de `getaddress*`
tienen que ser de la red del nodo; una de otra red es un error.

## Avisos de bloques

`blocknotify` en el TOML ejecuta un programa cada vez que cambia la punta, con el id del bloque
en lugar de `%s`:

```toml
blocknotify = ["/usr/local/bin/aviso-bloque", "--red", "testnet", "%s"]
# o, separado por espacios (sin comillas ni nada de shell):
blocknotify = "/usr/local/bin/aviso-bloque %s"
```

- **Sin shell:** el programa recibe los argumentos tal cual (`;`, `|` o `$()` no hacen nada) y
  tiene que ser una ruta absoluta (no hay `PATH`). Un comando mal escrito impide arrancar.
- **Entorno vacío:** no hereda variables del nodo. El token RPC está en la cookie y el proceso no
  la recibe; si el programa necesita hablar con el RPC, que la lea él.
- **Límites:** hasta 4 procesos a la vez y 60 s cada uno (después se mata). Si las puntas llegan
  más rápido (descarga inicial, `generatetoaddress`), se salta a la última: el programa siempre
  recibe la más reciente, pero puede no ver todas las intermedias. Para no perder ninguna,
  `getblockhash` por altura desde la última procesada.
- Un comando que falla, no existe o tarda deja un aviso en el registro; el nodo sigue.

`waitfornewblock` y `waitforblockheight` sirven para lo mismo sin un programa aparte (long
polling).

## Transacciones sin firmar (QPSBT)

El nodo no tiene llaves. Para pagar desde un servidor de solo vigilancia, la firma se hace en
otra máquina, sin red:

```sh
# 1. En el nodo: arma el QPSBT (entradas del UTXO; montos en quanta).
quantic-cli rpc createqpsbt '[{"txid":"…","vout":1}]' '[{"qt1…":700000000},{"qt1…cambio":299980000}]' \
  | jq -r .result > pago.qpsbt
quantic-cli rpc decodeqpsbt "$(cat pago.qpsbt)"     # revisar: tarifa, tamaño, destinos
# 2. Sin red, con la frase: muestra el resumen, pide «si» y firma.
quantic-cli firmar pago.qpsbt --salida pago.hex
# 3. En el nodo: envía.
quantic-cli rpc sendrawtransaction "$(cat pago.hex)"
```

Formato `QTC-PSBT-v1` (binario; en el archivo, en hex): la etiqueta, la magia de la red, la tx
sin firmar y, por cada entrada, el valor, el compromiso gastado, la **tx anterior completa**
(sin testigos), y opcionalmente la hoja con su prueba Merkle y la ruta en la cartera
(`crates/quantic-wallet/src/qpsbt.rs`). La lectura es estricta: sin bytes de más ni banderas
desconocidas, una entrada de datos por entrada, sin entradas repetidas ni testigos.

- **Valor de las entradas:** el firmante calcula el txid de la tx anterior, que tiene que ser el
  de la entrada, y comprueba que la salida tenga el valor y el compromiso declarados. Un valor
  falso se rechaza antes de mostrar el resumen, así que la tarifa que se muestra es la real. (El
  mensaje que se firma ya cubre todos los montos gastados, así que con un valor falso la tx
  tampoco sería válida; la comprobación evita llegar a firmarla.)
- **Hoja y prueba:** un nodo de solo vigilancia no conoce las llaves públicas, así que van
  vacías y el firmante las deriva de la frase. Si vienen, la prueba tiene que llevar de la hoja
  al compromiso y la hoja tiene que ser la A estándar de esas llaves; si no, no se firma.
- **Tamaño:** cada entrada firmada con la hoja A lleva unos 7 KB de testigo (llave ML-DSA-87 de
  2 592 B y firma de 4 627 B, más Schnorr), unos 1 900 vB. Una tx de 50 entradas mide unos
  95 000 vB, cerca del tope de 100 000 de la política.

## Cartera vigilada (solo vigilancia)

El nodo sigue direcciones sin tener llaves: solo sus compromisos, una etiqueta y la ruta en la
cartera. Para gastar se arma un QPSBT y se firma fuera (sección anterior).

```sh
# En la máquina de la frase: 10 000 direcciones de recepción, sin secretos.
quantic-cli --network testnet address --listar 10000 --exportar depositos.json
# En el nodo (la ruta es de la máquina del nodo):
quantic-cli --network testnet rpc importaddresses '"/srv/quantic/depositos.json"' '"depositos"'
quantic-cli --network testnet rpc getnewaddress '"cliente-42"'
quantic-cli --network testnet rpc listsinceblock '"<lastblock de la llamada anterior>"'
```

- **Guardado:** columna propia (`wallet`) en la base de la cadena. Los movimientos se escriben
  y se borran en el mismo lote atómico que cada bloque, así que una reorganización los deshace
  igual que al UTXO, y no hay que reescanear. Etiquetas y entregadas se guardan aparte.
- **Reorganizaciones:** `listsinceblock` con el `lastblock` de la llamada anterior devuelve en
  `removed` las tx de los bloques que salieron de la cadena activa; si vuelven a confirmarse,
  aparecen otra vez en `transactions`. Acreditar solo con al menos `max_reorg_depth + 1` = 21
  confirmaciones, y nunca con `safemode: true`.
- **Costo:** cada consulta recorre las direcciones vigiladas y la mempool; con cientos de miles
  de direcciones, conviene `addrindex` y consultar con `listsinceblock`, que lee solo lo nuevo.
- **`txnotify`:** como `blocknotify` (sin shell, entorno vacío, ruta absoluta, 4 procesos a la vez
  y 60 s cada uno), con `%s` = txid, para cada tx que paga a una dirección vigilada o gasta una
  salida vigilada: al entrar en la mempool y otra vez en cada bloque que la confirma. Hasta
  10 000 avisos en cola; con la cola llena se pierden avisos (con un mensaje en el registro), así
  que `listsinceblock` sigue siendo la fuente de verdad.

```toml
txnotify = ["/usr/local/bin/aviso-tx", "%s"]
```

## Retiros

```sh
# En el nodo vigilado: 50 pagos en una tx (montos en quanta).
quantic-cli rpc walletcreatefundedqpsbt '[{"qt1…":150000000},{"qt1…":2500000}]' | jq -r .result.qpsbt > retiro.qpsbt
# Sin red, con la frase:
quantic-cli firmar retiro.qpsbt --salida retiro.hex
quantic-cli rpc sendrawtransaction "$(cat retiro.hex)"
```

- **Tamaño:** cada entrada pesa unos 1 900 vB y cada salida unos 60 vB, así que una tx de
  política (100 000 vB) admite unas 50 entradas. Con muchas monedas chicas (depósitos), conviene
  consolidar cuando las tarifas están bajas: `{"consolidar": true}` agrega las más chicas que
  todavía pagan su propio peso, hasta el tope.
- **Cambio:** a la primera dirección libre de la rama de cambio importada
  (`address --listar N --rama-cambio --exportar`); cada QPSBT usa una nueva.
- **Sin bloqueo de monedas:** dos QPSBT armados seguidos, sin enviar el primero, pueden elegir
  las mismas monedas; solo uno entrará en la mempool. Enviar (o descartar) cada uno antes de
  armar el siguiente.
- Desde la CLI, sin nodo vigilado: `quantic-cli enviar --a <dirección>=<monto> …` (repetido, hasta
  1000) o `--csv pagos.csv` (`dirección,monto` por línea, montos en QTIC).

## Acceso

**Quién entra.**
- **La cookie** (`Authorization: Bearer <token>`, o Basic con el usuario `__cookie__`) puede todo.
  La crea el nodo en cada arranque, con permisos 0600.
- **Usuarios de `rpcauth`** (Basic `usuario:contraseña`): cada uno con una sal y el HMAC-SHA256 de
  su contraseña, como en Bitcoin Core. El nodo no guarda la contraseña. Se generan sin red:

  ```sh
  quantic-cli rpcauth retiros --contrasena-archivo /etc/exchange/rpc-retiros   # archivo nuevo 0600
  # rpcauth = ["retiros:3f9c…$5b1e…"]   ← va a la configuración del nodo
  ```

- **Lista de métodos** (`rpcwhitelist`): por usuario, `usuario:método,método`. Un usuario sin
  línea puede todo. Un método fuera de la lista da **HTTP 403**, y en un lote rechaza el lote
  entero, sin ejecutar ninguna petición.

```toml
rpcauth = ["depositos:…$…", "retiros:…$…"]
rpcwhitelist = [
  "depositos:getblockchaininfo,getbestblockhash,getblockhash,getblock,listsinceblock,gettransaction,getbalance,getnewaddress,waitfornewblock,getsafemode",
  "retiros:walletcreatefundedqpsbt,decodeqpsbt,sendrawtransaction,gettransaction,getsafemode",
]
```

Una configuración mal escrita (hmac que no tiene 64 caracteres hex, usuario repetido o una lista
para un usuario que no existe) **no arranca** el nodo.

**Lotes.** Un arreglo de hasta **100** peticiones recibe un arreglo de respuestas en el mismo
orden, cada una con su `id`. Una petición inválida o un método desconocido llevan su propio error
(`-32600`, `-32601`) sin cortar las demás. Un lote vacío o de más de 100 da HTTP 400.

**Límites.**

| Límite | Valor | Al pasarlo |
| --- | --- | --- |
| Cuerpo de la petición | 16 MiB | 413 |
| Peticiones a la vez (un lote cuenta como una) | 64 | 503, sin esperar |
| `Content-Type` | `application/json` | 415 (un formulario de otro sitio no puede mandarlo) |
| Autenticación fallida | espera 250 ms | 401 |

Las credenciales se comparan en tiempo constante.

**Fuera de la máquina: TLS con un proxy inverso.** El RPC no cifra. `rpc_allow_remote` sigue en
`false` por defecto y el nodo escucha en 127.0.0.1. Para llegar desde otra máquina, sin tocar
`rpc_listen`, ponga delante un proxy con TLS (y, mejor, con certificados de cliente) en la misma
máquina. Por ejemplo, con nginx:

```nginx
server {
    listen 443 ssl;
    ssl_certificate     /etc/ssl/quantic/servidor.pem;
    ssl_certificate_key /etc/ssl/quantic/servidor.key;
    ssl_client_certificate /etc/ssl/quantic/ca-clientes.pem;   # solo clientes con certificado
    ssl_verify_client on;
    client_max_body_size 16m;
    location = / {
        limit_except POST { deny all; }
        proxy_pass http://127.0.0.1:9734;   # el Authorization del cliente pasa tal cual
    }
}
```

Cada sistema se conecta con su propio usuario de `rpcauth` y la lista de métodos más corta que le
alcance. El nodo de depósitos no necesita `sendrawtransaction`, y el de retiros no necesita
`importaddresses`.

## Intercambios atómicos (HTLC)

`quantic-cli htlc` no usa métodos nuevos. `crear` lee la altura (`getblockchaininfo`); `cobrar`
y `reembolsar` comprueban la salida con `gettxout` (que exista, que no esté gastada, que pague a
este HTLC y, para cobrar, que tenga 21 confirmaciones) y envían con `sendrawtransaction`;
`extraer-preimagen --tx` usa `getrawtransaction` (en la mempool, con `txindex` o con el id del
bloque). El nodo rechaza un reembolso antes de `vence`: no es final. Guía completa, con el script
de Bitcoin y los tiempos: [intercambio-btc.md](intercambio-btc.md).

