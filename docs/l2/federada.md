# L2 federada: diseño

> **Qué es y qué no es.** Es una L2 **con confianza en la federación**: si `k` de sus miembros se
> ponen de acuerdo, pueden robar los fondos (§ 9.1). **No tiene salida unilateral** para el saldo
> de la L2. Lo único que un usuario recupera sin pedir permiso es un depósito que la federación
> todavía no barrió (§ 5.3). **Por ahora es solo para testnet y regtest**, con monedas de prueba.
> No debe usarse en mainnet.

**Estado: diseño, sin implementar en el nodo.** No cambia el consenso, ni la hoja 0x03, ni el
encabezado de lote (`QTC-L2-BATCH-v1`), ni la clase `0x0002`. Todo lo que hace falta ya existe en
la cadena base; lo demás vive fuera del nodo. Al final están las [decisiones](#decisiones), ya tomadas.

> Hay un prototipo fuera del nodo en [`l2-federada/`](../../l2-federada/README.md): estado,
> transacciones y lotes, y el puente con la cadena base (§ 5 y § 6), probado solo en regtest. Lo
> que decidí al implementarlo, y que puede cambiarse, está en
> [Al implementar el puente](#al-implementar-el-puente). Encima hay un servicio local, solo para
> regtest, que recibe transacciones, arma y publica lotes y guarda el estado en disco:
> [servicio.md](servicio.md).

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
| Depósito | `a, outpoint_L1, monto` | nadie: vale solo si el outpoint ya fue barrido por una transacción de lote con `C_dep ≥ 21` confirmaciones (§ 5.3). Un outpoint ya acreditado invalida el lote |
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

- **Entradas:** la salida puente vigente y los depósitos que el lote **barre**. Un depósito se
  acredita en un lote posterior, cuando este barrido ya tiene `C_dep` confirmaciones (§ 5.3).
- **Salidas:** un pago por cada retiro del lote, y la salida puente nueva con el resto.
- **Extensión:** una sola, `0x0002`, con la raíz del lote. Es la forma estándar de QIP-0003.

Pagar los retiros en la **misma** transacción que publica el lote los hace atómicos: no hay un
momento en que el QTIC esté en los dos lados, ni en ninguno.

Con los depósitos hay a propósito un intervalo: entre el barrido y la acreditación, el QTIC ya está
en el puente y todavía no está en la L2. Así, el puente tiene que guardar al menos la suma de los saldos de la
L2 más los depósitos barridos pendientes de acreditar. Cualquiera puede comprobarlo con la cadena
y el último estado publicado.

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
cada cuenta y no revela nada hasta que se gasta.

**Regla central: un depósito acreditado ya no se puede reembolsar.** Para eso, depositar y
acreditar son dos pasos separados, y entre uno y otro tiene que haber más bloques que la
reorganización máxima que acepta un nodo (`max_reorg_depth` = 20):

1. **Barrido.** La federación gasta el depósito con la hoja normal, como entrada de una
   transacción de lote, hacia la salida puente nueva. Ese lote **no acredita nada** por ese
   depósito. El puente no tiene hoja de reembolso (§ 5.2), así que una vez barrido el depósito, la
   hoja `older(T_d)` del usuario ya no existe en ninguna salida sin gastar.
2. **Confirmación.** La federación espera a que la transacción del barrido tenga `C_dep`
   confirmaciones, con `C_dep ≥ 21`. Deshacerla exigiría una reorganización de 21 bloques o más, y
   un nodo rechaza cualquier reorganización de más de 20 (regla de consenso, `max_reorg_depth`).
3. **Acreditación.** Un lote posterior lleva la transacción `Depósito` en la L2, con el outpoint
   depositado. Un verificador acepta ese depósito solo si en **su** cadena el outpoint está gastado
   por una transacción de lote con `C_dep` confirmaciones o más. Si no, rechaza el lote entero.

Decidido: `C_dep = 30` (unos 60 minutos), es decir, 21 más un margen (D4).

- **Si una reorganización deshace el barrido** (menos de 21 bloques), el depósito vuelve a estar
  sin gastar y su hoja de reembolso vuelve a contar. No pasa nada malo, porque todavía no se
  acreditó: la federación barre otra vez o, si ya venció `T_d`, el usuario se lo lleva.
- **Margen con `T_d`.** La federación no empieza un barrido si faltan menos de `C_dep + 21`
  bloques para que venza el reembolso. Si no barre a tiempo, el usuario recupera su QTIC con la
  hoja de reembolso, sin pedir permiso a nadie. Es la única salida unilateral de todo el diseño.
  `T_d` = 14 días (D4) deja de sobra tiempo para las dos esperas.
- **Un depósito se acredita una sola vez.** El estado guarda los outpoints ya acreditados (§ 3.1).
- **Costo:** barrer un depósito es gastar una hoja k-de-n, unos `k × 7 315` B de testigo. Con
  `k = 11` son unos 80 KB, y C23 cobra al menos `11 × 7 380` B. Hace falta un depósito mínimo (D5).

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
- Tope de `T_r`: 65 535 × 512 s, unos 388 días. Decidido: 90 días (D3).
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

- Cada miembro guarda y sirve todos los lotes, y hay al menos dos espejos independientes (D7).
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
| Robo por el consejo | 5 de los 7 del consejo | todo el puente, pero solo tras `T_r` = 90 días sin lotes | ver § 9.4 |
| Repetir una transacción | cualquiera | — | nonce por cuenta e id de la federación en la firma |
| Raíz publicada por otro | cualquiera | — | solo cuenta la de la transacción que gasta el puente |
| Reorganización | mineros | se pierde un lote reciente | 21 confirmaciones; la misma transacción se vuelve a publicar |
| Computadora cuántica | — | — | todas las firmas son híbridas y los hashes SHA3; con la válvula activa, cada gasto 0x03 espera 21 bloques más (C13) |
| Doble cobro de un depósito: lo acredita en la L2 y además lo reembolsa en la cadena base | el depositante | si funcionara, el puente pagaría dos veces el mismo QTIC | se acredita solo cuando el barrido tiene `C_dep ≥ 21` confirmaciones, más que la reorganización máxima (§ 5.3). Riesgo residual en § 9.3 |
| Acreditar un depósito antes de tiempo | la federación (o un fallo suyo) | expone el puente al doble cobro | los verificadores rechazan el lote; el prototipo lo comprueba |

### 9.3 Riesgo residual del depósito

La garantía de § 5.3 vale para los nodos que siguieron la cadena: ellos rechazan cualquier
reorganización de más de 20 bloques. Un nodo que se sincroniza desde cero no tiene esa protección
y sigue la cadena con más trabajo. Un atacante con más trabajo que el resto de la red podría
mostrarle una historia en la que el barrido no existe, y en esa historia la hoja de reembolso
vuelve a contar. Eso exige reescribir más de 21 bloques, un ataque del 51 % sostenido, que afecta
a toda la cadena base y no solo a la L2. Los checkpoints del nodo lo acotan.

### 9.4 Si el consejo se pone de acuerdo para robar

**Pasado `T_r` sin ningún lote, 5 de los 7 miembros del consejo pueden llevarse todo el puente.**
Sin covenants, la hoja de emergencia solo dice quién puede gastar, no a dónde, así que nada obliga
al consejo a repartir según el último estado.

- **Antes de `T_r` no puede hacer nada:** cada lote crea una salida puente nueva y su reloj vuelve
  a cero. Mientras la federación publique, aunque sea un lote vacío cada pocos días, el consejo
  nunca llega a poder gastar.
- **Para robar sin esperar, haría falta además detener a la federación** por 90 días: 5 miembros
  de la federación que dejan de firmar, o los 11 que se ponen de acuerdo, y en ese caso ya pueden
  robar ellos (§ 9.1).
- **Lo que reduce el riesgo:** que el consejo no comparta ningún miembro ni llave con la
  federación (D2), llaves en frío y un plazo largo que deja ver la caída y avisar antes de que
  venza.
- **Lo que no se puede evitar con las hojas actuales:** que, una vez vencido `T_r`, el consejo
  reparta mal o se quede con todo. Es el mismo límite de § 10.

## 10. Límites con las hojas actuales

- No hay salida unilateral para el saldo de la L2: haría falta un covenant.
- La federación es custodia, no solo operadora: § 9.1.
- `k ≤ 12` y `n ≤ 16` por hoja. Una federación más grande necesitaría otra versión de hoja.
- Cada gasto del puente o barrido cuesta unos 80 KB de firmas con `k = 11`.
- La raíz del lote tiene 128 bits frente a colisiones (SHA3-256), como dice su diseño.

## 11. Pendiente antes de testnet: una propuesta guardada que queda bloqueada

**Hay que decidirlo antes de llevar la L2 a testnet.** Aquí solo se describe; no está
programado.

### El caso

Con miembros separados (`docs/l2/servicio.md`, «Miembros separados»), el coordinador guarda la
propuesta del lote `n` (`propuesta.json`) y la vuelve a pedir igual hasta publicarla. Cada
miembro, a su vez, nunca firma dos lotes distintos con el mismo número (`firmados.reg`). Las dos
reglas juntas impiden que circulen dos lotes `n` firmados. La propuesta fija el contenido del
lote, la tasa y la transacción, así que puede quedar bloqueada para siempre:

1. **La tasa mínima sube por encima de la suya.** Cada miembro solo firma si la tasa está entre
   la mínima de su nodo y el doble. Si la mínima pasa de la tasa de la propuesta, los que aún no
   firmaron la rechazan. Aunque juntara `k` firmas, su nodo no la aceptaría en la mempool.
2. **La propuesta deja de valer.** Por ejemplo:
   - un depósito que barre se reembolsa a su dueño, o se gasta;
   - una reorganización lo saca de la cadena, o le quita confirmaciones;
   - pasa el margen de `T_d`.

   Entonces `proponer` falla en cada miembro, y la transacción ya no se puede confirmar.

Si `n − k + 1` miembros o más (5 de 15) ya firmaron esa propuesta, no quedan `k` que puedan
firmar otro lote `n`. La L2 se detiene, aunque no pierde nada: el puente no se gasta, y los
usuarios conservan el reembolso del depósito y la salida de emergencia (§ 6). Es la cara de
continuidad de una regla de seguridad.

### Salidas seguras

**A. Proponer otra cosa sin tocar la regla de los miembros.** El coordinador descarta la
propuesta y arma otra para el mismo número, con la tasa de ahora y sin lo que dejó de valer. Los
miembros que firmaron la primera responden 409; los demás firman. Si estos últimos son al menos
`k`, se publica la nueva, y la primera ya no puede juntar `k`: la firmaron como mucho `n − k`, y
los que firmaron la nueva no firmarán otra con ese número. No hace falta saber quién firmó: la
regla de cada miembro lo garantiza.
- *Riesgo:* si la firmaron más de `n − k`, sigue bloqueada, y hace falta B o C.
- *Riesgo:* el coordinador elige qué entra en la nueva y puede dejar fuera transacciones. Es la
  misma censura que ya puede hacer (§ 9.2).
- *Lo mínimo para programarlo:* descartar solo cuando la propuesta no vale para el propio
  coordinador o su tasa queda por debajo de la mínima, y registrarlo.

**B. Liberar el número cuando la primera es imposible de confirmar.** Un miembro firma otro lote
`n` solo si su propio nodo demuestra que la transacción que firmó no se puede confirmar nunca:
una de sus entradas, como el depósito barrido, está gastada por otra transacción con más de
`MAX_REORG` confirmaciones. Así cubre el caso 2 aunque la hayan firmado todos.
- *Riesgo:* no cubre el caso 1, porque la primera sigue siendo válida con su tasa baja y un
  minero podría incluirla más tarde.
- *Riesgo:* un error en esa comprobación permitiría dos lotes `n`. Debería tener su propia
  prueba de mutación, y su propio nodo debe estar al día.

**C. Pagar la tarifa con el lote siguiente (CPFP).** Para el caso 1, sin volver a firmar: el lote
`n + 1` gasta la salida puente del `n`, así que puede pagar por los dos como un paquete
(`submitpackage`).
- *Riesgo:* hoy un miembro solo avanza con un lote que su nodo ya tiene en la mempool o en un
  bloque. Un lote con tasa baja no entra, así que los miembros tendrían que verificar el paquete
  entero en su lugar.
- *Riesgo:* si la tasa sigue subiendo, el lote `n + 1` también puede quedar corto.

Recomendación para discutir: A como primera salida, B para el caso 2 y C para el 1. Una cuarta
opción queda descartada: dejar que un miembro firme un segundo lote `n` porque «pasó tiempo».
Mientras la primera transacción siga siendo válida, cualquiera de las dos podría confirmarse, y
una reorganización podría cambiar una por otra.

### D. Reemplazo por tarifa del mismo lote (diseño para regtest)

Para el caso 1 hay una salida que no pide firmar otro lote: volver a firmar **el mismo** con más
tarifa. Está programada solo para regtest, en un PR sin fusionar; para testnet falta decidirla.

**Qué es «el mismo lote».** Dos versiones del lote `n` tienen la misma huella:
`sha3_384("QTC-L2-HUELLA-v1" ‖ n ‖ tx)`, donde `tx` es la transacción de lote sin testigos y con
el valor de la salida puente nueva puesto a 0. La huella fija:
- el número, la raíz (extensión `0x0002`) y, con ella, todo el lote de la L2;
- las entradas en orden: la misma salida puente vigente y los mismos barridos;
- las salidas de los retiros, y el compromiso de la salida puente nueva;
- versión, `lock_time` y `sequence`.

Solo quedan libres la tarifa y el cambio del puente, que suman lo mismo. Como todas las versiones
gastan la misma salida puente, **en la cadena solo puede confirmarse una**.

**Lo que comprueba cada miembro, por su cuenta y antes de firmar:**
- que rehace la transacción pedida desde el lote, con su propio nodo, como siempre;
- que su huella es la del lote `n` que ya firmó, si firmó alguno; si cambia cualquier otra
  cosa, no firma;
- que la tarifa es mayor que la de todas las versiones que firmó, que la tasa está entre la
  mínima de su nodo y el máximo de § 12 (el doble o `tasa_tope`, lo que sea mayor), y que no pasa de `MAX_VERSIONES` (4: la original y 3 reemplazos);
- que no firmó ningún lote después del `n`.

Antes de responder, anota la versión en `firmados.reg` (huella, hash de la transacción y tarifa)
y lo sincroniza. La tarifa sale del sobrante del puente, y el puente sigue solvente: si no
alcanza, no hay reemplazo (§ 5, invariante). Nunca sale del saldo de los usuarios.

**Registros de antes.** Una línea vieja de `firmados.reg` (`n hash`) se sigue leyendo igual. Solo
permite firmar esa misma transacción. Un lote firmado antes de este cambio no admite reemplazos,
así que la protección contra la doble firma no se debilita.

**Cuándo se reemplaza.** El coordinador reemplaza solo el último lote, y solo si todavía no pidió
firmas para el siguiente:
- una propuesta guardada sin publicar, cuya tasa quedó por debajo de la mínima;
- un lote publicado que no está en un bloque ni en la mempool, y que el nodo ya no acepta.

Antes de pedir firmas guarda las versiones que firmaron los miembros (`versiones.json`). Si con
la tasa nueva la propuesta deja de valer, no se reemplaza: se detiene con un aviso claro. Por
ejemplo, si una reorganización se llevó un depósito, o un retiro o un barrido queda por debajo
del mínimo de D5. Eso es el caso 2, que queda para las salidas A y B.

**Cualquiera de las versiones puede confirmarse, incluida la primera.** El coordinador y los
miembros siguen la versión que esté en la cadena. Si se confirma otra, rehacen el puente desde el
estado anterior al lote `n` con esa versión y la guardan en disco. Los espejos solo copian lotes
con `CONFIRMACIONES_MIN` (21) confirmaciones, más que `MAX_REORG`, así que no ven versiones que
una reorganización pueda quitar.

**Después de un reemplazo, el lote `n + 1` espera a que el `n` sea firme.** Es decir, a que la
versión de la cadena tenga más de `MAX_REORG` confirmaciones: 21 bloques desde que entra en uno,
unos 42 minutos con bloques de 120 s (más lo que tarde en entrar). Mientras tanto no sale ningún
lote y las transacciones se acumulan para el `n + 1`; no se pierde ninguna. Lo exigen el
coordinador al proponer y cada miembro al firmar. Sin esta regla, un `n + 1` armado sobre una
versión podría quedar sin valor si una reorganización confirma la otra. Los miembros que ya lo
hubieran firmado no podrían firmar otro `n + 1`, y la L2 se detendría. Cómo acortar esa espera,
en [`espera-tras-reemplazo.md`](espera-tras-reemplazo.md) (solo diseño).

**Por qué no permite dos lotes distintos con el mismo número:**
- Todas las versiones del `n` llevan el mismo lote de la L2 (misma huella, misma raíz) y gastan
  la misma salida, así que se confirma una sola.
- Para el `n + 1` la regla de siempre no cambia. Cada miembro firma un solo lote `n + 1`, porque
  su huella incluye la salida puente que gasta. Si 11 firmaron uno, quedan 4 para cualquier otro.

**Riesgos:**
- Una versión vieja, con menos tarifa, puede confirmarse más tarde. Es válida y se acepta, como
  si no hubiera habido reemplazo.
- Si la tasa sube más del doble entre una vuelta y la siguiente, hacen falta varios reemplazos, y
  `MAX_VERSIONES` puede no alcanzar. Entonces se detiene, como hoy.
- El lote siguiente espera unos 21 bloques tras cada reemplazo: se pierde continuidad, no
  seguridad.
- Un coordinador malicioso podría juntar `k` firmas de dos versiones y publicar la que quiera.
  Las dos llevan el mismo lote y pagan los mismos retiros; solo cambia cuánto del sobrante se va
  en tarifa, con el tope de la tasa.

## 12. La tasa cuando los nodos no coinciden

**El caso.** Cada miembro rechaza una tasa por debajo de la mínima de su nodo. Hasta ahora,
además, rechazaba cualquier tasa por encima del doble de esa mínima. El coordinador pedía la
mínima de su propio nodo. Las mínimas de los nodos pueden separarse más del doble, por ejemplo
si un nodo se reinicia después de una subida de tasa: vuelve con la mempool vacía y la mínima
de siempre, mientras los demás siguen altos. Entonces ningún lote junta `k` firmas. La
resistencia de 3 h (`resistencia/resultados/2026-12-23-federada-semilla-20261224/`) estuvo
así unos 125 de 180 minutos. No se perdió nada, pero la L2 no avanzaba.

**La regla nueva.**
1. Antes de proponer (un lote nuevo o un reemplazo de § 11), el coordinador pide a cada
   miembro, por `POST /tasa` (autenticada), la tasa mínima de su nodo. Espera como mucho 5 s
   por miembro. Solo descarta las respuestas inválidas o fuera de tiempo: lo que no llega, lo
   mal formado o sin autenticar, y el 0. **Una mínima alta no se descarta**: descartarlas
   pararía la L2 justo cuando las tarifas suben en toda la red.
2. **Tasa del lote = la mayor entre la mínima de su propio nodo y la `k`-ésima más baja de las
   mínimas de los miembros** (`k` = 11 de 15). Así, al menos `k` miembros tienen una mínima
   que no pasa de esa tasa, y el nodo del coordinador la acepta. Si responden menos de `k`, no
   propone nada y lo dice en su registro. Las comprobaciones de admisión (el mínimo de un retiro
   y si un depósito se puede barrer) siguen usando la mínima del nodo propio, para no depender
   de que respondan los miembros. El lote vuelve a comprobar todo con su propia tasa.
3. Cada miembro sigue rechazando una tasa menor que la mínima de su nodo. **Como mucho firma
   la mayor entre el doble de su mínima y un tope absoluto**, `tasa_tope`, en quanta/vB. El
   tope es el mismo en todos los miembros y se configura en cada uno. Por defecto vale 64. El
   coordinador no lo usa.

**Riesgos y por qué la regla los acota.**
- *Miembros que mienten con mínimas altas, incluso enormes.* Si son menos de `k` (el modelo
  admite hasta `n − k` = 4 fallos), la `k`-ésima más baja es la de un miembro honesto.
- *Miembros que mienten con mínimas bajas.* La tasa nunca baja de la mínima del nodo del
  coordinador, y cada miembro honesto rechaza lo que quede por debajo de la suya.
- *Un coordinador que pide de más.* Por encima del máximo de cada miembro, `max(2·mínima,
  tasa_tope)`, nadie firma. La tarifa sale del sobrante y nunca de los saldos de los usuarios
  (la solvencia sigue exigida). Un reemplazo de § 11 solo cambia la tarifa, con el mismo
  máximo, y solo se confirma una versión. Lo que puede gastar, en el peor caso, está abajo.

**Lo que queda sin cubrir.** Con la tasa elegida `t` por encima del tope, un miembro solo firma
si su mínima `m` cumple `t/2 ≤ m ≤ t`. Un miembro con una mínima por debajo de `t/2` rechaza por
tasa alta, y uno con una mínima por encima de `t` rechaza por tasa baja (como la `t` es la
`k`-ésima más baja, son como mucho 4). **Si entre los dos grupos, más los caídos, suman 5 o
más, no hay 11 firmas** hasta que sus nodos se igualan. En particular, eso pasa si la tasa
supera 64 y 5 o más miembros tienen una mínima menor que la mitad de la tasa elegida. Es el
mismo caso del principio, pero solo por encima del tope. Por debajo, el tope lo cubre.

**El gasto en el peor caso.** Sean `m₁ ≤ … ≤ m₁₅` las mínimas reales de los miembros. Un
coordinador malicioso necesita 11 firmas, así que la tasa más alta que puede conseguir es el
11.º mayor de los máximos, `t_max = max(2·m₅, tasa_tope)`. Cada lote gasta la salida puente del
anterior, así que los lotes que aún no están en un bloque forman una cadena, y la mempool admite
como mucho 101 000 vB de ancestros (`MAX_ANCESTOR_VSIZE`). Además, una transacción estándar tiene
como mucho 100 000 vB. Con 720 bloques al día (uno cada 120 s):

- **por bloque:** `t_max × 101 000` quanta;
- **por día:** `t_max × 101 000 × 720` quanta.

| Situación | `t_max` | Por lote (100 000 vB) | Por día |
|---|---|---|---|
| Reposo (mínimas de 2) con la regla anterior (el doble) | 4 | 0,004 QTIC | 2,9 QTIC |
| Reposo, con `tasa_tope` = 64 | 64 | 0,064 QTIC | 46,5 QTIC |
| Tarifas altas en toda la red, `m₅` = 121 (con cualquiera de las dos reglas) | 242 | 0,242 QTIC | 176,0 QTIC |

Por encima de `tasa_tope / 2` de mínima, el límite vuelve a ser el doble de la mínima, como con
la regla anterior. El tope solo amplía lo que se puede gastar cuando las tarifas están bajas.
Sin más límites, el peor caso no necesitaba tráfico: ni el puente ni los miembros rechazaban un
lote vacío. Ahora los miembros lo rechazan, y § 13 acota el gasto por día.

**El valor del tope.** En las corridas de resistencia, la mínima más alta fue 31 quanta/vB, tras
subidas que llenan las mempools a propósito, y la de reposo es 2. El tope de 64 deja el doble
de margen sobre lo visto, así que con esas subidas ningún miembro rechaza por tasa alta.

## 13. Límite de gasto del coordinador

§ 12 acota lo que paga cada lote, pero no cuántos lotes hay: un coordinador malicioso puede
encadenar lotes al máximo de tasa y vaciar el sobrante del puente (P1) en días. Cada miembro
limita, por eso, **la tarifa total de los lotes que firma en una ventana móvil de 720 bloques**
(un día) de su propio nodo: `limite_tarifas` (por defecto 12 QTIC) y `ventana_gasto`
(720) en la sección `[miembro]`.

- **Qué cuenta.** Cada lote firmado cuenta una vez, con la tarifa mayor de sus versiones (un
  reemplazo por tarifa, § 11, no suma dos veces), esté confirmado o no. Un lote sale de la
  ventana 720 bloques después de que el miembro firmó su última versión.
- **De dónde sale.** De `firmados.reg`, que se sincroniza antes de firmar: cada versión se anota
  en una línea `w n huella hash tarifa altura suma`, con la tarifa que calculó el propio miembro
  al rehacer el lote y la altura de su nodo al firmar. Nada sale de lo que diga el coordinador, y
  todo sobrevive a un reinicio. Si una reorganización baja la altura, quedan más lotes dentro de
  la ventana, nunca menos; una reorganización que saca un lote de la cadena no libera su tarifa.
  Las líneas `v` anteriores, sin altura, cuentan como firmadas a la altura de la primera `w` que
  las sigue (se firman en orden), y dentro de la ventana si no hay ninguna. Las líneas de una sola
  transacción (las de antes de los reemplazos y los números dudosos) no tienen tarifa y no
  cuentan.
- **De `v` a `w`.** No hay que migrar nada: el miembro nuevo lee las líneas `v` como antes,
  con las mismas reglas (ningún número se firma con otro lote, un reemplazo solo con más
  tarifa), y escribe `w` desde la primera firma. Lo ya gastado no se pone a cero: los lotes `v`
  posteriores a la última `w` cuentan enteros, como firmados a la altura de su nodo la primera
  vez que arranca la versión nueva (se firmaron antes, así que nunca quedan menos dentro). Esa
  altura se guarda sincronizada en `firmados-v.altura`, así que un reinicio no la mueve; si el
  archivo se pierde, se vuelve a crear con la altura de ese momento (cuentan más tiempo, nunca
  menos), y si está mal formado el miembro no arranca. Al arrancar lo avisa (`AVISO: … líneas
  v, sin altura …`, con cuántos lotes, cuánta tarifa y hasta qué altura). Desde la primera `w`,
  cuentan a la altura de esa `w`. Si lo de antes ya llega al límite, el miembro no firma nada
  nuevo durante esos 720 bloques.
- **Ritmo.** El coordinador arma como mucho `lotes_por_bloque` lotes nuevos (1 por defecto) por
  cada punta de la cadena: con un bloque nuevo, o una reorganización, puede armar otro. Lo que
  llegue mientras tanto se acumula para el siguiente. Los reemplazos por tarifa y las propuestas
  guardadas antes de un corte no esperan. Con `0`, sin ritmo (como antes).
- **Al llegar al límite.** El miembro no firma y responde `409` con `"limite_gasto": true`. El
  coordinador lo avisa (`AVISO: … límite de gasto`) y no publica nada: las transacciones y los
  depósitos siguen pendientes y entran en cuanto salen lotes de la ventana. No se pierde nada,
  pero la L2 espera.
- **Lotes vacíos.** Un lote sin transacciones ni depósitos que barrer solo gasta tarifa. Los
  miembros no lo firman y el coordinador no lo propone (tampoco si todas sus transacciones
  resultan inválidas).

**El peor caso.** Cada lote necesita 11 firmas de 15, y cada miembro honrado firma como mucho
`L = limite_tarifas` en su ventana. Si todos los miembros son honrados, en una ventana se publican
como mucho `15·L/11` de tarifas (cada lote cuenta para al menos 11 miembros). Los nodos de los
miembros pueden ir unos bloques desfasados, así que la cota es de un día más esos bloques.
Además, un lote firmado que tarda en confirmarse puede pagar su tarifa en la ventana siguiente:
la cadena de lotes sin confirmar está acotada por la mempool (`MAX_ANCESTOR_VSIZE`, § 12).

Con el valor por defecto, `L` = 12 QTIC: como mucho 15·12/11 ≈ 16,4 QTIC al día. Con el
sobrante de la corrida de 3 h (≈ 48,6 QTIC, datos de prueba), un coordinador malicioso lo vacía
en unos **3 días**, y los miembros tienen ese tiempo para verlo (el aviso de límite de cada
miembro y la tarifa de cada lote en `firmados.reg`) y cambiar de coordinador. Sin límite, al
máximo de tasa y sin ritmo, lo vaciaría en horas.

**El equilibrio.** Un límite bajo acota el daño de un coordinador malicioso, pero también
detiene la L2 con tráfico legítimo: si las tarifas suben en toda la red, o hay mucho tráfico,
los lotes honrados llegan al límite y la L2 espera hasta el día siguiente. Un límite alto nunca
detiene la L2, pero deja vaciar el sobrante antes.

El valor sale de corridas cortas (30 min, misma carga de ≈ 0,95 transacciones por segundo, nada
más en la máquina), con el ritmo de antes y con un lote por bloque, en reposo y con dos subidas de
tasa (de 2 a 7 y de 7 a 31 quanta/vB).

| | antes, reposo | 1 por bloque, reposo | antes, tasa alta | 1 por bloque, tasa alta |
|---|---|---|---|---|
| tarifa por día | 1,30 QTIC | 0,43 QTIC | 2,73 QTIC | 4,09 QTIC |
| tarifa por transacción | 1 577 quanta | 524 quanta | 3 319 quanta | 4 930 quanta |
| transacciones por lote (mediana) | 27 | 92 | 26 | 62 |
| espera hasta entrar en un lote | 13 s | 46 s | 232 s | 53 s |

**Las dos columnas con tasa alta no se pueden comparar entre sí.** Cada una es una sola corrida, y
solo la del ritmo de antes tuvo un reemplazo por tarifa. La segunda subida llegó con el lote 33
publicado a tasa 7, fuera de la mempool (la cadena de lotes sin confirmar ya pasaba el límite de
ancestros) y sin entrar en un bloque. El coordinador pidió otra versión a 31 y, como manda § 11, no
armó el lote 34 hasta que el 33 fue firme. La corrida terminó antes: al cierre se minaron los
bloques que faltaban, y unas 850 transacciones entraron juntas en el 34 tras unos 15 minutos sin
lotes. Con bloques de 120 s, esa espera habría sido de unos 42 minutos.

Esa espera es la que da la media de 232 s y una tarifa por transacción más baja: un lote grande
reparte su tarifa entre muchas transacciones. **Estas corridas no demuestran que un lote por
bloque salga más caro que el ritmo de antes.** Para comparar los dos ritmos con tasa alta harían
falta varias corridas de cada uno, con y sin reemplazo. Las dos terminaron con los 4 nodos en la
misma punta y sin transacciones perdidas.

El tamaño del lote no cambia con el ritmo (mediana 20 478 vB, 40 854 con barridos), así que un
lote por bloque reparte la misma tarifa entre más transacciones. Un coordinador honrado con un
lote por bloque gasta como mucho 720 × 64 × 20 478 ≈ 9,4 QTIC al día si todos los lotes van al
tope de tasa (§ 12) con el tamaño mediano: 12 QTIC queda por encima, con margen para algunos
barridos. Si la tasa se queda en el tope todo un día y además hay muchos barridos, la L2 puede
esperar unas horas; no se pierde nada.

**Gasto neto.** Con la comisión de 1 000 quanta por transferencia, el sobrante crece en reposo
con un lote por bloque (entra 1 000, sale 524 por transacción) y baja con tasas altas (sale
≈ 4 930 en la única corrida de un lote por bloque con tasa alta): con un coordinador honrado, el
puente solo se sostiene si la tasa de la cadena base es baja. Para sostenerse con la tasa alta
medida haría falta una comisión de unos 5 000 quanta, y de unos 10 000 en el tope de 64; o una
comisión que siga a la tasa. Hay un diseño en [`comision.md`](comision.md), medido con las 20
corridas de frecuencia (solo diseño): la comisión todavía no cambia.

## Decisiones

Todas fueron tomadas por el usuario el 2026-12-21 y se pueden revertir, porque nada de esto es
consenso. Un prototipo fuera del nodo solo necesita D4, D6, D9 y D10.

### D1. Federación: 11-de-15

Para robar hay que comprometer a 11 miembros, y la L2 sigue funcionando con 4 caídos. Cada
barrido o lote lleva 11 firmas híbridas, unos 80 KB de testigo.

Alternativas descartadas:
- **7-de-10:** unos 51 KB por gasto, pero alcanza con comprometer a 7 y la L2 se detiene con 4
  caídos.
- **12-de-16,** el tope de la hoja 0x03: unos 88 KB por gasto y sin margen para crecer.

### D2. Consejo de recuperación: 5-de-7, con condiciones

El usuario aceptó el consejo con cuatro condiciones, y todas se cumplen:

| Condición | Cómo se cumple |
|---|---|
| Ningún miembro ni llave en común con la federación | Son 7 personas que no están entre los 15 miembros, y ninguna de sus llaves es de un miembro. Antes de crear el puente se comprueba que ningún `key_hash` del consejo esté en la lista de la federación |
| Firma híbrida completa | La hoja de emergencia es una hoja 0x03, y en ella cada llave es híbrida (Schnorr + ML-DSA-87, C22) y firma con las dos partes |
| Umbral de mayoría amplia | 5 de 7 (71 %, más de dos tercios) |
| Solo después de `T_r` | La misma hoja exige `older(T_r)` con **Y**: sin ese plazo, las 5 firmas no valen. Cada lote crea una salida puente nueva y reinicia el plazo |

**El consejo también puede robar.** Pasado `T_r` sin lotes, si 5 de sus 7 miembros se ponen de
acuerdo, pueden llevarse todo el puente, porque la hoja dice quién gasta pero no a dónde (§ 6). Se
detalla en § 9.4.

Alternativas descartadas: sin consejo (si la federación pierde sus llaves, los fondos quedan
trabados para siempre) y un consejo hecho con los mismos miembros de la federación (no protege si
desaparece entera).

### D3. `T_r` = 90 días

`older` por tiempo: 15 188 unidades de 512 s (7 776 256 s, 90 días y 4 minutos), muy por debajo
del tope de 65 535 unidades.

Alternativas descartadas: 30 días (el consejo podría actuar tras una caída de la que la federación
se habría recuperado) y 365 días (una caída real deja los fondos trabados un año).

### D4. `T_d` = 14 días y `C_dep` = 30 confirmaciones

El usuario aceptó 14 días con la condición de que un depósito acreditado ya no se pueda
reembolsar. Lo garantiza § 5.3: primero el barrido, después 30 confirmaciones (más que la
reorganización máxima de 20) y solo entonces la acreditación. El prototipo usa 30 y rechaza
cualquier configuración con menos de 21.

### D5 a D10

| | Decisión | Lo decidido |
|---|---|---|
| D5 | Depósito y retiro mínimos | Fijarlos para que el barrido (unos 80 KB de firmas) cueste menos del 1 % del monto. Cuánto es depende de la tarifa base real: hay que medirla en testnet |
| D6 | Etiquetas `QTC-L2-*` nuevas | **Dejarlas en el código de la L2**, fuera del registro del nodo, hasta que la L2 exista de verdad. Registrarlas después es solo documentación |
| D7 | Disponibilidad de datos | Cada miembro sirve todo, y **al menos dos espejos independientes** de la federación |
| D8 | Distribución prefirmada como salida de emergencia | **No por ahora.** La federación firmaría en cada lote una tx con `lock_time` futuro que reparte el puente según el estado; con miles de cuentas no cabe en una tx y sigue dependiendo de la federación |
| D9 | Firma de las transacciones de la L2 | **Híbrida completa**, como en la cadena base, aunque cueste 4,7 KB por transacción. Solo ML-DSA-87 ahorra 64 B y pierde la defensa contra un fallo de ML-DSA |
| D10 | Modelo de estado | **Cuentas con nonce**: es lo más simple de verificar y de probar. UTXO en la L2 se puede estudiar después |

## Al implementar el puente

El puente del prototipo (`l2-federada/src/puente.rs`) sigue las secciones 5 y 6 con D1 a D4. Al
implementarlo hubo que decidir algunas cosas que el diseño no fijaba. Todas son reversibles, porque
nada de esto es consenso:

| | Decisión | Por qué |
|---|---|---|
| P1 | **La tarifa de la cadena base sale del sobrante del puente**, es decir, lo que la federación aporta al crearlo por encima de la deuda. La `tarifa` de cada transacción de la L2 se acredita a la cuenta de tarifas, como dice § 3.2. Si el sobrante no alcanza, no hay lote | § 5.4 dice que la tarifa del retiro cubre la de la cadena base, pero esa tarifa queda como saldo en la L2. Pagarla además desde el puente lo dejaría debiendo más de lo que tiene. Así, la invariante (el puente vale al menos la deuda) se cumple siempre, y el costo nunca sale del saldo de los usuarios |
| P2 | **D5 como regla, sin un monto fijo:** un depósito se barre, y un retiro se paga, solo si su costo en la cadena base con la tasa de ese momento es menos del 1 % del monto (y nunca por debajo de 1 000 quanta) | D5 pedía medir la tarifa en testnet antes de fijar un monto. Con la regla no hace falta adivinarlo |
| P3 | **Id de la federación = compromiso de la salida puente** | Cambia si cambia cualquier llave, umbral o plazo, así que una firma de la L2 no vale en otra federación ni con otros parámetros |
| P4 | **La emergencia paga a cada cuenta en una salida 1-de-1 de su llave**, sin plazos. Los depósitos barridos sin acreditar vuelven a su depositante | La cuenta es el `key_hash` de una llave híbrida, y esa salida solo la gasta esa llave |
| P5 | **Parámetros por red:** mainnet, ninguno; testnet, solo los decididos; regtest, plazos en bloques (las pruebas usan `T_r` = 40 y `T_d` = 60) | Para probar la emergencia y el reembolso sin esperar 90 y 14 días. Las reglas que protegen (`C_dep` ≥ 21, consejo sin llaves de la federación, margen de `T_d`) valen igual en regtest |
| P6 | **Un verificador pide los datos del barrido** (salida, valor y cuenta de cada depósito barrido) además del lote, y comprueba en su cadena que la salida gastada era la dirección de depósito de esa cuenta, con ese valor | Sin eso, un verificador no puede saber de quién es un barrido pendiente, ni repartirlo en una emergencia |
