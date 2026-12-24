# Alcance de la auditoría externa

Este documento fija qué se audita, contra qué amenazas y con qué material de prueba. Es la
entrada para el equipo auditor; las reglas normativas siguen en
[`consensus-rules.md`](consensus-rules.md) y el modelo de amenazas general en
[`threat-model.md`](threat-model.md).

`scripts/verificar-alcance-auditoria.py` comprueba en el CI que este documento coincide con el
código: archivos y pruebas citados, vectores, fuzzers, número de etiquetas y `forbid(unsafe_code)`.
El equipo auditor puede empezar por la guía, [`auditoria/README.md`](auditoria/README.md). El script
también comprueba sus citas y las de estos dos documentos:

- [`auditoria/lista-verificacion.md`](auditoria/lista-verificacion.md): qué prueba demuestra cada regla
  y cada propiedad de § 2.2, y qué no se puede demostrar con pruebas.
- [`auditoria/autorrevision.md`](auditoria/autorrevision.md): revisión interna (dependencias,
  cobertura, pánicos posibles, `unsafe` y determinismo).

**Estado:** antes del génesis. No existe bloque génesis de mainnet ni de testnet (C18, SUPUESTO
S4); solo regtest. Cualquier hallazgo que obligue a un hard fork se puede corregir sin
coordinación de red hasta la ceremonia.

**Versión auditada:** el commit de `main` que se indique al abrir la auditoría. Toolchain
`1.97.0` (`rust-toolchain.toml`); `Cargo.lock` fijo; las cinco crates del alcance tienen
`#![forbid(unsafe_code)]`.

## 1. Qué entra

### 1.1 Crates

| Crate | Archivos | Qué revisar en especial |
|---|---|---|
| `quantic-crypto` | `lib.rs`, `hash.rs`, `ids.rs`, `hybrid.rs`, `mldsa.rs`, `slhdsa.rs`, `schnorr.rs`, `kem.rs`, `kdf.rs`, `rng.rs`, `kat.rs` | Combinador híbrido no separable (C11); verificación doble de ML-DSA-87 (`dual-verify`: RustCrypto `ml-dsa` **y** `libcrux-ml-dsa` deben aceptar); firma ML-DSA "hedged"; contextos de firma; registro de etiquetas de dominio (`tags::ALL`); manejo de secretos (`zeroize`, comparaciones en tiempo constante con `subtle`); fallo cerrado del RNG |
| `quantic-script` | `lib.rs`, `leaf.rs`, `verify.rs`, `sighash.rs`; pruebas en `tests.rs` y `tests_policy.rs` | Decodificación de hojas 0x01/0x02/0x03 y versiones desconocidas (C14); pruebas de inclusión en el árbol de hojas; `verify_input`; sighash v1 y v2 (C24); `after_ok` / `older_ok` |
| `quantic-consensus` | `lib.rs`, `validation.rs`, `blocksize.rs`, `fees.rs`, `timelock.rs`, `commit_reveal.rs`, `checkpoint.rs`, `reorg.rs`, `auxpow.rs`, `pow.rs`, `emission.rs`, `params.rs`, `genesis.rs`, `lanzamiento/` | `check_header`, `check_tx_basic`, `check_block`, `connect_block`; costo por firma (C23); quema por bloque (C10); bloqueos (C20/C21); commit-reveal (C13); checkpoints 5 de 7 (C15); reorg ≤ 20 (C16); AuxPoW (C5/C6); ASERT en dos fases con ancla por red (C4); hora futura (C7); emisión (C17); armado del génesis (C18). `lanzamiento/` son datos generados, hoy vacíos (S4), y la comprobación que impide arrancar sin ellos |
| `quantic-chainstate` | `lib.rs`, `chain.rs`, `index.rs`, `indices.rs` | `apply_block` / `undo_block` (UTXO, commits pendientes, deshacer); `activate_best_chain` y reorganizaciones; invalidez permanente (C19); índice de secuencias para BIP-68; índices opcionales dentro del lote atómico de cada bloque |
| `quantic-primitives` | `lib.rs`, `encode.rs`, `tx.rs`, `block.rs`, `amount.rs`, `hash.rs` | Codificación canónica (C1): los decodificadores son superficie de ataque directa; `Transaction`, `Extension` (C24); aritmética de montos |

