# Medición para la tesis (fuera del nodo)

Scripts de carga y medición para comparar Quantic con un control solo con Schnorr y con
bitcoind, con el mismo patrón de carga. **No cambian el nodo:** hablan con él por RPC, en nodos
regtest efímeros en 127.0.0.1 que se apagan al terminar.

> Lo que hay en `resultados/` son **pilotos**: ensayos para probar el método y estimar cuántas
> repeticiones hacen falta. **No son resultados de la tesis.** Para la tesis quedan fijadas 40
> repeticiones por sistema y escenario (3 × 2 × 40 = 240 corridas), en una sola sesión y en orden
> aleatorio. Todavía no se hicieron.
>
> - `resultados/piloto/`: el primero.
> - `resultados/piloto-2/`: con la latencia por etapas y bitcoind con `-checkmempool=0`, antes de
>   #131 y #132. Sus `hallazgos.md` explican de dónde salían la dispersión de la latencia y la
>   caída del envío a bitcoind, con la propuesta provisional de repeticiones de ese momento. Su
>   `informe.md` se regeneró con el `informe.py` actual (mismas cifras).
> - `resultados/piloto-3/`: el nodo con el anuncio inmediato (#131) y `TCP_NODELAY` con una
>   escritura por trama (#132), también en `experimental/solo-schnorr`. Compara la latencia por
>   etapas antes y después, y de ahí salen las 40 repeticiones.

## Piezas

- `quantic-medicion` (Rust, `src/main.rs`):
  - `direccion`: la dirección de la cartera de PRUEBA a la que minar.
  - `generar --n N --salida F`: reparte monedas en `N` salidas, lo confirma en un bloque y escribe
    `N` transacciones firmadas de 1 entrada y 2 salidas **sin mandarlas**.
  - `verificar --bloque H`: vuelve a verificar todas las entradas del bloque con
    `quantic_script::verify::verify_input`, en un hilo, y da el tiempo por bloque y por entrada.
  - `l2-preparar`, `l2-firmar`, `l2-motor` y `costo`: lo que necesita la comparación L1 / L2
    (`src/l2.rs`, más abajo).
  - Solo acepta un nodo regtest en `http://127.0.0.1:<puerto>`.
- `piloto.py` (Python 3.11): arma el plan (sistema × escenario × repetición) en **orden aleatorio**,
  espera a que la máquina esté sin carga antes de cada corrida, arranca nodos nuevos, mide y guarda
  todo en `corridas.csv`, `resumen.csv` y `plan.json`.
- `informe.py`: arma `informe.md` a partir de esos CSV; no agrega ninguna cifra que no esté en ellos.

## Sistemas

| Sistema | Qué es | De dónde sale |
|---|---|---|
| `quantic` | hoja 0x01 híbrida (Schnorr + ML-DSA-87) | `main` |
| `solo-schnorr` | la misma hoja solo con Schnorr: **el control, no es seguro** | rama `experimental/solo-schnorr`, que no tiene PR y nunca se fusiona; su `quanticd` solo arranca en regtest |
| `bitcoind` | taproot por la llave (P2TR) | Bitcoin Core 32.1, con el hash fijado en `.github/workflows/intercambio-btc.yml` |

## Escenarios y métricas

- **igual:** el mismo número de transacciones (`--n-igual`, 500 por defecto) en un bloque.
- **lleno:** más transacciones de las que caben en un bloque; se mide lo que entró.

Por corrida se miden:

- bytes por transacción y por entrada (1 entrada por transacción), y vbytes;
- transacciones y bytes por segundo aceptados por la mempool del nodo A;
- latencia de propagación del bloque de A a B, por etapas: minado, anuncio, pedido, recepción y
  validación hasta la nueva punta. Se miden con un proxy TCP en 127.0.0.1 entre A y B, que anota
  hora, sentido y tamaño de cada trozo; el P2P va cifrado, así que no ve los mensajes. En «lleno»
  se compara la latencia desde el anuncio, porque ahí no se pueden separar bien la recepción y la
  validación (el informe explica por qué);
- verificación por bloque y por entrada, en un hilo.

El resumen da media, desviación, CV, mediana, p95 y las repeticiones necesarias para un IC del
95 % con ±5 %. El informe explica en qué difieren los métodos de Quantic y de bitcoind.

## Uso

```sh
cargo build --release -p quantic-node -p quantic-medicion            # en main
# en un worktree de experimental/solo-schnorr, con otro CARGO_TARGET_DIR:
cargo build --release -p quantic-node -p quantic-medicion
python3.11 medicion/piloto.py \
  --quanticd target/release/quanticd --medicion target/release/quantic-medicion \
  --quanticd-schnorr <otro>/release/quanticd --medicion-schnorr <otro>/release/quantic-medicion \
  --bitcoin-bin <carpeta con bitcoind> --reps 5 --salida medicion/resultados/piloto-N
python3.11 medicion/informe.py medicion/resultados/piloto-N
```

Sin `--reps` corre las 40 repeticiones de la tesis (240 corridas), en una carpeta nueva: se niega a
escribir en una que ya tenga `corridas.csv`, para no mezclar sesiones.

```sh
python3.11 medicion/piloto.py <los mismos binarios> --salida medicion/resultados/tesis
python3.11 medicion/informe.py medicion/resultados/tesis
```

## Comparación L1 / L2 (ensayo)

> **Es un ensayo, no un resultado de la tesis.** La L2 es **federada, 11 de 15**: si 11 miembros
> se ponen de acuerdo, pueden robar los fondos, y **no tiene salida unilateral** para el saldo de
> la L2 ([`docs/l2/federada.md`](../docs/l2/federada.md)). Aquí la federación entera corre en una
> sola máquina, con llaves de PRUEBA. No tiene la misma seguridad que la L1.

Compara la misma transferencia en la cadena base y en la L2, con el servicio real
`quantic-l2-servicio` y sin cambiar el protocolo ni las reglas del puente.

- `l1l2.py` arma el plan (L1 y lotes de 1, 10, 100 y 1 000, 5 repeticiones por omisión) en orden
  aleatorio y en una sola sesión. Por corrida arranca un nodo regtest nuevo (y, en la L2, el
  servicio), mide y los apaga. Se niega a escribir en una carpeta que ya tenga `corridas.csv`.
- `informe_l1l2.py` arma `informe.md` con lo **medido** y lo **calculado** en secciones separadas.
- `l1l2.py --sin-l1` corre solo la L2. `comparar_latencia.py` compara corridas `antes-<k>` y
  `despues-<k>` de un cambio en el servicio (ensayo en `resultados/l2-latencia-tx/`: la latencia
  de `POST /tx` con 1000 pendientes, antes y después de guardar en memoria el estado con las
  pendientes).
- `quantic-medicion`:
  - `l2-preparar` crea la salida puente y un depósito con la cartera de PRUEBA, y escribe la
    configuración del servicio (los parámetros de su prueba de punta a punta);
  - `l2-firmar` firma transferencias y un retiro;
  - `l2-motor` mide el motor (`quantic-l2-federada`) en el proceso, sin HTTP;
  - `costo` da bytes, vbytes, firmas ML-DSA y costo (C23) de transacciones.

Qué se mide y qué se calcula:

| Medido en regtest | Calculado |
|---|---|
| Bytes, vB, costo y tarifa de la transferencia de la L1, del depósito y de cada lote (barrido, base, el de N transferencias, el del retiro) | Bytes y tarifa de la L1 por transferencia de la L2 (lote ÷ N) |
| tx/s por la API **con el tope** de 1 000 peticiones por minuto por IP (mide el tope, no la capacidad) | Capacidad por espacio en bloques de 4 y 8 MB |
| tx/s del motor, sin HTTP | Tiempos con bloques de 120 s (confirmación, 21 confirmaciones, depósito con 30) |
| Latencia de `POST /tx` y `POST /armar`, y hasta que el lote está en un bloque minado a pedido | Cuándo compensa usar la L2, para cada tamaño de lote |

El tope del servicio no se cambia ni se esquiva: el cliente espacia las peticiones, esa espera no
cuenta como latencia y cada rechazo 429 se anota.

<!-- tabla-l1l2: inicio (la escribe informe_l1l2.py) -->
Del ensayo en `medicion/resultados/l1l2-piloto` (semilla 2285053276, 25 corridas):

Por transferencia. Tiempos con bloques de 120 s. «M» es medido y «C» es calculado.

| Sistema | tx/s (M) | Bytes en la L1 (M en la L1; C en la L2) | vB en la L1 | Tarifa de la L1 en quanta | Aceptación (M) | Primera confirmación (C) | Definitiva, 21 conf. (C) |
|---|---|---|---|---|---|---|---|
| L1 | 1 524 aceptadas en la mempool, **no confirmadas**; capacidad por bloque (C): **4.41 tx/s con 4 MB y 8.82 con 8 MB** | 7 550 | 2 021 | 4 042 | 0.64 ms | ~2 min | ~42 min |
| L2, lote de 1 | API 133.8 (una sola petición, no es un ritmo); motor 4 363 | 81 437 | 20 478 | 40 956 | 7.26 ms (la federación) | ~2 min + espera del lote | ~42 min + espera del lote |
| L2, lote de 10 | API 18.0 (mide el tope); motor 4 289 | 8 144 | 2 048 | 4 096 | 9.67 ms (la federación) | ~2 min + espera del lote | ~42 min + espera del lote |
| L2, lote de 100 | API 16.5 (mide el tope); motor 4 120 | 814.4 | 204.8 | 409.6 | 21.4 ms (la federación) | ~2 min + espera del lote | ~42 min + espera del lote |
| L2, lote de 1000 | API 7.56 (lo limita la latencia del servicio, por debajo del tope); motor 4 295 | 81.4 | 20.5 | 41.0 | 127.9 ms (la federación) | ~2 min + espera del lote | ~42 min + espera del lote |

Las 1 524 tx/s de la L1 son transacciones que la mempool acepta por segundo, no confirmaciones. Lo que la L1 puede confirmar lo limita el espacio: 4.41 tx/s con bloques de 4 MB y 8.82 con 8 MB (sección «Capacidad por espacio en la L1» del informe).
<!-- tabla-l1l2: fin -->

```sh
cargo build --release -p quantic-node -p quantic-medicion -p quantic-l2-servicio
python3.11 medicion/l1l2.py --quanticd target/release/quanticd \
  --medicion target/release/quantic-medicion --servicio target/release/quantic-l2-servicio \
  --salida medicion/resultados/l1l2-piloto
python3.11 medicion/informe_l1l2.py medicion/resultados/l1l2-piloto --readme medicion/README.md
```


## Análisis estadístico (`analisis.py`)

Lee el `corridas.csv` de una sesión y escribe en `--salida` las tablas `tablas/*.csv`, los
gráficos `graficos/*.png` e `informe.md`. Va con versiones fijadas
(`requirements-analisis.txt`):

```sh
python3.11 -m venv .venv-analisis && .venv-analisis/bin/pip install -r medicion/requirements-analisis.txt
.venv-analisis/bin/python medicion/analisis.py medicion/resultados/<sesión>/corridas.csv --salida <carpeta>
.venv-analisis/bin/python -m unittest discover -s medicion/pruebas_analisis   # solo datos sintéticos
```

**Puertos.** `piloto.py`, `l1l2.py` y `memoria_nodo.py` toman los puertos de `puertos.py`, el
mismo módulo que usa el arnés de resistencia. Son puertos fuera del rango efímero del sistema,
sin repetir y libres al elegirlos. Al arrancar quanticd, bitcoind o el servicio de la L2 se
comprueba que quien responde es el proceso arrancado y no otro en su puerto; si no, la
corrida se detiene. Pruebas, sin binarios de Quantic ni de Bitcoin Core:
`python3 -m unittest discover -s medicion/pruebas_puertos`.

- **Unidad de análisis: la corrida.** Se contrasta `quantic` (híbrida) con `solo-schnorr`.
  `bitcoind` solo se describe.
- **Por combinación:** media, mediana, desviación, p95, IC 95 % de la media y cambio relativo.
  Los atípicos (1,5 × RIC) se cuentan y no se quitan.
- **Cinco contrastes unilaterales** (α = 0,05, Holm). Están descritos en el docstring del
  script. Entre grupos: Shapiro-Wilk, y después Welch + d de Cohen o Mann-Whitney + delta de
  Cliff. Contra 12 s: t de una muestra o Wilcoxon.
- **Contraste 5 (p95 de la latencia < 12 s).** Es un cuantil, así que se usa la prueba binomial
  exacta del cuantil, y la t o Wilcoxon solo como dato. **Con 40 corridas no puede salir
  significativa** ni con las 40 por debajo de 12 s (0,95⁴⁰ ≈ 0,13). Hacen falta al menos 59
  corridas de `quantic` en «lleno». Está pendiente de decidir.
- **Contraste 3.** Antes se comprueba que los bloques se llenaron por igual: todas las corridas
  «lleno» dejaron transacciones fuera, y la mediana de bytes por bloque difiere menos del 5 %. El
  límite del bloque es dinámico (`blocksize.rs`) y ningún RPC lo da. Los dos grupos parten de un
  regtest nuevo con el mismo procedimiento, así que comparten el límite.
- **Bytes por transacción.** Se comparan en la tabla, y solo se contrastan si varían entre
  corridas.
- `piloto.py` ahora guarda `duracion_s` y `espera_carga_s` por corrida.

**Cuánto tardarían las 240 corridas (sin ejecutarlas).** Los pilotos no guardaban la duración.
De la salida de 12 corridas piloto (2 a 27 s cada una, contando el arranque de los nodos) salen
unas **0,8 h** de corridas (1,0 h con el p95 de cada combinación). A eso se suma la espera a que la
máquina quede sin carga antes de cada corrida, que no se midió. Con 60 s de espera por corrida
serían unas **4,8 h**. Con `espera_carga_s` en la próxima sesión, la estimación será exacta.
