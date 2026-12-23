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

- **Puente con la cadena base (`puente`, § 5 y § 6 del diseño):** la salida puente
  `{ 11 de 15 } O { 5 de 7 del consejo Y older(T_r) }`, la dirección de depósito de cada cuenta
  `{ 11 de 15 } O { la cuenta Y older(T_d) }`, la transacción de lote (barrido, retiros, salida
  puente nueva y raíz en `0x0002`), el reembolso y la emergencia, todo con la hoja 0x03 que ya
  existe. Lo usan igual la federación (`proponer`, firmar, `completar`) y un verificador
  (`verificar`, que reconstruye el puente desde lo publicado). Lo que hay que saber de la cadena
  llega por el trait `Hechos`; en las pruebas lo responde un nodo regtest por RPC.

**La invariante del puente:** la salida puente vale siempre al menos lo que debe la L2, es decir, los
saldos más los depósitos barridos sin acreditar. Un lote que la rompería no se arma, y un verificador
lo rechaza. La tarifa de la cadena base sale del sobrante del puente (lo que aporta la federación
al crearlo, por encima de la deuda), nunca del saldo de los usuarios: si no alcanza, no hay lote.

**Parámetros por red:** en mainnet no hay puente. En testnet solo valen los decididos: 11 de 15,
consejo 5 de 7 sin llaves en común, `T_r` de 90 días, `T_d` de 14 días y `C_dep` de 30. En regtest
se aceptan plazos en bloques, para poder llegar a ellos en una prueba, pero nunca menos de 21
confirmaciones, ni llaves compartidas con el consejo, ni un `T_d` que no deje barrer a tiempo.

**Qué no tiene, a propósito:** fondos reales, servicio en red ni persistencia. Nada de esto es
consenso, y el nodo no lo usa. Como el diseño, es solo para testnet y regtest. El servicio y la
persistencia están aparte, en [`l2-servicio`](../l2-servicio) ([docs/l2/servicio.md](../docs/l2/servicio.md)),
solo para regtest.

```sh
cargo build -p quantic-node   # las pruebas del puente arrancan quanticd regtest
cargo test -p quantic-l2-federada
```

Las pruebas del puente (`tests/puente_regtest.rs`) usan nodos regtest efímeros en 127.0.0.1 que
se apagan al terminar:

- depósito, barrido, acreditación a las 30 confirmaciones (no a las 29), transferencia, retiro y un
  verificador que reconstruye todo desde lo publicado y no acepta un lote con menos de 21;
- doble acreditación (en el mismo lote y en otro), montos y cuentas que no cuadran, barridos
  repetidos y publicaciones alteradas;
- la invariante: sin sobrante no hay barrido, un retiro no deja al puente debiendo, y nada por
  debajo del mínimo de D5;
- reembolso: no antes de `T_d`, sí después si no hubo barrido, nunca después del barrido, y la
  federación deja de barrer cuando ya no hay margen;
- firmas: 10 de 15 no alcanzan, ni una repetida, ni el consejo o un usuario; un testigo armado a
  mano con 10 firmas, o con una firma cambiada, lo rechaza el nodo;
- retiro repetido (nonce), la misma transacción de lote otra vez y una firma de otra federación;
- emergencia: no antes de `T_r`, un lote nuevo reinicia el plazo, 4 del consejo no alcanzan, la
  federación no la firma, y reparte según el último estado;
- reorganización: el barrido se pierde con la red partida, no se acredita hasta que vuelve a tener
  30 confirmaciones, y los dos lados de la red ven lo mismo.

Las pruebas cubren casos válidos e inválidos: firma ajena, alterada o de otra federación, nonce
repetido, montos en cero, falta de fondos, desbordes, el tope de monedas, depósitos repetidos,
depósitos sin barrido firme (también en la cadena del verificador), configuraciones con menos de 21
confirmaciones o un umbral imposible, y lotes con raíces, números o encabezados anteriores que no
cuadran. Cada transacción o lote inválido deja el estado igual. Las 26 mutaciones que se probaron
a mano rompen alguna prueba.
