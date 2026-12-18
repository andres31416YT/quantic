# Dificultad inicial

Decisión del 16-dic-2026 (A + B + C). Los parámetros están en `crates/quantic-consensus/src/params.rs`,
congelados en `crates/quantic-consensus/tests/parametros_congelados.rs`, en la tabla
[`parametros-lanzamiento.md`](parametros-lanzamiento.md) y en los vectores
`spec/vectors/asert.json`. `pow_limit` (`0x1d00ffff`) no cambia.

## El problema

ASERT (C4, [ADR-0006](adr/0006-asert.md)) ancla la dificultad al génesis: el bloque 1 tiene
exactamente los `bits` del ancla, y desde ahí la dificultad se mueve según cuánto se adelanta o
atrasa la cadena respecto del horario (un bloque cada 120 s desde la hora del génesis). Con el
ancla en `pow_limit` (`0x1d00ffff`: en promedio 2^32 ≈ 4,3·10^9 hashes SHA-256d por bloque,
≈ 36 MH/s con bloques de 120 s) y una vida media de 12 h, una red que arranca con mucha más
potencia mina miles de bloques por encima del horario antes de llegar al equilibrio (~68 h). Esos
bloques son emisión regalada a los primeros mineros. Y si la hora del génesis es anterior al
arranque real, ASERT cree que la cadena va atrasada y regala un bloque por cada 120 s de
diferencia.

## Lo que se decidió

| | Mainnet | Testnet | Regtest |
|---|---|---|---|
| **A. Ancla** (`asert_anchor_bits`) | `0x1a0099b9` (1 PH/s a 120 s) | ninguna: los `bits` del génesis (`pow_limit`) | ninguna |
| **C. Fase de arranque**: vida media (`asert_launch_half_life`) | 3 600 s (1 h) | 3 600 s (1 h) | sin ajuste |
| **C. Hasta el bloque** (`asert_launch_height`, H) | 2 160 (~3 días) | 2 160 | 0 |
| Vida media después | 43 200 s (12 h, S7) | 43 200 s | sin ajuste |
| **B. Hora del génesis** | la del arranque real | la del arranque real | fija |

El génesis de mainnet sigue llevando `pow_limit` en su encabezado (su id no depende del ancla):
el ancla solo fija los `bits` del bloque 1 en adelante.

### Las dos fases (regla C4)

Para el bloque de altura `n = padre + 1`:

- **Fase de arranque**, `n ≤ H`: aserti3-2d con ancla = `asert_anchor_bits` (o los `bits` del
  génesis), hora del padre del ancla = hora del génesis − 120 s, `height_delta = altura del
  padre` y vida media 1 h.
- **Fase normal**, `n > H`: aserti3-2d con ancla = **el bloque H** (sus `bits`, y como hora del
  padre del ancla la del bloque H − 1), `height_delta = altura del padre − H` y vida media 12 h.

La fase normal vuelve a anclar en el bloque H: el bloque H + 1 sale de los `bits` de H, corregidos
solo por lo que tardó H. Así el cambio de vida media no produce un salto: la dificultad sigue
desde donde estaba (`pow::tests::transicion_sin_salto`, `arranque_asert.rs`). Si la fase normal
siguiera midiendo el atraso acumulado desde el génesis, todo el desvío de la fase de arranque
pesaría de golpe con otra vida media.

`chain.rs` (validación de bloques y plantillas) y `presync.rs` (encabezados antes de descargar)
usan la misma función, `pow::next_bits`, y la misma `AsertAnchor`. La prueba
`presync::tests::presync_y_cadena_dan_la_misma_dificultad` mina una cadena que cruza la
transición con `chain.rs` y la revisa con `presync.rs` desde el génesis, desde antes y desde
después de H; un `bits` alterado en H + 1 lo rechazan los dos.

## Por qué H = 2 160 (simulación)

Simulación con la función de consenso (`crates/quantic-consensus/tests/arranque_asert.rs`):
toda la potencia llega en el bloque 1 y cada bloque tarda su tiempo esperado. «Regalados» son los
bloques minados por encima del horario hasta que la dificultad queda a ±2 % del equilibrio.

