# Quantic — Especificación del repositorio

Dec 5, 2026 · @Tesis

## Resumen y alcance

Quantic se implementa como un monorepo en Rust (workspace de Cargo) con 14 crates: un nodo completo `quanticd`, un sembrador DNS `quantic-seeder`, una cartera `quantic-wallet`, una CLI `quantic-cli` y librerías separadas para criptografía, consenso, red, almacenamiento y mempool. Este documento dice qué va en cada carpeta y archivo, qué librerías usar y por qué, e incluye el código base de los módulos críticos. El libro blanco (qué es Quantic y por qué es seguro) va en otro documento; aquí solo está cómo se construye.

**Regla del proyecto:** ningún cambio de código puede bajar la seguridad (categoría NIST, umbral de ataque o defensas). Toda optimización debe dejar intactas las reglas de consenso de la tabla siguiente.

### Decisiones que el código implementa

| Área | Decisión | Dónde vive en el repo |
| --- | --- | --- |
| Consenso | Prueba de trabajo SHA-256d, minería fusionada con Bitcoin (AuxPoW) | `crates/quantic-consensus/src/pow.rs`, `auxpow.rs` |
| Modelo de cuentas | UTXO | `crates/quantic-primitives`, `crates/quantic-chainstate` |
| Firma normal (hoja A) | Schnorr BIP-340 **y** ML-DSA-87, ambas obligatorias | `crates/quantic-crypto/src/hybrid.rs` |
| Firma de recuperación (hoja B) | SLH-DSA-SHA2-256s (categoría 5), gastable solo si la válvula de emergencia está activa | `crates/quantic-script/src/leaf.rs` |
| Hash | SHA3-384 (48 B) para txid, Merkle, direcciones; SHA-256d solo para PoW | `crates/quantic-crypto/src/hash.rs` |
| Commit-reveal | Latente desde génesis, se activa con la válvula | `crates/quantic-consensus/src/commit_reveal.rs` |
| Transporte P2P | X25519 + ML-KEM-1024 híbrido, ChaCha20-Poly1305, sin modo en claro | `crates/quantic-p2p/src/transport/` |
| Checkpoints | ML-DSA-87 **y** SLH-DSA-SHA2-256s, 5 de 7 firmantes, horarios, caducan al año; se retiran solo si la fusión supera 30 % de BTC y ningún pool pasa de 40 % | `crates/quantic-consensus/src/checkpoint.rs` |
| Reorganizaciones | Máximo 20 bloques; modo seguro si una cadena con más trabajo diverge más de 20 | `crates/quantic-consensus/src/reorg.rs` |
| Bloques ocultos | Penalización a cadenas publicadas tarde | `crates/quantic-consensus/src/reorg.rs` |
| Confirmaciones | 7 / 12 / 21 según monto en la cartera; nunca menos de 7 | `crates/quantic-wallet/src/policy.rs` |
| Bloque | 120 s; límite adaptativo 4–8 MB (1,25 × mediana de 720 bloques, penalización cuadrática); bloques compactos obligatorios | `crates/quantic-consensus/src/blocksize.rs` |
| Tarifas | Tarifa base estilo EIP-1559 quemada; firmas pesan 1/4; emisión de cola | `crates/quantic-consensus/src/fees.rs`, `emission.rs` |
| Almacenamiento | RocksDB, poda opcional | `crates/quantic-storage` |
| Cartera | Semilla única de 24 palabras; SLIP-0021 + SLIP-0027, ruta `m/"QTC-WALLET-v1"/moneda/cuenta/"qt-v1"/esquema/cambio/índice`, todo endurecido, sin xpub (`docs/cartera.md`, ADR 0007) | `crates/quantic-wallet/src/keys.rs`, `path.rs`; `quantic-crypto/src/slip21.rs` |
| Ticker | QTIC (QTC lo usa Quantus Network en SLIP-0044); unidad mínima: quanta (1 QTIC = 10⁸) | `crates/quantic-primitives/src/amount.rs` |

