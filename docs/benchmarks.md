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
