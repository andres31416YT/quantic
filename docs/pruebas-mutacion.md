# Pruebas de mutación: l2-federada y l2-servicio

Una prueba de mutación cambia el código a propósito, por ejemplo `<` por `<=`, `&&` por `||` o
el cuerpo de una función por un valor fijo, y corre las pruebas. Si siguen pasando, el cambio
«sobrevive»: ninguna prueba mira ese detalle. Aquí se usó para encontrar huecos en
`l2-federada`, en `l2-servicio` y en el código nuevo del bloque 2 (miembros separados y espejos,
#137 y #138).

## Cómo se corrió

[cargo-mutants](https://mutants.rs) 27.1.0, sobre el commit de #138 (`9e95a3b`, que incluye #137).

Las pruebas de regtest buscan `quanticd` junto a su propio binario. Por eso la carpeta `target/`
va dentro del árbol, con `quanticd` ya compilado, y se copia a cada copia de trabajo:

```sh
cargo build -p quantic-node          # sin CARGO_TARGET_DIR: target/ dentro del árbol
cargo mutants -p quantic-l2-federada --copy-target=true -j 3
cargo mutants -p quantic-l2-servicio --copy-target=true -j 4
```

Cada mutante corre todas las pruebas del crate, también las de regtest (nodos reales en
127.0.0.1).

## Resultados

| Crate | Mutantes | Atrapados | Sobreviven | No compilan | Tiempo agotado | Tiempo |
| --- | --- | --- | --- | --- | --- | --- |
| `l2-federada`, antes | 331 | 237 | 34 | 58 | 2 | 12 min |
| `l2-federada`, con las pruebas nuevas | 331 | 259 | 12 | 58 | 2 | 10 min |
| `l2-servicio`, antes | 383 | 272 | 65 | 45 | 1 | 54 min |
| `l2-servicio`, con las pruebas nuevas, solo las funciones que tenían huecos | 95 | 81 | 9 | 5 | 0 | 18 min |

La segunda pasada de `l2-servicio` repite solo las funciones con sobrevivientes, en lugar de los
383 mutantes, para no ocupar la máquina otros 54 minutos. De los 9 que quedan, uno (`publicar`:
el depósito barrido sale de la lista) lo cubre una prueba añadida después. Los otros 8 se
explican abajo. Con `l2-federada`, una tercera pasada sobre `avanzar`, `ultimo` y `barridos` deja
uno solo, el `>=` de `avanzar`, que es más estricto.

Un «tiempo agotado» cuenta como atrapado: el mutante deja un bucle sin fin (`while n > 1` de la
raíz de Merkle, o `pos += …` del registro cambiado por `*=`) y la prueba no termina.

## Huecos importantes y la prueba que los cubre

**l2-federada** (`src/puente.rs`, módulo de pruebas):

| Hueco | Por qué importa | Prueba |
| --- | --- | --- |
| Margen de `T_d` (`C_dep + 21`) y monto mínimo de un depósito, justo en el límite | Con un margen mal calculado, un barrido podría competir con el reembolso del usuario | `el_margen_de_td_se_cumple_justo`, `deposito_justo_en_el_minimo_y_uno_menos` |
| Retiro mínimo (D5): `minimo_retiro` podía devolver 0 o 1 | Retiros que cuestan más en la cadena que lo que pagan | `retiro_justo_en_el_minimo_y_uno_menos` |
| `completar` con firmas de más, de menos, repetidas, con partes de menos o con un índice fuera de la hoja | Contar mal las firmas | `completar_con_firmas_de_mas_de_menos_o_mal_formadas_y_la_tarifa_estimada` |
| La tarifa se estima con un testigo de relleno: nada comprobaba que midiera lo mismo que el de verdad | Una tarifa de menos deja el lote sin publicar | la misma prueba: `vsize` real = estimado |
| El verificador aceptaba, para las pruebas, una transacción **sin la raíz del lote**, de otra versión o que paga de más | Un verificador o un espejo aceptaría una publicación que no compromete sus datos | `un_verificador_rechaza_una_transaccion_sin_la_raiz_de_otra_version_o_que_paga_de_mas` |
| El verificador no tenía prueba contra **barrer dos veces** un depósito (pendiente o ya acreditado) | Doble cobro de un depósito | `un_verificador_no_acepta_barrer_dos_veces_el_mismo_deposito` |
| Reparto de emergencia: cuentas sin saldo y la salida del sobrante | La emergencia es la salida de los usuarios: una salida de 0 la haría inválida | `el_reparto_de_emergencia_deja_fuera_las_cuentas_sin_saldo_y_paga_el_sobrante` |
| `C_dep` mínimo (21) en su borde y plazos por tiempo pasados a bloques | Parámetros mal comprobados | `c_dep_minimo_y_plazos_por_tiempo_en_bloques` |

**l2-servicio y bloque 2:**

| Hueco | Por qué importa | Prueba |
| --- | --- | --- |
| **La propuesta guardada no se reutilizaba de verdad en la prueba**: sin `propuesta.json`, el coordinador armaba el mismo lote por casualidad | Es lo que evita pedir a los miembros dos lotes distintos con el mismo número | `miembros_regtest`: llega otra transacción entre el intento fallido y el bueno, y el lote 2 no la lleva |
| Un miembro atrasado (409 con `falta_desde`) nunca se ponía al día en las pruebas | Sin eso, un miembro que estuvo caído no vuelve a firmar | `miembros_regtest`: entra un miembro sin lotes, recibe el 0 y el 1, los verifica y firma el 2 |
| Limpieza de pendientes y depósitos después de publicar | Una transacción ya incluida quedaría pendiente | `miembros_regtest`: `pendientes` y `depositos` después del lote 2 |
| Ventana de tasa del miembro: la prueba solo miraba el código de error, que salía igual por otro motivo | Un coordinador podría pedir una tasa fuera de lo aceptado | `miembros_regtest`: por debajo, `2×+1` y `3×` rechazadas por la tasa; justo `2×` firmada (miembro 1) |
| `/publicado` con un lote que ya tiene, con otro del mismo número y con uno futuro | Un miembro que aceptara otro lote con un número ya visto | `miembros_regtest` |
| Tope del cuerpo del miembro (24 MiB) | Un `*` cambiado por `+` lo bajaba a 1 MiB sin que nada lo notara | `miembros_regtest`: 2 MiB llega a la autenticación, 25 MiB no |
| Borde de la ventana de hora (±60 s) | — | `autenticacion::tests::pedido_y_respuesta` |
| La propuesta en disco: leer, guardar y borrar dos veces | — | `disco::tests::propuesta_ida_y_vuelta_y_borrar_dos_veces` |
| Un registro sano no deja copia de descarte | Una copia vacía en cada arranque y un aviso falso | `disco::tests::un_registro_sano_no_deja_copia_de_descarte` |
| `cada_s` del espejo por defecto | — | `espejo::tests::el_ejemplo_es_valido_con_sus_pendientes` |

## Lo que sigue sobreviviendo, y por qué no importa

**Equivalentes** (el mutante hace lo mismo que el original):
- `|` por `^` en `T_R_DECIDIDO`, `T_D_DECIDIDO` y `older_valido`: los bits no se cruzan.
- `100 / COSTO_MAXIMO_POR_CIEN` por `100 * …`: vale 1.
- `Firmados::abrir`, `||` por `&&`: si el archivo termina en salto de línea, lo que se corta mide 0.
- `<` por `<=` en `entrada_valida`, `partes` y `leer_registro`: el caso de borde (una entrada sin
  datos, o leer al final) no lo escribe nadie y termina igual.
- Los `&&` por `||` de `GET /lote/<n>` (servicio y espejo): el `parse` de después rechaza lo mismo.
- `confirmaciones > 0` por `>= 0`: el nodo no da `confirmations` a una transacción de la mempool.
- `SinDepositos::confirmaciones_del_barrido`: las pendientes nunca llevan créditos de depósito
  (la API los rechaza), así que no se llama.

**Más estrictos que el original:** `sale > entra` por `>=` en `avanzar` (solo cambia con tarifa
0) y `monto < minimo` por `<=` en `POST /tx` (el borde exacto ya lo prueba `l2-federada`).

**Solo mensajes o registros:** `texto` (el texto de un error), `if fuera > 0` y `if !ok` antes de
un `eprintln!`, y el contador que devuelve `Espejo::ronda`, que nadie usa.

**Durabilidad que solo se ve si se corta la luz:** sincronizar la carpeta al crear un archivo
(`anadir_pendiente`, `Firmados::anotar`) y marcar el registro como roto si ni siquiera se puede
cortar (`anadir_pendiente`). Una prueba no puede distinguir «sincronizado» de «en caché» sin
apagar la máquina.

**Defensivos que hoy no se alcanzan:**
- `n < txs.len()` en el reintento de `armar_lote`: las pendientes se mantienen válidas al
  aceptarlas, así que el lote no llega a rechazar una.
- La relectura de errores de `fs::metadata` en `leer`: solo cambia con un error que no sea «no
  existe», como permisos, y probarlo exige quitar permisos a la carpeta.
- `MAX_ARCHIVO` de 64 MiB: ningún archivo del servicio se acerca.

**Cubiertos desde otro crate:** `Puente::ultimo` y `Puente::barridos` (ahora también en
`l2-federada`) y `BYTES_LLAVE`, que usa el servicio al leer llaves. `BYTES_FIRMA` no se usa en
ningún sitio.

**Reintentos acotados:** en `juntar`, `&& ronda == 0` cambiado por `||` solo añade una ronda de
puesta al día que ya está acotada. Firmar sigue dependiendo de que cada miembro verifique.

**Errores que no son «no existe»:** `borrar_propuesta` con la guarda en `false` se tragaría un
error de permisos al borrar. Probarlo exige quitar permisos a la carpeta.

**Robustez del servicio, ya probada de punta a punta:** `republicar` (volver a mandar un lote
que ya está en la mempool solo da un error del nodo), `depurar` (hoy las pendientes no dependen
de la cadena, como dice su comentario) y si se guardan los depósitos cuando no cambiaron.

**Sin probar, para más adelante:** el armado automático con `intervalo_lote_s > 0`. Las pruebas
arman con `POST /armar`. El armado automático solo llama a `armar_lote`, que sí está probado.

Los dos mutantes de `Espejo::bajar` que sobrevivieron (el tope por `Content-Length`) ya no
existen. #138 cambió esa lectura por `leer_limitado`, que corta aunque la fuente no diga el
largo y tiene su propia prueba.
