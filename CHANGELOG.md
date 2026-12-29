# Cambios

Formato: [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/). Versionado: SemVer.

## [Sin publicar]

### Cambiado (consenso)
- **El cuerpo de un bloque ya no puede envenenar su id** (GHSA-xp3w-9qq2-x3hf; C5, C8, C9, C10, C19).
  Un par podía reenviar el encabezado de un bloque honesto con otros datos que el id no compromete y
  conseguir que un nodo lo marcara inválido para siempre, o que dos nodos midieran distinto el mismo
  bloque. Ahora las raíces de Merkle se miran antes que nada, el testigo de la coinbase tiene que
  estar vacío (`CoinbaseWitness`), la AuxPoW se comprueba en cada bloque recibido aunque su
  encabezado ya se conozca, y el tamaño, el costo, la mediana y la tarifa base se miden sin ella
  (`block_bytes`). A cambio, la AuxPoW tiene topes propios como regla de consenso: coinbase de Bitcoin
  de 100 000 B y rama de 32 niveles, 101 110 B en total. Ninguno de esos fallos marca el id. Los bloques sin AuxPoW miden lo mismo que antes
  y el génesis de regtest no cambia.
- **Hora futura en la fase de arranque:** en los bloques 1 a 2 160 de mainnet y testnet la hora
  de un bloque puede ir como mucho 120 s por delante del reloj del nodo (600 s desde el bloque
  2 161; regtest siempre 600 s). Con vida media de 1 h, un bloque adelantado baja la dificultad
  del siguiente como mucho un 2,3 % (10,9 % con 600 s). Lo aplican igual la validación, la
  presincronización y `submitauxblock`.
- **Dificultad inicial** ([`docs/dificultad-inicial.md`](docs/dificultad-inicial.md)). ASERT
  tiene ahora un ancla por red (`asert_anchor_bits`): mainnet arranca en `0x1a0099b9` (1 PH/s);
  testnet, sin ancla, en `pow_limit`. En mainnet y testnet la vida media es de 1 h hasta el
  bloque 2 160 y después de 12 h, volviendo a anclar en el bloque 2 160 para que la dificultad
  no salte. Con 1 000 EH/s al lanzar, mainnet regala 597 bloques en vez de 16 070, y testnet
  1 339. `chain.rs` y la presincronización de encabezados usan la misma función
  (`pow::next_bits`), con una prueba que lo comprueba; vectores independientes en
  `spec/vectors/asert.json`. `pow_limit` no cambia.
- **La hora del génesis tiene que ser la del arranque real:** `quanticd --verificar-lanzamiento`
  falla si el génesis es de hace más de 2 h y dice cuántos bloques regalaría.
  `--ya-arrancada` omite esa comprobación (la usan las unidades de systemd para poder reiniciar
  después del lanzamiento). `quantic-ckp genesis` avisa en el mismo caso.

### Añadido
- **Límite de gasto del coordinador en la L2** (`docs/l2/federada.md` § 13): cada miembro
  firma como mucho `limite_tarifas` quanta de tarifa (12 QTIC por defecto) en los lotes de
  una ventana móvil de `ventana_gasto` bloques de su nodo (720). Cada lote cuenta una vez, con la
  tarifa mayor de sus versiones, confirmado o no; las alturas se anotan en `firmados.reg` (líneas
  `w`, que se leen junto con las `v` de antes), así que sobreviven a un reinicio y no dependen del
  coordinador. Los miembros no firman lotes sin transacciones ni depósitos, y el coordinador no los
  propone. Al llegar al límite, el coordinador avisa y la L2 espera sin perder nada.
- **Medición: análisis estadístico de la tesis** (`medicion/analisis.py`, solo probado con datos
  sintéticos). Por combinación: media, mediana, desviación, p95, IC 95 % y cambio relativo.
  Cinco contrastes unilaterales corregidos por Holm, con tablas CSV, gráficos e informe con todos
  los valores p. `piloto.py` guarda ahora `duracion_s` y `espera_carga_s`. Las bibliotecas van
  fijadas en `medicion/requirements-analisis.txt`.
- **Resistencia de la L2 federada** (`resistencia/federada.py`, solo regtest). Usa 4 nodos, el
  coordinador, 15 miembros y 2 espejos. Mata al azar nodos, el coordinador, miembros (hasta 4,
  y a veces 5 para comprobar que la L2 para y vuelve) y espejos, y sube la tasa. Comprueba
  además que no hay dobles firmas, que los espejos coinciden y que el puente cubre la deuda.
  `quantic-medicion`: `l2-preparar --deposito-quanta --puente-quanta`,
  `l2-reconstruir --puente-quanta` y `generar --tasa`.
- **Fuzzing de la L2.** Cinco objetivos nuevos en `fuzz/`, también en el fuzzing nocturno
  (`fuzz.yml`, 30 min cada uno):
  - `l2_mensajes`: la autenticación de pedidos y respuestas entre coordinador y miembro, el
    pedido de firma, la respuesta con firma y el aviso de lote publicado;
  - `l2_espejo`: la respuesta de una fuente a un espejo;
  - `l2_propuesta`: `propuesta.json`;
  - `l2_firmados`: `firmados.reg`;
  - `l2_pendientes`: `pendientes.reg`.

  Comprueban que nada entra en pánico ni reserva más de lo que traen los datos, que una MAC
  solo vale para su cuerpo, ruta y método, y que un `firmados.reg` arbitrario nunca deja firmar
  otro lote con un número ya anotado. Los puntos de entrada viven en `quantic_l2_servicio::fuzz`,
  detrás de la feature `fuzzing`, que solo usa `fuzz/`. `l2_firmados` prueba también las
  versiones del reemplazo por tarifa (otra huella nunca, un reemplazo solo con más tarifa, nada
  se pierde al reabrir) y cada registro con las sumas recalculadas, y arranca de semillas
  válidas (`fuzz/semillas/l2_firmados`, con sus sumas calculadas aparte en Python). El CI y
  `check.sh` compilan ahora con `--features fuzzing` y corren la prueba de los arneses.
- **L2, la tasa de un lote cuando los nodos no coinciden (solo regtest).** El coordinador pide a
  cada miembro la tasa mínima de su nodo (`POST /tasa`, autenticada, 5 s como mucho) y solo
  descarta las respuestas inválidas o fuera de tiempo. La tasa del lote es la mayor entre la
  mínima de su nodo y la 11.ª más baja de los miembros. Si responden menos de `k`, no propone y
  lo dice. Cada miembro sigue rechazando una tasa menor que su mínima, y firma como mucho la
  mayor entre el doble de su mínima y `tasa_tope` (64 quanta/vB por defecto, el mismo en todos
  los miembros). Peor caso con tarifas bajas: 0,064 QTIC del sobrante del puente por lote y
  46,5 QTIC por día. Por encima de 32 de mínima, el límite vuelve a ser el doble. Queda sin
  cubrir que, por encima de 64, 5 o más miembros con una mínima fuera de `[t/2, t]` impiden las
  11 firmas. El reemplazo por tarifa usa la misma regla. Antes, un nodo reiniciado tras una subida de tasa dejaba la L2 parada (en
  la resistencia de 3 h, unos 125 de 180 minutos). Diseño en `docs/l2/federada.md` § 12; prueba
  en `tasa_entre_nodos_distintos`; `Red::reiniciar` en el testkit.
- **L2, reemplazo por tarifa del mismo lote (solo regtest, sin fusionar).** Si la tasa mínima
  sube por encima de la de una propuesta guardada, o de un lote publicado que ya no está en un
  bloque ni en la mempool, el coordinador pide otra versión **del mismo lote**. Es el mismo
  número, la misma raíz, los mismos barridos y retiros, y gasta la misma salida puente. Solo
  cambian la tarifa y el cambio del puente (`huella_lote`), así que en la cadena solo puede
  confirmarse una de las dos.

  Cada miembro comprueba la huella por su cuenta, que la tarifa sea mayor que la de las
  versiones que ya firmó, el tope de 4 versiones y el de la tasa (el doble de la mínima de su
  nodo), y que no haya firmado ningún lote posterior. Lo anota en `firmados.reg` (líneas
  `v n huella hash tarifa`) antes de firmar. Las líneas de antes se siguen leyendo y no admiten
  reemplazos.

  Coordinador y miembros siguen la versión que se confirme, también la primera. El lote
  siguiente espera a que el reemplazado sea firme. Si la propuesta deja de valer por otra causa,
  no se reemplaza: la L2 se detiene con un aviso. Diseño en `docs/l2/federada.md` § 11, salida D.
- **Prueba de resistencia en regtest** (`resistencia/`). 4 nodos y el servicio de la L2 durante
  horas, con tráfico constante, cortes con SIGKILL, reinicios, particiones y reorganizaciones de
  hasta 20 bloques. Comprueba cada cierto tiempo y al final la misma punta, el mismo UTXO, la
  emisión, que no se pierda ninguna transacción aceptada por la L2 y que su estado coincida con
  el reconstruido (`quantic-medicion l2-reconstruir`, nuevo). Registra memoria, disco y
  descriptores. Tiene tope de tiempo y de disco, y una semilla para repetirla. El informe de la
  primera corrida de 3 h está en `resistencia/resultados/`. Solo 127.0.0.1 y carpetas
  temporales: no levanta ninguna red.
- **Pruebas de mutación de la L2** (`docs/pruebas-mutacion.md`). Con cargo-mutants sobre
  `l2-federada` y `l2-servicio` (miembros separados y espejos incluidos): 34 y 65 mutantes
  sobrevivían. Hay pruebas nuevas para los huecos que importan: barrer dos veces un depósito,
  una publicación sin la raíz, el margen de `T_d`, el retiro mínimo, las firmas de más o mal
  formadas, la tarifa estimada, la reutilización de la propuesta guardada, un miembro
  atrasado, la ventana de tasa en sus bordes, `/publicado` con otro lote del mismo número y el
  tope del cuerpo del miembro. El documento explica por qué los demás no importan. Solo
  pruebas: no cambia el código.
- **L2: espejos de los lotes** (solo regtest; `docs/l2/servicio.md`, «Espejos»; D7). Nuevo
  `quantic-l2-espejo`: sin llaves, copia cada lote de varias fuentes y lo verifica por su cuenta
  antes de guardarlo (transacción en un bloque de su nodo y `Puente::reaplicar`). Lo sirve con el
  mismo formato que el servicio. Detecta y anota a la fuente que miente: lote ilegible, de otro
  número, que no se aplica, o distinto del verificado con ese número. Un fallo del disco o del
  nodo propios no cuenta como mentira (`fallos_propios`): el lote se reintenta. Con el servicio
  apagado, el
  estado se reconstruye solo desde un espejo. Solo escucha y copia en loopback.
- **L2: miembros separados** (solo regtest, llaves de PRUEBA; `docs/l2/servicio.md`, «Miembros
  separados»). Nuevo `quantic-l2-miembro`: un proceso por miembro, con una sola llave y su propia
  conexión RPC. Antes de firmar rehace el lote por su cuenta (transacciones, depósitos, créditos,
  retiros y la transacción completa, byte a byte). Nunca firma dos lotes con el mismo número,
  tampoco tras reiniciarse (`firmados.reg`, sincronizado antes de dar la firma). Si no puede leer
  ese registro, si no es texto o si falta en una carpeta ya usada, no arranca. Para el último
  caso, `--rehacer-firmados` lo crea con el lote siguiente marcado como dudoso, y ese lote no lo
  firma nunca. Una anotación que falla se deshace; si no se puede deshacer, no firma nada más
  hasta reiniciar. Avanza solo con
  lotes que su nodo conoce, y los guarda y sirve todos (D7). Con `[[l2.miembros]]`, el servicio
  no tiene llaves: pide las firmas, comprueba cada una con la llave pública del miembro
  (`Gasto::comprobar_firma`, nuevo en `l2-federada`) y sin `k` válidas no publica nada. Los
  mensajes entre los dos van autenticados con HMAC-SHA256 en los dos sentidos, con tope de
  tamaño, tiempo y peticiones a la vez, y solo por loopback. Las reglas de `l2-federada` no
  cambian.
- **Borrador del programa de recompensas por fallos de seguridad** (`docs/recompensas.md`).
  **No está activo, no promete pagos y no está publicado en ninguna plataforma**; los montos quedan
  `PENDIENTE(usuario)`. Tiene alcance, cuatro niveles de gravedad con ejemplos de Quantic (robar
  fondos de la L2 con menos de `k` firmas es Crítica, aunque la L2 sea una herramienta de testnet), lo que
  queda fuera, reglas para investigar solo en regtest sin dañar a nadie y plazos. Coincide con
  `SECURITY.md` (canal privado, 72 h, 90 días), que manda si algo difiere. Solo documentación.
