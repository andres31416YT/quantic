# L2 federada: diseño

**Estado: diseño, sin implementar en el nodo.** No cambia el consenso, ni la hoja 0x03, ni el
encabezado de lote (`QTC-L2-BATCH-v1`), ni la clase `0x0002`. Todo lo que hace falta ya existe en
la cadena base; lo demás vive fuera del nodo. Al final hay una [lista de decisiones](#decisiones-pendientes).

> Hay un prototipo de la parte fuera de la cadena (estado, transacciones y lotes, sin puente) en
> [`l2-federada/`](../../l2-federada/README.md).

## 1. En una frase

Una federación de `n` miembros custodia en la cadena base el QTIC de la L2 en una salida «puente»
k-de-n, publica cada lote como una transacción que gasta ese puente y lleva la raíz del lote, y
paga los retiros en esa misma transacción. **Los fondos están tan seguros como la federación:** si
`k` miembros se ponen de acuerdo, pueden robarlos todos (§ 9.1).

## 2. Piezas de la cadena base que usa

| Pieza | Regla | Uso aquí |
|---|---|---|
| Hoja 0x03: k-de-n híbrida, `after`, `older`, hashlock, con **Y** | C22 | puente, depósitos, salida de emergencia |
| Árbol de hojas de una salida (≤ 8 niveles) | C14 | el **O** entre gasto normal y emergencia |
| Bloqueo relativo (BIP-68) | C21 | plazo de la emergencia, que se reinicia en cada lote |
| Extensión `0x0002`, 32 B exactos | QIP-0003 | raíz del lote |
| Encabezado de 188 B | [diseño](diseno-encabezado-lote.md) | se usa tal cual |
| Reorganización ≤ 20 bloques | C16 | un lote es definitivo con 21 confirmaciones |

Topes que condicionan el diseño: `k ≤ 12`, `n ≤ 16`; `older` cuenta como mucho 65 535 bloques o
65 535 × 512 s (unos 388 días); el testigo de cada firmante de una hoja 0x03 mide 7 315 B (llaves y
firmas Schnorr y ML-DSA-87).

## 3. Estado y transacciones de la L2

### 3.1 Estado

Modelo de **cuentas**. Una cuenta se identifica por `id = key_hash` de una llave híbrida, el mismo
hash que usa la hoja 0x03 (`QTC-POLICY-KEY-v1`). Guarda `saldo` (quanta, u64) y `nonce` (u64).

Guarda también los **depósitos ya acreditados** (su outpoint de la cadena base), para que ninguno
se acredite dos veces.

El estado tiene además una **hoja de configuración**: la versión de la L2, el id de la federación,
sus `n` hashes de llave, `k`, y los parámetros de § 6 y § 7. Así la rotación de § 8 queda en la
raíz del estado sin tocar el encabezado.

**Raíz del estado** (48 B, va en el campo «raíz del estado» del encabezado):

- Hoja de cuenta: `H("QTC-L2-ACCOUNT-v1", id ‖ saldo ‖ nonce)`, enteros en little-endian.
- Hoja de configuración: `H("QTC-L2-CONFIG-v1", codificación de la configuración)`.
- Hoja de depósito acreditado: `H("QTC-L2-DEPOSIT-v1", txid ‖ vout)`.
- Primero la de configuración, después las cuentas ordenadas por `id` y al final los depósitos
  ordenados por outpoint. Árbol binario con
  `H("QTC-L2-NODE-v1", izq ‖ der)` y, como C3, el último nodo impar sube sin duplicarse.
- `H` es el `tagged` de SHA3-384 de siempre. Las cuentas con saldo 0 y nonce 0 no están.

Estas etiquetas son nuevas y **no** se registran en `quantic_crypto::hash::tags` en este diseño
(decisión D6).

### 3.2 Transacciones

| Tipo | Campos | Quién la firma |
|---|---|---|
| Transferencia | `de, a, monto, tarifa, nonce` | la cuenta `de` |
| Retiro | `de, destino_L1, monto, tarifa, nonce` | la cuenta `de` |
| Depósito | `a, outpoint_L1, monto` | nadie: lo prueba la transacción de lote (§ 5). Un outpoint ya acreditado invalida el lote |
| Configuración | la configuración nueva | `k` miembros (§ 8) |

- **Firma:** `hybrid::sign` sobre `H("QTC-L2-TX-v1", id_federación ‖ codificación)`. El id de la
  federación separa una L2 de otra: una firma no se puede repetir en otra L2.
- **Nonce:** tiene que ser exactamente el de la cuenta; al aplicarla sube en 1. Así no se puede
  repetir una transacción.
- **Tarifa:** la cobra la federación en una cuenta suya de la L2.
- **Una transacción inválida invalida el lote entero.** La federación debe dejar fuera las que
  no valen; un verificador no «salta» ninguna.

Reglas al aplicar, en orden: forma, firma, nonce, saldo suficiente para `monto + tarifa` sin
desborde, y `monto > 0`. Los montos no pasan de `MAX_MONEY`.

## 4. Armado de lotes

1. La federación toma transacciones, las valida contra el estado y las aplica **en orden**.
2. Encabezado: número de lote = anterior + 1; raíz del estado después de aplicarlo; raíz de las
   transacciones = árbol de `H("QTC-L2-TXID-v1", tx con firma)` en el orden del lote; encabezado
   anterior = raíz del lote anterior.
3. Raíz del lote (32 B) = `SHA3-256(… "QTC-L2-BATCH-v1" ‖ encabezado)`, como ya está definido.
4. `k` miembros firman la **transacción de lote** de § 5 y se publica.

**Lote aceptado por un verificador** si y solo si:

- su raíz va en la extensión `0x0002` de una transacción que **gasta la salida puente vigente**
  (la que creó la transacción del lote anterior);
- esa transacción tiene 21 confirmaciones;
- el verificador tiene los datos del lote y, al aplicarlos, obtiene exactamente esas raíces;
- las salidas de la transacción coinciden exactamente con los retiros del lote (§ 5).

Gastar el puente da el orden total y deja fuera raíces publicadas por cualquiera: solo la
federación puede gastarlo. Si la transacción de lote se pierde en una reorganización, se vuelve a
publicar la misma: sigue siendo válida.

## 5. Depósito y retiro

### 5.1 La transacción de lote

Una transacción de versión 2 por lote:

- **Entradas:** la salida puente vigente y los depósitos que el lote acredita.
- **Salidas:** un pago por cada retiro del lote, y la salida puente nueva con el resto.
- **Extensión:** una sola, `0x0002`, con la raíz del lote. Es la forma estándar de QIP-0003.

Acreditar depósitos y pagar retiros en la **misma** transacción que publica el lote los hace
atómicos: no hay un momento en que el QTIC esté en los dos lados, ni en ninguno.

### 5.2 Salida puente

Un árbol de dos hojas (`policy::tree2`):

- **Normal:** hoja 0x03, `k` de los `n` miembros.
- **Emergencia:** hoja 0x03, `k_r` de las `n_r` llaves del consejo de recuperación **Y**
  `older(T_r)` por tiempo (§ 6).

### 5.3 Depósito

Cada cuenta tiene su **dirección de depósito**, derivada de forma determinista:

- **Normal:** `k` de los `n` miembros, igual que el puente.
- **Reembolso:** la llave del propio usuario (1-de-1) **Y** `older(T_d)`.

La segunda hoja contiene el hash de la llave del usuario, así que la dirección es distinta para
cada cuenta y no revela nada hasta que se gasta. La federación vigila esas direcciones y, con 21
confirmaciones, **barre** el depósito como entrada de una transacción de lote que lleva el
depósito correspondiente en la L2.

- **Se acredita al barrer, no al ver el depósito.** Si se acreditara antes, el usuario podría
  cobrar el reembolso cuando vence `T_d` y quedarse además con el saldo de la L2.
- Si la federación no barre antes de `T_d`, el usuario recupera su QTIC con la hoja de
  reembolso, sin pedir permiso a nadie. Es la única salida unilateral de todo el diseño.
- **Costo:** barrer un depósito es gastar una hoja k-de-n: unos `k × 7 315` B de testigo (con
  `k = 11`, unos 80 KB, y C23 cobra al menos `11 × 7 380` B). Hace falta un depósito mínimo (D5).

### 5.4 Retiro

El usuario firma una transacción de retiro en la L2 con su `destino_L1` (un compromiso de salida
de Quantic). El lote la aplica (resta el saldo) y la transacción de lote paga `monto` a ese
destino. La tarifa de la cadena base la cubre la `tarifa` del retiro.

## 6. Salida de emergencia por tiempo

Si la federación deja de publicar lotes, el puente queda quieto y, pasado `T_r` desde la última
transacción de lote, el consejo de recuperación (`k_r` de `n_r`) puede gastarlo. Su trabajo es
repartir el QTIC según el **último estado publicado**.

- `older` se reinicia solo: cada lote crea una salida puente nueva, con su reloj a cero. Mientras
  la federación funcione, el consejo nunca puede gastar.
- Tope de `T_r`: 65 535 × 512 s, unos 388 días. Recomiendo 90 días (D3).
- **El consejo no puede obligarse a repartir bien.** Sin covenants, la hoja de emergencia solo
  dice *quién* puede gastar, no *a dónde*. Es otra confianza, más chica (solo actúa si la
  federación se cae) pero real.
- **Límite:** con las hojas actuales no existe una salida en la que **cada usuario** retire su
  saldo por su cuenta, como en un rollup. Haría falta un covenant (CTV o similar), que hoy es un
  QIP sin activar ([l2.md](../l2.md#lo-que-queda-para-qip)). No se propone aquí.
- Una alternativa sin cambiar el consenso, la distribución prefirmada, está en D8: tiene límites
  de tamaño y no quita la confianza.

## 7. Disponibilidad de datos

La cadena base solo guarda 32 B por lote. Los datos (las transacciones con sus firmas) los
publica la federación fuera de la cadena.

- Cada miembro guarda y sirve todos los lotes. Recomiendo, además, espejos independientes (D7).
- Un verificador no acepta un lote sin sus datos. Si faltan, para él la L2 se detiene.
- Cada usuario debería guardar la prueba de Merkle de su cuenta en cada lote que le importa: es lo
  que el consejo necesitaría para repartir.
- **Costo:** cada transacción de la L2 lleva una firma híbrida de 4 691 B, y la primera de cada
  cuenta también su llave pública (2 624 B). Es mucho más que una L2 con ECDSA; es el precio de
  ser post-cuántica.
- **Límite:** retener los datos no se puede castigar en la cadena base. Poner los datos en la
  cadena exigiría otra clase de extensión con su QIP; no se propone aquí.

## 8. Rotación de la federación

Una transacción de configuración en un lote, firmada por `k` miembros **actuales**, cambia la
hoja de configuración (llaves, `k`, `n`). La transacción de ese mismo lote crea la salida puente
nueva con las llaves nuevas, y las direcciones de depósito pasan a ser las nuevas.

- Las direcciones de depósito viejas siguen pidiendo las firmas de la federación vieja. Durante un
  tiempo de transición los miembros salientes tienen que seguir firmando barridos, o los usuarios
  esperan a `T_d` y usan el reembolso.
- Una rotación que reduce `k` es justo lo que haría una federación que quiere robar: un
  verificador debería alertar ante cualquier baja de `k` o cambio de más de un tercio de los
  miembros en un lote.

## 9. Modelo de amenazas

### 9.1 Si `k` miembros se ponen de acuerdo para robar

**Se llevan todo el QTIC del puente y de los depósitos sin barrer que vean, y la cadena base no
lo impide.** La hoja k-de-n solo comprueba firmas; no sabe nada de la L2. Pueden hacerlo de dos
maneras:

1. Firmar una transacción que gasta el puente hacia una dirección suya.
2. Publicar un lote inválido (que, por ejemplo, les sube el saldo) y retirar.

En los dos casos **se ve de inmediato**: cualquier gasto del puente que no corresponda a un lote
válido con sus datos es prueba pública del robo. Pero verlo no devuelve los fondos. Lo único que
reduce el riesgo es fuera de la cadena: un `k` alto, miembros independientes entre sí (personas,
jurisdicciones, equipos), llaves en hardware y avisos públicos. **Un usuario no debería poner en
la L2 más de lo que confía a esa federación.**

### 9.2 Resto

| Amenaza | Quién | Efecto | Defensa |
|---|---|---|---|
| Detener la L2 | `n − k + 1` miembros que no firman | no hay lotes ni retiros | salida de emergencia tras `T_r`; reembolso de depósitos tras `T_d` |
| Censurar a un usuario | `k` miembros | su retiro no entra | ninguna en la cadena base; se ve si publica su retiro firmado |
| Retener datos | la federación | nadie puede verificar | espejos; los verificadores no aceptan el lote |
| Robo por el consejo | `k_r` de recuperación | solo tras `T_r` sin lotes | `T_r` largo, llaves en frío, consejo distinto de la federación |
| Repetir una transacción | cualquiera | — | nonce por cuenta e id de la federación en la firma |
| Raíz publicada por otro | cualquiera | — | solo cuenta la de la transacción que gasta el puente |
| Reorganización | mineros | se pierde un lote reciente | 21 confirmaciones; la misma transacción se vuelve a publicar |
| Computadora cuántica | — | — | todas las firmas son híbridas y los hashes SHA3; con la válvula activa, cada gasto 0x03 espera 21 bloques más (C13) |
| Doble cobro de un depósito | el depositante | — | se acredita al barrer, nunca antes (§ 5.3) |

## 10. Límites con las hojas actuales

- No hay salida unilateral para el saldo de la L2: haría falta un covenant.
- La federación es custodia, no solo operadora: § 9.1.
- `k ≤ 12` y `n ≤ 16` por hoja. Una federación más grande necesitaría otra versión de hoja.
- Cada gasto del puente o barrido cuesta unos 80 KB de firmas con `k = 11`.
- La raíz del lote tiene 128 bits frente a colisiones (SHA3-256), como dice su diseño.

## Decisiones pendientes

Cada una con mi recomendación. Todas son reversibles porque nada de esto es consenso. Un prototipo
fuera del nodo solo necesitaría D6, D9 y D10; las demás importan cuando haya puente.

| | Decisión | Recomendación |
|---|---|---|
| D1 | `k` y `n` de la federación | **11-de-15**: hace falta comprometer a 11, y 5 caídos no la detienen |
| D2 | Consejo de recuperación | **5-de-7, distinto de la federación**, con llaves en frío |
| D3 | `T_r`, plazo de la emergencia | **90 días** por tiempo (`older` en unidades de 512 s). Más corto arriesga que el consejo actúe ante una caída breve; más largo deja fondos trabados |
| D4 | `T_d`, plazo de reembolso de un depósito | **14 días**: la federación tiene tiempo de barrer y el usuario no espera demasiado |
| D5 | Depósito y retiro mínimos | Fijarlos para que el barrido (unos 80 KB de firmas) cueste menos del 1 % del monto. Cuánto es depende de la tarifa base real: hay que medirla en testnet |
| D6 | Etiquetas `QTC-L2-*` nuevas | **Dejarlas en el código de la L2**, fuera del registro del nodo, hasta que la L2 exista de verdad. Registrarlas después es solo documentación |
| D7 | Disponibilidad de datos | Cada miembro sirve todo, y **al menos dos espejos independientes** de la federación |
| D8 | Distribución prefirmada como salida de emergencia | **No por ahora.** La federación firmaría en cada lote una tx con `lock_time` futuro que reparte el puente según el estado; con miles de cuentas no cabe en una tx y sigue dependiendo de la federación |
| D9 | Firma de las transacciones de la L2 | **Híbrida completa**, como en la cadena base, aunque cueste 4,7 KB por transacción. Solo ML-DSA-87 ahorra 64 B y pierde la defensa contra un fallo de ML-DSA |
| D10 | Modelo de estado | **Cuentas con nonce**: es lo más simple de verificar y de probar. UTXO en la L2 se puede estudiar después |