Tres archivos de estas crates tienen un tratamiento aparte:

- `crates/quantic-chainstate/src/indices.rs` (`txindex` y `addrindex`) **entra**. Está apagado por
  defecto y no decide si un bloque es válido, pero `apply_block` y `undo_block` lo llaman y escribe
  en el mismo lote atómico que el UTXO: un pánico o un error ahí detendría el nodo al conectar un
  bloque válido.
- `crates/quantic-chainstate/src/vigilada.rs` (cartera vigilada del nodo) queda **fuera**: es
  cartera, solo guarda compromisos y eventos, nunca llaves. Entra solo su punto de contacto: que lo
  que agrega al lote de `apply_block` y `undo_block` se limite a la columna `wallet` y no pueda
  impedir que se conecte un bloque.
- `crates/quantic-crypto/src/slip21.rs` (SLIP-0021) queda **fuera**: solo lo usa la cartera para
  derivar llaves. Ninguna regla de consenso lo llama.

### 1.2 Cambios recientes: serie L2 y lanzamiento

| Tema | Regla | Código | Documentación |
|---|---|---|---|
| Hoja de política 0x03: k-de-n híbrida + `after` + `older` + hashlock, todo con Y | C22 | `quantic-script/src/leaf.rs`, `verify.rs` | `consensus-rules.md` § Hoja de política; `qip/0001-registro-de-hojas.md` |
| Versiones de hoja desconocidas (válidas en consenso, no estándar) | C14 | `quantic-script/src/verify.rs` | `qip/0001-registro-de-hojas.md` |
| Costo por firma: `max(bytes, firmas ML-DSA-87 × 7 380)` contra el límite del bloque | C23 | `blocksize.rs`, `validation.rs` | `consensus-rules.md` § Costo por firma; `benchmarks.md` |
| Quema por bloque: Σ tarifa ≥ base · Σ vsize; se quema exactamente base · Σ vsize | C10 | `fees.rs`, `validation.rs`, `chain.rs` | `consensus-rules.md` § Quema por bloque |
| Extensiones de transacción (versión ≥ 2, ≤ 8, `kind` creciente, ≤ 4 096 B, en el txid, pesan completas) | C24 | `quantic-primitives/src/tx.rs`, `validation.rs` | `qip/0002-extensiones.md` |
| Sighash v2 con extensiones, etiqueta `QTC-SH-EXT-v1`; v1 sin cambios | C24 | `quantic-script/src/sighash.rs` | `consensus-rules.md` § Extensiones |
| Bloqueos por tiempo (BIP-65/68 adaptados) | C20, C21 | `timelock.rs`, `index.rs` | `consensus-rules.md` § Bloqueos por tiempo |
| Uso en capas 2: canal LN-penalty, HTLC, intercambio atómico, federación | — | `quantic-testkit/tests/canal_l2.rs` | `l2.md` |
| Compromiso L2: clase de extensión `0x0002`, exactamente 32 B. **Es política, no consenso** | — | `quantic-primitives/src/tx.rs`; `forma_estandar` en `crates/quantic-mempool/src/lib.rs` | `qip/0003-compromiso-l2.md` |
| Encabezado de lote L2 de 188 B y su raíz de 32 B (`QTC-L2-BATCH-v1`). **No es consenso:** para la cadena base son 32 B opacos | — | `quantic-testkit/src/lote_l2.rs` | `l2/diseno-encabezado-lote.md` |
| Dificultad inicial: ancla de ASERT por red y vida media de 1 h hasta el bloque 2 160 | C4 | `pow.rs`, `params.rs`, `chain.rs` | `dificultad-inicial.md` |
| Hora futura: 120 s en los bloques 1 a 2 160 y 600 s después (regtest, siempre 600 s) | C7 | `validation.rs` | `dificultad-inicial.md` |
| Génesis: armado y comprobación previa al lanzamiento; un binario de producción no arranca si falta un dato | C18 | `genesis.rs`, `quantic-consensus/src/lanzamiento/verificacion.rs` | `ceremonia-genesis.md` |

La política de mempool para paquetes TRUC 1+1 bajo la base (`quantic-mempool`) no es consenso,
pero se pide revisarla junto con C10: un desacuerdo entre política y consenso puede dejar
transacciones válidas sin camino al bloque o permitir DoS del mempool. Lo mismo vale para la forma
estándar de la clase `0x0002`: tiene que ser más estrecha que C24, nunca más ancha.

