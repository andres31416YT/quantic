# Integración para exchanges y custodios

Cómo acreditar depósitos y pagar retiros de QTIC sin guardar llaves en el nodo. Es un resumen
para quien integra. El detalle de cada método está en [rpc.md](rpc.md), la cartera de la línea
de comandos en [cartera.md](cartera.md) y los intercambios con Bitcoin en
[intercambio-btc.md](intercambio-btc.md).

> Testnet y mainnet **todavía no están lanzadas** ([despliegue.md](despliegue.md)). Todo lo de
> esta guía se puede probar hoy en regtest.

## Resumen

| Tema | Valor |
| --- | --- |
| Unidad | 1 QTIC = 100 000 000 quanta. El RPC usa **quanta** (enteros) |
| Direcciones | Bech32m: `qt1…` en mainnet (**88 caracteres**), `tqt1…` en testnet (89), `rqt1…` en regtest (90). **Sin memo ni etiqueta de destino**: una dirección por cliente |
| Confirmaciones para acreditar | **21** (`max_reorg_depth + 1`), unos **42 min** con bloques de 2 min, **y** `getsafemode` = `false` |
| Coinbase | Madura a los **100** bloques |
| Tamaño de tx | Unos **1 900 vB** por entrada (≈ 7,3 KB de bytes: firmas ML-DSA-87 + Schnorr) y unos 60 vB por salida. Tope de política: **100 000 vB** (unas 50 entradas) |
| Tarifa | Tarifa base del bloque (se quema) + propina, en quanta/vB. Ninguna tx entra por debajo de base + propina mínima. `estimatefee 6` da una tasa sugerida |
| Reemplazo | Full-RBF: una tx de la mempool puede reemplazarse por otra que gasta lo mismo y paga más |
| Llaves | Fuera del nodo. El nodo vigila direcciones y arma tx sin firmar; se firma sin red con la frase |

## 1. El nodo

```toml
# quantic.toml (mainnet): ver config/mainnet.toml.example
datadir = "/var/lib/quantic"
txnotify = ["/opt/exchange/bin/tx-recibida", "%s"]      # por cada tx de la cartera vigilada
blocknotify = ["/opt/exchange/bin/bloque-nuevo", "%s"]  # por cada punta nueva
rpcauth = ["depositos:…$…", "retiros:…$…"]             # quantic-cli rpcauth <usuario>
rpcwhitelist = [
  "depositos:getblockchaininfo,getbestblockhash,getblockhash,getblock,listsinceblock,gettransaction,getnewaddress,getwalletinfo,getsafemode,waitfornewblock",
  "retiros:validateaddress,walletcreatefundedqpsbt,createqpsbt,decodeqpsbt,sendrawtransaction,gettransaction,getrawtransaction,getsafemode,estimatefee",
]
# txindex = true      # opcional: getrawtransaction de cualquier tx confirmada
# addrindex = true    # opcional: getaddressutxos / getaddresstxids / getaddressbalance
```

- **Sin poda** si usa `txindex` o `addrindex`: el nodo se niega a arrancar con las dos cosas. La
  cartera vigilada funciona con poda, pero no puede reescanear bloques podados.
