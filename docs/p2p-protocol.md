# Protocolo P2P

- TCP, puerto 9733 (mainnet), 19733 (testnet), 29733 (regtest).
- Apretón de manos híbrido X25519 + ML-KEM-1024 (`quantic-p2p/src/transport`). Sin modo en claro.
- Tramas: AEAD(longitud) ‖ AEAD(carga), ChaCha20-Poly1305, nonce = contador, rotación cada 2^20 tramas.
- Mensajes: `version`, `verack`, `ping`, `pong`, `inv`, `getdata`, `getheaders`, `headers`,
  `block`, `tx`, `cmpctblock` (obligatorio), `checkpoint`.
- Mínimo 10 salientes, máximo 2 por /16; 117 entrantes.
- Sincronización: primero encabezados (con validación de PoW/AuxPoW), luego bloques en paralelo
  desde varios pares; checkpoints firmados acotan la rama válida.
