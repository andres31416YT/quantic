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
| `getpeerinfo` | – | pares, id de sesión cifrada |
| `getcheckpointstatus` | – | último checkpoint, firmantes, caducidad |
| `getauxblock` | – | id de bloque a comprometer, objetivo, etiqueta |
| `submitauxblock` | id, auxpow en hex | aceptado / motivo |
| `getsafemode` | – | verdadero si el nodo está en modo seguro |
