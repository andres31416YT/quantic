# Cartera: semilla y ruta de derivación

La cartera de referencia (`crates/quantic-wallet`) respalda todas sus llaves con una sola frase
BIP-39 de 24 palabras (256 bits de entropía). Cada dirección sale de una **ruta estilo BIP-44,
con todos los niveles endurecidos**:

```text
m / 44' / moneda' / cuenta' / cambio' / índice'
```

| Nivel | Valor | Notas |
|---|---|---|
| propósito | `44'` | fijo, como en BIP-44 |
| moneda | `9733'` en mainnet (QTIC), `1'` en testnet y regtest | SLIP-0044; `ChainParams::bip44_coin_type`. Como en BIP-44, todas las redes de prueba usan 1 |
| cuenta | `0'`, `1'`, … | cuentas separadas de la misma frase |
| cambio | `0'` recepción, `1'` cambio | ningún otro valor es válido |
| índice | `0'`, `1'`, … | hasta 2³¹ − 1 |

El registro de QTIC en SLIP-0044 está pedido (issue #15). Si el registro asigna otro número,
se cambia `bip44_coin_type` antes del génesis.

## Qué se parece a BIP-44 y qué no

- **Igual:** la estructura de cinco niveles, el propósito 44, el tipo de moneda de SLIP-0044 y
  el significado de cuenta, rama de cambio e índice. Una herramienta que entiende rutas BIP-44
  puede mostrar y guardar estas rutas tal cual.
- **Distinto:** no hay BIP-32 ni secp256k1 en la derivación. Cada nivel es un paso KMAC256
  endurecido. Por eso **no existe la derivación no endurecida ni la xpub**: ML-DSA no admite
  derivación pública, y una xpub filtrada junto con una llave hija expone toda la cuenta en
  BIP-32. Una ruta con un nivel sin `'` se rechaza.

## Derivación

Todas las funciones son KMAC256 (NIST SP 800-185), con `K` la llave, `X` los datos, `L` el largo
de salida en bits y `S` la personalización (una etiqueta registrada, `docs/consensus-rules.md`):

```text
semilla = PBKDF2-HMAC-SHA512(frase, "mnemonic" ‖ contraseña, 2048, 64 B)    (BIP-39)
raíz    = KMAC256(K = semilla,  X = "",                      L = 512, S = "QTC-WALLET-MASTER-v1")
hijo    = KMAC256(K = padre,    X = nivel | 2³¹ (4 B, big-endian), L = 512, S = "QTC-WALLET-CKD-v1")
llave   = KMAC256(K = hoja,     X = familia,                 L = 8·N, S = "QTC-WALLET-KEY-v1")
```

- `hijo` se aplica cinco veces, una por nivel y en orden: 44', moneda', cuenta', cambio',
  índice'. Cada nivel entra en su propio paso y con su propia llave secreta de 512 bits.
- De la hoja salen tres materiales independientes:

  | Familia (`X`) | N | Uso |
  |---|---|---|
  | `schnorr` | 32 | llave Schnorr de la firma híbrida (hoja A) |
  | `mldsa` | 32 | semilla ML-DSA-87 de la firma híbrida (hoja A) |
  | `slhdsa` | 96 | semilla SLH-DSA de la hoja de recuperación (hoja B) |

- KMAC incluye `L` en el cálculo, así que pedir otro largo da una salida independiente, no un
  prefijo.

### Por qué no baja la seguridad

- Cada paso es una PRF con llave secreta de 512 bits, y cada llave final sigue saliendo de 256
  bits de entropía de la frase, igual que antes. Para cada nivel hace falta el nodo padre, que
  es secreto: no hay derivación pública.
- Las etiquetas separan los tres usos (raíz, hijo, llave) entre sí y de cualquier otro uso de
  KMAC en Quantic.
- El nivel entra con un largo fijo de 4 bytes y cada paso deriva un solo nivel, así que dos
  rutas distintas nunca dan los mismos datos de entrada.
- Los materiales secretos se guardan en `Zeroizing` y se borran de la memoria al soltarse.

## Vectores

`spec/vectors/cartera.json` trae dos frases de prueba (con y sin contraseña) y seis rutas:
recepción, cambio, segunda cuenta, valores máximos y la ruta de testnet. Para cada caso trae las
tres llaves, y en el primero también los cinco nodos intermedios.

- Los genera `spec/vectors/generadores/cartera.py`, una implementación independiente en Python
  que solo usa la biblioteca estándar: Keccak, cSHAKE256 y KMAC256 están escritos ahí. Antes de
  generar nada comprueba la muestra 4 de KMAC256 del NIST.
- `crates/quantic-testkit/tests/vectores.rs::vectores_de_cartera` comprueba que la cartera en
  Rust reproduce cada valor.

Las frases de los vectores son públicas: **nunca se deben usar con fondos reales**.

## Uso

```text
QUANTIC_MNEMONIC="…" quantic-cli address --hrp qt --account 0 --index 0   # m/44'/9733'/0'/0'/0'
QUANTIC_MNEMONIC="…" quantic-cli address --hrp tqt --index 3              # m/44'/1'/0'/0'/3'
```

En Rust: `Wallet::keys(&Bip44Path::receive(params.bip44_coin_type, cuenta, índice)?, params.recovery_params)`.
