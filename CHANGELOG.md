# Cambios

Formato: [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/). Versionado: SemVer.

## [Sin publicar]
### Añadido
- Esqueleto del workspace con 13 crates, firma híbrida Schnorr + ML-DSA-87, AuxPoW, ASERT,
  bloque adaptativo, tarifa base quemada, checkpoints 5 de 7, transporte X25519 + ML-KEM-1024.
- `.dockerignore`: el contexto de Docker ya no incluye `target/`.
- `simulacion-red/`: modelos en Python que fijaron los parámetros de la red, con sus figuras,
  resultados, README y dependencias fijadas; CI comprueba que los scripts compilan.

### Cambiado
- Parámetros S1–S13 fijados antes del génesis (S4 sigue abierto hasta la ceremonia): vida media de
  ASERT 12 h (antes 2 días), espera del commit 21 bloques (antes 12), hoja de recuperación
  SLH-DSA-SHA2-256s (antes 192s), objetivo de la tarifa base 6,4 MB en bytes del bloque
  (`fees::base_fee_target`). Emisión, `MAX_MONEY`, adelanto del reloj y umbrales de la cartera sin
  cambios de valor.
- Ticker QTIC (antes QTC, que ya usa Quantus Network en SLIP-0044). Direcciones `qt1…` / `tqt1…` /
  `rqt1…` (antes `qtc1…`) y bytes mágicos P2P `QTI\x01`–`\x03`. Las etiquetas criptográficas
  `QTC-*-v1` no cambian.

### Corregido
- `quanticd` expande `~` en `datadir`; antes creaba una carpeta llamada `~` en el directorio actual.
- `quanticd` escribe el token RPC en `<datadir>/.cookie` (0600 en Unix); antes no lo guardaba
  y no había forma de autenticarse en el RPC.
- `quantic-cli` dice que el token fue rechazado en vez de "error decoding response body".
- Imagen Docker: la carpeta de datos pertenece al usuario `quantic`; los nodos fallaban al abrir RocksDB.
- Fuzzing nocturno: corre con `cargo +nightly`; con el toolchain fijado en 1.97 nunca compilaba.
- Publicación: `scripts/*.sh` son ejecutables y las sumas SHA3-384 van en un archivo por objetivo,
  en formato de `sha3sum -c`.

### Seguridad
- `ruint` >= 1.20 por RUSTSEC-2026-0220.
