# Intercambio atómico QTIC↔BTC

Dos personas cambian QTIC por BTC sin confiar la una en la otra ni en un tercero. Cada una
bloquea sus fondos en un **HTLC** (*hash time-locked contract*) con el mismo hash `H = SHA-256(s)`:

- quien conoce `s` cobra;
- si nadie cobra, cada uno recupera lo suyo cuando vence su HTLC.

Al cobrar en una cadena, `s` queda publicada, y con ella la otra parte cobra en la otra cadena.

Del lado de Quantic, el HTLC es una salida con dos hojas de política (0x03), las mismas de
[l2.md](l2.md#htlc):

- **cobro** `{ receptor Y hashlock SHA-256(H) }`;
- **reembolso** `{ emisor Y after(vence) }`.

`quantic-cli htlc` arma todo. Del lado de Bitcoin, el HTLC es un P2WSH con el script de abajo.

> **El lado de Bitcoin no es poscuántico.** Sus firmas son ECDSA/Schnorr sobre secp256k1: una
> computadora cuántica que saque la llave privada de una llave pública revelada podría gastar el
> HTLC de Bitcoin, sobre todo mientras el cobro o el reembolso esperan en la mempool. El lado de
> Quantic sigue siendo híbrido (ML-DSA-87 + Schnorr), y el hash SHA-256 de la preimagen da 128
> bits contra Grover. **Un intercambio es tan seguro como su cadena más débil.** Para montos
> grandes, prefiera intercambios cortos y no reutilice llaves de Bitcoin.

## Quién hace qué

El ejemplo usa a **Alicia**, que tiene QTIC y quiere BTC y es la **iniciadora** (genera `s`), y a
**Bob**, que tiene BTC y quiere QTIC.

| Paso | Quién | Qué |
| --- | --- | --- |
| 1 | Alicia | `htlc secreto` → `s` (archivo 0600) y `H`. Le pasa `H` a Bob. |
| 2 | Los dos | `htlc llave --indice N --cuenta C` → hash de su llave de política (48 bytes en hex). Se los pasan. Bob le pasa también su llave pública de Bitcoin. |
| 3 | Alicia | `htlc crear --receptor <Bob> --emisor <Alicia> --hash H --vence T_QTIC --salida htlc.json` y `enviar <dirección del HTLC> <monto>`. Le pasa `htlc.json` y el txid a Bob. |
| 4 | Bob | Rehace la dirección con `htlc crear` y los mismos datos: tiene que salir igual. Espera **21 confirmaciones** de la salida (`gettxout`) y `getsafemode` en `false`. |
| 5 | Bob | Bloquea BTC en el P2WSH de abajo: receptor Alicia, emisor Bob, mismo `H`, `T_BTC` **al menos 24 h antes** que `T_QTIC`. |
| 6 | Alicia | Comprueba el script y el monto en Bitcoin y espera sus confirmaciones. Cobra en Bitcoin con `s`, **antes de `T_BTC`**. |
| 7 | Bob | Saca `s` del testigo de Bitcoin y cobra en Quantic con `htlc cobrar`, **antes de `T_QTIC`**. |
| — | Si algo falla | Bob recupera su BTC después de `T_BTC`, y Alicia sus QTIC con `htlc reembolsar` después de `T_QTIC`. |

Si quien tiene BTC es el iniciador, los papeles de las cadenas se invierten. La regla de los
vencimientos se mantiene: **el HTLC del iniciador vence después.**

## El script de Bitcoin (P2WSH)

```text
OP_IF
    OP_SIZE 32 OP_EQUALVERIFY          ← OBLIGATORIO
    OP_SHA256 <H> OP_EQUALVERIFY
    <llave pública del receptor>
OP_ELSE
    <T_BTC> OP_CHECKLOCKTIMEVERIFY OP_DROP
    <llave pública del emisor>
OP_ENDIF
OP_CHECKSIG
```

- Cobro: testigo `<firma> <s> 0x01 <script>`.
- Reembolso: testigo `<firma> <vacío> <script>`, con `nLockTime = T_BTC` y una entrada con
  `nSequence` distinta de `0xFFFFFFFF`.
- Bytes del comienzo: `63 82 01 20 88 a8 20 <H>` (`OP_IF OP_SIZE <32> OP_EQUALVERIFY OP_SHA256
  <H>`). `bitcoin-cli decodescript <hex>` muestra el script y su dirección P2WSH (`segwit.address`)
  para comprobarlos.

**Por qué `OP_SIZE 32`.** El consenso de Quantic solo acepta preimágenes de **exactamente 32
bytes** (la hoja 0x03 rechaza cualquier otro largo). Sin esa comprobación en Bitcoin, el
iniciador podría elegir una preimagen de otro largo: la usaría para cobrar en Bitcoin y la
contraparte no podría usarla en Quantic, así que perdería sus fondos. `htlc secreto` siempre
genera 32 bytes. Lo que hay que exigir es que el script de Bitcoin **tenga** `OP_SIZE 32
OP_EQUALVERIFY`, sobre todo si lo arma la otra parte.

## Tiempos

| Regla | Valor | Por qué |
| --- | --- | --- |
| `T_QTIC` desde ahora | **> 20 bloques** (`max_reorg_depth`): `htlc crear` lo exige. Se recomiendan **≥ 720** (24 h) y la CLI avisa por debajo | Que una reorganización no pueda deshacer el depósito después de un reembolso, y tiempo para reaccionar |
| Diferencia entre vencimientos | El del iniciador vence **≥ 24 h** después que el de la contraparte | Después de que el iniciador cobra (y publica `s`), la contraparte tiene al menos 24 h para cobrar en la otra cadena, aunque haya congestión o una caída |
| Confirmaciones de Quantic antes de actuar | **21** (`max_reorg_depth + 1`, ≈ 42 min) y `getsafemode` = `false` | Lo mismo que para un depósito ([exchanges.md](exchanges.md)). `htlc cobrar` se niega con menos, porque cobrar publica `s` |
| Confirmaciones de Bitcoin antes de publicar `s` | Según su política (p. ej. 6) | Una reorganización de Bitcoin podría borrar el HTLC de Bitcoin con `s` ya publicada |
| Vencimientos | Por **altura** en las dos cadenas | Quantic: bloques de 2 min. Bitcoin: unos 10 min, pero varía. Convierta con margen y cuente alturas, no horas |

Ejemplo, con Alicia como iniciadora y con Quantic en la altura `q` y Bitcoin en `b`:

| | Vence | ≈ desde ahora |
| --- | --- | --- |
| HTLC de Bitcoin (de Bob) | `T_BTC = b + 288` | 48 h |
| HTLC de Quantic (de Alicia) | `T_QTIC = q + 2160` | 72 h (24 h más) |

Alicia tiene que cobrar en Bitcoin antes de `b + 288`. Si lo hace al final, Bob todavía tiene 24 h
para cobrar en Quantic. Al vencer, el que gana es el que entra primero en un bloque: `htlc
cobrar` avisa si el HTLC ya venció.

## Comandos

```sh
# Alicia
quantic-cli htlc secreto --archivo preimagen          # imprime hash_sha256: H
quantic-cli htlc llave --indice 0 --cuenta 7 --frase-archivo frase-alicia
quantic-cli htlc crear --receptor <KB> --emisor <KA> --hash <H> --vence <T_QTIC> --salida htlc.json
quantic-cli enviar <dirección del HTLC> 100 --frase-archivo frase-alicia

# Bob: la misma dirección con los mismos datos, y que la salida exista con 21 confirmaciones
quantic-cli htlc crear … --salida htlc-bob.json
quantic-cli rpc gettxout <txid> <n> | jq .result

# Bob, después de que Alicia cobró en Bitcoin
bitcoin-cli getrawtransaction <txid del cobro> true | jq -r '.vin[0].txinwitness[1]' > preimagen
chmod 600 preimagen
quantic-cli htlc cobrar htlc-bob.json --utxo <txid>:<n> --preimagen-archivo preimagen \
    --a <dirección de Bob> --indice 0 --cuenta 7 --frase-archivo frase-bob

# Alicia, si nadie cobró y ya pasó T_QTIC
quantic-cli htlc reembolsar htlc.json --utxo <txid>:<n> --a <dirección de Alicia> \
    --indice 0 --cuenta 7 --frase-archivo frase-alicia

# Si el iniciador fuera Bob y Alicia la contraparte: sacar s del cobro en Quantic
quantic-cli htlc extraer-preimagen htlc.json --tx <txid> [--bloque <id>] --salida preimagen
```

- **Llaves:** use una **cuenta aparte** para intercambios (`--cuenta`) y un índice por
  intercambio. La llave del HTLC es una llave de la cartera: la misma frase la recupera.
- **Archivo del HTLC:** red, `H`, vencimiento, las dos llaves, dirección y compromiso.
  `cobrar`, `reembolsar` y `extraer-preimagen` rehacen la dirección y se niegan si el archivo
  no cuadra o es de otra red. No contiene secretos.
- **Antes de firmar**, la CLI muestra la salida, el monto, la tarifa y avisos (cobrar publica
  `s`; el HTLC ya venció) y pide «si». Comprueba que la preimagen corresponde a `H` y que la
  llave es la del lado que firma.
- **Preimagen:** en un archivo 0600. Quien la tiene puede cobrar los dos HTLC. No reutilice `H`
  entre intercambios.

## Lo que la CLI no hace

- **Commit-reveal:** si algún día se activa la válvula de emergencia (`emergency_from_height`,
  hoy `None` en todas las redes), gastar una hoja 0x03 exigirá un commit previo
  ([consensus-rules.md](consensus-rules.md), C13), y `htlc cobrar` y `htlc reembolsar` no lo
  arman. No empiece intercambios con la válvula activa.
- **El lado de Bitcoin:** lo arma su cartera de Bitcoin. El script de prueba
  `scripts/intercambio_btc.py` lo hace solo para regtest, sin protección de llaves.

## Prueba de punta a punta

- `scripts/intercambio-btc-regtest.sh` corre el intercambio completo con `bitcoind` y `quanticd`
  en regtest efímero (127.0.0.1, carpeta temporal) y la CLI real:
  - Alicia bloquea QTIC y Bob bloquea BTC con el P2WSH de arriba;
  - una preimagen de 33 bytes no pasa en Bitcoin por `OP_SIZE 32`, y el mismo HTLC sin esa
    comprobación (solo como control, nunca enviado) la habría aceptado;
  - una preimagen equivocada no pasa en Bitcoin y Alicia cobra con la buena;
  - Bob saca `s` del testigo y cobra en Quantic;
  - un reembolso de Bitcoin no vale antes de vencer y sí después.
- Corre en el workflow **opcional** `.github/workflows/intercambio-btc.yml`, con Bitcoin Core
  32.1 de hash fijado. No está entre los chequeos obligatorios.
- Sin Bitcoin, `quantic-node/tests/cartera_regtest.rs` (`htlc_cobro_extraccion_y_reembolso`)
  prueba el lado de Quantic:
  - cobro con 21 confirmaciones (con 1 se niega);
  - llave o preimagen equivocadas, rechazadas;
  - extracción de `s` de la mempool y del bloque;
  - reembolso: se niega antes de vencer, el nodo rechaza una tx adelantada y se acepta al vencer.
