# Encabezado de un lote L2 y su raíz de 32 B

Cierra el diseño de la clase de extensión `0x0002` ([QIP-0003](../qip/0003-compromiso-l2.md)):
qué resumen los 32 bytes que una L2 publica por cada lote. **No es consenso.** Para la cadena
base son 32 bytes opacos: ningún nodo los interpreta ni los valida. El código está en
`quantic_testkit::lote_l2`, fuera del nodo.

## Formato

Encabezado de **188 bytes** de largo fijo, los campos en este orden, enteros en little-endian:

| Desde | Campo | Bytes | Contenido |
|---|---|---|---|
| 0 | versión | 4 | `1` (u32) |
| 4 | id de la federación | 48 | identifica a la L2; se fija al crearla y no cambia |
| 52 | número de lote | 8 | 0, 1, 2… sin saltos (u64) |
| 60 | raíz del estado | 48 | raíz de Merkle del estado **después** de aplicar el lote |
| 108 | raíz de las transacciones | 48 | raíz de Merkle de las transacciones del lote, en orden |
| 156 | encabezado anterior | 32 | la raíz publicada del lote anterior; ceros solo en el lote 0 |

```text
raíz = SHA3-256( largo de la etiqueta (1 B) ‖ "QTC-L2-BATCH-v1" ‖ encabezado (188 B) )
```

La etiqueta tiene el formato `QTC-<NOMBRE>-v1` y está en el registro común
(`quantic_crypto::hash::tags`, tabla de [`consensus-rules.md`](../consensus-rules.md)): la raíz
de un lote nunca coincide con un hash de otro contexto. Las etiquetas de hash de la cadena base
usan SHA3-384 (48 B); esta usa **SHA3-256** porque `0x0002` lleva exactamente 32 B. Es un hash de
32 B completo, no uno de 48 B recortado.

El largo fijo hace que dos encabezados distintos nunca se serialicen igual. Cómo se arman los
dos árboles de Merkle y cómo se elige el id de la federación lo define cada L2.

## Por qué bastan 32 B

La extensión no guarda datos del lote: los **compromete**. Quien tiene el encabezado recalcula
la raíz y la compara. Los campos largos quedan fuera de la cadena base.

| Ataque | Costo clásico | Costo cuántico |
|---|---|---|
| Fabricar otro encabezado para una raíz ya publicada (segunda preimagen) | 2^256 | ~2^128 (Grover) |
| Preparar dos encabezados con la misma raíz (colisión; solo puede hacerlo quien arma el lote) | 2^128 | ~2^85 consultas en teoría (BHT), con una memoria cuántica también de ~2^85 |

El margen frente a colisiones es menor que el del resto de Quantic (SHA3-384). Se acepta porque
la raíz no protege fondos de la cadena base. Si una L2 necesita más, registra otra clase.

## Qué prueba y qué no

Una raíz minada prueba que ese encabezado existía cuando se minó el bloque. Además:

- **No prueba que el lote sea válido**, ni que sus datos estén disponibles. Eso lo aseguran la
  federación y quienes verifican la L2, que deben guardar y servir los encabezados.
- **Cualquiera puede publicar cualquier raíz.** Un verificador solo debe aceptar las de
  transacciones autorizadas por la federación (por ejemplo, que gasten su salida) y comprobar el
  número y el encabezado anterior.
- Dos lotes con el mismo número son una bifurcación de la L2. Qué hacer con ella lo decide la L2.
- Hay que esperar **21 confirmaciones** antes de darla por definitiva: hasta 20 bloques se
  pueden reorganizar.

## Si hace falta otro formato

`0x0002` **no se modifica nunca**: siempre son 32 bytes.

- Si cambia el encabezado pero la raíz sigue siendo de 32 B, sube su campo `versión`. La cadena
  base no se entera.
- Si cambia lo que va en la extensión (otro largo, varias raíces, datos extra), se registra una
  **clase nueva**, por ejemplo `0x0003`, con su propio QIP.

## Vectores y demo

- `spec/vectors/lote_l2.json`: 8 encabezados con sus bytes y su raíz, de un generador Python
  independiente (`generadores/lote_l2.py`). Los comprueba `vectores_de_lote_l2`.
- `cambiar_cualquier_campo_cambia_la_raiz` (`quantic_testkit::lote_l2`).
- **Demo** en un nodo regtest efímero (127.0.0.1, se apaga al terminar): arma dos lotes
  encadenados, publica cada raíz en una transacción de versión 2, la mina, la lee con
  `getrawtransaction` y la compara byte a byte.

```bash
cargo test -p quantic-node --test cartera_regtest demo_lote_l2_publicado_y_verificado
```

El CI la corre con el resto de las pruebas. Los datos son ficticios.
