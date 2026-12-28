# Servicio local de la L2 federada

> **Solo regtest.** El servicio se niega a arrancar en testnet y en mainnet, y su API solo
> escucha en loopback, aunque se ponga `escuchar_fuera_de_localhost`. Las llaves de la
> federación que firma son de PRUEBA. Las monedas de regtest no tienen valor.

`quantic-l2-servicio` es el operador de la [L2 federada](federada.md) en una máquina: recibe
transacciones, arma lotes con el [puente](federada.md#al-implementar-el-puente) del prototipo y los
publica en la cadena base. No es parte del nodo ni cambia ninguna regla de consenso.

## Qué hace

1. **Recibe** transferencias y retiros firmados (`POST /tx`). Solo acepta los que valen sobre el
   estado del último lote más las pendientes, en orden. Los depósitos no se acreditan por la API.
   Ese estado (el del último lote con las pendientes ya aplicadas) se guarda en memoria: una
   transacción nueva se prueba solo a ella, con las mismas comprobaciones de firma, nonce y saldo.
   Se recalcula desde cero al arrancar, al armar un lote y cuando cambia la punta de la cadena
   (un bloque nuevo o una reorganización; se mira cada 2 s).
2. **Registra depósitos** (`POST /deposito` con `{origen, cuenta}`): la salida tiene que estar en
   un bloque, en la dirección de depósito de esa cuenta, con margen para barrerla antes de que
   venza su reembolso, y por encima del mínimo de D5.
3. **Arma un lote** (`POST /armar`, o cada `intervalo_lote_s` segundos). Con miembros
   separados, antes pide a cada uno la tasa mínima de su nodo (`POST /tasa`) y usa la mayor
   entre la de su nodo y la `k`-ésima más baja; con menos de `k` respuestas no arma nada
   ([federada.md § 12](federada.md)). Luego:
   - acredita los depósitos cuyo barrido ya tiene `C_dep` confirmaciones;
   - barre hasta 3 depósitos registrados;
   - aplica las pendientes (las que ya no valen quedan fuera; un lote nunca salta ninguna);
   - firma la transacción de lote con `k` llaves y la publica, con la raíz en la clase `0x0002`.
4. **Guarda en disco** cada lote **antes** de mandarlo al nodo, además de las pendientes y los
   depósitos registrados. Cada archivo se escribe en uno temporal, se sincroniza y se renombra,
   salvo las pendientes: cada una se **añade** al registro `pendientes.reg` y se sincroniza antes
   de responder «aceptada». El registro se reescribe entero al armar un lote y al arrancar. Cada
   entrada lleva una marca, su largo y una suma de comprobación. Si el final no forma una entrada
   sana, sus bytes se copian a `pendientes.reg.descartado-<segundos>-<n>` en la misma carpeta
   (sincronizada y sin pisar copias anteriores; si la copia no se puede guardar, el servicio no
   arranca), el aviso nombra la copia y el final se descarta. Si viene de un corte a mitad de
   escritura, todavía no se había respondido «aceptada»; si la última entrada se dañó después de
   escribirla, puede ser una transacción ya aceptada: por eso se guarda la copia. Si hay daño
   antes del final, el servicio no arranca y dice en qué byte. Un `pendientes.bin` de una versión anterior se lee una vez.
5. **Al arrancar**, vuelve a aplicar los lotes guardados (`Puente::reaplicar`, con todas las
   comprobaciones salvo las 21 confirmaciones) y vuelve a mandar cualquier transacción de lote que
   no esté en un bloque ni en la mempool. Repite esto cada 10 s, por si una reorganización se
   llevó alguna. Solo vigila los lotes que todavía se pueden deshacer: los que tienen más de
   `MAX_REORG` (20) confirmaciones son firmes y salen de la memoria. Siguen en disco y se sirven
   por `GET /lote/<n>`. Así, la memoria y las consultas al nodo de cada vuelta no crecen con toda
   la historia de la L2. `GET /estado` dice cuántos vigila (`lotes_en_vuelo`).

Consultas: `GET /estado` (red y aviso, último lote, raíz del estado, salida puente y su valor,
deuda, pendientes, lotes en vuelo), `GET /cuenta/<id>` (saldo y nonce) y `GET /lote/<n>` (el lote publicado, en
hexadecimal, para que cualquiera reconstruya el estado).

## Topes

| | |
|---|---|
| Escucha | solo loopback |
| Cuerpo de una petición | 32 KiB (413 si se pasa) |
| Peticiones por IP | `peticiones_por_minuto` (120 por defecto, 1 000 como mucho; 429) |
| A la vez | 8 (503) |
| Tiempo por petición | 60 s (504) |
| Pendientes | 1 000 (503 hasta el próximo lote) |
| Depósitos registrados | 100 |
| Barridos por lote | 3 (cada uno suma unos 20 000 vB) |

Las respuestas son JSON con CSP `default-src 'none'` y las cabeceras de `quantic-web`. Un error
interno se anota en el registro del servicio y el visitante solo recibe un mensaje genérico.

## Usuario RPC

El servicio necesita un usuario de `rpcauth` con exactamente estos métodos, y el nodo con
`txindex = true`:

```toml
rpcwhitelist = ["l2:getblockchaininfo,getmempoolinfo,getrawtransaction,gettxout,sendrawtransaction"]
```

La contraseña se lee de un archivo 0600 y no aparece en respuestas ni registros.

## Configuración

Ver [`l2-servicio/servicio.regtest.toml.example`](../../l2-servicio/servicio.regtest.toml.example).

## Prueba de punta a punta

`l2-servicio/tests/servicio_regtest.rs` arranca un nodo regtest efímero y el servicio de verdad:

- se niega a arrancar en testnet, en mainnet y fuera de loopback;
- rechaza entradas inválidas: hexadecimal malo, transacción mal formada, un cuerpo de más de
  32 KiB, un depósito acreditado por la API, ids y números malos;
- depósito: no mientras está en la mempool, ni a nombre de otra cuenta, ni dos veces;
- barrido en el lote 0, sin acreditar con 29 confirmaciones y acreditado con 30 en el lote 1;
- transferencia y retiro; rechaza una repetida, una de más y una firmada para otra federación;
- **corte con transacciones pendientes:** al volver, siguen ahí y entran en el lote 2, que paga el
  retiro en la cadena base;
- **corte entre guardar un lote y publicarlo:** el lote 3 está en disco pero no en el nodo; al
  arrancar, el servicio lo vuelve a aplicar y lo publica;
- **reconstrucción:** un verificador sin la carpeta del servicio baja los 4 lotes por la API, los
  verifica contra su nodo con 21 confirmaciones y obtiene la misma raíz, la misma salida puente y
  la misma deuda;
- límite de peticiones por IP: con 5 por minuto, la sexta recibe 429;
- **reorganización** entre 4 nodos (otra prueba del mismo archivo): el lote 2 se confirma en una
  rama, una rama más larga lo deja fuera, y el servicio ve la punta nueva, recalcula las
  pendientes y conserva el mismo estado; las reglas siguen igual (repetida y nonce usado, no; el
  siguiente nonce, sí), el lote 2 vuelve a la mempool y se confirma, y el estado coincide con el
  que reconstruye cualquiera desde lo publicado.

En `src/pendientes.rs` y `src/disco.rs`:

- en secuencias aleatorias (12 semillas, con lotes, pendientes que se caen, arranques, fallos
  del disco), el estado en memoria es igual al recalculado desde cero, y acepta exactamente lo
  mismo que el servicio de antes (aplicar todas las pendientes y después la nueva);
- un corte a mitad de escritura del registro, en cualquier byte (o con ceros, o con la entrada
  entera sin sus datos), no pierde ninguna transacción ya aceptada;
- un daño antes del final (en la marca, el largo, los datos o la suma, o una entrada cortada con
  otras detrás) detiene la lectura con un error que dice el byte;
- la última entrada completa con un byte cambiado se descarta, y su copia conserva los bytes
  exactos (otra lectura hace otra copia, sin pisar la primera); si la copia no se puede guardar,
  no arranca; los mensajes no llevan tiras de espacios en medio de la frase.

## Miembros separados

Con `[[l2.miembros]]` en lugar de `firmantes_archivo`, el servicio **no tiene llaves**: arma la
propuesta y les pide la firma a los miembros. Cada miembro es un proceso
`quantic-l2-miembro` ([ejemplo](../../l2-servicio/miembro.regtest.toml.example)) con **una sola
llave** de PRUEBA y su propia conexión RPC (su propio usuario, o su propio nodo). Tampoco funciona
fuera de regtest ni escucha fuera de loopback. Sigue el § 9.1 y la D7 del
[diseño](federada.md): sus reglas no cambian.

Antes de firmar, el miembro rehace el lote **por su cuenta**, con su estado (los lotes que él
mismo verificó) y su nodo:

- aplica cada transacción con las reglas de `l2-federada`: firma, nonce y saldo;
- comprueba que cada depósito que se barre existe en su nodo, paga a la cuenta que dice y está
  en un bloque, y acredita solo los barridos con `c_dep` confirmaciones;
- arma él mismo la transacción de lote, con retiros, sobrante y solvencia;
- firma solo si esa transacción es **byte a byte** la que le mandaron, el número es el siguiente
  al último que verificó y la tasa está entre la mínima de su nodo y la mayor entre el doble de
  esa mínima y `tasa_tope` (64 quanta/vB por defecto; [federada.md § 12](federada.md));
- no firma un lote sin transacciones ni depósitos que barrer, ni uno con el que la tarifa de los
  lotes que firmó en los últimos `ventana_gasto` bloques de su nodo (720) pasaría de
  `limite_tarifas` ([federada.md § 13](federada.md)). Entonces responde `409` con
  `"limite_gasto": true`, y el coordinador lo avisa y espera: nada se pierde.

Nunca firma dos lotes distintos con el mismo número. Anota cada firma en `firmados.reg` y la
sincroniza antes de darla, así que tampoco lo hace después de reiniciarse.

Cada línea es `n hash suma` (una firma de una sola transacción, o un número dudoso) o
`w n huella hash tarifa altura suma` (una versión de un lote, con el reemplazo por tarifa de
`docs/l2/federada.md` § 11, y la altura de su nodo al firmarla, para el límite de gasto de § 13).
Las líneas `v n huella hash tarifa suma`, sin la altura, las escribía la versión anterior y se
siguen leyendo. La suma son 16 bytes de SHA3-384 etiquetado sobre todos los campos,
el número incluido, y la suma de la línea anterior. Cada clase de línea tiene su etiqueta. Así, un dígito cambiado en el número (que dejaría firmar otra vez ese lote),
un byte cambiado en cualquier otra parte o una línea quitada del medio se notan al arrancar.

Si el corte llega a mitad de una línea, esa firma no se había dado, y la línea se descarta.
Cualquier otra duda sobre el registro detiene al miembro, en lugar de tomarse como «no firmé
nada»:
- **Al arrancar.** No arranca:
  - si no puede leer `firmados.reg` (permisos o disco), o si el archivo no es texto;
  - si una línea completa está mal formada o su suma no cuadra, también si es la última;
  - si la última línea no está terminada y no es el comienzo de una línea bien formada (por
    ejemplo, si su salto se cambió por otro byte). Una línea entera y buena a la que solo le
    falta el salto se da por anotada.

  Que no exista solo vale en una carpeta nueva: entonces lo crea vacío y sincronizado antes de
  nada.
- **Registros del formato anterior** (`n hash` o `v n huella hash tarifa`, sin suma): el miembro no arranca, porque en esas
  líneas un dígito cambiado no se nota. El operador revisa el registro (cada número tiene que ser
  el de un lote que ese miembro firmó) y lo convierte una vez con
  `quantic-l2-miembro --config … --migrar-firmados`. La conversión bloquea la carpeta, así que no
  corre con el miembro en marcha. Guarda el original en `firmados.reg.sin-suma` y termina sin
  atender. Solo convierte un archivo que sea entero del formato anterior y que, ya convertido,
  pase las mismas comprobaciones que al arrancar. Si no, no toca nada.
- **Si falta en una carpeta ya usada**, el miembro pudo haber firmado el lote siguiente al
  último que guardó sin verlo publicado, y no arranca. La salida es explícita:
  `quantic-l2-miembro --rehacer-firmados` crea el registro con ese número marcado como
  **dudoso**. El miembro no firmará nunca ese lote, y los demás pueden publicarlo sin él si
  quedan `k`. La opción no vale si el registro existe. Si además se perdieron lotes, el número
  marcado puede no ser el bueno: en ese caso hay que vaciar la carpeta y empezar de nuevo, con
  otra llave.
- **Al anotar.** Si una anotación falla a mitad, se corta lo escrito y esa firma no se da. Si
  ni eso se puede, no firma nada más hasta reiniciar. Al arrancar, una línea a medias se
  descarta. Si el archivo desaparece con el miembro en marcha, no se vuelve a crear vacío y
  no se firma.

Avanza solo con una publicación que **su nodo ya conoce**, en la mempool o en un bloque (es
decir, que ya juntó `k` firmas), y que vuelve a verificar con `Puente::reaplicar`. Guarda todos
los lotes y los sirve por `GET /lote/<n>` (D7). `GET /estado` da su número de lote, su raíz de
estado y cuántas firmas lleva anotadas.

El coordinador pide las firmas a todos a la vez y espera como mucho 20 s. Comprueba cada una con
la llave pública de ese miembro (`Gasto::comprobar_firma`) y descarta las malas. Sin `k` firmas
válidas no guarda ni publica nada. A un miembro atrasado (409 con `falta_desde`) le manda antes
los lotes que le faltan. Guarda la propuesta en `propuesta.json` antes de pedir firmas, y hasta
publicarla vuelve a pedir **la misma**. Ningún miembro que ya la firmó firmaría otra con ese
número, así que cambiarla solo atascaría la federación. Si la propuesta deja de valer, por
ejemplo porque una reorganización se llevó un depósito o porque la tasa mínima subió más del
doble, el servicio se queda sin publicar y lo dice en su registro. Se elige seguridad sobre
continuidad: destrabarlo es decisión de los miembros.

Los `POST` (`/firmar` y `/publicado`) van autenticados con una clave por miembro (archivo 0600,
al menos 16 bytes en hexadecimal). La autenticación es HMAC-SHA256 sobre método, ruta, hora y
cuerpo, con ±60 s de margen. La respuesta va autenticada también y queda atada a la petición.
Repetir una petición dentro del margen da el mismo resultado: se vuelve a dar la misma firma, o
el mismo lote se acepta otra vez. El cuerpo tiene un tope de 24 MiB, cada petición dura como
mucho 60 s y se atienden 4 a la vez.

La autenticación es una defensa más, no la principal: un coordinador con la clave de un miembro
(o el propio miembro comprometido) **no consigue** que ese miembro firme un lote inválido ni dos
con el mismo número.

`tests/miembros_regtest.rs` lo prueba con 11 miembros de verdad y 4 que fallan (uno caído, uno
que tarda más de lo que se espera, uno que firma mal y uno que responde sin la autenticación
correcta): se publica con 11. Con 10 no se publica nada, y al volver el que faltaba se publica el
mismo lote propuesto. Además, un coordinador malicioso no consigue firma para un lote con una
transacción sin saldo o con firma ajena, para una transacción que no sale del lote, para una
tasa de más ni para un segundo lote con el mismo número (tampoco tras reiniciar al miembro), y
el miembro no avanza con un lote que su nodo no conoce.

## Espejos

`quantic-l2-espejo` ([ejemplo](../../l2-servicio/espejo.regtest.toml.example)) es un espejo de
los lotes, como pide la D7 (al menos dos, independientes). No tiene llaves ni firma nada. Solo
funciona en regtest, solo escucha en loopback y solo copia de fuentes en loopback.

Cada `cada_s` segundos pide el lote siguiente a **todas** sus fuentes (el servicio, un miembro u
otro espejo) y lo **verifica por su cuenta** antes de guardarlo:

- la transacción de lote tiene que estar en un bloque según su propio nodo (en la mempool no
  basta: se espera);
- el lote tiene que aplicarse sobre el estado que ya verificó (`Puente::reaplicar`: firmas,
  nonces y saldos de la L2, depósitos, retiros y la raíz que lleva la transacción).

Guarda y sirve todo (`GET /lote/<n>` con el mismo formato que el servicio, y `GET /estado`). Al
arrancar vuelve a verificar todo lo que tiene en su disco.

**Detecta a una fuente que miente** y lo anota en su registro y en `GET /estado` (`fuentes`, con
`mentiras` y `ultima_mentira`). Miente la fuente que da:

- bytes que no se leen como lote, o el lote de otro número;
- un lote cuya transacción está en un bloque pero que no se aplica;
- un lote distinto del que el espejo verificó con ese número, aunque no esté en la cadena.

Después sigue copiando de las demás fuentes.

**Solo es mentira lo que se demuestra con los datos de la fuente.** A veces el lote no se
puede verificar por un fallo propio: el disco propio no deja guardar, o el nodo propio no
responde o da un error que no sea «esa transacción no está». Entonces el espejo no copia el
lote ni acusa a ninguna fuente. Lo cuenta en `GET /estado` (`fallos_propios` y
`ultimo_fallo_propio`) y lo reintenta en la ronda siguiente. Un lote que no se aplica tampoco
cuenta como mentira si, al comprobarlo otra vez, su transacción ya no está en un bloque (una
reorganización a mitad de la verificación).

**El estado se reconstruye solo desde un espejo**, con el servicio apagado. Los lotes de
`GET /lote/<n>`, aplicados con el puente de `l2-federada`, dan la misma raíz. Y un servicio
nuevo cuya carpeta `lotes/` tiene solo esos archivos (`<n con 8 cifras>.bin`) arranca con el
mismo estado.

`tests/espejos_regtest.rs` lo prueba con dos espejos, cada uno con su usuario RPC, y una fuente
que miente de tres maneras: con un lote vaciado que trae la transacción verdadera, con otro
lote 2 firmado por 11 miembros que no está en la cadena, y con el lote 0 cuando se le pide el 3.
El espejo que la tiene como primera fuente la detecta las tres veces y queda con el estado
bueno. Además, ningún espejo copia un lote antes de que esté en un bloque, y con el servicio
apagado el estado se reconstruye desde el otro espejo, de las dos maneras. Un tercer espejo
habla con su nodo a través de un paso que la prueba corta. Primero se corta el paso y después
se quita el permiso de escritura a su carpeta de lotes: las dos veces cuenta un fallo propio
y no acusa a su fuente. Con todo de vuelta, copia los cuatro lotes.

## Lo que no hace

- No funciona en testnet ni en mainnet.
- Con `firmantes_archivo`, una sola máquina tiene `k` llaves de PRUEBA. Con `[[l2.miembros]]`
  cada miembro tiene la suya (ver «Miembros separados»), pero en esta prueba todos corren en la
  misma máquina.
- Los espejos de la prueba corren en la misma máquina y contra el mismo nodo (con usuarios RPC
  distintos). Para que sean independientes de verdad, cada uno necesita su nodo y su operador.
- Dos instancias no pueden usar la misma carpeta de datos: la primera la bloquea (un bloqueo
  exclusivo del sistema sobre `datos/.bloqueo`, que se suelta al terminar el proceso, también si
  se corta), y la segunda no arranca y lo dice.
