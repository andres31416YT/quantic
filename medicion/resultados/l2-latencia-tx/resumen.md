# Latencia de `POST /tx` con 1000 pendientes: antes y después (ensayo)

> Es un ensayo, no un resultado de la tesis. La L2 es federada (11 de 15), sin salida unilateral, y aquí corre en una sola máquina con llaves de prueba.

L2 con lote de 1000, 5 corridas con el servicio de antes y 5 con el de después, alternadas en pares en una sola sesión (orden: despues antes antes despues despues antes despues antes antes despues). Mismo nodo, misma medición (`l1l2.py --sin-l1 --lotes 1000 --reps 1`), mismo tope del servicio. Mediana entre corridas; entre corchetes, mínimo y máximo. La espera por el tope no cuenta como latencia.

| Métrica | Antes | Después |
|---|---|---|
| Latencia de `POST /tx`, mediana (ms) | 124 [120–132] | 5.53 [4.81–6.24] |
| p95 (ms) | 234 [227–240] | 7.89 [7.29–8.54] |
| máximo (ms) | 257 [243–267] | 18.81 [15.08–46.81] |
| primer décimo (ms) | 20.95 [20.13–22.40] | 4.74 [4.35–6.09] |
| último décimo (ms) | 234 [227–240] | 6.59 [4.59–7.48] |
| tx/s por la API (con el tope de 1000 por minuto) | 7.63 [7.30–7.70] | 16.49 [16.48–16.49] |
| rechazos 429 | 0 [0–0] | 0 [0–0] |
| otros rechazos | 0 [0–0] | 0 [0–0] |
| `POST /armar` (ms) | 577 [567–631] | 561 [541–593] |
| hasta que el lote está en un bloque minado a pedido (ms) | 581 [571–636] | 619 [599–653] |