| Red | Potencia al lanzar | Regalados (QTIC) | Equilibrio | Sin la decisión (ancla `pow_limit`, 12 h) |
|---|---|---|---|---|
| mainnet | 100 TH/s | 0 (va lenta: el bloque 1 tarda ~20 min) | < 1 día | 7 699 |
| mainnet | 1 PH/s | 0 | inmediato | 8 895 |
| mainnet | 1 EH/s | 298 (1 789) | bloque 468, 5,7 h | 12 482 |
| mainnet | 1 000 EH/s | 597 (3 583) | bloque 767, 5,7 h | 16 070 |
| testnet | 1 PH/s | 741 (4 447) | bloque 911, 5,7 h | 8 895 |
| testnet | 1 EH/s | 1 040 (6 241) | bloque 1 210, 5,7 h | 12 482 |
| testnet | 1 000 EH/s | 1 339 (8 035) | bloque 1 509, 5,7 h | 16 070 |

- El peor caso llega al equilibrio en el bloque 1 509. H = 2 160 deja un 43 % de margen:
  la vida media de 12 h empieza con la dificultad ya equilibrada en todos los casos.
- Con H más corto (por ejemplo 720), en testnet con 1 000 EH/s la fase normal empezaría lejos del
  equilibrio, y con 12 h de vida media regalaría miles de bloques más.
- Con H más largo, la red queda más tiempo con la vida media corta, que es más sensible a la
  manipulación de horas (abajo). Tres días cubren el peor caso con margen.
- Saltos entre bloques consecutivos con tiempos aleatorios (exponenciales): el mayor salto en la
  transición (H a H + 2) es menor que los de la fase de arranque, en las 20 cadenas de la prueba
  y en 100 cadenas de la simulación en Python (|log₂| máximo 0,11 en la transición, 0,33 en la
  fase de arranque).

Si llega menos potencia que el ancla de mainnet, la red no se traba. Con 100 TH/s el bloque 1
tarda ~20 min (no 2 h, como sería con 12 h de vida media) y la dificultad baja en horas. Con
cualquier potencia la dificultad no baja de `pow_limit` (vector «mainnet lento»).

## B. La hora del génesis es la del arranque real

ASERT mide el atraso desde la hora del génesis. Cada 120 s entre esa hora y el momento en que
la red empieza a minar es un bloque regalado:

| Génesis antes del arranque | Regalados (ancla en la potencia real) |
|---|---|
| 0 | 0 |
| 1 día | 710 |
| 7 días | 5 030 |
| 30 días | 21 590 |

Por eso la hora del génesis tiene que ser la del arranque real, o un poco **después**. Nadie
puede minar el bloque 1 mucho antes de la hora del génesis: su hora tiene que ser posterior a la
del génesis (MTP) y como mucho 2 min por delante del reloj de cada nodo (abajo). Un génesis un
poco en el futuro no regala nada.

- `quanticd --verificar-lanzamiento --network <red>` agrega la comprobación **«hora del génesis =
  arranque real»**. Se cumple si el génesis está en el futuro o si pasaron como mucho 2 h. Si
  no, dice cuántos bloques regalaría y sale con 1.
- La comprobación depende del reloj y solo vale en el momento del lanzamiento. `--ya-arrancada`
  la omite: la usan las unidades de systemd (`ExecStartPre`) y los nodos que se suman a una red
  que ya arrancó. Las demás comprobaciones (génesis, custodios, semillas, …) siguen igual. El
  arranque de un binario de producción no la exige, por el mismo motivo.
- `quantic-ckp genesis` avisa si la hora pedida es de hace más de 2 h (aviso y no error: el
  mismo comando verifica después un génesis ya publicado).
- En la ceremonia ([`ceremonia-genesis.md`](ceremonia-genesis.md) §3.3) la hora acordada es la
  del arranque previsto. Si la ceremonia se atrasa, se rehace el génesis con la hora nueva.

## Hora futura: 120 s en la fase de arranque