Fuentes: [diseño de firma híbrida](https://claude.ai/artifact/CzxCyMB2SRU4URyFBiN9wJ), [simulación de red](https://claude.ai/artifact/YC4MvCbj86PeJQNiQvh5id) (código en [`simulacion-red/`](../simulacion-red/)), [evaluación de calidad v2](https://claude.ai/artifact/MoDnFsZ1qyBMu786jz72mw). Si estos documentos y este difieren, manda la evaluación v2.

### Parámetros fijados (5-dic-2026)

| # | Parámetro | Valor | Motivo |
|---|---|---|---|
| S1 | Emisión | 6 QTIC/bloque, se reduce a la mitad cada 4 años, cola 0,3 QTIC/bloque desde el año 20. ~12,22 M QTIC al llegar a la cola, luego +0,65 %/año y bajando. Sin preminado. MAX_MONEY 30 M QTIC es tope por transacción | La cola paga seguridad cuando las tarifas son bajas; la quema de la tarifa base compensa parte de la inflación |
| S2 | Dirección y puerto | `qt` / `tqt` / `rqt` (Bech32m), puertos 9733 / 19733 / 29733 | Libres en SLIP-0173. Una dirección mainnet mide 88 caracteres y las de prueba 89, bajo el límite de 90 de Bech32m |
| S3 | Identificador AuxPoW | Se elimina `chain_id`; la cadena se identifica con la etiqueta `QNTCBLK:` + id de bloque, presente exactamente una vez en la coinbase | El código ya usa la etiqueta y la regla de una sola aparición; un `chain_id` sin uso confunde |
| S4 | Firmantes de checkpoints | Abierto hasta la ceremonia de génesis. Criterios: 7 personas u organizaciones distintas, al menos 4 países, llaves generadas sin conexión, nadie controla más de una | Requiere personas reales |
| S5 | Licencia | MIT o Apache-2.0, doble | Estándar en Rust; Apache-2.0 da licencia de patentes |
| S6 | Hoja de recuperación | SLH-DSA-SHA2-256s (categoría 5) | Igual nivel que la hoja A y los checkpoints. Solo cuesta más espacio en una emergencia (29.792 B por firma, ~270 gastos de recuperación por bloque de 8 MB) |
| S7 | Vida media de ASERT | 12 h (360 bloques) | Si la minería fusionada cae a 10 %, la cadena se normaliza en ~38 h en vez de ~144 h; la variación normal del tiempo de bloque no cambia |
| S8 | Espera del commit | 21 bloques | Mayor que la reorganización máxima (20) |
| S9 | Objetivo de la tarifa base | Límite duro vigente / 2, medido en **bytes** del bloque | Con 6,4 MB fijo y el límite en 4–5 MB el objetivo nunca se alcanza: la base queda en el mínimo y 100 bloques de spam cuestan ~2 QTIC. Con límite/2, ~22.000 QTIC, y sostenerlo 24 h cuesta más que toda la emisión (`simulacion-red/s9_costo_spam.py`). Contrapartida: el límite crece más despacio con uso real |
| S10 | Tarifa base mínima | 1 quanta/vbyte (consenso). El mínimo en USD lo fija la política del mempool | Una tx típica paga ~0,00004 QTIC; el valor en USD depende del precio, que hoy no existe |
| S11 | Adelanto máximo del reloj | 10 min | ASERT a 12 h: 10 min de adelanto bajan la dificultad <1 %; más estricto arriesga partir la red por relojes mal puestos |
| S12 | Reemplazo por tarifa | Full-RBF y CPFP desde el lanzamiento (política, no consenso) | Con tarifa base variable, una tx puede quedar trabada sin poder subirla; los canales L2 lo necesitan. La cartera ya exige ≥7 confirmaciones, así que no se depende de 0 confirmaciones |
| S13 | Umbrales de confirmaciones | 100 QTIC (12) y 10.000 QTIC (21), mínimo 7 | Valores por defecto; se revisan cuando haya precio de mercado |

Full-RBF y CPFP ya están implementados en `quantic-mempool` (#17, cerrado): reemplazo sin señal y plantillas por propina de paquete, con el paquete padre-hijo 1+1 para un padre por debajo de la tarifa base. La regla del commit más antiguo (#18) ya está implementada, latente. La tarifa base ya rige en la validación, medida en bytes (#19).

## Stack tecnológico

Quantic se escribe en Rust 1.97 con criptografía de RustCrypto fijada a versiones exactas, transporte P2P propio sobre Tokio y RocksDB como base de datos. Todas las versiones de la tabla se comprobaron en crates.io el 5 de diciembre de 2026 y el código de este documento compila y pasa sus pruebas con ellas.

### Lenguaje: Rust

Rust da seguridad de memoria sin recolector de basura, que es la clase de error más común en nodos escritos en C++. El workspace prohíbe `unsafe` (`unsafe_code = "forbid"`), prohíbe `unwrap()` fuera de pruebas y compila en release con `overflow-checks = true`, así ninguna suma de montos puede envolver en silencio. Alternativas descartadas: C++ (Bitcoin Core) por la superficie de errores de memoria, Go (lo usa QRL Zond, derivado de go-ethereum) porque su recolector añade pausas en la verificación de bloques grandes.

### Librerías

| Uso | Crate | Versión | Por qué esta | Riesgo y mitigación |
| --- | --- | --- | --- | --- |
| ML-DSA-87 (FIPS 204) | [`ml-dsa`](https://crates.io/crates/ml-dsa) (RustCrypto) | =0.1.2 | Rust puro, FIPS 204 final, firma hedged | Sin auditoría independiente; 3 avisos en 2026 ([GitLab advisories](https://advisories.gitlab.com/pkg/cargo/ml-dsa/)), uno aceptaba firmas inválidas (CVE-2026-24850). Mitigación: verificación doble obligatoria en mainnet |
| ML-DSA, 2.ª implementación | `libcrux-ml-dsa` (verificación formal) o `oqs` 0.11 (liboqs) | ≥0.0.9 / ≥0.16 | Independiente de RustCrypto | libcrux tuvo [RUSTSEC-2026-0125](https://rustsec.org/advisories/RUSTSEC-2026-0125) (AVX2, corregido en 0.0.9); liboqs se declara para prototipos ([notas 0.16.0](https://raw.githubusercontent.com/open-quantum-safe/liboqs/0.16.0/RELEASE.md)). Solo se usa como segunda opinión |
| SLH-DSA (FIPS 205) | `slh-dsa` (RustCrypto) | =0.2.0 | Rust puro, conjuntos SHA2-192s y 256s | Sin auditoría; firmas solo en emergencias y checkpoints |
| ML-KEM-1024 (FIPS 203) | `ml-kem` (RustCrypto) | =0.3.4 | Rust puro, comprobación de módulo de la llave | Combinado con X25519: hace falta romper ambos |
| Schnorr BIP-340 | `k256` (RustCrypto) | =0.14.0 | Misma curva que Bitcoin | Clásico; nunca autoriza solo |
| X25519 | `x25519-dalek` | =3.0.0 | Rechaza puntos de orden pequeño | — |
| SHA3-384, SHA-256 | `sha3` 0.12, `sha2` 0.11 | fijadas | Estándar NIST | — |
| KMAC256 | `tiny-keccak` (feature `kmac`) | 2.0.2 | SP 800-185, ampliamente usado | — |
| AEAD | `chacha20poly1305` | =0.11.0 | Tiempo constante sin AES-NI | — |
| Red asíncrona | `tokio` | 1.54 | Estándar de facto | — |
| RPC HTTP | `axum` | 0.8 | Sobre hyper, mínimo | Solo localhost por defecto |
| Base de datos | `rocksdb` | 0.25 | Escrituras por lotes atómicas, familias de columnas, compresión | Necesita clang/libclang para compilar |
| Paralelismo | `rayon` | 1.12 | Verificación de firmas en todos los núcleos | — |
| Enteros de 256 bits | `ruint` | 1.x | Objetivos y trabajo acumulado | — |
| Frase de recuperación | `bip39` | 3.0 | 24 palabras estándar | — |
| Direcciones | `bech32` | 0.12 | Bech32m con suma de control | — |
| CLI, registros | `clap` 4.6, `tracing` 0.1 | — | — | — |
| Pruebas | `proptest` 1.12, `criterion` 0.8, `cargo-fuzz` | — | Propiedades, rendimiento, fuzzing | — |

Para FIPS 140-3 existe `aws-lc-rs`, cuyo módulo AWS-LC fue el primero en incluir ML-KEM en una validación ([AWS, dic. 2024](https://aws.amazon.com/blogs/security/aws-lc-fips-3-0-first-cryptographic-library-to-include-ml-kem-in-fips-140-3-validation)). Quantic no lo usa en consenso porque mezcla C y Rust y su API de ML-DSA aún es inestable; queda como alternativa para la cartera si un cliente institucional exige FIPS 140-3.

### Por qué no libp2p

libp2p (0.57) cifra con Noise usando X25519 solo. Para cumplir "sin modo en claro y post-cuántico desde el primer byte" habría que reemplazar su capa de seguridad, y aun así quedaría una pila grande (multiaddr, yamux, identify, kademlia) como superficie de ataque. El transporte de Quantic hace lo mismo que BIP-324 de Bitcoin con un intercambio híbrido: menos de 300 líneas, auditables.

### Por qué RocksDB

Un bloque debe aplicarse entero o no aplicarse. RocksDB ofrece lotes atómicos con WAL sincronizado, familias de columnas separadas para UTXO, bloques y datos de deshacer, y compresión zstd para bloques. LMDB y redb son alternativas válidas; RocksDB gana por su uso en nodos de alto volumen (Ethereum, Solana) y por soportar bien 2 TB/año de archivo.

## Árbol del repositorio

En diciembre de 2026 el repositorio tiene unos 560 archivos versionados y unas 64.000 líneas de Rust. El árbol muestra lo principal, no cada archivo. Los marcados con ★ son de consenso: cambiarlos exige QIP, vectores nuevos y dos revisiones.

```text
quantic/
├── Cargo.toml                    # workspace: 23 miembros, versiones fijadas, perfiles, lints
├── Cargo.lock                    # se versiona (binarios reproducibles)
├── rust-toolchain.toml           # Rust 1.97.0 fijo
├── rustfmt.toml · clippy.toml    # estilo y umbrales
├── deny.toml                     # cargo-deny: licencias, avisos RustSec, orígenes
├── README.md · SECURITY.md · CONTRIBUTING.md · CODE_OF_CONDUCT.md · CHANGELOG.md
├── LICENSE-MIT · LICENSE-APACHE
├── .gitignore
├── .github/
│   ├── workflows/ci.yml          # fmt, clippy, pruebas en 3 SO, build production, deny, vectores,
│   │                             # integración, pruebas de red, simulación
│   ├── workflows/fuzz.yml        # fuzzing nocturno, 13 objetivos × 30 min
│   ├── workflows/deny-diario.yml # cargo deny cada día; si falla, abre un issue
│   ├── workflows/intercambio-btc.yml  # intercambio QTIC↔BTC en regtest (opcional)
│   ├── workflows/lanzamiento.yml # comprobación manual de lanzamiento (falla hasta el génesis)
│   ├── workflows/release.yml     # binarios firmados con procedencia (attestations)
│   ├── CODEOWNERS · dependabot.yml · PULL_REQUEST_TEMPLATE.md
│   └── ISSUE_TEMPLATE/bug.md
├── crates/
│   ├── quantic-primitives/   ★   # tipos y codificación canónica
│   │   └── src/ lib.rs · hash.rs · amount.rs · encode.rs · tx.rs · block.rs
│   ├── quantic-crypto/       ★   # única puerta a la criptografía
│   │   ├── src/ lib.rs · hash.rs · ids.rs · schnorr.rs · mldsa.rs · slhdsa.rs
│   │   │        hybrid.rs · kem.rs · kdf.rs · rng.rs
│   │   └── benches/firmas.rs
│   ├── quantic-script/       ★   # hojas de gasto, sighash, verificación de entradas
│   │   └── src/ lib.rs · leaf.rs · sighash.rs · verify.rs
│   ├── quantic-consensus/    ★   # reglas de bloque y cadena
│   │   └── src/ lib.rs · params.rs · pow.rs · auxpow.rs · blocksize.rs · fees.rs
│   │            emission.rs · reorg.rs · checkpoint.rs · commit_reveal.rs · validation.rs
│   ├── quantic-chainstate/       # UTXO, aplicar/deshacer bloques, índice de commits
│   ├── quantic-storage/          # KvStore: memoria y RocksDB (src/lib.rs · src/rocks.rs)
│   ├── quantic-mempool/          # política, orden por propina, plantillas
│   ├── quantic-p2p/              # transporte híbrido, mensajes, pares, direcciones
│   │   └── src/ lib.rs · message.rs · peer.rs · addrman.rs
│   │            transport/ mod.rs · handshake.rs · cipher.rs
│   ├── quantic-rpc/              # JSON-RPC 2.0 con token
│   ├── quantic-wallet/           # semilla, derivación, direcciones, firma, política
│   │   └── src/ lib.rs · keys.rs · address.rs · builder.rs · policy.rs
│   ├── quantic-node/             # binario quanticd (main.rs · config.rs · node.rs)
│   ├── quantic-cli/              # binario quantic-cli
│   ├── quantic-testkit/          # utilidades regtest + pruebas de punta a punta
│   ├── quantic-ckp/              # herramienta sin conexión de los custodios de checkpoints
│   ├── quantic-web/              # piezas comunes de los servicios web (red, RPC, límites)
│   └── quantic-seeder/           # sembrador DNS (rastreador + DNS firmado)
│       └── tests/ gasto_hibrido.rs · vectores.rs
│   (cada crate lleva Cargo.toml y README.md)
├── faucet/                       # faucet web de testnet y regtest, fuera del nodo
├── cartera-web/ nucleo · servidor  # cartera web (WebAssembly) y su servidor de testnet
├── explorador/                   # explorador de bloques de solo lectura, fuera del nodo
├── l2-federada/                  # prototipo de la L2 federada (estado, lotes, puente)
├── l2-servicio/                  # servicio local de la L2, solo regtest
├── medicion/                     # carga y medición para la tesis, fuera del nodo
├── bench-firmas/                 # comparación de firmas (fuera del workspace)
├── monitoreo/                    # exportador Prometheus y tableros Grafana
├── contrib/systemd/              # unidades de systemd de ejemplo (quanticd y sembrador)
├── docs/
│   ├── architecture.md · consensus-rules.md · p2p-protocol.md · rpc.md · threat-model.md
│   ├── especificacion-repositorio.md   # este documento
│   ├── img/                     # diagramas de capas y hoja de ruta
│   ├── adr/0001-rust … 0010-auditoria-puerta-mainnet.md
│   ├── l2/ federada.md · servicio.md · diseno-encabezado-lote.md · espera-tras-reemplazo.md · comision.md
│   └── qip/0000-plantilla.md
├── spec/vectors/                 # vectores JSON de consenso
├── fuzz/                         # cargo-fuzz (Cargo.toml · fuzz_targets/)
├── simulacion-red/               # modelos en Python que fijaron los parámetros (scripts + resultados/)
├── config/{mainnet,testnet,regtest}.toml.example
├── docker/ Dockerfile · docker-compose.regtest.yml
└── scripts/ check.sh · package.sh
```

## Qué hace cada crate y cada archivo

Cada crate tiene una sola responsabilidad y depende solo de los que están debajo de él: `primitives` → `crypto` → `script` → `consensus` → (`chainstate`, `mempool`, `wallet`) → `node`. Las reglas de consenso no tocan red, disco ni reloj, así se prueban de forma determinista.

![Capas del workspace: cada capa depende solo de las de abajo](img/capas-workspace.png)

| Capa | Crates |
| --- | --- |
| Binarios | `quanticd` (nodo completo), `quantic-cli` (cliente y cartera) |
| Servicios | `quantic-p2p` (X25519 + ML-KEM-1024), `quantic-rpc` (JSON-RPC con token), `quantic-mempool` (orden por propina), `quantic-wallet` (24 palabras, KMAC256) |
| Estado | `quantic-chainstate` (UTXO y deshacer), `quantic-storage` (RocksDB, lotes atómicos) |
| Consenso ★ | `quantic-consensus` (PoW y AuxPoW, ASERT, bloque 4–8 MB, tarifas, reorg ≤ 20, checkpoints) |
| Base criptográfica ★ | `quantic-script` (hojas y sighash), `quantic-crypto` (ML-DSA, SLH-DSA, KEM), `quantic-primitives` (tipos y codificación) |

`quantic-testkit` (solo pruebas) usa todas las capas. Solo `quantic-crypto` importa librerías criptográficas.

Las dependencias van siempre hacia abajo; `docs/architecture.md` lo fija como regla y la revisión de PR la hace cumplir.

### quantic-primitives ★

| Archivo | Contenido |
| --- | --- |
| `hash.rs` | `Hash48` (SHA3-384) y `Hash32` (SHA-256d), con hex en serde |
| `amount.rs` | `Amount` en quanta (1 QTIC = 10⁸), sumas comprobadas, `MAX_MONEY` |
| `encode.rs` | Traits `Encodable`/`Decodable`, CompactSize mínimo obligatorio, topes anti-DoS, rechazo de bytes sobrantes |
| `tx.rs` | `OutPoint`, `TxIn`, `TxOut` (valor + compromiso de 48 B), `Witness`, `Transaction`; `vsize` con testigo a 1/4 |
| `block.rs` | `BlockHeader` (152 B), `AuxPow` (coinbase de BTC + rama Merkle + encabezado de 80 B), `Block` |

### quantic-crypto ★

| Archivo | Contenido |
| --- | --- |
| `hash.rs` | SHA3-384, hash etiquetado por dominio, SHA-256d, raíz Merkle sin duplicar el último nodo, etiquetas del protocolo |
| `ids.rs` | txid, wtxid, id de bloque, raíces de txid y wtxid |
| `schnorr.rs` | BIP-340 sobre secp256k1 (`k256`) |
| `mldsa.rs` | ML-DSA-87 hedged con contexto, codificación canónica de llaves, gancho de verificación doble |
| `slhdsa.rs` | SLH-DSA-SHA2-192s y 256s, identificados por un byte |
| `hybrid.rs` | Combinador no separable Schnorr + ML-DSA-87 |
| `kem.rs` | KEM híbrido X25519 + ML-KEM-1024 con combinador al estilo X-Wing |
| `kdf.rs` | KMAC256 del transporte P2P |
| `slip21.rs` | Derivación endurecida SLIP-0021 de la cartera (ADR 0007) |
| `rng.rs` | Aleatoriedad del SO; si falla, aborta (sin respaldo débil) |
| `benches/firmas.rs` | Criterion: verificación híbrida, para comparar con `simulacion-red/bench_firmas.py` |

### quantic-script ★

| Archivo | Contenido |
| --- | --- |
| `leaf.rs` | Hoja A (0x01: Schnorr + ML-DSA-87), hoja B (0x02: SLH-DSA), versiones futuras; árbol con hijos ordenados, profundidad ≤ 8 |
| `sighash.rs` | Mensaje firmado: todas las entradas, montos gastados, salidas y la hoja usada (un solo modo, equivalente a SIGHASH\_ALL) |
| `verify.rs` | Verifica una entrada: hoja ∈ compromiso, firma válida, hoja B solo con válvula activa |

### quantic-consensus ★

| Archivo | Contenido |
| --- | --- |
| `params.rs` | `ChainParams` de mainnet, testnet y regtest (magia, puertos, límites, custodios) |
| `pow.rs` | `bits` ↔ objetivo, trabajo por bloque, ASERT |
| `auxpow.rs` | Validación de minado fusionado |
| `blocksize.rs` | Límite adaptativo y penalización cuadrática |
| `fees.rs` | Tarifa base quemada y reparto base/propina |
| `emission.rs` | Subsidio con reducciones y cola |
| `reorg.rs` | Límite de 20, penalización por bloques ocultos, modo seguro |
| `checkpoint.rs` | Checkpoints 5 de 7 con doble firma y caducidad |
| `commit_reveal.rs` | Regla latente de commit-reveal |
| `validation.rs` | `check_header`, `check_block`, `connect_block` (firmas en paralelo) |

### Resto de crates

| Crate | Archivos | Contenido |
| --- | --- | --- |
| `quantic-chainstate` | `lib.rs` | `ChainState`: aplica y deshace bloques en un lote atómico; implementa `UtxoView` y `CommitIndex`. Fase 0 añade `index.rs` (árbol de bloques con trabajo acumulado) y la poda (en `chain.rs`, junto a los bloques que borra) |
| `quantic-storage` | `lib.rs`, `rocks.rs` | Trait `KvStore` con 7 familias de columnas; `MemoryStore` para pruebas; `RocksStore` (zstd en bloques, LZ4 en UTXO, WAL sincronizado) |
| `quantic-mempool` | `lib.rs` | Aceptación con política estricta, orden por propina por vbyte, expulsión por tope, selección para plantillas |
| `quantic-p2p` | `transport/handshake.rs`, `transport/cipher.rs`, `message.rs`, `peer.rs`, `addrman.rs` | Apretón de manos híbrido, tramas cifradas con rotación, 12 mensajes, bucle de par, diversidad /16 |
| `quantic-rpc` | `lib.rs` | Router axum JSON-RPC, comparación del token en tiempo constante, aviso si se expone fuera de localhost |
| `quantic-wallet` | `keys.rs`, `address.rs`, `builder.rs`, `policy.rs` | 24 palabras → SLIP-0021 + SLIP-0027 → llaves (ADR 0007); direcciones `qt1…`; firma de entradas; 7/12/21 confirmaciones |
| `quantic-node` | `main.rs`, `config.rs`, `node.rs` | `quanticd`: carga configuración, abre almacenamiento, arranca RPC y P2P; mainnet exige `--features production` |
| `quantic-cli` | `main.rs` | `quantic-cli rpc …`, `new-wallet`, `address` |
| `quantic-seeder` | `crawler.rs`, `db.rs`, `stats.rs`, `zone.rs` | Rastrea la red y sirve nodos vivos por DNS con DNSSEC |
| `quantic-testkit` | `lib.rs`, `tests/*.rs` | Minado regtest, frase de prueba fija, prueba de punta a punta del gasto híbrido, vectores |

### Documentación y soporte

| Ruta | Contenido |
| --- | --- |
| `docs/architecture.md` | Diagrama de crates, reglas de dependencia, flujo de un bloque |
| `docs/consensus-rules.md` | Las 17 reglas normativas (C1–C17), cada una con el archivo que la implementa |
| `docs/p2p-protocol.md` | Puertos, apretón de manos, tramas, mensajes, límites de conexiones |
| `docs/rpc.md` | Tabla de métodos |
| `docs/threat-model.md` | Amenaza → defensa → archivo |
| `docs/adr/` | Seis decisiones de arquitectura (Rust, UTXO con hojas, librerías PQ, transporte propio, RocksDB, ASERT) |
| `docs/qip/` | Plantilla de propuestas de mejora; toda QIP debe justificar que no baja la seguridad |
| `spec/vectors/` | Vectores JSON que cualquier otra implementación debe reproducir |
| `simulacion-red/` | Simulación de capacidad, propagación, defensas, tarifas y minería fusionada; ver su README |
| `fuzz/` | 13 objetivos cargo-fuzz: decodificar tx, bloque, mensaje, dirección, commit, estimaciones de tarifa, hoja de política y lote de la L2; bloque compacto, máquina de estados del par, verificar entrada, AuxPoW y ML-DSA diferencial |
| `config/{mainnet,testnet,regtest}.toml.example` | Todas las opciones con valores seguros, una por red (ver `despliegue.md`) |
| `docker/` | Imagen de dos etapas con usuario sin privilegios; red regtest de 4 nodos |
| `scripts/` | `check.sh` (lo mismo que CI) y `package.sh` (binarios + `SHA3-384SUMS-<objetivo>`) |

## Código de los módulos núcleo

El código de esta sección es el del repositorio, no pseudocódigo: compila con Rust 1.97, pasa `clippy -D warnings` y `rustfmt`, y sus 26 pruebas pasan, incluida una de punta a punta en la que una coinbase madura, se gasta con firma híbrida y un bit alterado en la firma ML-DSA invalida el bloque.

### 1. Firma híbrida no separable (`quantic-crypto/src/hybrid.rs`)

Schnorr firma un resumen que ata las dos llaves; ML-DSA-87 firma ese resumen **más** la firma Schnorr. Quitar o cambiar cualquiera de las dos invalida el gasto.

```rust
fn digest(pk: &PublicKey, msg: &[u8]) -> [u8; 48] {
    tagged(TAG, &[&pk.schnorr, &pk.mldsa, msg]).0 // "QTC-HYB-MSG-v1"
}

pub fn sign(&self, msg: &[u8]) -> Result<HybridSignature, CryptoError> {
    let pk = self.public();
    let d = digest(&pk, msg);
    let mut d32 = [0u8; 32];
    d32.copy_from_slice(d.get(..32).ok_or(CryptoError::InvalidSignature)?);
    let s = self.schnorr.sign(&d32)?;
    let m = self.mldsa.sign(&[&d[..], &s[..]].concat(), CTX)?; // CTX = "QTC-HYB-v1"
    Ok(HybridSignature { schnorr: s, mldsa: m })
}

/// Schnorr primero (24 µs) para rechazar basura barata antes de ML-DSA (~160 µs).
pub fn verify(pk: &PublicKey, msg: &[u8], sig: &HybridSignature) -> Result<(), CryptoError> {
    let d = digest(pk, msg);
    let mut d32 = [0u8; 32];
    d32.copy_from_slice(d.get(..32).ok_or(CryptoError::InvalidSignature)?);
    schnorr::verify(&pk.schnorr, &d32, &sig.schnorr)?;
    mldsa::verify(&pk.mldsa, &[&d[..], &sig.schnorr[..]].concat(), CTX, &sig.mldsa)
}
```

### 2. Verificación doble de ML-DSA-87 (`quantic-crypto/src/mldsa.rs`)

En 2026 hubo fallos que hacían aceptar firmas inválidas tanto en `ml-dsa` como en `libcrux-ml-dsa`. En mainnet una firma vale solo si las dos implementaciones la aceptan; un error en una de ellas puede rechazar una firma válida, nunca aceptar una falsa.

```rust
pub fn verify(pk: &[u8], msg: &[u8], ctx: &[u8], sig: &[u8]) -> Result<(), CryptoError> {
    if pk.len() != PK_LEN || sig.len() != SIG_LEN {          // 2592 / 4627 bytes
        return Err(CryptoError::InvalidSignature);
    }
    verify_primary(pk, msg, ctx, sig)?;                     // RustCrypto ml-dsa
    #[cfg(feature = "dual-verify")]
    verify_secondary(pk, msg, ctx, sig)?;                   // libcrux-ml-dsa (verificado formalmente)
    Ok(())
}

#[cfg(feature = "dual-verify")]
fn verify_secondary(pk: &[u8], msg: &[u8], ctx: &[u8], sig: &[u8]) -> Result<(), CryptoError> {
    use libcrux_ml_dsa::ml_dsa_87::{MLDSA87Signature, MLDSA87VerificationKey, verify};
    let pk: [u8; PK_LEN] = pk.try_into().map_err(|_| CryptoError::InvalidKey)?;
    let sig: [u8; SIG_LEN] = sig.try_into().map_err(|_| CryptoError::InvalidSignature)?;
    verify(&MLDSA87VerificationKey::new(pk), msg, ctx, &MLDSA87Signature::new(sig))
        .map_err(|_| CryptoError::InvalidSignature)
}
```

### 3. Verificación de una entrada (`quantic-script/src/verify.rs`)

```rust
pub fn verify_input(tx: &Transaction, index: usize, spent: &[TxOut], flags: ScriptFlags)
    -> Result<(), ScriptError>
{
    let input = tx.inputs.get(index).ok_or(ScriptError::BadWitness)?;
    let prev = spent.get(index).ok_or(ScriptError::BadWitness)?;
    let [leaf_b, path_b, sig_b] = input.witness.0.as_slice() else {
        return Err(ScriptError::BadWitness);
    };
    let leaf = Leaf::decode(leaf_b).ok_or(ScriptError::BadWitness)?;
    let path = parse_path(path_b).ok_or(ScriptError::BadWitness)?;
    let lh = leaf.hash();
    if root_from_path(&lh, &path) != Some(prev.commitment) {
        return Err(ScriptError::CommitmentMismatch);       // la hoja no es de esta salida
    }
    let msg = sighash(tx, index as u32, spent, &lh);
    match leaf {
        Leaf::Hybrid(pk) => { /* separa σ_schnorr (64 B) y σ_mldsa (4627 B) */
            hybrid::verify(&pk, &msg.0, &sig).map_err(|_| ScriptError::BadSignature) }
        Leaf::Recovery { params, pk } => {
            if !flags.recovery_active { return Err(ScriptError::RecoveryNotActive); }
            slhdsa::verify(params, &pk, &msg.0, RECOVERY_CTX, sig_b).map_err(|_| ScriptError::BadSignature)
        }
        Leaf::Unknown { .. } if flags.discourage_unknown_leaf => Err(ScriptError::NonStandardLeaf),
        Leaf::Unknown { .. } => Ok(()),                     // reservado para soft forks
    }
}
```

### 4. Transporte P2P híbrido (`quantic-crypto/src/kem.rs`, `quantic-p2p/src/transport/`)

Una ida y vuelta de 3.200 bytes. El secreto es seguro mientras X25519 **o** ML-KEM-1024 lo sea.

```rust
// ss = SHA3-256("QTC-KEM-v1" ‖ ss_mlkem ‖ ss_x25519 ‖ ct_x25519 ‖ pk_x25519)
pub async fn connect<S: AsyncRead + AsyncWrite + Unpin>(mut io: S, magic: [u8; 4])
    -> Result<Session<S>, TransportError>
{
    let (st, m1) = kem::Initiator::start()?;          // ek ML-KEM-1024 (1568) ‖ pk X25519 (32)
    io.write_all(&magic).await?;
    io.write_all(&m1).await?;
    let mut m2 = vec![0u8; kem::MSG2_LEN];             // ct (1568) ‖ pk X25519 (32)
    io.read_exact(&mut m2).await?;
    let ss = st.finish(&m2)?;
    let transcript = [magic.as_slice(), &m1, &m2].concat();
    let (send, recv, session_id) = keys(&ss[..], &transcript, true); // KMAC256
    let (r, w) = split(io);
    Ok(Session { reader: FrameReader::new(r, recv), writer: FrameWriter::new(w, send), session_id })
}
```

Cada trama es `AEAD(longitud) ‖ AEAD(carga)` con ChaCha20-Poly1305; la llave rota cada 2^20 tramas con KMAC256.

### 5. Minería fusionada (`quantic-consensus/src/auxpow.rs`)

```rust
pub fn check_auxpow(aux: &AuxPow, block_id: &Hash48, tag: &[u8], target: U256)
    -> Result<(), AuxPowError>
{
    // 1. "QNTCBLK:" + id de 48 B exactamente una vez en la coinbase de Bitcoin
    let pos = count_occurrences(&aux.parent_coinbase, tag);
    let [p] = pos.as_slice() else { return Err(AuxPowError::BadCommitment) };
    let start = p + tag.len();
    if aux.parent_coinbase.get(start..start + 48) != Some(&block_id.0[..]) {
        return Err(AuxPowError::BadCommitment);
    }
    // 2. la coinbase está en el bloque de Bitcoin (rama Merkle, índice 0)
    let mut h = sha256d(&aux.parent_coinbase);
    for sib in &aux.coinbase_branch { h = sha256d(&[h.0, sib.0].concat()); }
    if aux.parent_header.get(36..68) != Some(&h.0[..]) { return Err(AuxPowError::BadBranch); }
    // 3. el encabezado de Bitcoin cumple el objetivo de Quantic
    if !meets_target(&sha256d(&aux.parent_header), target) {
        return Err(AuxPowError::InsufficientWork);
    }
    Ok(())
}
```

### 6. Bloque adaptativo y tarifa base (`blocksize.rs`, `fees.rs`)

```rust
/// L = clamp(1,25 · mediana(720), 4 MB, 8 MB); zona libre P = clamp(mediana, 4 MB, 8 MB)
pub fn limits(recent: &[u64], p: &ChainParams) -> (u64, u64) {
    let w = recent.len().saturating_sub(p.block_median_window);
    let m = median(recent.get(w..).unwrap_or(&[]));
    let hard = (m.saturating_mul(5) / 4).clamp(p.min_block_bytes, p.max_block_bytes);
    let free = m.clamp(p.min_block_bytes, p.max_block_bytes);
    (hard, free)
}

/// Pierde subsidio · ((s − P)/P)², y esa parte se quema.
pub fn penalized_subsidy(subsidy: u64, size: u64, hard: u64, free: u64) -> Option<u64> {
    if size > hard { return None; }
    if size <= free || free == 0 { return Some(subsidy); }
    let (e, f) = ((size - free) as u128, free as u128);
    let penalty = (subsidy as u128) * e * e / (f * f);
    Some(subsidy.saturating_sub(penalty.min(subsidy as u128) as u64))
}

/// base' = base · (1 + (usado − objetivo)/objetivo/8); la base se quema, la propina va al minero.
pub fn next_base_fee(base: u64, used: u64, target: u64) -> u64 { /* ver archivo */ }
```

### 7. Elección de cadena (`quantic-consensus/src/reorg.rs`)

```rust
pub fn choose(active: &Branch, candidate: &Branch, max_reorg_depth: u64) -> ForkDecision {
    // rama oculta: su primer bloque llegó > 120 s después que el nuestro
    let withheld = candidate.first_seen > active.first_seen.saturating_add(WITHHOLD_GRACE_SECS);
    let needed = if withheld { active.work.saturating_mul(U256::from(2u8)) } else { active.work };
    if candidate.work <= needed { return ForkDecision::KeepActive; }
    if active.depth > max_reorg_depth { return ForkDecision::SafeMode; } // > 20: no seguirla a ciegas
    ForkDecision::Reorg
}
```

### 8. Validación de bloque (`quantic-consensus/src/validation.rs`)

`connect_block` no modifica el estado: comprueba entradas, madurez, montos, tarifa base y commit-reveal en orden, junta todas las verificaciones de firma y las corre en paralelo. Medido (M0-12, `cargo bench -p quantic-testkit --bench bloque --features dual-verify`): un bloque lleno de 8 MB tiene 1.067 entradas híbridas de \~7,5 KB; con verificación doble, `check_block` + `connect_block` tarda \~405 ms con 1 hilo (\~0,38 ms por entrada), \~132 ms con 4 y \~66 ms con 24, frente a 120 s de intervalo. La estimación previa era de \~0,5 ms por entrada y \~140 ms con 4 núcleos. Detalle en [benchmarks.md](benchmarks.md).

```rust
jobs.par_iter().try_for_each(|(ti, ii, spent)| {
    let tx = b.txs.get(*ti).ok_or(BlockError::Script(*ti, *ii))?;
    verify_input(tx, *ii, spent, flags).map_err(|_| BlockError::Script(*ti, *ii))
})?;
let base_sub = subsidy(ctx.height);
let sub = penalized_subsidy(base_sub, size, ctx.size_limits.0, ctx.size_limits.1)
    .ok_or(BlockError::TooLarge)?;
summary.burned = summary.burned.saturating_add(base_sub - sub);
if cb_out > sub.saturating_add(summary.tips) {
    return Err(BlockError::BadCoinbase);   // el minero cobra subsidio penalizado + propinas
}
```

### 9. Cartera: una semilla, tres familias de llaves (`quantic-wallet/src/keys.rs`)

```rust
pub fn from_mnemonic(phrase: &str, passphrase: &str) -> Result<Self, WalletError> {
    let m = Mnemonic::parse_in(Language::English, phrase).map_err(|_| WalletError::BadMnemonic)?;
    if m.word_count() != 24 { return Err(WalletError::BadMnemonic); }   // 256 bits
    let seed = Zeroizing::new(m.to_seed(passphrase));
    Ok(Self { master: Node::master(&seed[..]) })          // SLIP-0021: HMAC-SHA512
}

// m/"QTC-WALLET-v1"/moneda/cuenta/"qt-v1"/<esquema>/cambio/índice/<insumo> (SLIP-0027, docs/cartera.md)
pub fn keys(&self, path: &WalletPath, slh: slhdsa::Params) -> Result<AccountKeys, WalletError> {
    let m = self.mldsa_seed(path);                        // "ML-DSA-87"/…/"seed"
    let slh_seed = self.slh_seed(path, slh);              // "SLH-DSA-SHA2-256s"/…/"SK.seed"|"SK.prf"|"PK.seed"
    let (schnorr, _) = self.schnorr_key(path)?;           // "BIP-340"/…/"sk"/intento (extensión)
    /* … construye hybrid::SecretKey y la hoja de recuperación … */
}
```

Las direcciones son Bech32m de `versión ‖ compromiso de 48 B`: 88 caracteres en mainnet (`qt1q…`) y 89 en las redes de prueba (`tqt1q…`, `rqt1q…`), dentro del máximo de 90 de Bech32m.

## Calidad, CI, seguridad y licencias

Cada PR pasa por siete puertas automáticas antes de que una persona lo revise, y el código de consenso necesita además dos aprobaciones de `CODEOWNERS`.

### Integración continua (`.github/workflows/`)

| Trabajo | Qué comprueba | Cuándo |
| --- | --- | --- |
| `fmt-clippy` | `cargo fmt --check`, `cargo clippy -D warnings` | Cada PR |
| `test` | `cargo test --workspace` en Linux, macOS y Windows | Cada PR |
| `production-build` | Compila `quanticd` con RocksDB y verificación doble | Cada PR |
| `deny` | Licencias permitidas, avisos RustSec, crates retirados, orígenes | Cada PR |
| `vectors` | Los vectores de `spec/vectors/` no cambian (si cambian, es un hard fork) | Cada PR |
| `integration` | Red regtest de 4 nodos (`scripts/regtest-4-nodos.sh`) y monitoreo | Cada PR |
| `pruebas-red` | Reorganización y carga entre nodos reales (`reorg_red`, `carga_red`) | Cada PR |
| `simulacion` | Los modelos de `simulacion-red/` compilan | Cada PR |
| `fuzz` | 13 objetivos × 30 min (los de `fuzz/fuzz_targets/`) | Cada noche |
| `deny-diario` | `cargo deny` contra la base de avisos; si falla, abre un issue | Cada día |
| `intercambio-btc` | Intercambio QTIC↔BTC con bitcoind en regtest; opcional, no bloquea fusiones | PR que tocan la cartera o el script |
| `lanzamiento` | `quanticd --verificar-lanzamiento`; falla a propósito hasta el génesis | Solo a mano |
| `release` | Binarios para Linux x86/ARM y macOS, `SHA3-384SUMS-<objetivo>` (formato de `sha3sum -c`), atestación de procedencia | Al etiquetar `v*` |

### Pruebas

| Nivel | Dónde | Ejemplos que ya existen |
| --- | --- | --- |
| Unitarias | `#[cfg(test)]` en cada módulo | Vector NIST de SHA3-384, ASERT estable a tiempo, penalización de 6,25 % al 125 %, rama oculta necesita 2× trabajo |
| Propiedades | `proptest` | CompactSize ida y vuelta para todo `u64` |
| Integración | `crates/quantic-testkit/tests/` | Gasto híbrido de punta a punta; vectores de hash |
| Red | `docker/docker-compose.regtest.yml` | 4 nodos regtest (fase 0) |
| Rendimiento | `benches/` con Criterion | Verificación híbrida |
| Diferencial | fase 0 | Misma firma en `ml-dsa` y `libcrux-ml-dsa`; vectores Wycheproof y ACVP de NIST |
| Auditoría | `cargo clippy -- -W clippy::arithmetic_side_effects` | Revisión manual de toda aritmética en consenso antes de cada versión |

### Reglas de código

- `unsafe` prohibido en todo el workspace; `unwrap()` prohibido fuera de pruebas.
- Release con `overflow-checks = true` y `panic = "abort"`: si algo imposible pasa, el nodo se detiene en vez de seguir con un estado dudoso.
- Criptografía fijada con `=`; Dependabot la ignora y se actualiza a mano con dos revisiones.
- Todo secreto (semillas, llaves, secretos de sesión) usa `Zeroizing` y se borra de memoria al soltarse.
- El RPC escucha solo en `127.0.0.1` y compara el token en tiempo constante.

### Documentos de gobierno del repositorio

- `README.md`: qué es, cómo compilar, parámetros, estado pre-alfa.
- `SECURITY.md`: canal privado, 72 h de respuesta, divulgación a 90 días, prioridades.
- `CONTRIBUTING.md`: flujo de PR, checklist local, reglas de consenso.
- `docs/qip/`: toda mejora de consenso pasa por una QIP que debe justificar que no baja la seguridad.
- `CHANGELOG.md` en formato Keep a Changelog; versiones SemVer. Una versión mayor = hard fork.

### Licencia

MIT o Apache-2.0 a elección del usuario, como el resto del ecosistema Rust. Apache-2.0 aporta la cláusula de patentes, que importa en criptografía. `cargo-deny` rechaza dependencias con licencias fuera de la lista (MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0, CC0).

## Hoja de ruta y criterios de aceptación

El esqueleto ya cubre las reglas de consenso, la criptografía y el transporte; la fase 0 completa lo que falta para que dos nodos sincronicen una cadena real. Ninguna fase se adelanta: cada una tiene una puerta que debe cumplirse antes.

![Hoja de ruta: 4 etapas y 3 puertas](img/hoja-de-ruta.png)

> La imagen todavía muestra la puerta antigua de la fase 0 (la auditoría externa). Vale la lista
> de abajo: la auditoría externa pasó a la puerta de la fase 1
> ([ADR 0010](adr/0010-auditoria-puerta-mainnet.md)).

Propuesta de hoja de ruta; sin fechas hasta estimar la fase 0. Cada fase empieza solo cuando su puerta se cumple.

1. **Fase 0 · Núcleo completo.** Índice de bloques, sincronización por encabezados, bloques compactos, poda, RPC completa con `getauxblock`. Pruebas diferenciales de ML-DSA (Wycheproof, ACVP), red regtest de 4 nodos, benchmarks reales.
   - *Puerta:* pruebas propias y CI en verde en el commit que se lance, autorrevisión de `docs/auditoria/` al día, `--verificar-lanzamiento` sin pendientes y autorización explícita del responsable. Sin auditoría externa ([ADR 0010](adr/0010-auditoria-puerta-mainnet.md)).
2. **Fase 1 · Testnet pública.** Minería fusionada con la testnet de Bitcoin, ceremonia de checkpoints de prueba, límite adaptativo medido. Carteras de terceros, explorador de bloques, pools piloto.
   - *Puerta:* 3 meses sin división de consenso, primera auditoría externa (`crypto`, `script`, `consensus` y `chainstate`) y segunda, ambas sin hallazgos críticos abiertos, pools con ≥ 10 % del hashrate de BTC comprometidos.
3. **Lanzamiento de mainnet.** Génesis, ceremonia de 7 custodios, checkpoints horarios, verificación doble obligatoria. Bloques de 120 s con límite 4–8 MB, 7 confirmaciones por defecto.
   - *Puerta:* GHOSTDAG validado en testnet y QIP aprobada (Falcon-1024 solo con FIPS 206 publicado).
4. **Fases 2 y 3 del diseño.** Fase 2: GHOSTDAG con bloques de 1 MB cada 10 s y ML-DSA-87; Falcon-1024 cuando esté estandarizado. Fase 3: prueba STARK por bloque, solo con parámetros de seguridad demostrables.

### Tareas de la fase 0

Los identificadores M0-n son los que citan los comentarios del código.

- [x] **M0-1** Índice de bloques con trabajo acumulado y punta activa (`quantic-chainstate/src/index.rs`), conectado a `reorg::choose` y al modo seguro.
- [x] **M0-2** Sincronización por encabezados con localizador y descarga paralela de bloques.
- [x] **M0-2.1** Retransmisión de transacciones por wtxid (retraso Poisson, topes por par, huérfanas) y mempool al día con la cadena.
- [x] **M0-3** Bloques compactos obligatorios (ids cortos SipHash de 8 B, `getblocktxn`).
- [x] **M0-4** Poda (mínimo 2 días de bloques, 11.520 MB) y modo archivo.
- [x] **M0-5** Gestor de salientes: ≥ 10 conexiones, ≤ 2 por /16, persistencia de direcciones.
- [x] **M0-5.1** Arranque sin pares: semillas DNS con DNSSEC, lista fija de respaldo y sembrador `quantic-seeder`.
- [x] **M0-6** Mempool con paquetes padre-hijo (CPFP), full-RBF y estimador de tarifas.
- [x] **M0-7** RPC restante: `getblock`, `getrawtransaction`, `estimatefee`, `getpeerinfo`, `getcheckpointstatus`.
- [x] **M0-8** `getauxblock` / `submitauxblock` y guía para pools (formato del compromiso en la coinbase).
- [x] **M0-9** Difusión, almacenamiento y aplicación de checkpoints; herramienta de firma para custodios con llaves fuera de línea.
- [x] **M0-10** Pruebas diferenciales y vectores Wycheproof/ACVP para ML-DSA-87, SLH-DSA y ML-KEM-1024.
- [x] **M0-11** Red regtest de 4 nodos en Docker con pruebas de reorganización, partición y modo seguro.
- [x] **M0-12** Benchmarks reales de verificación por bloque; ajustar la estimación de \~140 ms.

### Tareas L2: la L1 lista para capas 2 sin hard fork

Ver [l2.md](l2.md). Todo lo que no entra acá queda para QIP, por soft fork.

- [x] **L2-1** Bloqueos por tiempo absolutos y relativos en consenso (C20, C21).
- [x] **L2-2** Versiones de hoja extensibles: una versión desconocida acepta cualquier testigo ([QIP-0001](qip/0001-registro-de-hojas.md)).
- [x] **L2-3** Hoja de política 0x03 (k-de-n híbrida, `after`, `older`, hashlock; C22) y costo por firma (C23).
- [x] **L2-4** Tarifa base cobrada al bloque (C10) y paquetes 1+1 por debajo de la base.
- [x] **L2-5** Extensiones de transacción (C24) y sighash `QTC-SH-EXT-v1` ([QIP-0002](qip/0002-extensiones.md)).
- [x] **L2-6** Documento [l2.md](l2.md) y prueba de canal, HTLC e intercambio atómico en regtest.
- [ ] QIP de tokens nativos (clase `0x0001`, borrador).
- [ ] QIP de PTLC post-cuántico, cuando haya un esquema revisado.

### Cómo empezar con el repositorio

```bash
git clone https://github.com/andres31416YT/quantic && cd quantic
cargo test --workspace                       # 26 pruebas
cargo run -p quantic-node --bin quanticd -- --network regtest
cargo build --release -p quantic-node --features production   # requiere clang y libclang
```

Pendiente: un segundo revisor en `CODEOWNERS` para cumplir la regla de dos revisiones en consenso.
