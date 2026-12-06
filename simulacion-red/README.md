# Simulación de red

Modelos en Python que fijaron los parámetros de Quantic: tamaño e intervalo de bloque,
defensas contra doble gasto, costo de las medidas post-cuánticas, tarifas y minería fusionada.
Son la base cuantitativa de la [especificación](../docs/especificacion-repositorio.md) y del
[informe de la simulación](https://claude.ai/artifact/YC4MvCbj86PeJQNiQvh5id).
No forman parte del nodo: nada del workspace de Rust depende de ellos.

## Ejecutar

```bash
python3 -m venv .venv && . .venv/bin/activate
pip install -r requirements.txt
python3 simulacion.py resultados          # figuras 1–7 y resultados.json
python3 defensas.py resultados            # o cualquier otro script de la tabla
```

Cada script escribe en la carpeta que recibe (por defecto `resultados/`) y sobrescribe lo que
haya. Las semillas aleatorias están fijas, así que los modelos repiten sus números; solo
cambian los tiempos medidos (`bench_firmas.py`, `evaluacion_pq.py` y los de ML-KEM en
`mejoras.py`), que dependen de la máquina.

## Qué hace cada script

| Script | Qué modela | Salida en `resultados/` |
| --- | --- | --- |
| `parametros.py` | Supuestos compartidos: tamaños de firma, red de 1.000 nodos, hashprice | — (lo importan los demás) |
| `bench_firmas.py` | Verificación de Schnorr, ML-DSA y SLH-DSA en un núcleo | `bench.json` (argumento) |
| `simulacion.py` | Capacidad, carga del nodo, propagación, huérfanos, doble gasto, costo del 51 %, Grover | `1_tps.png` … `7_grover.png`, `resultados.json` |
| `defensas.py` | Doble gasto por Monte Carlo con reorg máx. 20, penalización y checkpoints | `8_defensas.png`, `defensas.json` |
| `evaluacion_pq.py` | Costo y beneficio de cada medida post-cuántica | `9_medidas_pq.png`, `medidas_pq.json` |
| `comparacion.py` | Quantic frente a Bitcoin, Ethereum y Solana | `10_velocidad.png`, `11_costo_ataque.png`, `comparacion.json` |
| `velocidad.py` | Opciones para acelerar sin bajar la seguridad (DAG, Falcon, STARK) | `12_velocidad_opciones.png`, `velocidad.json` |
| `fees.py` | Tarifa de equilibrio, costo del spam, presupuesto de seguridad | `13_fees_demanda.png`, `fees.json` |
| `lanzamiento_8mb.py` | Lanzar con bloques de 4 MB o de 8 MB | `14_fees_4_vs_8mb.png`, `lanzamiento_8mb.json` |
| `bloque_adaptativo.py` | Límite adaptativo 4–8 MB frente a límites fijos | `15_bloque_adaptativo.png`, `bloque_adaptativo.json` |
| `mejoras.py` | Mejoras que no bajan la seguridad: ML-KEM-1024, fusión, modo seguro | `16_fusion_capital.png`, `mejoras.json` |
| `cifrado_overhead.py` | Costo del transporte cifrado en la propagación | Solo imprime; recibe la carpeta de `parametros.py` |
| `simulacion_s1_s13.py` | Emisión (S1), objetivo de la tarifa base (S9) y vida media de ASERT (S7) | `s1_s13.txt` (salida impresa) |
| `s9_costo_spam.py` | Costo de llenar cada bloque con spam según el objetivo de la tarifa base (S9), con la aritmética entera del consenso. También genera `spec/vectors/base_fee.json` | `s9_costo_spam.txt` |

`velocidad.py` y `lanzamiento_8mb.py` importan `simulacion.py`, así que también regeneran las
figuras 1–7.

## Relación con el código

| Resultado | Dónde se usa |
| --- | --- |
| Defensas de `defensas.py` (reorg ≤ 20, penalización 2×, modo seguro) | `crates/quantic-consensus/src/reorg.rs` |
| Tiempos de `bench_firmas.py` | Comparar con `cargo bench -p quantic-crypto` (`benches/firmas.rs`) |
| Bloque adaptativo y tarifa base | `crates/quantic-consensus/src/blocksize.rs`, `fees.rs` |
| Confirmaciones 7 / 12 / 21 | `crates/quantic-wallet/src/policy.rs` |
| Suministro de S1 (~12,22 M en la cola, 30 M hacia el año 245) y vida media de 12 h de S7 (~38 h de recuperación frente a ~144 h) | `emission.rs`, `params.rs`; tabla S1–S13 de la especificación |

**Límite de `simulacion_s1_s13.py`:** la parte de S9 modela demanda real con elasticidad, no un atacante, y usa el objetivo de 6,4 MB que se descartó. El costo del spam lo mide `s9_costo_spam.py`: con 6,4 MB el objetivo nunca se alcanza (límite de 4–5 MB) y 100 bloques de spam cuestan ~2 QTIC; con límite/2 en bytes, ~22.000 QTIC. Por eso S9 quedó en límite/2.

## Versiones de los parámetros

`parametros.py` y `simulacion.py` son la primera iteración: ML-DSA-65 y hashes de 32 B.
Los scripts posteriores (`lanzamiento_8mb.py`, `velocidad.py`, `mejoras.py`, `bloque_adaptativo.py`)
usan el diseño final: ML-DSA-87 y SHA3-384 (48 B), que es lo que implementa el código.
Si un número de aquí no coincide con la especificación, manda la especificación.
