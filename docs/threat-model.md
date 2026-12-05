# Modelo de amenazas

| Amenaza | Defensa | Dónde |
| --- | --- | --- |
| Computadora cuántica rompe ECDSA/Schnorr | ML-DSA-87 obligatoria en cada gasto | `hybrid.rs` |
| Rotura futura de retículos (ML-DSA) | Hoja SLH-DSA + válvula de emergencia; Falcon-1024 en fase 2 | `leaf.rs` |
| Robo en mempool tras revelar llaves | Commit-reveal latente | `commit_reveal.rs` |
| Fallo de implementación de ML-DSA | Verificación doble con dos librerías | `mldsa.rs` |
| 51 % por alquiler de SHA-256 | Minería fusionada, checkpoints, reorg ≤ 20, penalización de bloques ocultos | `auxpow.rs`, `reorg.rs` |
| Grabar ahora, descifrar después (tráfico P2P) | X25519 + ML-KEM-1024 | `kem.rs` |
| Eclipse | ≥ 10 salientes, diversidad /16 | `addrman.rs` |
| Spam para subir el bloque | Penalización cuadrática y tarifa base quemada | `blocksize.rs`, `fees.rs` |
| Custodios de checkpoints coludidos | 5 de 7, caducidad anual, retiro programado | `checkpoint.rs` |
