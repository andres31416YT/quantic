# Cartera: semilla y derivación (SLIP-0021 + SLIP-0027)

La cartera de referencia (`crates/quantic-wallet`) respalda todas sus llaves con una sola frase
BIP-39 de 24 palabras (256 bits de entropía). Cada insumo de la generación de llaves sale de
**SLIP-0021**, en la ruta que fija **SLIP-0027** para llaves poscuánticas. Decisión y
alternativas en [`adr/0007-cartera-slip27.md`](adr/0007-cartera-slip27.md).

## Derivación (SLIP-0021, sin variantes)

```text
semilla           = PBKDF2-HMAC-SHA512(frase, "mnemonic" ‖ contraseña, 2048, 64 B)   (BIP-39)
m                 = HMAC-SHA512(key = "Symmetric key seed", msg = semilla)
hijo(N, etiqueta) = HMAC-SHA512(key = N[0:32], msg = 0x00 ‖ etiqueta)
Key(N)            = N[32:64]
```

- Las etiquetas son cadenas de bytes. Un entero va en **decimal ASCII**, sin ceros a la
  izquierda (`0` → `"0"`, `1364478275` → `"1364478275"`).
- El valor de entrada de un insumo es `Key(N)[0:largo]` del nodo de su ruta.
- Todo es endurecido: **no hay derivación pública ni xpub**.

Implementación: `crates/quantic-crypto/src/slip21.rs` (HMAC-SHA512 de RustCrypto; nodos en
`Zeroizing`).

## Rutas (SLIP-0027)

```text
m / "QTC-WALLET-v1" / moneda / cuenta / "qt-v1" / <esquema> / cambio / índice / <insumo>
```