- **Medición: comparación L1 / L2 en regtest** (`medicion/l1l2.py`, `medicion/informe_l1l2.py` y
  los subcomandos `l2-preparar`, `l2-firmar`, `l2-motor` y `costo` de `quantic-medicion`). Mide la
  misma transferencia en la cadena base y en la L2 federada, con el servicio real: bytes, vB, costo
  y tarifa de cada transacción de la L1 (transferencia, depósito y lotes), latencia de la API y del
  armado del lote, tx/s por la API (que mide el tope de 1 000 peticiones por minuto, no la
  capacidad) y tx/s del motor sin HTTP. Aparte calcula los tiempos con bloques de 120 s, la
  capacidad por espacio y cuándo compensa usar la L2 para cada tamaño de lote. Junto a las tx/s
  que acepta la mempool de la L1 va su capacidad por bloque (4,41 tx/s con 4 MB y 8,82 con 8 MB),
  porque aceptar no es confirmar; `informe_l1l2.py --readme` escribe la misma tabla en el README. Piloto de 5
  repeticiones en `medicion/resultados/l1l2-piloto/`: **es un ensayo, no un resultado de la tesis**.
  La L2 es federada (11 de 15), sin salida unilateral, y en la prueba corre en una sola máquina con
  llaves de prueba. No cambia el protocolo, las reglas del puente ni el tope del servicio.
- **Explorador: direcciones y compromisos de la L2** ([`docs/explorador.md`](docs/explorador.md)).
  La página de una dirección muestra saldo, coinbase sin madurar, total recibido e historial de a 25.
  Necesita `addrindex`; sin él, avisa. La de compromisos L2 lista las raíces publicadas en la
  extensión 0x0002 y su bloque, de a 20 bloques, y aclara que el explorador solo ve la raíz. El
  buscador acepta direcciones y dice de qué red es una de otra. El usuario RPC del explorador suma
  `getaddressbalance` y `getaddresstxids` a su `rpcwhitelist`: con la lista vieja no arranca. Incluye
  capturas tomadas en regtest.
- **Explorador de bloques web, de solo lectura** (`explorador/`, [`docs/explorador.md`](docs/explorador.md)).
  Tiene inicio (altura, dificultad, tarifa base, pendientes, últimos bloques), bloque (encabezado,
  tamaño, peso, comisiones, minería fusionada y transacciones de a 25), transacción (entradas, salidas,
  comisión, confirmaciones y bytes de firma Schnorr, ML-DSA-87 y SLH-DSA por separado) y un buscador
  por altura, hash o txid. Las páginas se arman en el servidor, sin JavaScript, con la CSP
  `default-src 'none'; style-src 'self'; form-action 'self'`, y todo dato se escapa. Usa un usuario
  RPC propio con `rpcwhitelist` de siete métodos de consulta, y no arranca si puede llamar a otro.
  Escucha en 127.0.0.1, limita las peticiones por IP y pone topes de turnos, tiempo y paginación.
  No funciona en mainnet, como el faucet y la cartera web. No cambia el RPC ni ningún crate del
  protocolo: lo quemado de un bloque no se muestra porque el RPC no da la tarifa base de un bloque
  pasado.
- **Servicio local de la L2, solo regtest** (`l2-servicio/`, `docs/l2/servicio.md`):
  - recibe transferencias y retiros, registra depósitos y arma lotes con el puente: barre,
    acredita con 30 confirmaciones, aplica, firma y publica la raíz con la clase `0x0002`;
  - guarda cada lote en disco antes de publicarlo, más las pendientes y los depósitos, con
    escrituras atómicas;
  - al arrancar reconstruye el estado desde los lotes guardados y vuelve a mandar lo que no llegó
    al nodo;
  - se niega a arrancar en testnet y mainnet, su API solo escucha en loopback, y tiene topes de
    tamaño, de peticiones por IP, de peticiones a la vez, de tiempo y de pendientes.

  La prueba de punta a punta en regtest hace un depósito, transferencias, un lote y un retiro, con
  un corte con pendientes y otro entre guardar y publicar. Al final, alguien sin la carpeta del
  servicio reconstruye el estado desde los lotes publicados. El objetivo de fuzzing `decode_l2`
  prueba los decodificadores de lo que el servicio lee de disco y de la API. Corre cada noche en
  `fuzz.yml`, como los demás.
- **Puente de la L2 federada con la cadena base, solo regtest** (`l2-federada/src/puente.rs`,
  `docs/l2/federada.md` § 5 y § 6). Usa la hoja 0x03 que ya existe:
  - la salida puente es `{ 11 de 15 } O { 5 de 7 del consejo Y older(T_r) }`;
  - el depósito de cada cuenta es `{ 11 de 15 } O { la cuenta Y older(T_d) }`;
  - la transacción de lote (versión 2, raíz en `0x0002`) barre depósitos, paga retiros y crea la
    salida puente nueva;
  - además, el reembolso y la emergencia.

  Un depósito solo se acredita cuando su barrido tiene 30 confirmaciones, y solo con su cuenta y su
  monto. La salida puente vale siempre al menos lo que debe la L2: un lote que lo rompería no se
  arma, y un verificador lo rechaza. La tarifa de la cadena base sale del sobrante de la
  federación, nunca del saldo de los usuarios.

  Un verificador independiente reconstruye el puente desde lo publicado y exige 21 confirmaciones.
  En mainnet no hay puente; en testnet solo valen los parámetros decididos. Hay 8 pruebas contra
  nodos regtest efímeros: doble acreditación, reembolso después del barrido, reorganización, firmas
  insuficientes, retiro repetido, emergencia antes de tiempo, montos que no cuadran y solvencia. No
  toca el nodo ni ningún crate del protocolo.
- **Medición: latencia por etapas, segundo y tercer piloto, y 40 repeticiones** (`medicion/`). Un proxy TCP en 127.0.0.1
  entre A y B separa la latencia en minado, anuncio, pedido, recepción y validación. bitcoind corre
  con `-checkmempool=0`: la comprobación de depuración de regtest hacía cada envío O(tamaño de la
  mempool), y esa era la caída de ~955 a ~86 tx/s. `resultados/piloto-2/` explica la dispersión de
  la latencia de Quantic (el anuncio espera el `tick` de 250 ms del bucle de sincronización, y sin
  `TCP_NODELAY` aparecen esperas de ~40 ms), y deja las opciones al dueño, sin
  tocar el nodo. `resultados/piloto-3/` es el nodo con #131 y #132: la latencia de punta a punta
  de Quantic baja de ~213 a ~122 ms y su CV de 0,27 a 0,07. En «lleno», el informe compara la
  latencia desde el anuncio en los tres sistemas, porque ahí no se pueden separar recepción y
  validación. Quedan fijadas 40 repeticiones por sistema y escenario (240 corridas, en una sola
  sesión y en orden aleatorio): son el valor por omisión de `piloto.py`, que se niega a mezclar
  sesiones en una misma carpeta. Los pilotos son ensayos, no resultados de la tesis, y las 240
  corridas todavía no se hicieron.
- **Medición para la tesis, fuera del nodo** (`medicion/`):
  - `quantic-medicion` genera transacciones firmadas de 1 entrada sin mandarlas y vuelve a
    verificar las entradas de un bloque con la función del consenso, en un hilo;
  - `piloto.py` corre Quantic, el control solo con Schnorr (rama `experimental/solo-schnorr`, que
    no es segura, no tiene PR y nunca se fusiona) y bitcoind, con el mismo patrón de carga, en
    nodos regtest efímeros y en orden aleatorio, y guarda los datos en CSV;
  - `informe.py` arma el informe.

  Mide bytes por transacción y por entrada, verificación por entrada y por bloque, tx/s, bytes/s
  y latencia de propagación (mediana y p95), con igual número de transacciones y con bloques
  llenos. `medicion/resultados/piloto/` es un **piloto** de 5 repeticiones por escenario, con la
  estimación de cuántas harán falta: no es el resultado de la tesis. No toca el nodo.
- **Prototipo de la L2 federada** ([`l2-federada/`](l2-federada/README.md)): estado en memoria,
  transferencias, retiros y depósitos con la firma híbrida del nodo, armado y verificación de lotes
  sobre el encabezado `QTC-L2-BATCH-v1` y raíces de Merkle, con pruebas de los casos inválidos. Un
  depósito solo se acredita con su barrido a 21 confirmaciones o más, así que ya no se puede
  reembolsar. Sin puente, sin fondos y sin red; ningún crate del protocolo lo usa.
- **Diseño de una L2 federada** ([`docs/l2/federada.md`](docs/l2/federada.md)), solo documento: estado y
  transacciones, lotes sobre el encabezado `QTC-L2-BATCH-v1` y la clase `0x0002`, depósito y retiro con
  la hoja 0x03, salida de emergencia por tiempo, disponibilidad de datos, rotación y modelo de amenazas.
  No cambia el consenso. Con las decisiones D1–D10 tomadas: federación 11-de-15, consejo 5-de-7
  sin nada en común con ella y solo tras 90 días, y depósitos acreditados con 30 confirmaciones.
- **Benchmark de firmas** ([`bench-firmas/`](bench-firmas/INFORME.md)) para la Tesis 1: ECDSA, Schnorr,
  ML-DSA-44/65/87, Falcon-512, SLH-DSA y la híbrida del nodo (también con la verificación doble).
  Tamaños y tiempos de generar, firmar y verificar, con mediana y cuartiles; un script reproducible, el
  CSV y un informe con la CPU, las versiones y las limitaciones. Va fuera del workspace: no añade
  dependencias a ningún crate del protocolo.
- **Pruebas de los 10 huecos de prioridad media** de la lista de verificación: commits de commit-reveal,
  caducidad de los checkpoints, margen de la rama oculta, topes al decodificar, génesis, marca de los
  bloques inválidos y verificación doble de ML-DSA. Con esto los 26 huecos tienen prueba.
- **Paquete para el equipo auditor:** guía de entrada ([`docs/auditoria/README.md`](docs/auditoria/README.md))
  con el orden de lectura, cómo correr todo, cómo reportar y la escala de severidad; y
  `scripts/paquete-auditoria.sh <commit>`, que arma en local las fuentes, la lista de crates con su hash,
  los registros de las pruebas y los hashes de todo. Las fuentes salen idénticas en cada corrida. No sube
  nada, y se niega si el árbol tiene cambios sin confirmar o el commit lleva un secreto.
- **Pruebas de 16 condiciones de consenso** que ninguna vigilaba, entre ellas el doble gasto dentro de
  un bloque, la tarifa negativa, la madurez de la coinbase, una Schnorr inválida bajo una ML-DSA válida
  y un checkpoint con firmas malas. Cada una falla si se quita su condición. Quedan 10 huecos de
  prioridad media en [`docs/auditoria/lista-verificacion.md`](docs/auditoria/lista-verificacion.md).
- **Lista de verificación y autorrevisión** para la auditoría
  ([`docs/auditoria/`](docs/auditoria/lista-verificacion.md)): qué prueba demuestra cada regla de
  consenso, comprobado rompiendo a propósito 113 condiciones; los 26 huecos que quedan, con prioridad; y
  el resultado de revisar dependencias, cobertura, pánicos posibles y `unsafe`. El script del alcance
  comprueba también las citas de estos documentos.
- **Alcance de la auditoría al día** ([`docs/audit-scope.md`](docs/audit-scope.md)): entran los
  índices del nodo, la dificultad y la hora de arranque, el génesis, QIP-0003 y el encabezado de lote
  L2; la cartera web, el faucet, el monitoreo, los custodios y el swap con BTC quedan para una segunda
  ronda. `scripts/verificar-alcance-auditoria.py` falla en el CI si el documento y el código dejan de
  coincidir.
- **Pruebas de carga y spam** en la red regtest de 4 nodos, con informe
  ([`docs/pruebas-red.md`](docs/pruebas-red.md)): bloques llenos de 4 MB, spam con tarifa mínima y
  con muchas firmas, un par que manda transacciones inválidas y la mempool llena. El generador,
  `quantic_testkit::carga`, parte de una semilla y corre la misma carga contra `bitcoind`.
- **Pruebas de particiones y reorganizaciones** en una red regtest de 4 nodos sin Docker
  ([`docs/regtest.md`](docs/regtest.md)): converge a la cadena de más trabajo, 20 bloques se
  deshacen y 21 activan el modo seguro con su alerta, y un doble gasto de la cadena perdida no queda
  en el UTXO. El arnés, `quantic_testkit::red`, parte la red en dos y la vuelve a unir.
- **Cartera web de testnet** ([`docs/cartera-web.md`](docs/cartera-web.md), carpeta `cartera-web/`).
  Crear, restaurar, recibir con QR y enviar. La cartera de `quantic-cli` corre en el navegador
  compilada a WebAssembly: la frase y las llaves no salen de ahí, y se guardan cifradas (Argon2id y
  XChaCha20-Poly1305). El servidor solo reenvía al nodo seis métodos con parámetros comprobados.
  Mainnet bloqueada. Dependencias nuevas, con versión exacta: `argon2` y `qrcodegen`.
- `quantic_cli::cartera::Nodo`: la cartera ya no depende del cliente RPC, solo de quién contesta.
- **Faucet web de testnet** ([`docs/faucet.md`](docs/faucet.md), carpeta `faucet/`). Servicio aparte
  del nodo, que le habla por loopback con un usuario RPC limitado a seis métodos. No arranca en
  mainnet y solo acepta direcciones de su red. Monto fijo, un envío por dirección y por IP cada 24 h,
  tope diario y reserva mínima, que se conservan al reiniciar. Captcha por prueba de trabajo, sin
  terceros. De la IP solo guarda un HMAC con sal, que se borra al vencer. Sin dependencias nuevas.
