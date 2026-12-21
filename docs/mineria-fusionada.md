# Guía para pools: minería fusionada con Bitcoin

Quantic usa la prueba de trabajo de Bitcoin (SHA-256d). Un pool que ya mina Bitcoin puede
minar Quantic **sin gastar energía extra**: le alcanza con poner 56 bytes en su coinbase.
Cualquier encabezado de Bitcoin cuyo hash llegue al objetivo **de Quantic** sirve para un
bloque de Quantic, aunque no alcance el de Bitcoin.

Las reglas de consenso están en [`consensus-rules.md`](consensus-rules.md) (C5 y C6) y el
código en `crates/quantic-consensus/src/auxpow.rs`.

## Resumen del flujo

```text
pool ── getauxblock ──────────▶ quanticd   ← hash, target, commitment
pool: pone `commitment` UNA vez en el scriptSig de su coinbase de Bitcoin
pool: mina Bitcoin como siempre
   cada share con SHA-256d(encabezado) ≤ target de Quantic:
pool ── submitauxblock hash auxpow ──▶ quanticd   → true, o el motivo del rechazo
```

## 1. Pedir trabajo: `getauxblock`

```sh
quantic-cli rpc getauxblock '"qt1...direccion..."'
```

Sin dirección se usa `mining_address` del TOML del nodo (`config/<red>.toml.example`).
`createauxblock` es un alias. En testnet: `quantic-cli --network testnet rpc getauxblock
'"tqt1..."'` (ver [Testnet](#testnet-con-bitcoin-testnet4)).

| Campo | Qué es |
| --- | --- |
| `hash` | Id del bloque de Quantic (48 bytes, hex) |
| `previousblockhash`, `height`, `bits` | Bloque anterior, altura y dificultad |
| `target` | Objetivo de Quantic: entero de 256 bits en hex big-endian |
| `coinbasevalue` | Lo que cobra la dirección: subsidio + propinas, en quanta (la tarifa base se quema) |
| `commitment` | **Los bytes a poner en la coinbase de Bitcoin**: `QNTCBLK:` (8 B) ‖ `hash` (48 B) |
| `transactions` | Tx del bloque, contando la coinbase |

El nodo arma el bloque con su mempool y nunca pasa de la zona sin penalización del tamaño, así
que el subsidio llega entero. Pida trabajo nuevo con cada bloque nuevo de Quantic (cada ~2
min). Las plantillas de una punta vieja se descartan, y el nodo guarda como mucho 64.

## 2. La coinbase de Bitcoin

Ponga `commitment` en el **scriptSig** de la coinbase, por ejemplo después de la altura de
BIP34:

```text
scriptSig = <altura BIP34> ‖ commitment (56 B) ‖ extranonce…
```

Reglas (si se rompe alguna, el bloque de Quantic se rechaza):

- `QNTCBLK:` aparece **exactamente una vez** en toda la coinbase serializada, seguido del id.
  Cuidado con que el extranonce no la reproduzca por casualidad.
- La coinbase se serializa **sin testigo** (como para calcular su txid), porque Quantic recalcula
  el txid con SHA-256d de esos bytes.
- Tope de 100.000 bytes.

No hace falta `chain_id` ni árbol de Merkle de cadenas auxiliares: Quantic se identifica solo
por la etiqueta.

## 3. Cuándo una share sirve

Calcule `h = SHA-256d(encabezado de Bitcoin de 80 B)` y léalo como entero **little-endian**,
igual que en Bitcoin. Si `h ≤ target`, la share sirve para Quantic. El objetivo de Quantic
suele ser mucho más fácil que el de Bitcoin: muchas shares sirven, pero solo hace falta
entregar una por plantilla.

## 4. Entregar: `submitauxblock`

```sh
quantic-cli rpc submitauxblock '"<hash>"' '"<auxpow en hex>"'
```

También `getauxblock <hash> <auxpow>`, como en Namecoin. La `auxpow` se serializa así:

| Campo | Codificación |
| --- | --- |
| Coinbase de Bitcoin | CompactSize con el largo ‖ bytes (sin testigo) |
| Rama Merkle de la coinbase | CompactSize con la cantidad (≤ 32) ‖ 32 B por hermano, desde la hoja hacia la raíz |
| Encabezado de Bitcoin | 80 B tal cual |

La coinbase siempre es la hoja de índice 0, así que en cada nivel el hash propio va a la
izquierda: `h = SHA-256d(h ‖ hermano)`. Es la misma rama que usa Stratum (`merkle_branch`), en
el mismo orden de bytes.

Respuesta: `true` si el bloque entró. Si no, un error con el motivo:

| Motivo | Qué hacer |
| --- | --- |
| `plantilla desconocida o vencida` | El nodo se reinició o ya la usó: pida otra |
| `plantilla obsoleta: la punta cambió` | Llegó otro bloque antes: pida otra |
| `compromiso del bloque ausente o ambiguo` | Falta `commitment`, está dos veces o con otro id |
| `auxpow demasiado grande` | La coinbase pasa de 100 000 B o la rama de 32 niveles |
| `rama Merkle de la coinbase inválida` | La rama no lleva de la coinbase a la raíz del encabezado |
| `trabajo insuficiente` | El hash del encabezado no llega al objetivo de Quantic |

Después se valida el bloque entero, igual que cualquiera que llegue por la red. Si se acepta,
el nodo lo anuncia a sus pares solo.

## Ejemplo completo

`scripts/regtest-4-nodos.sh` (paso 5) tiene un pool de juguete en Python, de unas 20 líneas,
que hace todo lo anterior contra un nodo real. En Rust, `quantic_testkit::merge_mine` hace lo
mismo para las pruebas (`crates/quantic-testkit/tests/mineria_fusionada.rs`).

## Testnet (con Bitcoin testnet4)

En testnet de Quantic el bloque padre es de **testnet4** de Bitcoin (decidido; `testnet.md`).
Todo lo de arriba vale igual:

- mismos métodos `getauxblock` / `submitauxblock` y mismo formato de `auxpow`;
- el nodo de testnet escucha en P2P 19733 y su RPC en `127.0.0.1:19734`
  (`quantic-cli --network testnet …`); direcciones `tqt1…`;
- misma etiqueta `QNTCBLK:` en la coinbase del bloque de testnet4.

La AuxPoW **no depende de la red del padre**: `auxpow.rs` comprueba que la etiqueta y el id
estén una sola vez en la coinbase, la rama Merkle hasta la raíz del encabezado de 80 B y que
SHA-256d de ese encabezado llegue al objetivo **de Quantic**. No mira la cadena, la altura ni la
dificultad del padre. Por eso un pool de testnet4 sirve para testnet, y también lo serviría uno de
Bitcoin mainnet: el trabajo es SHA-256d igual. Lo que separa las redes de Quantic es el id del
bloque (que incluye su génesis y sus bytes mágicos), no el padre. Como la etiqueta tiene que
aparecer **exactamente una vez**, una misma coinbase no puede minar a la vez testnet y mainnet
de Quantic.

Testnet todavía no está lanzada (no tiene génesis): hasta la ceremonia no hay a qué fusionar.
Quién la mina al principio, y qué asegura (y qué no) la AuxPoW en mainnet:
[ADR 0009](adr/0009-mineria-testnet.md).