Un bloque puede llevar una hora por delante del reloj del nodo que lo valida, hasta un margen
(C7, S11: 600 s). ASERT calcula la dificultad del bloque siguiente con esa hora: si un minero
adelanta su bloque L segundos, el siguiente es más fácil en `1 − 2^(−L/τ)`, con τ la vida media.
Con τ = 1 h, eso pesa 12 veces más que con 12 h. Por eso **en los bloques 1 a 2 160 el margen
baja a 120 s** (`MAX_FUTURE_SECS_LAUNCH`). Desde el bloque 2 161 vuelve a 600 s.

La bajada no se acumula: ASERT mira la hora absoluta del padre, y ninguna hora puede pasar el
reloj de los nodos más el margen. Adelantar muchos bloques seguidos da lo mismo que adelantar
uno.

| Margen | Bajada máxima de la dificultad por bloque adelantado (τ = 1 h) | Riesgo por reloj (NTP normal, ±30–60 s) |
|---|---|---|
| 600 s (antes) | 10,9 % | ninguno |
| 300 s | 5,6 % | ninguno |
| 180 s | 3,4 % (no cumple ≤ 3 %) | ninguno |
| **120 s (elegido)** | **2,3 %** | ninguno con ±60 s: el peor caso (minero +60 s y nodo −60 s) da 120 s, que todavía entra. Si el desfase es mayor, el bloque **se retrasa unos segundos, no se pierde** (abajo). |
| 600 s desde el bloque 2 161 (τ = 12 h) | 0,96 % | ninguno |

Calculado con `pow::next_bits` en `crates/quantic-consensus/tests/arranque_asert.rs`
(`margen_de_hora_futura_en_el_arranque`). Además, el margen real de un bloque honesto es mayor:
su hora se fija al armar la plantilla (`getauxblock`) y llega a los nodos segundos o minutos
después, ya en el pasado.

**Un nodo con el reloj desfasado no se separa de la red.** Hasta este cambio, una hora futura
era un `BadTime` como cualquier otro y el nodo **baneaba** al par que le mandaba el bloque (así,
un nodo con el reloj 10 min atrasado se aislaba de la red). Ahora es un error propio,
`TimeTooNew`:

- no castiga ni desconecta al par: puede ser el reloj de este nodo;
- no marca el bloque como inválido: el encabezado no se guarda;
- a los 30 s se le vuelven a pedir los encabezados al par, y el bloque entra cuando el reloj
  llega;
- conectar un bloque cuyo encabezado ya se aceptó no vuelve a mirar la hora, así que un reloj
  que retrocede tampoco marca nada.

La hora no posterior a la MTP sigue siendo `BadTime`: inválida siempre y castigada.

El mismo límite (`validation::max_future_secs`, según la altura del bloque) lo aplican la
validación de la cadena, la presincronización de encabezados y `submitauxblock` (minería
fusionada). `crates/quantic-testkit/tests/hora_futura_arranque.rs` comprueba que los tres
aceptan justo hasta el límite y rechazan un segundo más, a los dos lados de la transición.
Vectores: `spec/vectors/asert.json`, sección `hora_futura`.

## Lo que cuesta

- **Manipulación de horas en la fase de arranque.** Con vida media de 1 h, una hora adelantada
  pesa 12 veces más que con 12 h. Con el margen de 120 s de la fase de arranque, un minero puede
  bajar la dificultad del bloque siguiente como mucho un 2,3 % (con 600 s habrían sido 10,9 %).
  No se acumula, y dura 3 días. Después de H vale la vida media de 12 h con 600 s (0,96 %).
- **Relojes desfasados más de 60 s en la fase de arranque.** Ven los bloques recién minados
  hasta 30 s más tarde (el reintento), sin perderlos ni castigar a nadie. Un pool con el reloj
  adelantado más de 120 s ve rechazados sus bloques hasta que los nodos alcanzan esa hora: le
  conviene tener NTP.
- **El ancla de mainnet es una estimación.** Si llega mucho menos que 1 PH/s, los primeros
  bloques son lentos (arriba: 100 TH/s se equilibra en menos de un día). Si llega mucho más,
  regala como mucho unos cientos de bloques (597 con 1 000 EH/s).
- **Testnet** no tiene ancla: arranca en `pow_limit` y regala más (como mucho 1 339 bloques
  con 1 000 EH/s), pero no tiene valor y así puede arrancar con poca potencia.