- `quantic_cli::rpc::Rpc::con_usuario`: cliente RPC con un usuario de `rpcauth` en vez de la cookie,
  solo hacia loopback.
- **Aviso de testnet sin valor.** `quanticd` y `quantic-cli` muestran por stderr, cuando la red es
  testnet, que sus monedas no tienen valor y que la red puede reiniciarse. Es solo texto: stdout y
  el comportamiento no cambian, y en mainnet y regtest no aparece. También en el README y en
  [`docs/testnet.md`](docs/testnet.md), que ahora explica qué es testnet, cómo correr un nodo,
  cómo monitorearlo y que sus 7 llaves de custodio nunca se reutilizan en mainnet. Génesis,
  custodios y semillas siguen `PENDIENTE(usuario)`.
- **Monitoreo externo con Prometheus y Grafana** ([`docs/monitoreo.md`](docs/monitoreo.md),
  carpeta `monitoreo/`). `exportador.py` corre fuera del nodo (solo biblioteca estándar de
  Python) y lee su RPC con un usuario de `rpcauth` limitado a seis métodos de lectura. Solo se
  conecta a loopback (o a un túnel SSH) y rechaza la cookie. Publica altura, punta, dificultad,
  tiempo desde el último bloque, pares, mempool, tamaño del último bloque, modo seguro y
  reorganizaciones; si el RPC no responde, publica `quantic_up 0` y sigue en pie. Trae alertas
  de ejemplo con pruebas de `promtool`, un panel y un compose de prueba solo para regtest, con
  Prometheus y Grafana en 127.0.0.1. El nodo y sus valores por defecto no cambian.
- **Encabezado de lote L2** ([`docs/l2/diseno-encabezado-lote.md`](docs/l2/diseno-encabezado-lote.md),
  enlazado desde QIP-0003): qué resumen los 32 B de la extensión `0x0002`. 188 B de largo fijo
  (versión, federación, número, raíz del estado, raíz de las transacciones, lote anterior) y
  SHA3-256 con la etiqueta nueva `QTC-L2-BATCH-v1`. El tipo vive en
  `quantic_testkit::lote_l2`; el consenso y el nodo no lo usan. Vectores en
  `spec/vectors/lote_l2.json` con generador independiente, y demo en regtest
  `demo_lote_l2_publicado_y_verificado`.
- **ADR 0009: minería de testnet** ([`docs/adr/0009-mineria-testnet.md`](docs/adr/0009-mineria-testnet.md)).
  La mina desde el lanzamiento un minero propio (el pool de prueba de
  `scripts/regtest-4-nodos.sh`, adaptado a plantillas reales de testnet4); los pools reales de
  testnet4 se invitan después. Explica que `check_auxpow` solo exige que el encabezado padre
  alcance el objetivo de Quantic y no verifica la cadena padre (como Namecoin), que la seguridad
  de mainnet depende del hash de Bitcoin que participe y que por eso existen los checkpoints y
  el tope de reorganización. Reglas: RPC del minero solo en `127.0.0.1` o por túnel SSH; las 7
  llaves de custodio de testnet son de prueba y nunca se reutilizan en mainnet. Solo
  documentación.
- **`docs/dificultad-inicial.md`:** `pow_limit` (`0x1d00ffff`) equivale a 2^32 hashes por bloque
  en promedio, ≈ 36 MH/s con bloques de 120 s (decía «~7 TH/s», que era un error). Solo
  documentación.
- **Compromiso L2: clase de extensión `0x0002`, solo política**
  ([QIP-0003](docs/qip/0003-compromiso-l2.md), registrada en QIP-0002). La mempool acepta,
  retransmite y pone en plantillas una tx de versión 2 **solo** si trae una única extensión
  `0x0002` de exactamente 32 B (el hash del encabezado de un lote de una L2;
  `quantic_mempool::forma_estandar`). Todo lo demás sigue `NonStandard`. Sin descuento: pesa
  36 vB completos (C24). El consenso no cambia; vale igual en regtest, testnet y mainnet desde
  el génesis. `getrawtransaction`, `decoderawtransaction` y `getblock 2` muestran
  `extensions` cuando hay. La cartera de la CLI la arma con
  `Cartera::preparar_envio_con_compromiso_l2` (solo biblioteca). Pruebas: entra en plantilla y
  en bloque; otra clase, 31/33/0 B, dos extensiones, versión 2 vacía y versión ≥ 3 se rechazan;
  cambiar un byte de la raíz invalida la firma; de punta a punta en regtest
  (`compromiso_l2_publicar_y_leer`).
- **Guía para exchanges** (`docs/exchanges.md`, enlazada desde README y `docs/rpc.md`): el nodo
  (índices, poda, acceso), las direcciones (`qt1…`, 88 caracteres, sin memo), acreditar con 21
  confirmaciones y `safemode` en `false`, depósitos con `listsinceblock` y `removed`, retiros
  por lotes con QPSBT firmada sin red, consolidación, tamaños y tarifas, coinbase a los 100
  bloques, modo seguro y una lista de comprobación.
- **Intercambios atómicos QTIC↔BTC.** `quantic-cli htlc secreto | llave | crear | cobrar |
  reembolsar | extraer-preimagen`. Usa la hoja 0x03 de siempre: cobro con hashlock SHA-256,
  reembolso con `after`. `crear` exige un vencimiento de más de `max_reorg_depth` bloques y
  avisa por debajo de 720. `cobrar` exige 21 confirmaciones. Guía en `docs/intercambio-btc.md`:
  script P2WSH con `OP_SIZE 32 OP_EQUALVERIFY`, tiempos y el aviso de que el lado de Bitcoin no
  es poscuántico. Workflow opcional con `bitcoind` regtest (Bitcoin Core 32.1, hash fijado).
- **Acceso al RPC.** Usuarios `rpcauth` (sal y HMAC-SHA256, como en Bitcoin Core; `quantic-cli
  rpcauth` los genera) con lista de métodos por usuario (`rpcwhitelist`, 403 fuera de la lista).
  Lotes JSON-RPC de hasta 100. Topes de cuerpo (16 MiB, 413) y de peticiones a la vez (64, 503).
  Se exige `Content-Type: application/json` y un fallo de autenticación espera 250 ms. La cookie
  sigue igual y `rpc_allow_remote` sigue apagado; docs/rpc.md explica TLS con un proxy inverso.
- **Retiros.** `quantic-cli enviar` a varios destinos en una tx (`--a dirección=monto`
  repetido o `--csv`, hasta 1000). RPC `walletcreatefundedqpsbt`: QPSBT con monedas de la
  cartera vigilada, de la más grande a la más chica (menos entradas), cambio a la rama de cambio
  importada, opción `consolidar` y error claro antes de pasar los 100 000 vB.
- **Cartera vigilada del nodo (solo vigilancia, sin llaves).** RPC `importaddresses`,
  `getnewaddress`, `getwalletinfo`, `getbalance`, `listunspent`, `getreceivedbyaddress`,
  `listreceivedbyaddress`, `gettransaction`, `listtransactions` y `listsinceblock` (con
  `removed` en reorganizaciones y `safemode`). Columna `wallet` propia, escrita y deshecha en el
  mismo lote atómico que cada bloque. `txnotify` con las mismas reglas que `blocknotify`.
  `quantic-cli address --listar N --exportar archivo` (JSON sin secretos, hasta 100 000).
- **Transacciones sin firmar y QPSBT.** RPC `validateaddress`, `decoderawtransaction`,
  `createrawtransaction`, `createqpsbt` y `decodeqpsbt`; formato `QTC-PSBT-v1` con la tx
  anterior completa de cada entrada; `quantic-cli firmar archivo.qpsbt`, sin red: rechaza
  valores de entrada falsos, muestra tarifa total, vbytes y bytes antes de firmar, pide «si» y
  se niega por encima de 100 000 vB o de `--tarifa-maxima` (1000 quanta/vB por defecto).
- **Avisos de bloques: `blocknotify`, `waitfornewblock` y `waitforblockheight`.**
  `blocknotify` ejecuta un programa (ruta absoluta, `%s` = id del bloque) por cada punta nueva,
  **sin shell** y con el **entorno vacío**, hasta 4 a la vez y 60 s cada uno; si las puntas
  llegan más rápido salta a la última, y un comando que falla solo deja un aviso. Las esperas
  largas no ocupan un hilo del servidor RPC (`RpcBackend::call_async`), tienen plazo máximo de
  10 min y hasta 32 a la vez.
- **Índices opcionales para exchanges: `txindex` y `addrindex`** (apagados por defecto). Con
  `txindex = true`, `getrawtransaction` encuentra cualquier tx confirmada sin el id del bloque.
  Con `addrindex = true` hay RPC nuevos `getaddressutxos`, `getaddresstxids` (con alturas
  `desde`/`hasta`), `getaddressbalance` y `getindexinfo`, y `scanutxos`/`scanhistory` leen solo
  los compromisos pedidos en vez de barrer el UTXO y la cadena, con la misma respuesta. Los
  índices se escriben en el mismo lote atómico que el UTXO al conectar y deshacer cada bloque,
  se reconstruyen desde los bloques al encenderlos y no conviven con la poda (el nodo no
  arranca con `prune_mb` y un índice, y con índices no se poda). Columnas nuevas de RocksDB
  `txindex` y `addrindex`; `KvStore::for_each_from` para leer un prefijo sin recorrer la columna.
- **Cartera en `quantic-cli`:** `saldo` (confirmado, inmaduro y sin confirmar), `listar-utxo`,
  `historial` y `enviar <dirección> <monto> [--tarifa]`, con `--cuenta` y `--json`. Deriva con
  SLIP-0021/SLIP-0027 (20 direcciones de recepción y 20 de cambio, más si hace falta), firma cada
  entrada con Schnorr + ML-DSA-87 (hoja A; la dirección compromete también la hoja SLH-DSA de
  recuperación), rechaza direcciones de otra red diciendo de cuál son, usa solo monedas
  confirmadas y maduras, nunca paga menos que la tarifa mínima y pide «si» antes de enviar. No
  guarda nada en disco y no imprime ni registra la frase ni las llaves (la frase se borra de la
  memoria con `zeroize`). `quantic-cli` es ahora también una biblioteca (`quantic_cli`).
- **RPC `scanutxos` y `scanhistory`** (solo lectura, por compromisos, hasta 1.000 por llamada):
  monedas sin gastar y movimientos, con lo de la mempool. Recorren el UTXO y la cadena activa.
- **Mempool persistente (`mempool.dat`).** Al apagar, el nodo guarda su mempool en la carpeta de
  su red, con versión, bytes mágicos de la red y SHA3-384, en escritura atómica (temporal +
  `fsync` + `rename`, 0600). Al arrancar la recarga **revalidando cada tx** contra el UTXO actual
  con la misma `Mempool::accept` que una tx de la red: firmas, tarifa base y propina mínima,
  bloqueos por tiempo, madurez de la coinbase, límites de paquete y tope de memoria. Un archivo
  corrupto, truncado, de otra red, de otra versión, más grande que la mempool configurada,
  guardado hace más de 14 días o con hora futura se descarta entero; una tx que entró hace más de
  10 080 bloques no se recarga. Se desactiva con `persistmempool = false`.
- `fee_estimates.dat` se escribe con la misma escritura atómica (ahora con `fsync`).
- **Archivos de despliegue por red (no se levanta nada).**
  - `config/{mainnet,testnet,regtest}.toml.example` reemplazan a `quantic.toml.example`;
    `config/quantic-seeder.{mainnet,testnet}.toml.example` reemplazan a
    `quantic-seeder.toml.example`, con zona y semillas `PENDIENTE(usuario)`.
  - `contrib/systemd/quanticd@.service` y `quantic-seeder@.service`: una instancia por red, usuario
    propio, `ProtectSystem=strict`, sin capacidades, solo `AF_INET`/`AF_INET6`/`AF_UNIX`,
    `@system-service`, escritura solo en su carpeta, y `ExecStartPre` con
    `--verificar-lanzamiento`. El sembrador escucha en 5353 y el 53 se redirige afuera, así no
    necesita `CAP_NET_BIND_SERVICE`. Verificados con `systemd-analyze verify`.
  - `docker/docker-compose.{testnet,mainnet}.yml`: un nodo con las protecciones de regtest; solo
    el P2P publicado. El trabajo `integration` del CI los valida con `docker compose config -q`
    y no los levanta.
  - `docs/despliegue.md`: guía por red (regtest, testnet, mainnet), puertos y cortafuegos, orden
    del día del lanzamiento y qué hacer si algo falla en las primeras 24 h.
  - `docs/mineria-fusionada.md`: sección de testnet con Bitcoin testnet4. La AuxPoW no depende
    de la red del padre.
