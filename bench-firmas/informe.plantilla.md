# Benchmark de firmas (Tesis 1)

Tamaños y tiempos de ECDSA, Schnorr, ML-DSA-44/65/87, Falcon-512, SLH-DSA y la firma híbrida
Schnorr + ML-DSA-87 de Quantic, medidos en la misma máquina con el mismo método. Todas las cifras
salen de [`resultados/firmas.csv`](resultados/firmas.csv); ninguna está copiada de otra fuente.

Repetir: `bash bench-firmas/medir.sh` (unos 40 s de medición y la compilación). El proyecto está
fuera del workspace del nodo y no añade dependencias a ningún crate del protocolo.

## Entorno

```text
@ENTORNO@
```

## Tamaños (bytes)

@TAMANOS@

- **Llave privada:** lo que hay que guardar. En ML-DSA es la semilla de 32 B, que FIPS 204 permite;
  la forma expandida que define la norma mide 2 560, 4 032 y 4 896 B (dato de FIPS 204, no medido
  aquí). En la híbrida son las dos semillas de 32 B.
- **Falcon-512:** `fn-dsa` da firmas de largo fijo, 666 B. El formato comprimido de Falcon es de
  largo variable y, en promedio, algo más corto.
- **Híbrida:** llave = 32 + 2 592 B, firma = 64 + 4 627 B. Dentro de una hoja 0x03 cada firmante
  publica además sus dos llaves: 7 315 B por firmante.

## Tiempos (µs por operación, un núcleo)

Mediana y, entre paréntesis, cuartiles 1 y 3, de @MUESTRAS@ muestras. Cada muestra repite la operación
las veces que hagan falta para durar al menos 20 ms. El CSV trae también el mínimo y el máximo.

@TIEMPOS@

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

@LECTURA@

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