| Nivel | Valor | Notas |
|---|---|---|
| aplicación | `"QTC-WALLET-v1"` | etiqueta registrada (`docs/consensus-rules.md`) |
| moneda | `"1364478275"` en mainnet (`"QTIC"` en ASCII, 0x51544943), `"1"` en testnet y regtest | SLIP-0044, `ChainParams::bip44_coin_type`; registro pedido (#15). Antes era 9733, que pidió otra moneda (satoshilabs/slips#2142) |
| cuenta | `"0"`, `"1"`, … hasta 2³¹ − 1 | cuentas separadas de la misma frase |
| tipo de dirección | `"qt-v1"` | las direcciones del génesis; un tipo futuro (QIP) usa otra etiqueta |
| esquema | ver tabla | nivel propio, como exige SLIP-0027 |
| cambio | `"0"` recepción, `"1"` cambio | ningún otro valor es válido |
| índice | `"0"`, `"1"`, … hasta 2³¹ − 1 | |

| Esquema | Insumos | Largo | Uso |
|---|---|---|---|
| `"ML-DSA-87"` | `"seed"` | 32 B | ξ de `ML-DSA.KeyGen_internal` (FIPS 204, alg. 6): hoja A |
| `"SLH-DSA-SHA2-256s"` | `"SK.seed"`, `"SK.prf"`, `"PK.seed"` | 32 B cada uno | `slh_keygen_internal` (FIPS 205, alg. 18), en ese orden: hoja B |
| `"BIP-340"` | `"sk"` / intento | 32 B | llave Schnorr de la hoja A (extensión de Quantic, abajo) |

La posición del esquema sigue la regla 4 de SLIP-0027: debajo de la cuenta y del tipo de
dirección (así una cuenta se puede entregar como un solo nodo) y encima de cambio e índice, que
solo enumeran llaves. Ejemplo, primera dirección de recepción de mainnet:

```text
m/"QTC-WALLET-v1"/"1364478275"/"0"/"qt-v1"/"ML-DSA-87"/"0"/"0"/"seed"
m/"QTC-WALLET-v1"/"1364478275"/"0"/"qt-v1"/"SLH-DSA-SHA2-256s"/"0"/"0"/"SK.seed"   (y "SK.prf", "PK.seed")
m/"QTC-WALLET-v1"/"1364478275"/"0"/"qt-v1"/"BIP-340"/"0"/"0"/"sk"/"0"
```

`quantic-cli address` muestra la ruta en stderr con el nivel del esquema como `…`:
`m/"QTC-WALLET-v1"/"1364478275"/"0"/"qt-v1"/…/"0"/"0"`.

### Extensión de Quantic: Schnorr BIP-340

Schnorr no está en el registro de SLIP-0027: su sección 10 deja a la aplicación las llaves
clásicas de una construcción que combina pares de llaves. Quantic usa la misma derivación con la
etiqueta de esquema `"BIP-340"` y un nivel de reintento, siguiendo la idea de la sección 3 de
SLIP-0027:

```text
candidato(i) = Key(m/…/"BIP-340"/cambio/índice/"sk"/i)     con i = "0", "1", "2", …
```

Se usa el primer candidato que, leído como entero big-endian, cumple `0 < k < n` (`n`, el orden
de secp256k1). Que un candidato falle tiene probabilidad ~2⁻¹²⁸; la cartera se rinde (error,
nunca una llave inválida) tras 256 intentos.

## Por qué no baja la seguridad

- **Toda llave sigue saliendo de 256 bits de entropía de la frase**, que es el techo tanto en el
  diseño anterior como en este. La frase sigue siendo de 24 palabras, y ML-DSA-87 y
  SLH-DSA-SHA2-256s no cambian.
- **Cada nivel es una PRF** (HMAC-SHA512) con una llave secreta de 256 bits, la misma fuerza que
  la entropía de la frase: 256 bits clásicos y 128 frente a Grover, igual que antes. El diseño
  anterior usaba llaves de KMAC de 512 bits, pero esos bits salían de los mismos 256 de la
  frase, así que la fuerza efectiva no cambia.
- **SLIP-0021 separa la mitad que deriva hijos de la mitad que es llave**: filtrar una llave (o
  un insumo) no expone a los hijos de su nodo.
- **Etiquetas distintas por esquema y por insumo**: nunca se reutiliza material entre esquemas,
  ni entre los tres insumos de SLH-DSA. Hay una prueba de eso.
- Los insumos son exactamente los que piden FIPS 204 y FIPS 205: se comprueba contra los vectores
  oficiales de SLIP-0027, incluido el hash de la llave pública.
- Sin derivación pública ni xpub, como antes. Los nodos y los insumos se guardan en `Zeroizing`.

## Vectores

- **Propios:** `spec/vectors/cartera.json`, dos frases de prueba (con y sin contraseña) por
  seis rutas (recepción, cambio, segunda cuenta, valores máximos y testnet), con los insumos de
  los tres esquemas y, en el primer caso, todos los nodos de la ruta de ML-DSA-87.
  - Los genera `spec/vectors/generadores/cartera.py`, una implementación independiente que solo
    usa `hmac` y `hashlib`, y que antes de generar comprueba el ejemplo del documento SLIP-0021.
    El CI comprueba que reproduce el archivo byte a byte.
  - Ningún caso real necesita el reintento de Schnorr (probabilidad ~2⁻¹²⁸). El reintento se
    prueba con un nodo simulado (`keys.rs`, `schnorr_reintenta_con_candidatos_invalidos`).
- **Externos:** `spec/vectors/externos/slip-0027.json`, copia sin cambios de los vectores
  oficiales. Se reproducen los 346 valores de entrada de los 148 casos y, para ML-DSA-87,
  SLH-DSA-SHA2-256s y SLH-DSA-SHA2-192s, el hash de la llave pública.
- **SLIP-0021:** el ejemplo de su documento, en `slip21.rs`.

`crates/quantic-testkit/tests/vectores.rs` (`vectores_de_cartera`,
`vectores_externos_slip_0027`) comprueba todo lo anterior contra la cartera en Rust.

Las frases de los vectores son públicas: **nunca se deben usar con fondos reales**.

## Uso

```text
quantic-cli address --hrp qt --account 0 --index 0          # pide la frase sin eco
quantic-cli address --hrp tqt --index 3 --frase-archivo ~/.frase-pruebas   # archivo 0600
quantic-cli --network testnet address --listar 20            # índice, dirección y si ya recibió fondos
```

`address` le pregunta al nodo (`scanhistory`) si la dirección ya recibió fondos, en un bloque o
en la mempool, y lo avisa: reutilizarla enlaza los pagos. La frase se borra antes de consultar.
Sin nodo dice que no pudo consultarlo y da la dirección igual; `--sin-nodo` no lo intenta.

## Frase nueva

`new-wallet` crea 24 palabras con entropía del sistema y solo las muestra en una terminal: con
la salida redirigida a un archivo, una tubería o un registro se niega, porque ahí quedarían en
claro. Después de pulsar Enter borra la pantalla y el historial de la terminal y pide 3
palabras al azar, sin eco; si una no coincide, falla y la frase no debe usarse (no quedó
guardada en ningún lado). `--archivo <ruta>` (solo Unix) la escribe en un archivo **nuevo** con
permisos 0600, sin mostrarla: para pruebas o para pasarla a un medio seguro.

En Rust: `Wallet::keys(&WalletPath::receive(params.bip44_coin_type, cuenta, índice)?, params.recovery_params)`.

## Cartera en la línea de comandos

`quantic-cli` tiene una cartera de referencia que no guarda nada en disco: todo sale de la frase
y del nodo. La frase nunca va en un argumento:

| Fuente | Cómo | Cuándo |
|---|---|---|
| Terminal (por defecto) | sin eco, desde `/dev/tty` (Unix) o la consola (Windows); nunca de la entrada estándar | uso normal |
| `--frase-archivo <ruta>` | archivo normal (no un enlace), del usuario, permisos **0600 o 0400**; con otros permisos se niega | sin terminal (scripts, contenedores); solo Unix |
| `--frase-del-entorno-para-pruebas` | `QUANTIC_MNEMONIC`, con un aviso | solo pruebas: el entorno lo heredan los hijos y se lee en `/proc/<pid>/environ` |

Si `QUANTIC_MNEMONIC` está definida y no se pasó el flag, se ignora con un aviso. La contraseña
BIP-39 (opcional, la «palabra 25») se pide sin eco con `--contrasena` o se lee de un archivo
0600 con `--contrasena-archivo`; sin ninguno de los dos es vacía. Otra contraseña da otra
cartera: si se olvida, los fondos no se recuperan con la frase sola. La frase y la contraseña
se borran de la memoria al terminar, igual que la semilla, los nodos SLIP-0021 y las llaves
Schnorr, ML-DSA-87 y SLH-DSA (`ZeroizeOnDrop`; `crates/quantic-crypto/tests/borrado_de_memoria.rs`
y `crates/quantic-wallet/tests/borrado_de_memoria.rs` no compilan si alguna deja de borrarse).

```text
quantic-cli --network regtest saldo         [--cuenta N] [--json]
quantic-cli --network regtest listar-utxo   [--cuenta N] [--json]
quantic-cli --network regtest historial     [--cuenta N] [--json]
quantic-cli --network regtest enviar <dirección> <monto en QTIC> [--tarifa <quanta/vB>] [--cuenta N]
quantic-cli --network regtest enviar --a <dirección>=<monto> [--a …] [--csv pagos.csv] [--tarifa <quanta/vB>]
quantic-cli --network regtest firmar <archivo.qpsbt> [--salida <ruta>] [--buscar N] [--tarifa-maxima <quanta/vB>] [--cuenta N]
```

- **Direcciones:** las de `address` (misma ruta, misma hoja de recuperación de la red). Se
  revisan 20 de recepción y 20 de cambio; si hay alguna usada cerca del final se siguen
  derivando hasta tener 20 seguidas sin usar.
- **Datos:** el nodo responde con `scanutxos` (recorre el UTXO) y `scanhistory` (recorre los
  bloques de la cadena activa y la mempool). Solo recibe compromisos, nunca llaves. Cuestan en
  proporción al UTXO y a la cadena; en un nodo podado `historial` falla si falta un bloque.
- **Monedas:** `listar-utxo` muestra una por línea, `txid:vout  monto QTIC  N conf.` y, si
  hay, notas (`sin confirmar`, `coinbase`, `inmadura`, `gastada en la mempool`), y al final
  `total: … QTIC en N monedas; gastable ahora: … QTIC`. Con `--json`, los mismos campos.
- **Saldo:** *confirmado* es lo gastable (maduro y sin gastar en la mempool); *inmaduro*, las
  coinbase de menos de 100 bloques; *sin confirmar*, el neto de la mempool (lo que entra menos lo
  confirmado que ya se gasta).
- **Envío:** monto en QTIC con hasta 8 decimales. Solo monedas confirmadas, maduras y que no
  gasta otra tx de la mempool, de mayor a menor. La tarifa por vbyte es `--tarifa` o la de
  `estimatefee 6`, nunca menos que la mínima de ahora (base del próximo bloque + propina
  mínima). El cambio va a la primera dirección de cambio sin usar; un cambio de menos de 1 000
  quanta va a la tarifa. Cada entrada se firma con la hoja A: Schnorr BIP-340 **y** ML-DSA-87.
  Una dirección de otra red (`qt`, `tqt`, `rqt`) se rechaza diciendo de qué red es. Antes de
  enviar muestra destino, monto, tarifa, cambio y entradas, y solo sigue si se escribe «si».
- **Varios destinos:** `--a dirección=monto` (repetido) o `--csv archivo` (`dirección,monto` por
  línea; se saltan las vacías, las que empiezan con `#` y un encabezado `direccion,monto`), hasta
  1000, en una sola tx, en ese orden y con el cambio al final. El resumen lista cada destino y el
  total. Los destinos se validan antes de pedir la frase.
- **Exportar direcciones (`address --listar N --exportar archivo`):** escribe en un archivo
  nuevo (0600 en Unix) un JSON sin secretos con la red, la cuenta, la rama y, por dirección, el
  índice y el texto; hasta 100 000, sin consultar al nodo. `--rama-cambio` exporta la rama de
  cambio. Se importa en un nodo de solo vigilancia con `importaddresses` (`docs/rpc.md`).
- **Firma fuera de línea (`firmar`):** para un nodo de solo vigilancia, que arma la tx con
  `createqpsbt` sin tener llaves (ver `docs/rpc.md`, «Transacciones sin firmar»). `firmar` no
  se conecta a nada. Antes de mostrar nada comprueba el QPSBT: red, la tx anterior de cada
  entrada (su txid y su salida tienen que dar el valor y el compromiso declarados, así que un
  valor falso se rechaza) y que las salidas no sumen más que las entradas. Ubica cada entrada
  por la ruta que trae (y comprueba que sea esa dirección) o buscando en las primeras
  `--buscar` direcciones de cada rama (1000 por defecto). Muestra entradas, salidas (marca las
  de la cartera), tarifa total, quanta/vB, vbytes y bytes (unos 7 KB y 1 900 vB por entrada) y
  solo firma con «si». Se niega con más de 100 000 vB o más de `--tarifa-maxima` quanta/vB
  (1000 por defecto). La tx firmada va a stdout o a `--salida` (archivo nuevo; no pisa uno que
  exista), y se envía con `quantic-cli rpc sendrawtransaction <hex>`.
- **Secretos:** la frase se borra de la memoria al terminar (`zeroize`) y ningún comando la
  imprime ni la registra, ni las llaves. Los tipos que las contienen no implementan `Debug`.
- **Nodo:** por defecto el de esta máquina, con la cookie de la red. El token RPC nunca va como
  argumento ni del entorno (`QUANTIC_RPC_TOKEN` se ignora con un aviso): `--token-archivo`
  (0600) o `--pedir-token` (sin eco). El cliente solo habla HTTP, sin cifrar: un `--rpc` que no
  es 127.0.0.0/8, `::1` o `localhost` se rechaza salvo con `--rpc-remoto-sin-cifrar`, que avisa
  que el token y todas las direcciones de la cartera viajan en claro. Para un nodo en otra
  máquina, un túnel cifrado: `ssh -L 19734:127.0.0.1:19734 <servidor>`.

## Intercambios atómicos con Bitcoin

`quantic-cli htlc secreto | llave | crear | cobrar | reembolsar | extraer-preimagen`. La llave
del HTLC es una llave más de la cartera (`--cuenta`, `--indice`, `--rama-cambio`), así que la
frase la recupera. Ver [intercambio-btc.md](intercambio-btc.md).