- **Herramientas del génesis para la ceremonia.**
  - `quantic-ckp genesis --network <red> --time <unix> --note <texto>|--note-hex <hex>`
    calcula sin conexión el génesis con `genesis::build_from` e imprime en JSON hora, mensaje,
    nonce, raíces, encabezado e id. No escribe archivos.
  - `spec/vectors/generadores/genesis.py`: implementación independiente en Python (sin código
    Rust) que arma coinbase, raíces, encabezado y nonce desde `consensus-rules.md`. Escribe
    `spec/vectors/genesis.json` con el génesis de regtest y dos casos `PRUEBA-NO-USAR` con la
    dificultad de testnet y mainnet. `scripts/verificar-generadores.sh` lo corre en cada PR, y
    `vectores_de_genesis` comprueba que Rust da los mismos bytes.
  - `docs/ceremonia-genesis.md` §3.3 y §4 tienen los comandos exactos.
- **`quanticd --verificar-lanzamiento [--network <red>]`.** Lista con ✓ / ✗ lo que falta para
  lanzar la red y termina con 0 si está lista o 1 si falta algo. No abre la base, no escucha en
  ningún puerto, no se conecta a nadie y no escribe en disco (lo prueba
  `tests/verificar_lanzamiento.rs`, también con la carpeta sin permisos). La lista sale de
  `lanzamiento::pendientes_lanzamiento`, que revisa:
  - génesis definido;
  - 7 custodios con llaves distintas y umbral 5;
  - ≥ 3 semillas DNS **y** ≥ 6 fijas;
  - `min_chainwork`;
  - tipo de moneda;
  - ids de génesis distintos entre redes.

  Regtest siempre está lista. `scripts/verificar-lanzamiento.sh <red>` compila y la corre.
  `.github/workflows/lanzamiento.yml` (solo manual) corre la verificación y las pruebas
  `*_listo_para_lanzar`, que fallan a propósito hasta la ceremonia.
- **Lanzamiento como datos por red, con marcadores `PENDIENTE(usuario)`.** El día de la ceremonia
  solo se pegan datos:
  - `genesis::GenesisSpec { time, note, id }` y `genesis_spec(red)`: regtest con su id fijado;
    testnet y mainnet `None` (pendientes). `genesis()` comprueba que el bloque armado dé el id
    fijado. `genesis::build_from` (para la herramienta de la ceremonia) devuelve error en vez de
    buscar sin fin si ningún nonce de 32 bits cumple el objetivo con esa hora, y valida el
    mensaje (ASCII imprimible, 1–80 bytes) y la hora (≥ 5-dic-2026);
  - `quantic-consensus::lanzamiento::{mainnet, testnet}`: custodios (`CUSTODIOS`,
    `CUSTODIOS_SHA3_384`) y semillas (`DNS_SEEDS`, `FIXED_SEEDS`), vacíos. Los generan
    `scripts/custodios-a-rust.py` (exactamente 7 custodios, llaves distintas y del largo
    correcto) y `scripts/semillas-a-rust.py` (≥ 3 DNS con DNSSEC de operadores y registradores
    distintos, ≥ 6 fijas públicas, máx. 2 por /16, ≥ 4 ASN), desde las plantillas de
    `spec/lanzamiento/<red>/`. Pruebas en `scripts/pruebas/` con datos `PRUEBA-NO-USAR`;
  - prueba `parametros_congelados` (en `quantic-consensus` y, para S12 y S13, en
    `quantic-testkit`): fija cada valor de las tres redes;
  - `docs/parametros-lanzamiento.md`, generado por
    `cargo run -p quantic-testkit --example tabla-parametros`. El trabajo `vectors` del CI lo
    regenera y falla si difiere.
- **CI: los generadores Python de los vectores se verifican en cada PR.**
  `scripts/verificar-generadores.sh` corre todos los generadores de `spec/vectors/generadores/`
  y falla si alguno falla, si cambia un archivo de `spec/vectors/` o si aparece uno nuevo. Un
  generador nuevo queda cubierto sin tocar el script. Es un paso más del trabajo `vectors`; no
  se quita ni se relaja ninguna comprobación.
- `docs/ceremonia-genesis.md` (borrador): ceremonia que cierra S4. Cubre:
  - custodios, llaves generadas sin conexión y prueba de posesión 7 de 7;
  - verificación independiente del hash, el mensaje y las llaves;
  - qué hacer si se pierde o se compromete una llave, antes y después del génesis.
  No crea ningún génesis.
- `docs/testnet.md` (borrador): parámetros y lo que falta antes del lanzamiento, qué se
  monitorea, política de reinicio y criterios de salida de la fase 1. No crea ningún génesis.
- `docs/audit-scope.md`: alcance de la auditoría externa. Cubre `quantic-crypto`,
  `quantic-script`, `quantic-consensus`, `quantic-chainstate` y la serie L2, con el modelo de
  amenazas, preguntas para el equipo auditor y la lista de vectores y fuzzers.
- `spec/vectors/generadores/timelocks.py`: generador independiente de `timelocks.json` (C20,
  C21). Reproduce el archivo byte a byte; los vectores no cambian.
- Fuzz nocturno: `decode_policy_leaf` y `mldsa_differential` entran en la matriz. Ya existían,
  pero el CI no los corría.
- **Documento L2 y prueba de canal en regtest (L2-6).** `docs/l2.md` explica:
  - el canal LN-penalty con hojas 0x03 y revocación por hashlock;
  - HTLC, y por qué no PTLC;
  - el intercambio atómico;
  - la federación 11-de-15 con salida de emergencia a un año;
  - las anclas (valor > 0);
  - la válvula de emergencia y lo que queda para QIP.

  `tests/canal_l2.rs` corre de punta a punta: compromiso firmado antes de fondear, base
  subida, cierre unilateral con ancla + hijo, `to_self_delay`, revocación, HTLC con éxito y con
  vencimiento, e intercambio atómico con SHA-256 entre dos cadenas. Sección L2 en
  `docs/architecture.md` y tareas L2 en `docs/especificacion-repositorio.md`.
- **Extensiones de transacción (L2-5, C24).** `Transaction::extensions: Vec<Extension { kind:
  u16, data }>`, serializadas solo con `version ≥ 2`, entre `lock_time` y los testigos, dentro
  del txid y del sighash. El sighash de `version ≥ 2` usa la etiqueta nueva `QTC-SH-EXT-v1`; el
  de versión 1 no cambia, y una firma de un dominio no vale en el otro. Como mucho 8, `kind ≠ 0` estrictamente creciente y ≤ 4 096 B de datos.
  Las clases desconocidas se ignoran pero pesan completas (sin descuento) en vsize y en el
  bloque. La versión 1 no cambia: `spec/vectors/hashes.json` sigue igual. La política no
  retransmite ni mete en plantillas `version ≥ 2` ni extensiones. Registro de clases en
  `docs/qip/0002-extensiones.md` (`0x0001`: activos nativos, borrador, no activo, con un esbozo
  de una página). Vectores `spec/vectors/tx_extensions.json` y
  `spec/vectors/sighash_ext.json`, con sus generadores. El objetivo de fuzzing `decode_tx`
  comprueba los topes.
- **Quema de la tarifa base por bloque (L2-4, C10).** El consenso exige Σ tarifa ≥ base · Σ vsize
  sobre todo el bloque; se quema `base · Σ vsize` exacto y el resto son propinas. Ninguna tx puede
  tener tarifa negativa. Con todas las tx pagando su base, el resultado es idéntico al de antes
  (prueba de propiedad). La mempool sigue exigiendo la base a cada tx suelta, pero acepta un
  padre por debajo de ella en un paquete 1+1 (TRUC: padre ≤ 10 000 vbytes, un solo hijo, sin
  otros padres sin confirmar) cuyo hijo pague la diferencia. La plantilla los toma juntos o no
  toma ninguno, y la retransmisión guarda al padre (`LowFee`) hasta que llega el hijo. Después
  de una reorganización vuelven como paquete. Vectores en `spec/vectors/base_fee.json`
  (`quema_por_bloque`) con su generador en Python.
- **Hoja de política 0x03 (L2-3).** Multifirma híbrida k-de-n (`n ≤ 16`, `k ≤ 12`) más `after`
  (como CLTV), `older` (como CSV) y hashlock de 32 bytes (SHA3-256 o SHA-256), todo con **Y**.
  La hoja guarda `key_hash = tagged("QTC-POLICY-KEY-v1", schnorr_pk ‖ mldsa_pk)`, no las
  llaves. Testigo exacto de `4 + k` elementos. Reutiliza `hybrid::verify` y `QTC-HYB-v1`. Exige
  commit-reveal bajo la válvula. Cartera: `policy::multisig`, `htlc`, `channel_to_self`,
  `tree2`, `sign_part` (firma parcial) y `combine` (arma el testigo). Regla C22, vectores
  `spec/vectors/policy_leaf.json` con su generador en Python y objetivo de fuzzing
  `decode_policy_leaf`. Las `k` firmas de una entrada se verifican en paralelo.
- **Costo por firma (C23).** Cada tx cuesta `max(bytes, firmas ML-DSA-87 × 7 380)`, y el límite
  duro y la penalización del bloque miden el costo. 7 380 B es la entrada 0x01 más chica, así
  que nada cambia para las hojas 0x01 y 0x02. Sin la regla, un bloque con entradas 0x03 12-de-12
  metía 1 085 firmas contra 1 083 de la 0x01; con la regla, 1 083. La plantilla de la mempool
  suma el costo. Vectores `spec/vectors/sig_cost.json`, benchmark `benches/peor_bloque.rs` y
  prueba `tests/peor_bloque.rs`.
- `quantic_crypto::hash::{sha3_256, sha256}` (SHA-256 simple, no doble).
- **Versiones de hoja extensibles (L2-2).** `verify_input` decodifica la hoja antes de exigir una
  forma. `0x01` y `0x02` siguen exigiendo exactamente 3 elementos. Una versión desconocida es
  válida en consenso con cualquier número de elementos (≤ 16) si está en el compromiso, y la
  política la rechaza (`NonStandardLeaf`): una hoja nueva con otro testigo entra por soft fork,
  no por hard fork. `Leaf::needs_commit_reveal()` decide qué hojas exigen commit-reveal bajo la
  válvula. Registro de versiones en `docs/qip/0001-registro-de-hojas.md` y vectores
  `spec/vectors/leaf_versions.json`. El objetivo de fuzzing `verify_input` comprueba las
  invariantes nuevas.
- **Bloqueos por tiempo en consenso (L2-1).** `lock_time` absoluto como IsFinalTx + BIP-113
  (altura o MTP; la coinbase queda exenta; `BlockError::NonFinal`) y `sequence` relativo como
  BIP-68 para todas las versiones de tx (bloques o unidades de 512 s; `BlockError::SequenceLock`).
  `BlockContext` gana `mtp: Option<&dyn MtpLookup>`, que implementa el índice de bloques. La
  mempool aplica la misma regla contra el próximo bloque y, tras una reorganización, saca lo que
  dejó de cumplirla. Reglas C20 y C21, sección "Bloqueos por tiempo" en
  `docs/consensus-rules.md` y vectores `spec/vectors/timelocks.json`.
- Pruebas unitarias en los crates que no tenían: `quantic-script` (hojas, pruebas Merkle,
  sighash campo por campo, gasto híbrido válido y alterado, testigos mal formados, hoja de
  recuperación con y sin válvula, hoja desconocida en consenso y en política),
  `quantic-storage` (contrato de `KvStore` para memoria y RocksDB; RocksDB en el CI),
  `quantic-rpc` (token, 401, errores JSON-RPC, JSON mal formado) y `quantic-cli` (parámetros y
  `@archivo`).
- Benchmark de un bloque lleno (M0-12): 8 MB, 1.067 entradas híbridas, `check_block` +
  `connect_block` con 1, 2, 4 y todos los hilos, con y sin `dual-verify`. Con verificación doble
  y 4 hilos tarda ~132 ms; la estimación era ~140 ms. Resultados en `docs/benchmarks.md`.
- Vectores oficiales (M0-10): ACVP del NIST y Wycheproof de C2SP para ML-DSA-87 (llaves,
  verificación con contexto, 241 casos límite y firma determinista byte a byte), ML-KEM-1024
  (llaves, encapsulación con chequeo de módulo, decapsulación con rechazo implícito) y
  SLH-DSA-SHA2-256s/192s (llaves y verificación). Procedencia y sumas SHA3-384 en
  `spec/vectors/kat/README.md`. Prueba diferencial entre RustCrypto y libcrux (más de 10.000
  casos), corre en el CI con `dual-verify`. Fuzzing: objetivo `mldsa_differential`.
- RPC restante (M0-7): `getblock` (verbosidad 0/1/2), `getrawtransaction` (mempool o, con el
  id del bloque, confirmada; sin índice de transacciones), `getrawmempool` y `gettxout`. Errores
  claros para bloques podados o de los que solo hay encabezado.