### 1.3 Qué no entra

Lo siguiente **se auditará en una segunda ronda**:

| Área | Dónde |
|---|---|
| P2P y transporte cifrado (de `kem.rs` entra aquí solo lo criptográfico) | `crates/quantic-p2p/` |
| Nodo, RPC, mempool (salvo lo pedido en § 1.2) y minero | `crates/quantic-node/`, `crates/quantic-rpc/`, `crates/quantic-mempool/` |
| Almacenamiento, salvo como lo usa `quantic-chainstate` | `crates/quantic-storage/` |
| Cartera y su línea de comandos, con `slip21.rs` y la cartera vigilada | `crates/quantic-wallet/`, `crates/quantic-cli/` |
| Cartera web: `quantic-web`, núcleo WebAssembly, servidor y página | `crates/quantic-web/`, `cartera-web/` |
| Herramienta de custodios (`quantic-ckp`) | `crates/quantic-ckp/` |
| Semillero DNS (`quantic-seeder`) | `crates/quantic-seeder/` |
| Faucet de testnet | `faucet/` |
| L2 federada: prototipo, puente y servicio local (coordinador, miembros y espejos), solo regtest (el nodo no lo usa) | `l2-federada/`, `l2-servicio/` |
| Monitoreo (exportador, Prometheus y Grafana) | `monitoreo/` |
| Intercambio atómico con BTC | `scripts/intercambio_btc.py` |

Las pruebas y los fuzzers de esas áreas se listan abajo solo como referencia. `quantic-testkit` es el
arnés de pruebas: no va en ningún binario del nodo.

## 2. Modelo de amenazas

### 2.1 Atacantes

| Atacante | Capacidad | Objetivo |
|---|---|---|
| Remitente de transacciones | Envía tx y bloques arbitrarios (también mal formados) por P2P o RPC | Gastar lo ajeno, crear moneda, partir el consenso, agotar CPU/memoria de los nodos |
| Minero | Arma bloques válidos con PoW o AuxPoW; ordena y elige tx | Saltarse la quema, inflar el costo de validación, reorganizar, gastar doble |
| Minero con mayoría temporal de SHA-256 | Alquila potencia | Reorganización profunda, bloques ocultos |
| Adversario cuántico | Rompe ECDLP (Schnorr) y ve llaves públicas en el mempool | Robar gastando con la llave rota |
| Rotura de retículos (futura) | Falsifica ML-DSA-87 | Robar; forzar la válvula de emergencia |
| Implementación defectuosa | Bug de una librería ML-DSA que acepta firmas inválidas | Falsificar gastos sin romper la matemática |
| Custodios de checkpoints | Hasta 4 de 7 coludidos o comprometidos | Fijar una cadena falsa |
| Contraparte en L2 | Publica un estado revocado, retiene preimágenes, juega con los plazos | Robar fondos del canal o del HTLC |

### 2.2 Propiedades que deben valer

1. **Ninguna firma falsificable con un solo esquema roto.** Un gasto de hoja 0x01 o 0x03 exige
   Schnorr **y** ML-DSA-87 válidas sobre el mismo resumen, que ata las dos llaves y el mensaje;
   ML-DSA cubre también la firma Schnorr. Con `dual-verify`, ML-DSA debe pasar en dos librerías.
2. **Separación de dominios.** Ningún hash etiquetado ni contexto de firma de un uso es válido
   en otro. Las 29 etiquetas `QTC-<NOMBRE>-v1` son distintas y una prueba lo exige; una firma
   v1 no vale como v2 ni al revés (`sighash_ext.json`).
3. **Codificación canónica.** Cada objeto tiene una sola codificación aceptada; decodificar y
   re-codificar da los mismos bytes; nunca hay pánico ni reservas desproporcionadas.
