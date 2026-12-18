# API JSON-RPC

`POST /` con `Authorization: Bearer <token>`; el token está en la cookie de la red:
`<datadir>/.cookie` en mainnet, `<datadir>/testnet/.cookie` y `<datadir>/regtest/.cookie` en
las redes de prueba. `quantic-cli --network <red>` la lee sola y apunta al puerto RPC de la red
(9734, 19734 o 29734, siempre en 127.0.0.1 salvo `rpc_allow_remote = true`).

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
| `generatetoaddress` | n (≤ 1.000), dirección | ids de los bloques minados. **Solo regtest** |
| `getblock` | id, [verbosidad 0/1/2, por defecto 1] | 0: el bloque en hex. 1: encabezado (como `getblockheader`) más `size`, `vsize`, `ntx`, `tx` (txids) y `nextblockhash`. 2: igual, con cada tx entera (como `getrawtransaction` detallado). Error claro si el bloque está podado o solo tenemos su encabezado |
| `getrawtransaction` | txid, [detallado: `true`/`false` o 1/0], [id de bloque] | tx en hex; detallado: `txid`, `wtxid`, `size`, `vsize`, `vin` (con testigos en hex), `vout` (valor en quanta, `commitment`, `reveal` si es un commit), `hex`, y `blockhash`/`confirmations` o `in_mempool`. Una tx confirmada se encuentra sin el id del bloque solo con `txindex = true`; sin él, hay que darlo |
| `getrawmempool` | [detallado] | txids; detallado: por txid, `wtxid`, `vsize`, `fee`, `tip`, `height` |
| `gettxout` | txid, n, [con mempool, por defecto `true`] | salida sin gastar: `value`, `commitment`, `coinbase`, `height`, `confirmations`, `bestblock`; `null` si no existe, ya se gastó o (con mempool) la gasta una tx de la mempool. Solo salidas confirmadas |
| `sendrawtransaction` | tx en hex | txid |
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