- Poda (M0-4): con `prune_mb` > 0 el nodo borra bloques viejos y sus datos para deshacer hasta
  quedar bajo el objetivo (mínimo 11.520 MB), nunca los últimos 1.440 bloques. Se anuncia con
  `NODE_NETWORK_LIMITED` y no se le piden bloques viejos. Un nodo ya podado no arranca como
  archivo. RPC `pruneblockchain`; `getblockchaininfo` da `pruned`, `pruneheight` y
  `size_on_disk`; `getpeerinfo` da los servicios. Guía en `docs/poda.md`.
- Checkpoints (M0-9): mensaje `checkpoint` tipado (≤ 16 firmas de largo fijo, custodios en
  orden), difusión a todos los pares y a los que se conectan después, guardado firmado en la
  base de datos, castigo por firmas inválidas o custodios insuficientes. RPC
  `getcheckpointstatus` y `submitcheckpoint`. Herramienta nueva `quantic-ckp` para custodios, sin
  red: `keygen`, `pubkey`, `message`, `sign` (comprueba su propia firma), `combine` y `verify`.
  Guía en `docs/checkpoints.md`. `quantic-cli rpc` acepta `@archivo` como parámetro.
- Minería fusionada por RPC (M0-8): `getauxblock [dirección]` / `createauxblock` arman el bloque
  con la mempool y devuelven el compromiso exacto para la coinbase de Bitcoin; `submitauxblock`
  (o `getauxblock id auxpow`) valida la AuxPoW y entrega el bloque. Opción `mining_address`
  (comprobada al arrancar). Guía para pools en `docs/mineria-fusionada.md`. La red de 4 nodos en
  Docker mina un bloque por fusión con un pool simulado.
- Bloques compactos obligatorios (M0-3, protocolo 4): `cmpctblock` con ids cortos SipHash-2-4 de
  8 B y llave por bloque y nonce (`QTC-CMPCT-v1`), `getblocktxn` y `blocktxn`. Fuera de IBD, los
  bloques cercanos a la punta se piden compactos y se arman con la mempool; si chocan ids, se
  pide el bloque completo sin castigar al par. Fuzzing: objetivo `compact_block`.
- Mempool (M0-6, issue #17): cadenas sin confirmar (≤ 25 ancestros y 25 descendientes, ≤ 101.000
  vbytes), reemplazo por tarifa completo (full-RBF: ≤ 100 desalojadas, sin entradas sin confirmar
  nuevas, propina total ≥ lo desalojado + 1/vB y propina por vbyte mayor), CPFP con aceptación de
  paquete 1+1 (`submitpackage` y por la red) y plantillas por propina de paquete. Al llenarse sale
  el paquete de menor propina y la mínima dinámica sube; baja a la mitad cada 360 bloques.
- Estimador de tarifas (objetivos 1/3/6/12 bloques, ≥ 85 % de éxito) guardado en
  `fee_estimates.dat` con versión y SHA3-384; RPC `estimatefee`. `getmempoolinfo` da bytes y
  propina mínima.
- Fuzzing: objetivo `decode_fee_estimates`.
- Retransmisión de transacciones: `inv` por wtxid con retraso exponencial (2 s salientes, 5 s
  entrantes), `getdata` → `tx`/`notfound`, nada a pares `relay = false` ni a solo-bloques, topes
  por par (5.000 pendientes, 100 en vuelo, cubeta de 5.000 a 100/s) y huérfanas (100, ≤ 100 KB,
  20 min, desalojo al azar). Una tx inválida por consenso suma 100 puntos; una no estándar, nada.
- Mempool al día con la cadena: un bloque conectado saca sus tx y las que entran en conflicto;
  uno deshecho devuelve las suyas revalidadas. `sendrawtransaction` anuncia la tx y
  `generatetoaddress` mina las de la mempool.
- P2P: máquina de estados del par (`Conectado → VersiónRecibida → Listo`) con plazos de 60 s para
  el apretón de manos, `ping` cada 2 min y corte sin `pong` en 20 min, y detección de autoconexión.
  `version` lleva la altura real, el reloj, `addr_from` y `relay` (protocolo 2).
- P2P: mensajes `getaddr`, `addr`, `notfound` y `sendheaders`; topes por mensaje comprobados antes
  de reservar memoria (`addr` 1.000, `inv`/`getdata` 50.000, `headers` 2.000, localizador 101).
- P2P: puntaje de mal comportamiento y baneos de 24 h guardados en `banlist.dat`; las IP baneadas
  se cortan antes del apretón ML-KEM. Tope de 8 apretones simultáneos y 6 por IP por minuto.
