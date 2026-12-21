# Benchmark de firmas (Tesis 1)

Tamaños y tiempos de ECDSA, Schnorr, ML-DSA-44/65/87, Falcon-512, SLH-DSA y la firma híbrida
Schnorr + ML-DSA-87 de Quantic, medidos en la misma máquina con el mismo método. Todas las cifras
salen de [`resultados/firmas.csv`](resultados/firmas.csv); ninguna está copiada de otra fuente.

Repetir: `bash bench-firmas/medir.sh` (unos 40 s de medición y la compilación). El proyecto está
fuera del workspace del nodo y no añade dependencias a ningún crate del protocolo.

## Entorno

```text
fecha: 2026-12-21T21:36:54Z
commit: 6a1a4cb549663e47b95a872eb40887453a093c72
rustc: rustc 1.97.0 (2d8144b78 2026-07-07)
perfil: release, codegen-units=1, lto=thin, sin target-cpu=native
núcleo fijado: taskset -c 2
muestras por operación: 51
cpu: Intel(R) Core(TM) i9-14900HX
núcleos lógicos: 24
sistema: Linux 6.18.33.2-microsoft-standard-WSL2 x86_64
virtualización: WSL2
crates medidos (de Cargo.lock):
  k256 0.14.0
  ml-dsa 0.1.2
  slh-dsa 0.2.0
  fn-dsa 0.4.0
  libcrux-ml-dsa 0.0.12
```

## Tamaños (bytes)

| Algoritmo | Nivel | Llave pública | Llave privada | Firma |
|---|---|---:|---:|---:|
| ECDSA secp256k1 | clásico (~128 bits); ninguno frente a Shor | 33 | 32 | 64 |
| Schnorr BIP-340 | clásico (~128 bits); ninguno frente a Shor | 32 | 32 | 64 |
| ML-DSA-44 | NIST categoría 2 | 1312 | 32 | 2420 |
| ML-DSA-65 | NIST categoría 3 | 1952 | 32 | 3309 |
| ML-DSA-87 | NIST categoría 5 | 2592 | 32 | 4627 |
| Falcon-512 (FN-DSA, borrador) | NIST categoría 1 | 897 | 1345 | 666 |
| SLH-DSA-SHA2-128s | NIST categoría 1 | 32 | 64 | 7856 |
| SLH-DSA-SHA2-128f | NIST categoría 1 | 32 | 64 | 17088 |
| SLH-DSA-SHA2-192s | NIST categoría 3 | 48 | 96 | 16224 |
| SLH-DSA-SHA2-256s | NIST categoría 5 | 64 | 128 | 29792 |
| Híbrida Schnorr + ML-DSA-87 (la del nodo) | ML-DSA-87 (categoría 5) y además Schnorr (clásico) | 2624 | 64 | 4691 |
| Híbrida Schnorr + ML-DSA-87, verificación doble (la del nodo de producción) | ML-DSA-87 (categoría 5) y además Schnorr (clásico) | 2624 | 64 | 4691 |

- **Llave privada:** lo que hay que guardar. En ML-DSA es la semilla de 32 B, que FIPS 204 permite;
  la forma expandida que define la norma mide 2 560, 4 032 y 4 896 B (dato de FIPS 204, no medido
  aquí). En la híbrida son las dos semillas de 32 B.
- **Falcon-512:** `fn-dsa` da firmas de largo fijo, 666 B. El formato comprimido de Falcon es de
  largo variable y, en promedio, algo más corto.
- **Híbrida:** llave = 32 + 2 592 B, firma = 64 + 4 627 B. Dentro de una hoja 0x03 cada firmante
  publica además sus dos llaves: 7 315 B por firmante.

## Tiempos (µs por operación, un núcleo)

Mediana y, entre paréntesis, cuartiles 1 y 3, de 51 muestras. Cada muestra repite la operación
las veces que hagan falta para durar al menos 20 ms. El CSV trae también el mínimo y el máximo.

