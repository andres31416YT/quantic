## Piloto 3: con el anuncio inmediato (#131) y `TCP_NODELAY` con una escritura por trama (#132)

Corresponde al nodo con #131 y #132 ya fusionados en main. Se midió antes de fusionarlos, con
una rama temporal (main 28f1187 + #131 + #132), cuyo código es el mismo que el de main después de
las dos fusiones. El control es `experimental/solo-schnorr` (790d63d), que tiene los mismos dos
cambios: la firma sigue siendo la única diferencia entre `quantic` y `solo-schnorr`. bitcoind es el mismo de siempre (32.1, con `-checkmempool=0`). El
método es igual al del piloto 2: 30 corridas, 5 por escenario, en orden aleatorio y con la máquina
sin otra carga. **Es un ensayo, no un resultado de la tesis.**

### Latencia por etapas, antes (piloto 2) y después (piloto 3)

Mediana en ms, y entre corchetes el mínimo y el máximo.

| Quantic, «igual» | Antes | Después |
|---|---|---|
| desde que empieza a minar hasta el anuncio | 61,1 [53,8–177,4] | 55,5 [54,1–69,1] |
| del anuncio al pedido de B | 41,1 [0,7–46,4] | 0,4 [0,4–0,7] |
| del pedido al último byte de A | 53,2 [9,8–56,0] | 10,3 [9,0–11,8] |
| del último byte a la punta en B (validar) | 53,2 [50,3–62,1] | 56,3 [55,2–60,1] |
| del anuncio a la punta | 147,5 [66,0–157,3] | 66,9 [66,1–71,6] |
| **de punta a punta** | **212,9 [162,1–327,3]** | **122,3 [120,9–140,7]** |

| De punta a punta (mediana, ms) | Antes | Después |
|---|---|---|
| quantic «igual» | 212,9 | 122,3 |
| quantic «lleno» | 221,5 | 130,8 |
| solo-schnorr «igual» | 148,4 | 29,8 |
| solo-schnorr «lleno» | 609,0 | 591,6 |
| bitcoind «igual» | 3,9 | 3,8 |
| bitcoind «lleno» | 38,0 | 44,1 |

- **La espera hasta el anuncio desapareció.** Desde que vuelve la llamada que mina, el anuncio
  sale en menos de 0,4 ms en todas las corridas de Quantic (antes, hasta 125 ms).
- **Las esperas de ~40 ms desaparecieron.** Del anuncio al pedido, 0,3–0,9 ms; la recepción en
  Quantic pasa de ~53 a ~10 ms.
- **La validación no cambia** (Quantic «igual»: de 53 a 56 ms), como se esperaba: ninguno de los
  dos cambios toca la verificación.
- En «lleno» del control solo con Schnorr manda el tiempo de minar (~284 ms) y el de validar 12 032
  entradas, así que la mejora casi no se ve.
- bitcoind no cambió, y en «lleno» dio unos 6 ms más que en el piloto 2: los dos pilotos se
  corrieron en sesiones distintas. **Solo se deben comparar sistemas medidos en la misma sesión**,
  con el orden aleatorio, como hace el piloto.
- En «lleno» del control, una corrida mezcló recepción y validación: la recepción dio 257,6 ms y
  la validación 50,9. Por eso el CV de la validación sale alto (0,44). La sección de método del
  informe explica por qué en «lleno» no se pueden separar.

### Escenario «lleno»: latencia desde el anuncio hasta la punta en B

En «lleno» esta es la latencia que se compara, en los tres sistemas. Mediana en ms, entre
corchetes el mínimo y el máximo, y el CV.

| Sistema | Antes (piloto 2) | Después (piloto 3) | CV después |
|---|---|---|---|
| quantic | 157,0 [110,0–158,2] | 72,3 [70,0–76,8] | 0,036 |
| solo-schnorr | 332,7 [272,4–391,4] | 307,9 [285,1–325,2] | 0,052 |
| bitcoind | 21,8 [20,8–23,6] | 26,0 [23,6–27,7] | 0,068 |

Las etapas por separado quedan en el informe y en `corridas.csv`.

### Repeticiones para la tesis

Con un IC del 95 % y un margen de ±5 %, casi todo pide ahora entre 5 y 10 repeticiones (antes, la
latencia de Quantic pedía entre 109 y 145). Lo que más pide:

| Sistema y escenario | Métrica | Media | CV | Repeticiones (±5 %) |
|---|---|---|---|---|
| solo-schnorr «igual» | latencia de punta a punta | 31,5 ms | 0,165 | 43 |
| bitcoind «igual» | latencia de punta a punta | 4,1 ms | 0,165 | 42 |
| bitcoind «igual» | verificación por entrada | 24,5 µs | 0,149 | 35 |

En «lleno», la validación separada por etapas no se usa para comparar, así que su CV (0,44 en el
control) no cuenta.

**Quedan fijadas 40 repeticiones por combinación: 3 sistemas × 2 escenarios × 40 = 240 corridas**,
en una sola sesión y en orden aleatorio. Con ±5 %, 40 cubren casi todo. Las dos latencias de «igual»
que piden 42 y 43 son de pocos milisegundos: con 40, su margen queda en ±5,1 %. Las 240 corridas
todavía no se hicieron.
