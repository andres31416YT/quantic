# Vectores externos

Copias sin modificar de vectores publicados por terceros. Las pruebas de Quantic comprueban que
nuestra implementación los reproduce. No se regeneran: para actualizarlos se vuelve a
descargar el archivo y se anota aquí el commit nuevo.

| Archivo | Origen | Commit | SHA-256 del archivo |
|---|---|---|---|
| `slip-0027.json` | [`satoshilabs/slips`](https://github.com/satoshilabs/slips), `slip-0027/vectors.json` (generado por `slip-0027/testvectors.py`) | `d575f2d59bc5c2dd965573cd71d5a71568f0e760` | `34bc44c04c256c28c6de7314795b9f60d38a745f4c25dfc56c179f00b944de4d` |

Licencia de `slip-0027.json`: [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/),
la del repositorio `satoshilabs/slips`. Autores de SLIP-0027: Andrew R. Kozlik y Petr Sušil
(SatoshiLabs). Se distribuye sin cambios.

Qué se comprueba (`crates/quantic-testkit/tests/vectores.rs`):

- en los 148 casos, todos los valores de entrada (346), derivados con nuestra implementación de
  SLIP-0021 desde la semilla del documento;
- en los casos de `ML-DSA-87`, `SLH-DSA-SHA2-256s` y `SLH-DSA-SHA2-192s`, también el
  `public_key_hash` (SHA-256 de la llave pública) con nuestras implementaciones de FIPS 204 y
  FIPS 205.
