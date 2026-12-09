# Vectores de prueba de criptografía post-cuántica (M0-10)

Los usa `crates/quantic-crypto/src/kat.rs`. Las pruebas pasan por las mismas funciones que usa el
nodo (`mldsa::verify`, `SecretKey::from_seed`, `kem::encapsulate`, `slhdsa::verify`…), no por las
bibliotecas directamente.

## Procedencia

- **ACVP**, del NIST: [`usnistgov/ACVP-Server`](https://github.com/usnistgov/ACVP-Server), commit
  `c719d09ba78c58c8a2083f0967c23fafb2e088bc`, archivos `gen-val/json-files/<carpeta>/internalProjection.json`.
  Dominio público (obra del gobierno de EE. UU.). Se dejaron solo los grupos de nuestros
  parámetros y se quitaron campos que no se usan, como las llaves privadas expandidas (ver tabla).
- **Wycheproof**, de C2SP: [`C2SP/wycheproof`](https://github.com/C2SP/wycheproof), commit
  `c0cfeee0654850a5f407628a00381e6e685227cd`, carpeta `testvectors_v1/`. Licencia Apache-2.0. Copiados sin cambios: solo se les
  antepuso `wycheproof_` al nombre.

| Archivo | Origen | Qué se dejó |
|---|---|---|
| `acvp_mldsa87_keygen.json` | ACVP `ML-DSA-keyGen-FIPS204` | ML-DSA-87; `sk` quitado |
| `acvp_mldsa87_sigver.json` | ACVP `ML-DSA-sigVer-FIPS204` | ML-DSA-87, interfaz externa, pura; `sk` quitado |
| `acvp_mlkem1024_encapdecap.json` | ACVP `ML-KEM-encapDecap-FIPS203` | ML-KEM-1024: encapsulación y chequeo de la llave de encapsulación; `dk` quitado |
| `acvp_mlkem1024_keygen.json` | ACVP `ML-KEM-keyGen-FIPS203` | ML-KEM-1024 |
| `acvp_slhdsa_keygen.json` | ACVP `SLH-DSA-keyGen-FIPS205` | SLH-DSA-SHA2-256s y SHA2-192s |
| `acvp_slhdsa_sigver.json` | ACVP `SLH-DSA-sigVer-FIPS205` | SLH-DSA-SHA2-256s y SHA2-192s, interfaz externa, pura; `sk` y `additionalRandomness` quitados |
| `wycheproof_mldsa_87_sign_seed_test.json` | Wycheproof `mldsa_87_sign_seed_test.json` | completo |
| `wycheproof_mldsa_87_verify_test.json` | Wycheproof `mldsa_87_verify_test.json` | completo |
| `wycheproof_mlkem_1024_encaps_test.json` | Wycheproof `mlkem_1024_encaps_test.json` | completo |
| `wycheproof_mlkem_1024_keygen_seed_test.json` | Wycheproof `mlkem_1024_keygen_seed_test.json` | completo |
| `wycheproof_mlkem_1024_test.json` | Wycheproof `mlkem_1024_test.json` | completo |

## Sumas SHA3-384

```
05d8f4591bc4410a7e1dd83fc881dedd3b71110ea6f7c15c649ddbe5af6d5f3993857b4fdaac8dadbe795b2fc6f4373c  acvp_mldsa87_keygen.json
b6df75a3370eeeed96517ab2c789a8b0dc6d156b59a20de249de19fed3de3f18381577b6510ab3beaa5c28a22f59d06a  acvp_mldsa87_sigver.json
fd1b26b6bfcabea41589c89d221ace55b6bd302f4feec971c1c5627c285678936abe55e6786ce7a9e44869469ac61825  acvp_mlkem1024_encapdecap.json
9b6f435194c0aab6018edb5fc1a492f20503c7011d8134dfe41e6540a0cd27ac9b0eecfff4991cc67f2a059a66391b3c  acvp_mlkem1024_keygen.json
3f550029a84bc6802777a251782117f6fde88e228cd64a1f0b25b66c011b337427d0f7f1b8ea6a96043dde85c4e443e0  acvp_slhdsa_keygen.json
f9d8d3be39299dfd707ad2b29878e08451ea168cbb26897c0776e1ce5b9d4f18480fa259f8dd861866fb87fc195bc4ee  acvp_slhdsa_sigver.json
1b0bc5e9f570200ccf0278c66ac4a8adc576b2836eb244560b37838281884c022da61ce74881c0a4af90e76d97f5eae1  wycheproof_mldsa_87_sign_seed_test.json
16b66af6cd9b61f506b4817efa019991765527f6f8d58fb20cde2cad2a78f76bbb9759db2abedb903aeda3d1b57e516d  wycheproof_mldsa_87_verify_test.json
5a325703e871db6920361909e9b7ab498ac8318c6704e0a04229740b5297bae63634f79439b7464cf9d0a1a2009fd89f  wycheproof_mlkem_1024_encaps_test.json
7dfd1c1b8c3cddf9cb8cd4423ccf32389acfa0598b791aa75b0f846a2a27bc24841e9f0657008760c363dabe9ea04072  wycheproof_mlkem_1024_keygen_seed_test.json
03ac1c684ffc074a9a3caa880d9ce9b3d9099e575e3267243a105108efd3cf6f4ddc3f015ddf96cdae051f9ca72af4dd  wycheproof_mlkem_1024_test.json
```

## Qué se comprueba

| Esquema | Prueba | Casos |
|---|---|---|
| ML-DSA-87 | generación de llaves desde la semilla (ACVP) | 25 |
| ML-DSA-87 | verificación con contexto (ACVP) | 15 |
| ML-DSA-87 | verificación: casos límite, pistas mal codificadas, normas, largos (Wycheproof) | 241 |
| ML-DSA-87 | firma determinista desde la semilla, byte a byte, y armado de M' (Wycheproof; se saltan los 17 de la interfaz interna, que no exponemos) | 96 |
| ML-KEM-1024 | generación de llaves desde `d ‖ z` (ACVP y Wycheproof) | 25 + 100 |
| ML-KEM-1024 | encapsulación y chequeo de módulo de la llave (ACVP y Wycheproof) | 35 + 269 |
| ML-KEM-1024 | decapsulación con rechazo implícito (Wycheproof) | 202 |
| SLH-DSA-SHA2-256s/192s | generación de llaves y verificación con contexto (ACVP) | 20 + 28 |

Con `--features dual-verify` se suma la **prueba diferencial**: RustCrypto (`ml-dsa`) y libcrux
(`libcrux-ml-dsa`) tienen que dar el mismo veredicto en los 241 casos de Wycheproof y en más de
10.000 alteraciones de esas firmas y llaves. El fuzzing `mldsa_differential` busca lo mismo con
alteraciones guiadas por cobertura.

Para actualizar los vectores: bajar los archivos del commit nuevo, recortarlos igual, actualizar
las sumas y los commits de este archivo, y correr `cargo test -p quantic-crypto --features dual-verify`.