- Fuzzing: objetivos `decode_addr` y `peer_fsm`.
- P2P (M0-5): libreta al estilo de Bitcoin Core (*new*/*tried* con llave secreta, tope por origen,
  *test-before-evict*, `peers.dat`) y gestor de conexiones: 10 salientes completas + 2
  solo-bloques, anclas, conexiones de prueba, máx. 2 por /16, reintentos con espera exponencial,
  117 entrantes (4 por IP) con desalojo, rotación anti-eclipse, `getaddr`/`addr` con límite de tasa.
- `quanticd`: opciones `connect` y `addnode` (configuración y línea de comandos); al recibir
  Ctrl-C o SIGTERM guarda `peers.dat` y `anchors.dat`.
- RPC: `getpeerinfo`, `getconnectioncount`, `addnode`, `setban`, `listbanned`, `clearbanned`.
- Arranque sin pares: `ChainParams::dns_seeds` y `fixed_seeds` (vacías en mainnet y testnet hasta
  que existan los servidores); semillas DNS a los 11 s, todas a la vez y aceptadas solo con DNSSEC
  válido (máx. 256 por semilla); lista fija a los 60 s. Opciones `dnsseed` y `fixedseeds`. Un binario
  de producción de mainnet no arranca sin ≥ 3 semillas DNS o ≥ 6 fijas.
- Cadena (M0-1): índice de bloques con trabajo acumulado, estado (`FAILED`/`FAILED_CHILD`),
  punteros de salto, localizador y persistencia; `activate_best_chain` con `reorg::choose` (máx. 20
  bloques, si no modo seguro persistido; doble trabajo para ramas ocultas) y checkpoints.
  Génesis de regtest; mainnet y testnet sin génesis hasta la ceremonia (SUPUESTO S4).
- `addnode` por nombre que no resuelve al arrancar se reintenta cada 10 s durante 1 h (como Core).
- Red regtest de 4 nodos en Docker (M0-11): anillo con `addnode`, `scripts/regtest-4-nodos.sh` y
  trabajo de CI `integration`. Comprueba sincronización, cifrado del tráfico con `tcpdump`,
  partición con reorg de 5 bloques y partición de 25 > 20 bloques que termina en modo seguro.
- Sincronización (M0-2): encabezados primero con presincronización anti-DoS (`min_chainwork`,
  compromisos salados cada 512), descarga paralela con ventana de 1.024, 16 por par, tope de
  256 MiB en vuelo, plazos adaptativos y corte de pares que traban la ventana; difusión de bloques
  nuevos por `headers`/`inv`. Protocolo 3: `headers` lleva la AuxPoW.
- RPC: `getbestblockhash`, `getblockhash`, `getblockheader`, `getchaintips` y `generatetoaddress`
  (solo regtest).
- `quantic-seeder`: sembrador DNS con rastreador P2P, disponibilidad en ventanas de 2 h a 1 mes y zona
  firmada con DNSSEC (≤ 25 respuestas, ≤ 2 por grupo, TTL 60 s). Dockerfile y servicio de compose.
- Esqueleto del workspace con 13 crates, firma híbrida Schnorr + ML-DSA-87, AuxPoW, ASERT,
  bloque adaptativo, tarifa base quemada, checkpoints 5 de 7, transporte X25519 + ML-KEM-1024.
- `.dockerignore`: el contexto de Docker ya no incluye `target/`.
- `simulacion-red/`: modelos en Python que fijaron los parámetros de la red, con sus figuras,
  resultados, README y dependencias fijadas; CI comprueba que los scripts compilan.

### Cambiado
- **La auditoría externa pasa a ser puerta de la mainnet, no de la testnet** (decisión del
  responsable del 28/12/2026, [ADR 0010](docs/adr/0010-auditoria-puerta-mainnet.md)). Solo
  documentación.
  - **Puerta de la testnet (fase 0):** las pruebas propias y el CI en verde en el commit que se
    lance, la autorrevisión de `docs/auditoria/` al día, `--verificar-lanzamiento` sin pendientes y
    la autorización explícita del responsable.
  - **Criterios de salida de la fase 1** (antes de la mainnet): se suma la primera auditoría externa
    (`crypto`, `script`, `consensus` y `chainstate`) junto a la segunda, ambas sin hallazgos
    críticos abiertos. No se quita ni se ablanda ningún otro criterio.
  - `testnet.md` avisa de que la testnet corre sin auditoría externa y puede reiniciarse si aparece
    un fallo grave, y su política de reinicio incluye ese caso.
  - Cambian `testnet.md`, `despliegue.md`, `ceremonia-genesis.md`, la hoja de ruta de
    `especificacion-repositorio.md`, el README y `l2/espera-tras-reemplazo.md` (un cambio en la
    regla de la doble firma de la L2 va a testnet con revisión propia y autorización, y a mainnet
    con la auditoría externa). La imagen `docs/img/hoja-de-ruta.png` todavía
    muestra la puerta antigua: no tiene fuente en el repositorio, y una nota lo aclara.
  - Esto no autoriza a lanzar la testnet.
- **Cartera: el número de moneda de mainnet pasa de 9733 a 1364478275** (`"QTIC"` en ASCII,
  0x51544943). Otra moneda que ya tiene usuarios pidió el 9733 en SLIP-0044
  (satoshilabs/slips#2142). El registro del número nuevo sigue pendiente (#15).
  - **Aviso:** cambian las direcciones de mainnet derivadas antes con la misma frase. La ruta es
    `m/"QTC-WALLET-v1"/"1364478275"/…`, y una frase da en mainnet otras llaves y otras direcciones.
    No hay red pública, así que nadie pierde fondos.
  - Testnet y regtest siguen con la moneda 1: sus rutas y direcciones no cambian.
  - Cambian `ChainParams::mainnet().bip44_coin_type`, la comprobación de lanzamiento, la prueba
    de parámetros congelados, los vectores `spec/vectors/cartera.json` (regenerados con su
    generador), la ayuda de `quantic-cli address`, `docs/cartera.md`, la tabla de parámetros y el
    ADR-0007. El puerto P2P 9733 (y 19733 y 29733) no cambia.
- **Docs L2: resultado de la frecuencia de reemplazos y diseño de una comisión que sigue a la tasa**
  (solo documentación). En [`docs/l2/espera-tras-reemplazo.md`](docs/l2/espera-tras-reemplazo.md):
  0 de 20 corridas con reemplazo (intervalo de Wilson al 95 %, de 0 a 16,1 %), el criterio acordado
  y la decisión de mantener la regla de los 21 bloques. Se dicen los límites: solo subidas a 7 y
  31, un lote por bloque, la espera tras un reemplazo sin medir, y la explicación como hipótesis.
  Nuevo [`docs/l2/comision.md`](docs/l2/comision.md): tres opciones para que la comisión de la L2
  siga a la tarifa de la cadena base, comparadas con las tarifas de esas 20 corridas, y la
  elegida (B: la mediana de la tasa de los últimos 5 lotes en la cadena, sin contar los de hace 5
  bloques o más). Explica el cálculo, el mínimo y el máximo, y la ventana de tolerancia de 3
  bloques, con la cobertura si las carteras pagan la comisión del momento o el mínimo admitido.
  También qué pasa con lo ya firmado, cómo la comprueban los miembros y las carteras, y cuánto
  cuesta inflarla (unos 5,7 QTIC al día). El límite de gasto de § 13 no cambia.
- **Documentación de la L2: la espera tras un reemplazo y las corridas con tasa alta** (solo
  docs). En `docs/l2/federada.md` § 11, la espera del lote siguiente tras un reemplazo por tarifa
  (21 bloques, unos 42 minutos con bloques de 120 s). En § 13, las dos corridas con tasa alta son
  una sola muestra cada una y no se pueden comparar, porque solo una tuvo un reemplazo. Nuevo
  diseño, sin código, con opciones para acortar esa espera
  ([`docs/l2/espera-tras-reemplazo.md`](docs/l2/espera-tras-reemplazo.md)). En `miembro.rs`, el
  comentario de `gasto_en_ventana` vuelve a su sitio.
- **La L2 arranca sin cargar toda la historia** (`l2-servicio`): el coordinador, los miembros y
  los espejos leen y aplican sus lotes de a uno (`Disco::recorrer_lotes`), en vez de tenerlos
  todos en memoria a la vez. Las comprobaciones son las mismas: un lote dañado, uno que falta o
  dos cambiados de lugar siguen impidiendo arrancar. El coordinador guarda en memoria solo los
  lotes que todavía no son firmes, igual que después de su primera vuelta, y copia el puente solo
  antes del último lote.
- **Documentación de la L2 al día con main** (solo docs). En `architecture.md`, el coordinador,
  los miembros y los espejos. En `audit-scope.md`, las pruebas de la L2 (servicio, miembros,
  espejos), la mutación y la resistencia, como referencia de la segunda ronda. En
  `pruebas-red.md`, una sección de resistencia, con `federada.py` y las dos corridas de 3 h.
- **Prueba `leer_limitado_corta_aunque_no_se_diga_el_largo` sin carrera** (`l2-servicio`): su
  servidor falso contesta un pedido por conexión y la cierra sin decirlo, así que el cliente podía
  guardar la conexión y mandar el pedido siguiente por ella mientras se cerraba («Connection reset
  by peer»; falló así en el macOS de #149). Ahora las dos respuestas del servidor falso llevan
  `Connection: close`. No cambian el cliente, `leer_limitado` ni las comprobaciones.
- **Prueba `enviar_de_punta_a_punta_y_rechazos` de la cartera web:** la salida del nodo ya no se
  descarta. Va a `nodo-salida.log`, y si el nodo no responde en los 60 s de siempre, el fallo dice
  si el proceso terminó, con qué estado y en qué puertos, y muestra esa salida. Con esa salida se
  vio la causa del fallo intermitente («tiempo agotado: el nodo») de `check.sh`: el puerto RPC
  elegido ya lo usaba otro proceso (`Address already in use`). Como en #122, el nodo se vuelve a
  arrancar con otros puertos solo ante ese error (hasta 20 veces); cualquier otro error, o no
  responder en los 60 s de siempre, hace fallar la prueba enseguida con la salida del nodo. El
  tiempo de espera no cambia.
- **Pruebas de red: `Red::reiniciar` espera a que el nodo reiniciado alcance la punta** (`quantic-testkit`).
  Antes volvía en cuanto el anillo estaba conectado. Sin `production` la cadena vive en memoria, así
  que el nodo reiniciado vuelve desde el génesis; `tasa_entre_nodos_distintos` minaba en él antes de
  que terminara de bajarla y, a veces, creaba un bloque rival a la misma altura que la red (un
  empate que nadie resolvía) o veía su cartera sin saldo. Falló así en el macOS de #152. Ahora
  `reiniciar` también espera, con los mismos 60 s, a que todos los nodos tengan la misma punta.
  Ninguna comprobación cambia.
- **Prueba de los espejos sin carreras** (`dos_espejos_verifican_detectan_a_una_fuente_que_miente_y_reconstruyen`):
  falló una vez en macOS (#147) porque el espejo B copió el lote 1 verdadero sin ver que el falso
  de la mentirosa no se aplica: una ronda que pidió el lote a la mentirosa antes de que tuviera el
  falso, o que verificó el falso justo antes del bloque, verificaba el verdadero después del
  bloque. Ahora B copia del servicio a través de una puerta honrada que no da el lote 1 hasta que
  B ha visto que el falso no se aplica. El espejo C espera al fallo propio que dice «mi disco», y
  no al siguiente que cuente (podía ser otro «mi nodo falló»). Solo cambia la sincronización: las
  comprobaciones son las mismas y los tiempos de espera también.
- **L2: el caso de una propuesta guardada que queda bloqueada, anotado** (`docs/l2/federada.md`,
  § 11). Si la tasa mínima sube por encima de la suya, o si la propuesta deja de valer, y ya la
  firmaron 5 miembros o más, no quedan 11 que puedan firmar otro lote con ese número. La sección
  describe tres salidas seguras, con sus riesgos, para decidirlas antes de llevar la L2 a
  testnet. Solo documentación: no se programa nada.
- **Nodo: tope de 64 MiB para las memtables de RocksDB**, sumando todas las familias de columnas
  (`set_db_write_buffer_size`). Antes, cada una de las 11 familias podía guardar 64 MiB por búfer.
  El tope limita los búferes de escritura, no el RSS total. No cambian ni el WAL ni el formato en
  disco. Medido con 3 repeticiones por ritmo, en orden al azar: las memtables pasan de 71–87 a
  55 MiB de pico, con la misma velocidad; 128 MiB no mejora más que la variación. Nueva opción
  `estadisticas_almacen_s`, que anota la memoria de RocksDB (`KvStore::memoria`). En Linux con
  glibc, `MALLOC_ARENA_MAX=2` baja el RSS pico un 24 % al ritmo rápido; queda documentado como
  opción para operadores (`docs/despliegue.md` § 6). Una prueba mata con SIGKILL un proceso que
  escribe y comprueba que no se pierde ninguna escritura confirmada.
- **Servicio de la L2: la carpeta de datos se bloquea.** Una segunda instancia sobre la misma
  carpeta no arranca (bloqueo exclusivo del sistema sobre `datos/.bloqueo`, que se suelta al terminar
  el proceso). Antes, dos instancias podían escribir a la vez los mismos archivos.
- **Documentación al día con el código** (solo docs). `especificacion-repositorio.md`: 13
  objetivos de fuzzing (decía 5), full-RBF y CPFP ya implementados (#17, decía pendiente), y el
  árbol y los trabajos de CI de hoy. `architecture.md`: los servicios fuera del nodo y la L2.
  `threat-model.md`: defensas que ya estaban en main (cuerpo de bloque que no envenena su id,
  baneo de pares, topes de la mempool, acceso al RPC, servicios web, riesgo de la federación).
  `docs/l2/federada.md` y el README de `l2-federada` enlazan el servicio. `rpc.md`:
  `submitpackage`.
- **Servicio de la L2: `POST /tx` ya no vuelve a aplicar todas las pendientes ni reescribe su
  archivo en cada petición.** El estado del último lote con las pendientes aplicadas se guarda en
  memoria y se recalcula desde cero al arrancar, al armar un lote y cuando cambia la punta de la
  cadena (también en una reorganización). Cada transacción nueva se añade a un registro
  (`pendientes.reg`, con marca, largo y suma por entrada) y se sincroniza antes de responder
  «aceptada». Un final que no forma una entrada sana se copia a un archivo aparte (sincronizado, sin
  pisar copias; si no se puede, no arranca) y se descarta; un daño en medio detiene el arranque con
  un error claro. No cambian las reglas de `quantic-l2-federada`, los topes ni las comprobaciones de
  firma, nonce y saldo.
- **ADR 0009 aceptado** (minería de testnet al principio), por decisión del dueño. Aceptarlo **no
  autoriza a lanzar testnet ni a levantar ninguna red:** el génesis sigue en pausa. No cambia el
  código.
- **`fuzz.yml` corre también `decode_l2`.** Los decodificadores de la L2 entran en el fuzzing de
  cada noche, 30 min, como los demás objetivos.
- **Explorador: mejoras futuras anotadas** en `docs/explorador.md`. Son el índice de extensiones, la
  paginación en el RPC y lo quemado por bloque; ninguna se hace ahora, y el explorador sigue sin
  abrirse a mainnet. Además, el comentario de `quantic-crypto/src/schnorr.rs` decía KMAC256: ahora
  dice SLIP-0021 y SLIP-0027. Solo cambia el comentario.
- **Mínimos de semillas por red** ([ADR 0008](docs/adr/0008-minimos-semillas-testnet.md)).
  Mainnet sigue igual: ≥ 3 semillas DNS, ≥ 6 direcciones fijas y ≥ 4 ASN. Testnet: ≥ 1, ≥ 3 y
  ≥ 2. Los aplican `scripts/semillas-a-rust.py` (`MINIMOS`) y `quanticd
  --verificar-lanzamiento` / el arranque de producción (`lanzamiento::minimos_semillas`, un
  `match` sin comodín). Una red desconocida es un error, nunca un caso con mínimos bajos.
  Pruebas: mainnet con 2 DNS, 5 fijas o 3 ASN falla; testnet con 1 + 3 + 2 pasa y con 2 fijas
  falla; regtest, `Mainnet` o `signet` fallan en el script. No toca el consenso.
- **`listar-utxo` termina con una línea de total** (`total: … QTIC en N monedas; gastable
  ahora: … QTIC`) y ya no deja espacios al final de las monedas sin notas. El formato vive en
  `cartera::listar_monedas` y tiene prueba de la salida exacta; el script de regtest comprueba
  el cambio de un envío y el total. Pruebas de punta a punta nuevas: envío con 3 entradas y
  cambio (a la siguiente dirección de cambio en el envío siguiente) y envío sin cambio, con el
  sobrante en la tarifa.
- **README:** estado de cada red (regtest disponible; testnet y mainnet no lanzadas, con lo que
  falta), requisitos, compilación, cómo ejecutar un nodo por red con comandos copiables,
  configuración (opciones, carpetas, puertos y cookie por red), cartera y CLI, Docker, minería
  fusionada, custodios y despliegue. Aclara que sin `production` la cadena vive en memoria.
- **Carpeta de datos, puertos y cookie separados por red.** Antes las tres redes usaban
  `~/.quantic` y los puertos de mainnet aunque se pasara `--network testnet`. Ahora:
  - mainnet usa `<datadir>/`, testnet `<datadir>/testnet/` y regtest `<datadir>/regtest/`
    (cadena, `peers.dat`, `banlist.dat`, `anchors.dat`, `.cookie` y `fee_estimates.dat`);
  - `listen` y `rpc_listen` son opcionales: si faltan, P2P es el puerto de la red y RPC
    `127.0.0.1:<P2P + 1>` (9734 / 19734 / 29734, nuevo campo `ChainParams::rpc_port`);
  - un puerto de otra red en el TOML, o P2P y RPC en el mismo puerto, impide arrancar;
  - `quantic-cli --network <red>` fija la URL del RPC, lee la cookie de `<datadir>/<red>/` si
    no hay `--token` y da el HRP de `address`. `--rpc`, `--token` y `--hrp` explícitos siguen
    valiendo; un `--hrp` de otra red falla.

  Una base de regtest guardada en `~/.quantic/chain` por una versión anterior queda en la
  carpeta de mainnet: muévala a `~/.quantic/regtest/` o bórrela.
- **Cartera: derivación SLIP-0021 + SLIP-0027 (reemplaza el KMAC256 propio de #64; ADR 0007).**
  - Ruta `m/"QTC-WALLET-v1"/moneda/cuenta/"qt-v1"/<esquema>/cambio/índice/<insumo>`, con
    SLIP-0021 sin variantes (HMAC-SHA512) y los esquemas de SLIP-0027: `"ML-DSA-87"` (`"seed"`)
    y `"SLH-DSA-SHA2-256s"` (`"SK.seed"`, `"SK.prf"`, `"PK.seed"`, en vez de una semilla de
    96 B). Schnorr usa la extensión `"BIP-340"/…/"sk"/intento`, con reintento si el candidato
    es 0 o ≥ n.
  - Frase de 24 palabras, ML-DSA-87 y SLH-DSA-SHA2-256s sin cambios. Moneda: 9733 en mainnet
    y 1 en las redes de prueba.
  - `Bip44Path` pasa a `WalletPath`; `quantic-cli address` imprime la ruta en stderr.
  - Etiquetas: sale la derivación KMAC256 de la cartera con sus tres etiquetas y entra
    `QTC-WALLET-v1` (etiqueta de aplicación SLIP-0021).
  - Vectores: `spec/vectors/cartera.json`, regenerado por `cartera.py`, que ahora solo usa
    `hmac` y `hashlib`. Además, los oficiales de SLIP-0027 en `spec/vectors/externos/`: se
    reproducen sus 346 valores de entrada y los hashes de llave pública de ML-DSA-87 y SLH-DSA.
  - **Cambian otra vez todas las direcciones derivadas de una frase.** No hay génesis ni fondos.
    No es consenso.
- **Cartera: ruta estilo BIP-44, todo endurecido (`docs/cartera.md`).** Las llaves salen de
  `m/44'/moneda'/cuenta'/cambio'/índice'`: un paso KMAC256 por nivel, sin BIP-32 ni secp256k1, y
  sin derivación pública ni xpub.
  - Moneda: 9733 (QTIC) en mainnet, pendiente del registro en SLIP-0044 (#15); 1 en testnet y
    regtest (`ChainParams::bip44_coin_type`).
  - Etiquetas nuevas, registradas: `QTC-WALLET-MASTER-v1`, `QTC-WALLET-CKD-v1` y
    `QTC-WALLET-KEY-v1`. Reemplazan a `Quantic wallet v1`, que era la última fuera del formato.
  - `Wallet::keys` recibe un `Bip44Path`. `quantic-cli address` suma `--account` y toma la
    moneda de la red del `--hrp`; un `hrp` desconocido ahora es un error.
  - **Cambian todas las direcciones derivadas de una frase.** Todavía no hay génesis, así que no
    hay fondos afectados. No es consenso.
  - Vectores en `spec/vectors/cartera.json`, con un generador Python independiente (Keccak y
    KMAC256 propios, comprobados contra la muestra del NIST).
- **Decisiones de lanzamiento registradas (sin génesis).**
  - Testnet usa **testnet4** de Bitcoin para la minería fusionada.
  - `min_chainwork` queda en 0 hasta el génesis y después se fija en cada versión.
  - Las semillas quedan vacías, con un TODO, hasta tener los nodos del plan de infraestructura.
  - La rotación de custodios sin hard fork pasa a estudio como QIP (#61).

  Solo cambian comentarios de `params.rs`, `docs/testnet.md` y `docs/ceremonia-genesis.md`;
  ningún valor cambia.
- **Reintento de enlaces manuales con espera exponencial (#55).** `connect` y `addnode` ya no
  esperan siempre 60 s: reintentan a los 5 s y duplican la espera hasta 60 s
  (`Timing::manual_retry_min` / `manual_retry`). Solo vuelve a 5 s un enlace que estuvo listo al
  menos 60 s, así que un par que nos acepta y corta no recibe más intentos que antes. Una prueba
  nueva confirma que `127.0.0.1` por gossip solo entra en la libreta de regtest.
- **Etiquetas de dominio en un solo formato, `QTC-<NOMBRE>-v1`** (hard fork, antes del génesis).
  - Las 17 `Quantic/*` cambian: `Quantic/txid` → `QTC-TXID-v1`, `Quantic/sighash` →
    `QTC-SIGHASH-v1`, `Quantic/hybrid-v1` → `QTC-HYB-MSG-v1`, `Quantic/checkpoint` →
    `QTC-CKP-MSG-v1`, etc.
  - `QTC-P2P-rekey` → `QTC-P2P-REKEY-v1`.
  - `QNTCBLK:` (AuxPoW) no cambia.
  - Las 26 quedan en `quantic_crypto::hash::tags::ALL`; la tabla completa está en
    `docs/consensus-rules.md`.
  - Nueva prueba `tests/etiquetas.rs`: falla si el código usa una etiqueta fuera del registro o
    con otro formato, si se repite una, o si falta una fila en la tabla.
  - Vectores regenerados: `hashes`, `commit_reveal`, `leaf_versions`, `policy_leaf`,
    `tx_extensions` y `sighash_ext`.
  - Nuevos generadores Python independientes para `hashes`, `commit_reveal` y `leaf_versions`.
    Con las etiquetas viejas (`--etiquetas-viejas`) reproducen exactamente los archivos
    anteriores.
- `spec/vectors/leaf_versions.json`: los 5 casos de la versión `0x03` con datos que no forman
  una hoja de política pasan de "válida en consenso" a `BadWitness`. Es el efecto de asignar
  la versión.
- Parámetros S1–S13 fijados antes del génesis (S4 sigue abierto hasta la ceremonia): vida media de
  ASERT 12 h (antes 2 días), espera del commit 21 bloques (antes 12), hoja de recuperación
  SLH-DSA-SHA2-256s (antes 192s), objetivo de la tarifa base = límite duro vigente / 2 en bytes del
  bloque (`fees::base_fee_target`). Emisión, `MAX_MONEY`, adelanto del reloj y umbrales de la cartera sin
  cambios de valor.
- Ticker QTIC (antes QTC, que ya usa Quantus Network en SLIP-0044). Direcciones `qt1…` / `tqt1…` /
  `rqt1…` (antes `qtc1…`) y bytes mágicos P2P `QTI\x01`–`\x03`. Las etiquetas criptográficas
  `QTC-*-v1` no cambian.

### Corregido
- **Prueba P2P inestable: `connect_reintenta_a_los_5_s_si_el_par_aun_no_escucha`** (solo pruebas,
  `crates/quantic-testkit/tests/p2p_red.rs`). Reservaba un puerto efímero y lo soltaba para que B
  escuchara ahí más tarde. Mientras tanto, otro proceso podía tomarlo, y el primer intento de A
  conectaba con él (falló así una vez en el CI de un PR de Dependabot). Ahora B toma su puerto
  desde el principio, con un socket enlazado que todavía no escucha: las conexiones se rechazan
  y nadie más puede usarlo. Luego empieza a escuchar en ese mismo socket. Sin cambios en el código
  del nodo. Repetida 50 veces sola y 10 veces con el resto del archivo: sin fallos.
- **Scripts de medición: los mismos puertos que el arnés de resistencia** (`medicion/`, solo
  pruebas). `piloto.py`, `l1l2.py` y `memoria_nodo.py` seguían tomando puertos efímeros, que el
  sistema podía dar a otro proceso entre elegirlos y arrancar. Ahora toman los puertos de
  `medicion/puertos.py`, un módulo común con `resistencia/`: fuera del rango efímero, sin
  repetir y libres. Además comprueban que quien responde es el proceso arrancado (quanticd,
  bitcoind o el servicio de la L2), y si no, paran ese proceso y la corrida. No cambian qué se
  mide, las cargas, los parámetros ni el formato de los resultados. El CI corre estas pruebas y
  las de `resistencia/pruebas` en el job `vectors`.
- **Arnés de resistencia: puertos sin choques y ningún proceso que falte sin que se note**
  (`resistencia/`, solo pruebas). Antes cada proceso tomaba un puerto efímero que el sistema podía
  volver a dar a otro, también dentro de la misma corrida. Un nodo podía no arrancar en 60
  intentos, y un miembro que no pudo abrir su puerto se daba por arrancado porque otro proceso
  contestaba en él (una corrida siguió con 14 de 15 miembros). Ahora los puertos salen de fuera
  del rango efímero, sin repetir y libres al elegirlos. Si en el primer arranque uno está ocupado,
  se elige otro y se cambia en las configuraciones; los reinicios conservan el suyo. Antes del
  tráfico, cada proceso tiene que seguir vivo, escuchar él mismo en sus puertos y responder. Con
  pruebas propias en `resistencia/pruebas` (un puerto ocupado a propósito, un miembro que no
  arranca, uno caído y uno cuyo puerto contesta otro proceso).
- **Un `getblocktxn` sin respuesta dejaba a un nodo esperando un bloque hasta 3 minutos**
  (`quantic-node`, sincronización). Un nodo que había servido un bloque compacto no respondía
  al `getblocktxn` de ese bloque si su punta había avanzado más de 10 bloques mientras tanto, o
  si ya no tenía el bloque. El que lo pidió esperaba todo el plazo del vuelo y después cortaba al
  par. Ahora:
  - de un bloque que ya no es reciente se responde con el bloque completo, como Bitcoin Core
    (los índices se siguen comprobando antes);
  - de uno que no se tiene o no se puede leer, con `notfound`;
  - el compacto a medias se borra al llegar el bloque completo de ese par o su `notfound`. Antes
    quedaba en memoria hasta que el par se desconectaba, y mientras tanto se ignoraba el
    compacto del mismo bloque que mandara otro par.

  No cambian el consenso, las firmas ni el formato de los mensajes.
- **Tras un `notfound` de un bloque, se le volvía a pedir enseguida al mismo par**
  (`quantic-node`, sincronización). El par quedaba con cupo libre y, como los pares se recorren
  de menos a más ocupado, el mismo bloque le volvía a tocar en la misma vuelta, sin espera ni
  tope. Ahora, después de un `notfound`, ese par no recibe ese bloque durante un plazo de 2 s, que
  se dobla con cada `notfound` suyo del mismo bloque hasta un tope de 60 s. Si otro par lo tiene,
  lo recibe en la misma vuelta. El par no recibe ningún castigo, porque un par honesto puede no
  tener todavía el bloque o haberlo borrado. Lo anotado de cada par cabe en la ventana de
  descarga, y un `notfound` con el plazo vigente no se olvida nunca: con el registro lleno, a ese
  par no se le piden bloques nuevos hasta que haya sitio. Se olvida cuando el bloque ya está, o si
  su plazo venció hace más de 10 minutos sin que se volviera a pedir. No cambian el consenso, las
  firmas ni el formato de los mensajes.
- **L2, `firmados.reg` con suma de comprobación por línea** (solo regtest). Antes, un dígito
  cambiado en el número de lote de una línea pasaba por bueno: ese lote quedaba sin anotar y el
  miembro podía firmarlo otra vez con otra transacción. Ahora cada línea es `n hash suma`, con una
  suma encadenada que cubre el número. Una línea completa que no cuadra impide arrancar, también
  si es la última. Una última línea sin terminar solo se descarta si puede ser una escritura
  cortada. Las líneas del formato anterior impiden arrancar hasta convertirlas con
  `quantic-l2-miembro --migrar-firmados`, que guarda el original.
- **Servicio L2: `pendientes.reg` se puede deshacer también en Windows** (`l2-servicio/src/disco.rs`).
  Se abría con `append`, que en Windows quita el permiso que `set_len` necesita. Una entrada
  escrita a medias no se podía cortar, y no se aceptaban transacciones hasta el lote siguiente.
  Ahora se abre para escribir y cada entrada va al final. La sincronización antes de responder
  «aceptada» no cambia, y una prueba que corre también en Windows lo comprueba.
- **El fuzzing de `fee_estimates.dat` no pasaba de la suma de control**
  (`fuzz/fuzz_targets/decode_fee_estimates.rs`). El archivo exige el tamaño exacto y una suma
  SHA3-384 antes de mirar nada más, así que en 87 millones de ejecuciones el objetivo no salió
  de 45 aristas ni añadió una sola entrada al corpus. Ahora cada entrada se prueba también con
  el tamaño y la suma correctos y tras el encabezado válido, y llega a las cubetas y las
  cuentas. Las comprobaciones de antes siguen: la entrada tal cual se prueba igual.
- **El servicio de la L2 ya no guarda en memoria todos los lotes publicados** (`docs/l2/servicio.md`,
  punto 5). Antes los guardaba todos y, cada 10 s, preguntaba al nodo por cada uno: la memoria y
  el trabajo crecían con toda la historia. En la prueba de resistencia de 3 h, la mediana de su
  memoria pasó de 52 a 87 MiB en 68 minutos sin reinicios, y al final eran 368 consultas por
  vuelta. Ahora olvida los que tienen más de `MAX_REORG`
  confirmaciones, que ninguna reorganización puede deshacer; siguen en disco y en `GET /lote/<n>`.
  `GET /estado` dice cuántos vigila (`lotes_en_vuelo`).
- **Un bloque propio se anuncia enseguida.** Un bloque minado por RPC (`generatetoaddress`,
  `submitauxblock`) esperaba la vuelta siguiente del bucle de sincronización, casi siempre su
  `tick` de 250 ms, para anunciarse. Ahora el bucle se despierta cuando el RPC publica la punta
  nueva, después de validar y guardar el bloque, y lo anuncia una sola vez por par, como antes. El
  `tick` queda de respaldo. No cambian el consenso, el formato de los mensajes ni los límites por
  par. La prueba `anuncio_bloque_propio` pone el `tick` en una hora: con el código anterior el
  bloque no llegaba en 30 s, y ahora llega en unos 2 s. Lo encontró la medición de #129.
- **P2P: `TCP_NODELAY` y una sola escritura por trama.** Las conexiones entrantes y salientes
  activan `TCP_NODELAY`, y cada trama cifrada sale en una sola escritura: el largo cifrado y el
  cuerpo, los mismos bytes en el mismo orden y con los mismos nonces. Antes salía en dos, y la
  segunda podía esperar unos 40 ms al ACK de la primera (Nagle con ACK diferido). No cambian el
  formato, el cifrado, los nonces ni los límites. Una prueba compara los bytes con los de siempre
  y falla con las dos escrituras de antes. Lo encontró la medición de #129.
- **Textos desactualizados (solo documentación).** `parametros-lanzamiento.md` pedía para testnet 3
  semillas DNS y 6 fijas; el código exige 1 y 3 (ADR 0008). El generador (`tabla-parametros`) ahora
  lee los mínimos de `lanzamiento::minimos_semillas` en vez de tenerlos escritos, y la tabla se
  regeneró. La figura de capas y el README de `quantic-wallet` decían que la cartera deriva con
  KMAC256; usa SLIP-0021 + SLIP-0027 desde #66, y KMAC256 queda solo en el transporte P2P (también
  corregido en `especificacion-repositorio.md`). La figura decía 13 crates; el workspace tiene 20, y
  ahora la figura nombra los que van fuera del nodo y tiene su fuente en
  `docs/img/capas-workspace.html`. Los ADR 0007 y 0008 pasan a aceptados, porque su decisión está en
  main (#66, #91). El 0009 se aceptó después, por decisión del dueño (ver «Cambiado»).
- **El mismo choque de puertos en `cartera_regtest.rs` y `generate_sobre_4mb.rs`.** El listener de
  `generate_sobre_4mb` escucha en un puerto que elige el sistema, y su nodo arranca con
  `Nodo::arrancar_libre`, que reintenta también el P2P. `cartera_regtest` usa el `puerto_libre` del
  arnés, sin un contador propio que pudiera repetir puertos, y vuelve a arrancar el nodo con otros
  puertos solo si dice que el suyo estaba en uso. `indices_con_poda_no_arranca` hace lo mismo, porque
  desde #119 el puerto RPC se abre antes de la comprobación de los índices. Lo que comprueban las
  pruebas no cambia.
- **`quanticd` ya no sigue encendido sin RPC** si no puede abrir su puerto RPC (#119). Ahora abre el
  puerto RPC antes de tocar la carpeta de datos y, si no puede, termina con código 1 y el mensaje
  `no se pudo abrir el puerto RPC <dirección>: <motivo>`, igual que con el puerto P2P. Como no llegó
  a abrir la base de datos, no queda nada a medias. Un fallo del servidor RPC después del arranque
  se sigue anotando como antes.
- **Choque de puertos en el arnés de red** (`quantic-testkit/src/red.rs`). El trabajo `pruebas-red`
  podía fallar con `AddrInUse` sin que hubiera ningún fallo en el código probado. Ahora los
  sockets del propio arnés (los puentes entre nodos) escuchan en un puerto que elige el sistema,
  sin hueco entre elegirlo y usarlo. Los puertos de los nodos no se pueden reservar desde fuera del
  proceso: si un nodo dice que su puerto P2P o RPC ya está en uso, el arnés vuelve a arrancarlo con
  otro puerto, hasta 20 veces. Ante cualquier otro error, la prueba sigue fallando como antes y
  ahora muestra lo que escribió el nodo. Lo mismo para el exportador de métricas que arranca
  `reorg_red.rs`. Lo que comprueban las pruebas no cambia. Pruebas nuevas en
  `crates/quantic-node/tests/arnes_puertos.rs`.
- **Paquete de auditoría sin SBOM:** si faltaba `cargo cyclonedx`, el script armaba el paquete completo
  sin SBOM y solo lo decía en el manifiesto. Ahora se niega antes de empezar, salvo con `--sin-sbom`. La
  comprobación rápida (`--sin-pruebas`, la del CI) avisa y sigue.
- **Prueba de carga:** espera hasta 5 s a que el nodo quite de su cuenta al atacante que ya cortó, en
  vez de mirar una sola vez (#109). Exige lo mismo: que quede solo con sus 2 pares.
- **Falta el registro de deshacer de un bloque** (#107): con la base dañada, `undo_block` seguía como
  si el bloque no hubiera gastado ninguna moneda y dejaba mal el UTXO sin avisar. Ahora da error y no
  escribe nada; igual al reconstruir `txindex` y `addrindex` y al reescanear la cartera vigilada.
- **`generatetoaddress` (solo regtest) ya no da éxito con un bloque rechazado** (#103). Con el límite
  por encima de 4 MB podía armar un bloque que cobraba el subsidio sin restar la penalización por
  tamaño. Ahora llena solo hasta la zona sin penalización, como `getauxblock`, y devuelve un error si
  el nodo no acepta como punta el bloque que minó.
- **Un bloque con hora futura ya no hace que se banee a quien lo manda.** Es un error propio
  (`TimeTooNew`): no castiga al par, no marca el bloque y se vuelve a pedir a los 30 s. Antes,
  un nodo con el reloj atrasado más de 10 min baneaba a sus pares y quedaba aislado. La hora no
  posterior a la MTP sigue siendo inválida y castigada.
- **`getblockchaininfo`: `headers` es la altura del mejor encabezado válido**, no la cantidad
  de encabezados del índice (daba la altura + 1 contando el génesis, y además contaba las ramas
  laterales). Ahora es igual a `blocks` cuando el nodo está sincronizado.
- **Seguridad: doble gasto de una salida gastada en su mismo bloque.** `ChainState::apply_block`
  borraba las monedas gastadas y después escribía en el UTXO **todas** las salidas del bloque.
  Una salida creada y gastada en el mismo bloque quedaba viva y se podía gastar otra vez en un
  bloque posterior; `gettxout` la daba por no gastada y la mempool aceptaba ese doble gasto.
  `undo_block`, al deshacer el bloque, devolvía esa moneda. Error presente desde d714048. Ahora
  esas salidas no entran al UTXO ni a los datos de deshacer, y `undo_block` ignora las monedas
  creadas por el propio bloque. Pruebas: `quantic-testkit/tests/utxo_mismo_bloque.rs` y la
  propiedad `quantic-chainstate/tests/utxo_propiedad.rs` (UTXO tras conectar y desconectar
  bloques al azar = UTXO recalculado desde cero).
- `scripts/regtest-4-nodos.sh`: el anillo espera cada enlace `addnode` (n1→n2→n3→n4→n1), no
  solo 2 conexiones por nodo; con dos conexiones en la misma dirección, el anillo podía quedar
  incompleto y el trabajo `integration` fallaba de forma intermitente.
- La mempool trataba una hoja de versión desconocida (rechazo de política) como firma
  inválida, y castigaba al par que la retransmitía. Ahora es `NonStandard`, sin castigo.
- Sincronización: un nodo en descarga inicial podía quedarse parado para siempre en una red sin
  bloques nuevos. Pasaba cuando su primer par de encabezados estaba atrasado y el que tenía la
  cadena se conectaba mientras lo esperaba. Ahora el turno pasa a otro par cuando el actual da
  todo lo que tiene, no contesta en 20 s (sin castigo) o se desconecta. Los anuncios se deciden
  por par y no a partir de la primera punta vista, que antes no se anunciaba nunca. Corrige
  código de #25 y #29.
- CPFP por la red: si el hijo llegaba antes que su padre de propina baja, quedaba huérfano y el
  paquete no se probaba nunca. Ahora el hijo se vuelve a probar cuando llega el padre.
- Mempool: aceptaba tx con entradas repetidas (contaba el valor dos veces) y tx que gastan una
  coinbase inmadura. Las dos podían llegar a la plantilla y hacer minar un bloque inválido. Ahora
  aplica `check_tx_basic` y la madurez de consenso, y tras una reorganización saca lo que dejó de
  valer.
- RPC: la tarifa base de `getblockchaininfo` y `sendrawtransaction` era siempre la mínima (nunca
  se actualizaba); ahora es la del próximo bloque. Las plantillas descartan las tx que ya no la
  pagan.
- Commit-reveal (issue #18): gana el commit **más antiguo** de cada hoja, no cualquiera con 21
  bloques. Un commit es ahora una salida de valor 0 con clave `H("Quantic/commit-key" ‖ hoja)` y
  `C` (48 B extra solo en esas salidas). Cada commit se consume al usarse, hay hasta 8 pendientes
  por clave y todo se deshace en una reorganización. Sigue latente:
  `ChainParams::emergency_from_height` es `None` en todas las redes.
- Tarifa base (issue #19): se ajustaba con los **vbytes** del bloque contra un objetivo en
  **bytes**. Un bloque lleno de 4 MB tiene ~1,07 M vbytes, nunca llegaba al objetivo de 2 MB y la
  base quedaba en el mínimo (spam a ~2 QTIC cada 100 bloques). Ahora se mide en bytes.
- Tarifa base: con bloques bajo el objetivo baja al menos 1 por bloque. Antes, por truncamiento,
  quedaba pegada en 8 tras un ataque y nunca volvía al mínimo.
- Cartera: la llave pública SLH-DSA se deriva una vez por dirección; antes se regeneraba en cada
  firma.
- `quanticd` expande `~` en `datadir`; antes creaba una carpeta llamada `~` en el directorio actual.
- `quanticd` escribe el token RPC en `<datadir>/.cookie` (0600 en Unix); antes no lo guardaba
  y no había forma de autenticarse en el RPC.
- `quantic-cli` dice que el token fue rechazado en vez de "error decoding response body".
- Imagen Docker: la carpeta de datos pertenece al usuario `quantic`; los nodos fallaban al abrir RocksDB.
- Fuzzing nocturno: corre con `cargo +nightly`; con el toolchain fijado en 1.97 nunca compilaba.
- Publicación: `scripts/*.sh` son ejecutables y las sumas SHA3-384 van en un archivo por objetivo,
  en formato de `sha3sum -c`.
- Pruebas con nodos reales (`retransmision`, `sincronizacion`, `checkpoints`): topología fija.
  En regtest la libreta acepta 127.0.0.1, así que un nodo sin `connect` aprendía por gossip las
  direcciones de los demás y abría salientes propias (en `tx_cruza_tres_nodos…`, C terminaba
  con un enlace de más hacia B). Ahora ningún nodo de prueba anuncia su dirección, y cada prueba
  espera a que estén listos exactamente los enlaces que describe antes de minar. Además, el
  registro de los nodos se guarda en memoria y se imprime solo si la prueba falla. Fallas
  intermitentes en CI vistas en #37. Ninguna comprobación ni plazo se relajó.

### Seguridad
- **`quantic-cli firmar` se niega a firmar un QPSBT de versión distinta de 1 o con
  extensiones.** No las muestra antes de firmar, y con el compromiso L2 ya estándar un nodo
  vigilante podría colar uno. Prueba `version_2_o_extensiones_no_se_firman`.
- **Protecciones de uso de la cartera en `quantic-cli`.** `new-wallet` solo muestra la frase en
  una terminal (con la salida redirigida se niega), borra la pantalla y pide 3 palabras al azar
  sin eco; `--archivo` la escribe en un archivo nuevo 0600. `address` avisa si la dirección ya
  recibió fondos (`--listar N`, `--sin-nodo`). `--token` y `QUANTIC_RPC_TOKEN` se quitan: el
  token sale de la cookie, de `--token-archivo` (0600) o de `--pedir-token` (sin eco), y se
  borra de la memoria. Un `--rpc` que no es de esta máquina se rechaza salvo con
  `--rpc-remoto-sin-cifrar`, que avisa que va sin cifrar; `https://` se rechaza siempre (el
  cliente no tiene TLS).
- **Las llaves ML-DSA-87 y SLH-DSA se borran de la memoria al soltarlas** (opción `zeroize` de
  `ml-dsa` y `slh-dsa`; antes solo se borraban la llave Schnorr, la semilla y los nodos
  SLIP-0021). También la frase parseada (`zeroize` de `bip39`), las copias normalizadas (NFKD)
  de la frase y de la contraseña, que `bip39` dejaba en un `String` sin borrar, y la frase que
  devuelve `Wallet::generate`, ahora en `Zeroizing`. Pruebas en tiempo de compilación: si una
  biblioteca pierde la opción o un tipo con secretos deja de borrarse, no compila.
- **La frase de la cartera ya no se lee del entorno por defecto.** `quantic-cli` (`address`,
  `saldo`, `listar-utxo`, `historial`, `enviar`) la pide **sin eco** en la terminal, o la lee
  con `--frase-archivo` de un archivo del usuario con permisos 0600 (o 0400), y se niega con
  otros permisos, con un enlace simbólico o con un archivo de otro usuario (solo Unix).
  `QUANTIC_MNEMONIC` solo se usa con `--frase-del-entorno-para-pruebas`, con un aviso; definida
  sin el flag, se ignora con otro aviso. Nueva contraseña BIP-39 opcional (`--contrasena` sin
  eco o `--contrasena-archivo`). `scripts/regtest-4-nodos.sh` ya no pasa la frase con
  `docker exec -e` (que la dejaba en los argumentos de `docker`, visibles con `ps`): la escribe
  por la entrada estándar en un archivo 0600 del contenedor.
- **Un binario de producción no arranca testnet ni mainnet si falta algo para lanzarlas**, y
  dice qué. Reemplaza `check_bootstrap`, que solo miraba mainnet y aceptaba 3 semillas DNS **o**
  6 fijas: ahora se exigen las dos, más génesis y custodios. Sin `production`, testnet sigue
  arrancando sin cadena para desarrollo; mainnet ya exigía `production`.
- **Marca de red en la base de datos.** `Chain::open` guarda los bytes mágicos de la red
  (`META_NETWORK`) y no abre una base marcada con otra (`ChainError::WrongNetwork`). Vale también
  sin génesis: antes una base de testnet abierta como mainnet antes de la ceremonia no se
  notaba. Una base sin marca (de versiones anteriores) se marca al abrirla si su génesis coincide.
- **RPC fuera de localhost solo con permiso explícito.** Antes solo lo decía un comentario: un
  `rpc_listen` que no sea de loopback ya no arranca salvo con `rpc_allow_remote = true`, y
  entonces avisa en el registro. El caso por defecto (127.0.0.1) no cambia.
- `serde_json` 1.0.154 → 1.0.157: RUSTSEC-2026-0649 (validación omitida en `RawValue`),
  RUSTSEC-2026-0650 (un `Value` de entrada no confiable puede desbordar la pila; afecta al RPC,
  que parsea JSON de afuera) y RUSTSEC-2026-0659. `serde` 1.0.229 (retirada de crates.io) →
  1.0.230.
- `ruint` >= 1.20 por RUSTSEC-2026-0220.
- CI: `cargo deny` diario sobre `main` (`deny-diario.yml`); si falla abre un issue `seguridad`.
- Sincronización: el detector de atascos cortaba a la **única fuente útil** si había otro par
  conectado, aunque ese par no tuviera el bloque que faltaba. La descarga se frenaba hasta la
  reconexión (60 s para `addnode`, 10 min o más para salientes). Ahora solo se corta al lento
  si otro par con cupo tiene ese bloque en su cadena conocida. Prueba de regresión
  `no_se_corta_a_la_unica_fuente_util_aunque_la_ventana_este_llena`.
- `ecdsa` 0.17.0 (retirada de crates.io el 2026-12-09) → 0.17.1: conversión errónea del
  prehash en P-521 al firmar, verificar y recuperar llaves (RustCrypto/signatures#1451). Entra
  por `k256` (Schnorr sobre secp256k1); Quantic no usa P-521, pero `cargo deny` rechaza la
  versión retirada.
