## Piloto 3: con el anuncio inmediato (#131) y `TCP_NODELAY` con una escritura por trama (#132)

Binarios de una rama temporal (main 28f1187 + #131 + #132) y de `experimental/solo-schnorr`
(790d63d), que tiene los mismos dos cambios. La firma sigue siendo la única diferencia entre
`quantic` y `solo-schnorr`. bitcoind es el mismo de siempre (32.1, con `-checkmempool=0`). El
método es igual al del piloto 2: 30 corridas, 5 por escenario, en orden aleatorio y con la máquina
sin otra carga. **Sigue siendo un piloto, no el resultado de la tesis.**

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
  la validación 50,9. Con un bloque compacto grande, la regla que separa las etapas por el último
  byte de A no siempre acierta, y por eso el CV de la validación sale alto (0,44). La latencia
  desde el anuncio, que no depende de esa separación, tiene un CV de 0,052.

### Repeticiones propuestas para la tesis (recalculadas)

Con un IC del 95 % y un margen de ±5 %, ahora casi todo pide 5–10 repeticiones (antes, la latencia
de Quantic pedía 109–145). Lo que sigue pidiendo más:

| Sistema y escenario | Métrica | Media | CV | Repeticiones (±5 %) |
|---|---|---|---|---|
| solo-schnorr «igual» | latencia de punta a punta | 31,5 ms | 0,165 | 43 |
| bitcoind «igual» | latencia de punta a punta | 4,1 ms | 0,165 | 42 |
| bitcoind «igual» | verificación por entrada | 24,5 µs | 0,149 | 35 |
| solo-schnorr «lleno» | validación (separada por etapas) | 236 ms | 0,443 | 302, por el problema del método descrito arriba |

Propuesta: **40 repeticiones por escenario para todas las métricas**, que cubren los tres primeros
casos con ±5 %.

- Si se acepta un margen **absoluto** para lo que mide pocos milisegundos (por ejemplo, ±0,5 ms en
  la latencia de bitcoind «igual»), alcanza con menos.
- Para la validación en «lleno» del control conviene informar la latencia desde el anuncio, o
  mejorar la regla que separa las etapas, en vez de subir las repeticiones.
- Esto reemplaza la propuesta provisional de 20 y 40. Vale con #131 y #132 en el nodo: si no se
  fusionan, vuelve a valer lo del piloto 2.