- **Índices** apagados por defecto. Se reconstruyen desde los bloques y se deshacen con cada
  reorganización ([rpc.md](rpc.md#índices-opcionales)).
- **El RPC escucha en 127.0.0.1** y no cifra. Para otra máquina, use un proxy TLS delante y un
  usuario de `rpcauth` por sistema, con la lista de métodos más corta que le alcance
  ([rpc.md](rpc.md#acceso)). `rpc_allow_remote` queda en `false`.
- **Varios nodos:** compare `getbestblockhash` y `getchaintips` entre dos o más nodos propios
  conectados a pares distintos. Una diferencia que dura es una alerta.

## 2. Direcciones de depósito

Las direcciones salen de una frase que **no está en el nodo**. Se exportan sin secretos y se
importan en el nodo vigilado:

```sh
# En la máquina de la frase (sin red):
quantic-cli address --listar 100000 --exportar depositos.json --account 0 --frase-archivo frase
quantic-cli address --listar 10000 --rama-cambio --exportar cambio.json --account 0 --frase-archivo frase
# En el nodo:
quantic-cli rpc importaddresses /ruta/absoluta/depositos.json depositos
quantic-cli rpc importaddresses /ruta/absoluta/cambio.json cambio
```

- `getnewaddress` entrega la próxima dirección nunca entregada y sin fondos. Con menos del 10 %
  libres avisa (registro y `getwalletinfo`): exporte e importe más con `--index`.
- **Una dirección por cliente**, porque no hay memo. Reutilizar direcciones enlaza los pagos.
- Valide toda dirección que le den para retirar con `validateaddress`: una de otra red (`tqt`,
  `rqt`) da `isvalid: false` y un `error` que lo dice.

## 3. Depósitos

```text
bucle:
  esperar txnotify, blocknotify o waitfornewblock
  r = listsinceblock(cursor, 21)
  si r.safemode != false: PARAR acreditaciones y avisar (ver §7)
  para cada tx en r.removed:       descontar si ya se había acreditado (reorganización)
  para cada tx en r.transactions:
      category "receive" y confirmations ≥ 21  → acreditar una sola vez (txid, vout)
      category "receive" y confirmations < 21  → mostrar como pendiente
  cursor = r.lastblock
```

- Con `listsinceblock <cursor> 21`, `lastblock` queda 21 bloques atrás, así que cada tx se vuelve
  a informar hasta llegar a 21 confirmaciones. Acredite por `(txid, vout)`, solo una vez.
- **Reorganizaciones:** hasta 20 bloques, el nodo sigue la rama con más trabajo. Las tx de la
  rama abandonada salen en `removed` y, si siguen siendo válidas, vuelven a la mempool. Con 21
  confirmaciones, una reorganización ya no puede sacar un depósito sin que el nodo entre en
  modo seguro.
- `getbalance 21` da el saldo con 21 confirmaciones. Las coinbase inmaduras no cuentan.
- `gettransaction <txid>` da el detalle de una tx de la cartera (montos netos, confirmaciones,
  bloque, en la mempool o no).
- No acredite **nada** de la mempool. Una tx sin confirmar puede reemplazarse (full-RBF).

## 4. Retiros

```sh
# 1. En el nodo vigilado (usuario "retiros"): QPSBT sin firmar, hasta unos 50 entradas
quantic-cli rpc walletcreatefundedqpsbt '[{"qt1…":150000000},{"qt1…":2500000}]' \
    | jq -r .result.qpsbt > lote.qpsbt
# 2. En la máquina de firma, SIN RED: muestra destinos, cambio, tarifa y pide «si»
quantic-cli firmar lote.qpsbt --salida lote.hex --frase-archivo frase
# 3. De vuelta en el nodo
quantic-cli rpc sendrawtransaction "$(cat lote.hex)"
```

- **Lotes:** muchas salidas en una tx abaratan los retiros. Cada salida suma unos 60 vB y cada
  entrada unos 1 900. Un lote de 50 destinos con una entrada mide unos 5 000 vB.
- **Cambio:** a la rama de cambio importada, una dirección nueva por QPSBT.
- **Una QPSBT a la vez:** el nodo no bloquea monedas. Dos QPSBT armadas seguidas pueden elegir
  las mismas, y solo una entraría en la mempool. Envíe o descarte cada una antes de armar la
  siguiente.
- **Firma:** `firmar` comprueba cada entrada contra su compromiso, reconoce el cambio como propio
  y tiene un tope de tasa (`--tarifa-maxima`, 1 000 quanta/vB por defecto).
- **Tx atascada:** sus entradas ya figuran gastadas en la mempool, así que
  `walletcreatefundedqpsbt` no las vuelve a elegir. Arme el reemplazo con `createqpsbt` (las
  mismas entradas y salidas, con menos cambio y por lo tanto más tarifa), fírmelo y envíelo: por
  full-RBF reemplaza a la anterior si paga más.
- `quantic-cli enviar --csv pagos.csv` hace lo mismo desde una cartera de la línea de comandos,
  sin nodo vigilado.

## 5. Consolidación

Los depósitos dejan muchas monedas chicas, y cada una cuesta unos 1 900 vB al gastarla. Cuando
`estimatefee` esté baja, consolide hacia la rama de cambio:

```sh
quantic-cli rpc walletcreatefundedqpsbt '[{"qt1…<dirección propia>":<monto>}]' '{"consolidar": true}'
```

Con `consolidar`, se agregan las monedas más chicas que todavía pagan su propio peso, hasta el
tope de 100 000 vB.

## 6. Tamaño y tarifas

- La **tarifa base** sube con los bloques llenos y baja con los vacíos (nunca menos de 1
  quanta/vB) y se quema. La **propina** va al minero. Lo que se pide a una tx es `tasa ≥ base +
  propina mínima`, y esa suma es lo que devuelve `estimatefee`.
- `walletcreatefundedqpsbt` usa `estimatefee 6` por defecto (o `feerate`), nunca por debajo de
  la mínima. `decodeqpsbt` muestra `vsize_estimated`, `size_estimated` y la tasa resultante
  antes de firmar.
- El testigo cuenta 1/4 en los vbytes, pero los bytes reales importan para el ancho de banda y
  el disco: unos 7,3 KB por entrada.

## 7. Modo seguro

`getsafemode` es `false` en la operación normal. Si devuelve un objeto (`fork_height`, `depth` y
`candidate`), el nodo vio una rama válida con más trabajo que se aparta más de 20 bloques, o una
rama oculta sin el doble de trabajo, y **no reorganiza solo**.

- `getblockchaininfo` (`safe_mode`) y `listsinceblock` (`safemode`) lo informan.
- **Detenga acreditaciones y retiros** hasta que se analice la causa. No hay un RPC para salir
  del modo seguro: la salida es una decisión explícita ([despliegue.md](despliegue.md#5-si-algo-falla-en-las-primeras-24-h)).

## 8. Lista de comprobación

- [ ] Nodo propio, sincronizado, sin poda si usa índices, y al menos un segundo nodo para comparar.
- [ ] RPC en 127.0.0.1. Un usuario de `rpcauth` por sistema, con `rpcwhitelist`. TLS con proxy si
      sale de la máquina.
- [ ] La frase de los depósitos **no** está en el nodo. Se exportaron las direcciones de
      recepción y de cambio y se importaron con `importaddresses`.
- [ ] Una dirección por cliente (no hay memo). Las direcciones de retiro se validan con
      `validateaddress`.
- [ ] Se acredita con **≥ 21 confirmaciones** y `safemode` en `false`, por `(txid, vout)`, una sola vez.
- [ ] Se procesan las tx de `removed` (reorganizaciones) y no se acredita nada de la mempool.
- [ ] Las coinbase solo se usan maduras (100 bloques).
- [ ] Los retiros se firman sin red, con el resumen revisado. Una QPSBT a la vez.
- [ ] Los lotes y las consolidaciones respetan los 100 000 vB.
- [ ] Hay alertas para modo seguro, reorganizaciones de 3 o más bloques, diferencias entre
      nodos y menos del 10 % de direcciones libres.
- [ ] Se probó todo el flujo en regtest (`scripts/regtest-4-nodos.sh` y las pruebas de
      `crates/quantic-node/tests/cartera_regtest.rs`).
