# Benchmarks (M0-12)

## Verificación de un bloque lleno

`crates/quantic-testkit/benches/bloque.rs` arma un bloque de 8 MB (el máximo de consenso) con
transacciones de una entrada híbrida (Schnorr + ML-DSA-87), todas firmadas de verdad. Mide
`check_block` + `connect_block`, que es lo que hace el nodo para aceptar un bloque. El UTXO está
en memoria, así que se mide la CPU y no el disco.

```sh
cargo bench -p quantic-testkit --bench bloque                         # una implementación de ML-DSA
cargo bench -p quantic-testkit --bench bloque --features dual-verify  # producción: RustCrypto + libcrux
```

### Resultados

Medido el 7 de diciembre de 2026 en un Intel Core i9-14900HX (24 hilos, WSL2), compilado en
release. El bloque tiene 7.996.389 B y 1.067 entradas (unos 7,5 KB por entrada).

| Hilos | Verificación simple | Verificación doble (producción) |
|---:|---:|---:|
| 1 | 286 ms (0,27 ms/entrada) | 405 ms (0,38 ms/entrada) |
| 2 | 163 ms | 210 ms |
| 4 | 96 ms | 132 ms |
| 24 | 51 ms | 66 ms |

### Lectura

- **La estimación de la especificación se confirma:** ~140 ms con 4 núcleos y verificación doble
  (medido: 132 ms). Por entrada sale mejor de lo estimado: 0,38 ms contra 0,5 ms.
- **Margen:** con 1 hilo, en esta máquina, un bloque lleno tarda 0,4 s, un 0,3 % del intervalo de
  120 s. Una CPU 4 o 5 veces más lenta, como una placa ARM chica, seguiría por debajo de 2 s con
  un núcleo.
- La verificación doble cuesta un **~40 %** más que la simple. Es el precio de exigir que dos
  implementaciones independientes acepten cada firma ML-DSA (ver ADR-0003).
- Pasar de 4 a 24 hilos no escala igual. Parte del trabajo es secuencial: decodificar, revisar
  montos y armar las tareas.

## Peor bloque por firmas: hoja 0x01 contra hoja 0x03 (L2-3)

`crates/quantic-testkit/benches/peor_bloque.rs` arma los dos bloques de 8 MB que más firmas
ML-DSA-87 meten, todas firmadas de verdad:

- **0x01:** entradas de hoja sola (prueba vacía, la entrada más chica posible), 108 por tx.
- **0x03:** entradas 12-de-12 de hoja sola, 9 por tx, y el hueco final lleno con entradas 0x01.

```sh
cargo bench -p quantic-testkit --bench peor_bloque --features dual-verify
QTC_COSTO_FIRMA=7380 cargo bench -p quantic-testkit --bench peor_bloque --features dual-verify
```

La variable `QTC_COSTO_FIRMA` arma el bloque 0x03 respetando la regla de costo por firma (C23).
El de la hoja 0x01 sale idéntico con o sin regla.

Medido el 8 de diciembre de 2026 en el mismo i9-14900HX, verificación doble:

| Bloque | Firmas | 1 hilo | 4 hilos | Todos (24) |
|---|---:|---:|---:|---:|
| 0x01 | 1 083 | 405–415 ms | 127–130 ms | 60–77 ms |
| 0x03 sin la regla C23 | 1 085 (+0,18 %) | 384 ms | 120 ms | 73 ms |
| 0x03 con la regla C23 | 1 083 | 379–385 ms | 120–121 ms | 67–74 ms |

- **Sin la regla, la 0x03 salía peor:** 2 firmas más por bloque. Cada firma de la 0x03 trae su
  llave y su firma (7 315 B), pero el resto de la entrada se reparte entre 12 firmas. Queda un
  0,11 % más densa que la 0x01 (7 371,75 B contra 7 380 B por firma).
- **Con la regla, empata:** 1 083 firmas en los dos.
- Por tiempo, la 0x03 sale más rápida con 1 y 4 hilos (−7 % y −6 %). La 0x01 calcula más
  sighash: 108 entradas por tx, y el sighash de cada una recorre toda la tx.
- Con todos los hilos el ruido manda (WSL, núcleos P y E): la misma medición varió entre 60 y
  77 ms en la 0x01. En la primera corrida, la 0x03 sin la regla tardó 73 ms contra 60 ms de la
  0x01. Desde L2-3, las `k` firmas de una entrada 0x03 se verifican en paralelo; antes, una
  entrada 12-de-12 era una tarea 12 veces más larga. En tres corridas intercaladas de 15 s, con
  la regla, salió 67–74 ms la 0x03 contra 73–77 ms la 0x01.

## Firma híbrida suelta

`crates/quantic-crypto/benches/firmas.rs`: una verificación híbrida Schnorr + ML-DSA-87.

```sh
cargo bench -p quantic-crypto --bench firmas
cargo bench -p quantic-crypto --bench firmas --features dual-verify
```

## Repetir y comparar

Los números dependen de la máquina. Para comparar dos versiones del código, corre los dos
comandos en la misma máquina, sin otra carga. criterion guarda la corrida anterior en
`target/criterion/` y marca las diferencias significativas.
