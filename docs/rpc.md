# API JSON-RPC

`POST /` con `Authorization: Bearer <token>`; el token está en `<datadir>/.cookie`.

| Método | Parámetros | Devuelve |
| --- | --- | --- |
| `getblockchaininfo` | – | red, altura, punta, trabajo acumulado, encabezados, modo seguro, tarifa base |
| `getbestblockhash` | – | id de la punta activa |
| `getblockhash` | altura | id en la cadena activa |
| `getblockheader` | id | encabezado, altura, confirmaciones (−1 fuera de la cadena activa), trabajo acumulado, estado |
| `getchaintips` | – | puntas de todas las ramas: `active`, `valid-fork`, `headers-only`, `invalid` |
| `generatetoaddress` | n (≤ 1.000), dirección | ids de los bloques minados. **Solo regtest** |
| `getblock` | id, verbosidad | bloque |
| `getrawtransaction` | txid | tx en hex |
| `sendrawtransaction` | tx en hex | txid |
| `estimatefee` | bloques objetivo | base + propina sugerida (quanta/vB) |
| `getmempoolinfo` | – | tamaño, bytes |
| `getpeerinfo` | – | por par: dirección, entrante/saliente, tipo (`inbound`, `outbound-full`, `block-relay`, `manual`, `feeler`), versión, altura inicial, puntaje de mal comportamiento, bytes enviados/recibidos, latencia |
| `getconnectioncount` | – | conexiones listas |
| `addnode` | `ip:puerto`, `add` \| `remove` \| `onetry` | – (las manuales no cuentan en el límite de salientes) |
| `setban` | ip, `add` \| `remove`, [segundos] | – (al banear se cortan sus conexiones; 24 h por defecto) |
| `listbanned` | – | ip y fin del baneo |
| `clearbanned` | – | – |
| `getcheckpointstatus` | – | último checkpoint, firmantes, caducidad |
| `getauxblock` | – | id de bloque a comprometer, objetivo, etiqueta |
| `submitauxblock` | id, auxpow en hex | aceptado / motivo |
| `getsafemode` | – | `false`, o la altura de la bifurcación, la profundidad y la punta que no se siguió |