4. **Conservación de valor.** Salidas ≤ entradas + subsidio; la quema es exacta; ninguna tx
   tiene tarifa negativa; `apply_block` seguido de `undo_block` deja el UTXO idéntico (incluso
   con salidas creadas y gastadas en el mismo bloque, el fallo corregido en #46).
5. **Costo de validación acotado.** El peor bloque válido se valida en tiempo acotado: C23 cobra
   cada firma ML-DSA; los testigos, las extensiones y las pruebas de inclusión tienen topes.
6. **Determinismo.** Dos nodos con el mismo estado aceptan exactamente los mismos bloques
   (sin dependencia de reloj salvo C7, ni de orden de hilos con `rayon`, ni de plataforma).
7. **Compatibilidad hacia adelante segura.** Versiones de hoja y clases de extensión
   desconocidas son válidas en consenso pero no estándar, y pesan completas.
8. **Commit-reveal (con la válvula activa).** Un atacante que ve las llaves en el mempool no
   puede adelantar su commit al del dueño (ver límites en `threat-model.md`).

### 2.3 Supuestos y límites conocidos

- **S4:** los custodios de checkpoints y el génesis de mainnet/testnet no existen todavía.
- La válvula de emergencia (C12, C13) no tiene mecanismo de activación:
  `emergency_from_height` es `None` en todas las redes.
- Las librerías poscuánticas son todas anteriores a 1.0 y están fijadas con `=` en `Cargo.toml`:
  `ml-dsa` 0.1.2, `libcrux-ml-dsa` 0.0.12, `slh-dsa` 0.2.0 y `ml-kem` 0.3.4. Las dos de ML-DSA
  tuvieron fallos de verificación en 2026 (CVE-2026-24850, RUSTSEC-2026-0125). Por eso existe
  `dual-verify`. SLH-DSA y ML-KEM no tienen segunda implementación.
- `cargo deny check advisories` no da ningún aviso (20-dic-2026) y `deny.toml` no ignora ninguno.
- Dos vectores no los reproduce `scripts/verificar-generadores.sh`: `sig_cost.json`, escrito a mano,
  y los 20 bloques de `base_fee.json`, que salieron de `simulacion-red/s9_costo_spam.py`. Las firmas
  de `sighash_ext.json` las genera el código Rust.
- Reutilizar una dirección con la válvula activa no es seguro (`threat-model.md`).
- Las cifras de C23 (7 380 por firma) salen de `benchmarks.md` en hardware concreto; se pide
  opinión sobre el margen.

### 2.4 Preguntas concretas para el equipo auditor

1. ¿El combinador híbrido es realmente no separable? ¿Hay ataque de sustitución de llaves o de
   firmas entre hojas 0x01 y 0x03?
2. ¿Puede una hoja 0x03 mal formada, o una versión desconocida, aceptarse con menos firmas de
   las que fija su `k`, o con una prueba de inclusión que no corresponde a la raíz?
3. ¿El sighash v2 cubre todo lo que debe (extensiones, salidas gastadas, secuencias) y nada que
   pueda cambiar un tercero sin invalidar la firma?
4. ¿Hay forma de que Σ tarifa, Σ vsize o el costo desborden, se trunquen distinto en dos
   plataformas o se calculen distinto en `validation.rs` y en `chain.rs`?
5. ¿`undo_block` deshace exactamente `apply_block` en reorgs de hasta 20 bloques, incluidos los
   commits pendientes (C13) y el índice de secuencias (C21)?
6. ¿Algún decodificador acepta dos codificaciones del mismo objeto?
7. ¿El cambio de ancla de ASERT en el bloque 2 160 deja la misma dificultad en todos los nodos,
   también si una reorganización cruza esa altura?
8. ¿Pueden los índices opcionales o la cartera vigilada hacer que un nodo que los tiene encendidos
   rechace, o no pueda deshacer, un bloque que otro acepta?

## 3. Material de prueba

### 3.1 Vectores (`spec/vectors/`)

Todos se comprueban en `crates/quantic-testkit/tests/vectores.rs` (trabajo `vectors` del CI).
Los marcados con generador Python son implementaciones independientes de la de Rust.

| Archivo | Regla | Casos | Generador |
|---|---|---|---|
| `hashes.json` | C2, C3 | SHA3-384 vacío, txid etiquetado, Merkle de 3 hojas | `generadores/hashes.py` y `quantic-testkit/examples/generar_vectores.rs` (coinciden) |
| `base_fee.json` | C10 | 20 bloques de evolución de la base + 30 de `quema_por_bloque` | `generadores/quema_por_bloque.py` (solo la quema; la base, `simulacion-red/s9_costo_spam.py`) |
| `commit_reveal.json` | C13 | clave, `C` y codificación de salidas | `generadores/commit_reveal.py` |
| `timelocks.json` | C20, C21 | 56 absolutos, 70 relativos | `generadores/timelocks.py` (semilla 20261207; reproduce el archivo byte a byte) |
| `leaf_versions.json` | C14 | 47 testigos: versiones desconocidas, 0x03 mal formada, pruebas de inclusión, 0x01/0x02 con forma incorrecta | `generadores/leaf_versions.py` |
| `policy_leaf.json` | C22 | 65 casos: forma, compromiso, hashes de llave, hashlock, `after`, `older`, firmas | `generadores/policy_leaf.py` |
| `sig_cost.json` | C23 | 12 conteos de firmas, 8 costos | escrito a mano en Python |
| `tx_extensions.json` | C24 | 16 casos de forma y txid | `generadores/tx_extensions.py` |
| `sighash_ext.json` | C24 | 5 sighash, 7 firmas reales (v1 ≠ v2 en ambos sentidos) | `generadores/sighash_ext.py` + generador Rust (`QTC_GENERAR=1`) |
| `lote_l2.json` | ninguna (diseño de L2, [doc](l2/diseno-encabezado-lote.md)) | 8 encabezados de lote y su raíz de 32 B | `generadores/lote_l2.py` |
| `asert.json` | C4, C7 | 5 cadenas (8 990 bloques) con sus `bits`, y 106 casos de hora futura | `generadores/asert.py` |
| `genesis.json` | C1, C2, C3, C5, C18 | 3 génesis: el de regtest y dos PRUEBA-NO-USAR | `generadores/genesis.py` |
| `cartera.json` | ninguna (cartera, fuera de alcance) | 2 semillas, 12 rutas SLIP-0021 y SLIP-0027 | `generadores/cartera.py` |
| `externos/slip-0027.json` | ninguna (cartera, fuera de alcance) | vectores oficiales de SLIP-0027 | externo, sin cambios |
| `kat/` | ML-DSA-87, ML-KEM-1024, SLH-DSA | ACVP (NIST) y Wycheproof (C2SP), ver `kat/README.md` | externos, sin cambios |

### 3.2 Fuzzers (`fuzz/fuzz_targets/`)

`cargo +nightly fuzz run <objetivo>`; el flujo `fuzz.yml` corre cada noche 30 min por objetivo.

| Objetivo | Qué comprueba | En alcance |
|---|---|---|
| `decode_tx` | ida y vuelta canónica de tx (con extensiones), sin pánico | sí |
| `decode_block` | ida y vuelta canónica de bloques | sí |
| `decode_policy_leaf` | ida y vuelta canónica de la hoja 0x03 | sí |
| `decode_commit` | salida de commit (C13): ida y vuelta, una sola forma | sí |
| `verify_input` | testigos arbitrarios: sin pánico, sin aceptación espuria de hojas conocidas | sí |
| `mldsa_differential` | RustCrypto y libcrux dan el mismo veredicto en ML-DSA-87 | sí |
| `auxpow` | AuxPoW arbitraria sin pánico | sí |
| `compact_block` | bloques compactos hostiles | referencia (P2P) |
| `decode_message` | mensajes P2P sin pánico ni reservas enormes | referencia (P2P) |
| `decode_addr` | `addr` con tope de 1 000 | referencia (P2P) |
| `peer_fsm` | máquina de estados del par | referencia (P2P) |
| `decode_fee_estimates` | archivo de estimación de tarifas | referencia (nodo) |
| `decode_l2` | publicaciones y transacciones firmadas de la L2: ida y vuelta canónica, sin pánico | referencia (L2) |
| `l2_mensajes` | mensajes entre coordinador y miembro: una MAC vale solo para su cuerpo, ruta y método; pedido y respuesta de firma, aviso de lote | referencia (L2) |
| `l2_espejo` | respuesta de una fuente a un espejo: sin pánico; un lote que se aplica deja el puente solvente | referencia (L2) |
| `l2_propuesta` | la propuesta guardada del coordinador (propuesta.json), sin pánico ni reservas mayores que la entrada | referencia (L2) |
| `l2_firmados` | registro de firmas del miembro (firmados.reg) arbitrario: nunca deja firmar otro lote con un número anotado | referencia (L2) |
| `l2_pendientes` | registro de pendientes (pendientes.reg) arbitrario: lo leído se vuelve a guardar y leer igual | referencia (L2) |

### 3.3 Pruebas de integración y propiedades relevantes

En alcance:

| Crate | Archivo | Qué comprueba |
|---|---|---|
| `quantic-chainstate` | `utxo_propiedad.rs` | conectar y desconectar bloques al azar y comparar el UTXO con uno recalculado desde cero (40 semillas × 120 pasos + proptest) |
| `quantic-chainstate` | `indices_propiedad.rs` | lo mismo para `txindex` y `addrindex`, byte a byte y contra un modelo ingenuo |
| `quantic-consensus` | `parametros_congelados.rs` | cada parámetro de consenso y de red de las tres redes, escrito a mano |
| `quantic-consensus` | `arranque_asert.rs` | dificultad de arranque con 1 PH/s, 1 EH/s y 1 000 EH/s (C4) |
| `quantic-crypto` | `kat.rs` | KAT de ACVP y Wycheproof por las mismas funciones que usa el nodo |
| `quantic-crypto` | `borrado_de_memoria.rs` | cada tipo con una llave secreta la borra al soltarse |
| `quantic-testkit` | `vectores.rs` | todos los vectores de § 3.1 menos `spec/vectors/kat/` |
| `quantic-testkit` | `etiquetas.rs` | etiquetas de dominio registradas, únicas y documentadas |
| `quantic-testkit` | `parametros_congelados.rs` | parámetros fuera de `quantic-consensus`: mempool (S12) y cartera (S13) |
| `quantic-testkit` | `hora_futura_arranque.rs` | C7 en el límite, igual en la validación, la presincronización y `submitauxblock` |
| `quantic-testkit` | `utxo_mismo_bloque.rs` | una salida creada y gastada en el mismo bloque no queda ni reaparece en el UTXO |
| `quantic-testkit` | `gasto_hibrido.rs`, `hoja_politica.rs`, `versiones_de_hoja.rs` | hojas 0x01, 0x03 y desconocidas sobre la cadena real (C11, C14, C22) |
| `quantic-testkit` | `bloqueos_tiempo.rs`, `commit_reveal.rs`, `extensiones.rs` | C20 y C21; C13; C24 y la forma estándar de `0x0002` |
| `quantic-testkit` | `quema_por_bloque.rs`, `tarifa_base.rs`, `peor_bloque.rs` | C10 y C23 |
| `quantic-testkit` | `checkpoints.rs`, `mineria_fusionada.rs` | C15; C5 y C6 |
| `quantic-testkit` | `canal_l2.rs` | canal, HTLC y federación sobre la cadena real |
| `quantic-node` | `reorg_red.rs` | 4 nodos reales: 20 bloques se deshacen, 21 activan el modo seguro (C16) y un doble gasto perdido no queda en el UTXO |

De referencia (segunda ronda), para la L2: `l2-servicio/tests/servicio_regtest.rs`,
`l2-servicio/tests/miembros_regtest.rs` y `l2-servicio/tests/espejos_regtest.rs` (servicio, miembros
separados con fallas y un coordinador malicioso, y espejos ante una fuente que miente), las pruebas
de mutación de [`pruebas-mutacion.md`](pruebas-mutacion.md) y la prueba de resistencia de horas
con reorganizaciones y cortes (`resistencia/`, [`pruebas-red.md`](pruebas-red.md) § Resistencia).

También de referencia (segunda ronda): la del borrado de memoria de la cartera
(`crates/quantic-wallet/tests/borrado_de_memoria.rs`) y las de la línea de comandos,
`crates/quantic-cli/tests/htlc.rs` y `crates/quantic-cli/tests/firmar.rs`. Las firmas que produce
`quantic-cli firmar` se verifican ahí con las reglas de consenso.

## 4. Cómo reproducir

```sh
bash scripts/check.sh                                          # todo lo que se corre en local
cargo test -p quantic-testkit --test vectores
cargo test --release -p quantic-crypto --features dual-verify  # las dos ML-DSA
cargo deny check
bash scripts/verificar-generadores.sh   # los generadores independientes reproducen los vectores
python3 scripts/verificar-alcance-auditoria.py                 # este documento está al día
(cd fuzz && cargo +nightly fuzz run decode_tx -- -max_total_time=600)
```

Regtest: `docs/regtest.md`.
