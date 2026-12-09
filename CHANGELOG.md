# Cambios

Formato: [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/). Versionado: SemVer.

## [Sin publicar]
### Seguridad
- `serde_json` 1.0.154 → 1.0.157: RUSTSEC-2026-0650 (un `Value` de entrada no confiable puede
  desbordar la pila; afecta al RPC), RUSTSEC-2026-0649 y RUSTSEC-2026-0659. `serde` 1.0.229
  (retirada de crates.io) → 1.0.230.
- CI: `cargo deny` diario sobre `main` (`deny-diario.yml`); si falla abre un issue `seguridad`.

### Añadido
- Esqueleto del workspace con 13 crates, firma híbrida Schnorr + ML-DSA-87, AuxPoW, ASERT,
  bloque adaptativo, tarifa base quemada, checkpoints 5 de 7, transporte X25519 + ML-KEM-1024.
- `.dockerignore`: el contexto de Docker ya no incluye `target/`.
- `simulacion-red/`: modelos en Python que fijaron los parámetros de la red, con sus figuras,
  resultados, README y dependencias fijadas; CI comprueba que los scripts compilan.

### Cambiado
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