| Algoritmo | Generar | Firmar | Verificar |
|---|---:|---:|---:|
| ECDSA secp256k1 | 27,8 (27,3–28,2) | 31,3 (30,8–32,4) | 37,3 (36,6–38,2) |
| Schnorr BIP-340 | 27,7 (27,2–28,2) | 28,1 (27,5–29,0) | 36,5 (35,8–36,9) |
| ML-DSA-44 | 124,2 (121,7–127,1) | 308,2 (289,9–332,9) | 71,2 (70,1–71,8) |
| ML-DSA-65 | 209,7 (206,4–212,1) | 499,7 (465,3–541,1) | 110,1 (109,6–110,7) |
| ML-DSA-87 | 325,0 (321,1–329,7) | 559,4 (506,1–589,9) | 173,4 (171,1–175,1) |
| Falcon-512 (FN-DSA, borrador) | 1,47 ms (1,38 ms–1,57 ms) | 144,9 (143,5–146,0) | 8,2 (8,0–8,3) |
| SLH-DSA-SHA2-128s | 12,63 ms (12,55 ms–12,97 ms) | 98,79 ms (97,45 ms–100,11 ms) | 93,6 (92,5–95,9) |
| SLH-DSA-SHA2-128f | 197,8 (195,9–202,1) | 4,64 ms (4,57 ms–4,74 ms) | 284,2 (281,4–294,1) |
| SLH-DSA-SHA2-192s | 19,11 ms (18,91 ms–19,60 ms) | 211,12 ms (207,73 ms–214,10 ms) | 185,3 (184,4–189,5) |
| SLH-DSA-SHA2-256s | 13,70 ms (13,48 ms–14,14 ms) | 199,62 ms (197,37 ms–201,75 ms) | 277,4 (270,1–282,0) |
| Híbrida Schnorr + ML-DSA-87 (la del nodo) | 344,8 (339,4–349,8) | 673,6 (595,4–725,8) | 211,8 (206,9–214,2) |
| Híbrida Schnorr + ML-DSA-87, verificación doble (la del nodo de producción) | 343,0 (338,1–347,8) | 621,9 (580,3–682,0) | 277,1 (273,6–281,0) |

## Qué se mide exactamente

- **Mensaje** de 32 B. ECDSA firma ese resumen tal cual (RFC 6979, como Bitcoin). Schnorr es BIP-340
  con aleatoriedad auxiliar.
- **Generar** incluye derivar la llave pública y codificarla. ML-DSA y SLH-DSA parten de una semilla
  aleatoria (`from_seed`, `slh_keygen_internal`), igual que el nodo.
- **Firmar:** ML-DSA en modo «hedged» con contexto, como el nodo; SLH-DSA aleatorizada con contexto;
  Falcon decodifica la llave privada en cada firma, porque así trabaja su API.
- **Verificar** parte de la llave y la firma **codificadas**, como llegan en una transacción: incluye
  decodificarlas.
- **Híbrida:** el código del nodo (`quantic_crypto::hybrid`), sin tocar. La fila «verificación doble»
  es la del binario de producción (`--features production`): verifica ML-DSA-87 con dos librerías.
- Antes de medir, cada esquema firma, verifica y comprueba que rechaza la firma con un bit cambiado.

## Lectura rápida

Cada proporción divide dos medianas de la tabla de tiempos, de esta misma corrida; entre paréntesis va el par de medidas.

- **Verificar**, lo que hace cada nodo con cada firma: el más rápido es Falcon-512 (FN-DSA, borrador), con 8,2 µs.
- ML-DSA-87 tarda 4,7 veces (173,4 / 36,5 µs) lo que Schnorr.
- La híbrida, con una sola librería, tarda 5,8 veces (211,8 / 36,5 µs) lo que Schnorr.
- La híbrida del binario de producción, con la verificación doble de ML-DSA-87, tarda 7,6 veces (277,1 / 36,5 µs) lo que Schnorr.
- **Tamaño:** la firma híbrida mide 73 veces una de Schnorr (4691 / 64 B) y 7,0 veces una de Falcon-512 (4691 / 666 B).
- **SLH-DSA, variantes «s»:** firmar tarda de 0,10 a 0,21 s. Sirve para firmas raras (checkpoints, recuperación), no para cada gasto.

## Limitaciones

- **Una sola máquina, en WSL2.** El reloj de la CPU varía (turbo, núcleos P y E) y la virtualización
  añade ruido. El proceso se fija a un núcleo, pero no se pudo fijar la frecuencia ni elegir un
  núcleo P. Entre dos corridas completas, con minutos de diferencia, la mediana de verificar
  ML-DSA-87 pasó de 166,6 a 173,4 µs (4 %), y la de la híbrida con verificación doble de 294,3 a
  277,1 µs (6 %). Este informe y el CSV son de la segunda corrida; la primera no se guardó. Las proporciones entre algoritmos son más fiables que
  los valores absolutos.
- **Una librería por algoritmo**, todas en Rust puro, sin `target-cpu=native`. Otras implementaciones
  (las de referencia en C, o con AVX2 en tiempo de compilación) pueden ser bastante más rápidas.
  `fn-dsa` sí detecta AVX2 en tiempo de ejecución.
- **Falcon-512 / FN-DSA:** FIPS 206 no está publicada. `fn-dsa` 0.4.0 implementa el borrador, y sus
  llaves y firmas pueden no ser compatibles con la norma final. Firmar usa coma flotante, lo que
  complica hacerla en tiempo constante en otras plataformas.
- **No se mide** el tiempo en tiempo constante, el consumo de memoria ni la verificación por lotes.
  Tampoco SLH-DSA con SHAKE ni las variantes 192f/256f.
- **Seguridad clásica de ECDSA y Schnorr:** el «~128 bits» es la estimación habitual para secp256k1;
  ante una computadora cuántica con el algoritmo de Shor no dan ninguna.
