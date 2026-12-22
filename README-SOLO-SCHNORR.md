# ⚠️ RAMA EXPERIMENTAL `experimental/solo-schnorr`: NO ES SEGURA

Esta rama existe **solo** como grupo de control para la medición de la tesis
(`medicion/README.md`). **Nunca se fusiona, no tiene PR y no se usa con monedas reales.**

- La hoja 0x01 lleva solo la llave Schnorr y se firma solo con Schnorr (BIP-340). **No tiene
  ninguna defensa post-cuántica:** una computadora cuántica suficiente podría falsificar sus firmas.
- El costo mínimo por firma ML-DSA (C23) no se aplica a la hoja 0x01.
- `quanticd` de esta rama **se niega a arrancar fuera de regtest**.
- Las pruebas, los vectores y los KAT de la hoja 0x01 y de la firma híbrida **fallan a propósito**
  en esta rama: describen el protocolo de verdad, que aquí no se cumple.

Cambios respecto de `medicion/piloto`: `quantic-crypto/src/hybrid.rs`, `quantic-script/src/leaf.rs`,
`quantic-script/src/verify.rs` y `quantic-node/src/main.rs`, marcados con `EXPERIMENTAL solo-schnorr`.
