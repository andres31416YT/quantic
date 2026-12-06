# Modelo de amenazas

| Amenaza | Defensa | Dónde |
| --- | --- | --- |
| Computadora cuántica rompe ECDSA/Schnorr | ML-DSA-87 obligatoria en cada gasto | `hybrid.rs` |
| Rotura futura de retículos (ML-DSA) | Hoja SLH-DSA + válvula de emergencia; Falcon-1024 en fase 2 | `leaf.rs` |
| Robo en mempool tras revelar llaves | Commit-reveal latente con la regla del **commit más antiguo**: un commit hecho después de ver las llaves nunca gana, aunque el dueño tarde en minar | `commit_reveal.rs`, `quantic-chainstate/src/lib.rs` |
| Fallo de implementación de ML-DSA | Verificación doble con dos librerías | `mldsa.rs` |
| 51 % por alquiler de SHA-256 | Minería fusionada, checkpoints, reorg ≤ 20, penalización de bloques ocultos | `auxpow.rs`, `reorg.rs` |
| Grabar ahora, descifrar después (tráfico P2P) | X25519 + ML-KEM-1024 | `kem.rs` |
| Eclipse | ≥ 10 salientes, diversidad /16 | `addrman.rs` |
| Spam para subir el bloque | Penalización cuadrática y tarifa base quemada | `blocksize.rs`, `fees.rs` |
| Custodios de checkpoints coludidos | 5 de 7, caducidad anual, retiro programado | `checkpoint.rs` |

## Commit-reveal: qué cubre y qué no

Con la válvula de emergencia activa, gastar la hoja A exige que el commit pendiente **más antiguo** de su clave (`H("Quantic/commit-key" ‖ hash_hoja)`) sea el de esa transacción y tenga ≥ 21 bloques.

**Cubre:**
- El robo de quien rompe las llaves al verlas en el mempool. Su commit siempre es más nuevo que el del dueño, que se hizo antes de revelar nada.
- La demora: con la regla anterior bastaba un commit con profundidad, así que un atacante podía competir si la revelación del dueño tardaba en minarse. Ahora no.

**No cubre** (el atacante necesita conocer la hoja antes del commit del dueño):
- **Hojas ya reveladas**, es decir, direcciones reutilizadas: el `hash_hoja` es público desde el primer gasto, y un atacante puede adelantar su commit al próximo del dueño. Con la válvula activa, una dirección ya usada no es segura. Las carteras deben usar una dirección nueva por recepción.

**Otros límites:**
- La revelación queda fija desde el commit: `C` ata el txid, así que no se le puede subir la tarifa. Si la tarifa base sube por encima de lo que paga, espera a que baje; un hijo que pague por ella (CPFP) también sirve.
- Cada commit sirve para una sola transacción y se consume al usarse.
- Se guardan hasta 8 commits pendientes por clave; los que llegan después se ignoran. Eso acota el índice frente a quien inunde de commits una hoja conocida.
- Dos revelaciones de la misma hoja en un mismo bloque: la segunda se rechaza.
- La válvula todavía no tiene mecanismo de activación: `emergency_from_height` es `None` en todas las redes.

