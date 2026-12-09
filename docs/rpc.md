# API JSON-RPC

`POST /` con `Authorization: Bearer <token>`; el token está en `<datadir>/.cookie`.

| Método | Parámetros | Devuelve |
| --- | --- | --- |
| `getblockchaininfo` | – | red, altura, punta, modo seguro, tarifa base |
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
| `getsafemode` | – | verdadero si el nodo está en modo seguro |
