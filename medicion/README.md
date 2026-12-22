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
