# quantic-l2-federada (prototipo)

Prototipo de la L2 federada de [`docs/l2/federada.md`](../docs/l2/federada.md). Contiene:

- **Estado en memoria:** cuentas (saldo y nonce) indexadas por el `key_hash` de su llave híbrida,
  depósitos ya acreditados y la configuración de la federación, con su raíz de Merkle (SHA3-384).
- **Transacciones:** transferencia y retiro, con la firma híbrida del nodo (Schnorr + ML-DSA-87,
  `quantic_crypto::hybrid`) sobre un mensaje que incluye el id de la federación. Y depósito, sin firma.
- **Lotes:** armado y verificación. El encabezado es el de `QTC-L2-BATCH-v1` sin cambios y se
  comprueba con los vectores de `spec/vectors/lote_l2.json`.

- **Depósitos (D4):** un depósito se acredita solo si su barrido tiene las confirmaciones que pide la
  configuración (lo decidido son 30, D4), y nunca menos de 21, una más que la reorganización
  máxima del consenso. Así, un depósito acreditado ya no se puede reembolsar. La vista de la cadena base llega por el trait
  `CadenaBase`; en las pruebas es una tabla en memoria.

**Qué no tiene, a propósito:** puente con la cadena base, fondos reales, servicio en red, persistencia
ni firmas de la federación. Nada de esto es consenso, y el nodo no lo usa. Como el diseño, es solo
para testnet y regtest.

```sh
cargo test -p quantic-l2-federada
```

Las pruebas cubren casos válidos e inválidos: firma ajena, alterada o de otra federación, nonce
repetido, montos en cero, falta de fondos, desbordes, el tope de monedas, depósitos repetidos,
depósitos sin barrido firme (también en la cadena del verificador), configuraciones con menos de 21
confirmaciones o un umbral imposible, y lotes con raíces, números o encabezados anteriores que no
cuadran. Cada transacción o lote inválido deja el estado igual. Las 26 mutaciones que se probaron
a mano rompen alguna prueba.
