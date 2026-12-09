# Checkpoints: guía para custodios

Un checkpoint fija un bloque `(altura, id)`: toda cadena que no lo contenga es inválida. Así,
alquilar hashrate de SHA-256 no alcanza para reescribir la historia reciente. Las reglas están
en `crates/quantic-consensus/src/checkpoint.rs`:

- **5 de 7 custodios**, cada uno con **dos** firmas: ML-DSA-87 y SLH-DSA-SHA2-256s (categoría 5).
  Si una de las dos familias se rompe, la otra sigue protegiendo.
- Lo que se firma es `SHA3-384(largo ‖ "Quantic/checkpoint" ‖ magia de la red ‖ altura ‖ id)`, con
  contexto `QTC-CKP-v1`. Una firma de testnet no vale en mainnet, ni la de una altura en otra.
- Caducan a los 262.800 bloques (~1 año): no pueden congelar la cadena para siempre.
- Se emiten cada 30 bloques (~1 hora). El retiro programado (minería fusionada > 30 % de BTC y
  ningún pool > 40 %) es una regla de gobernanza, no de código.

Los 7 custodios y sus llaves públicas son el supuesto **S4**, abierto hasta la ceremonia de
génesis: 7 personas u organizaciones distintas, de al menos 4 países, con llaves generadas sin
conexión, y nadie que controle más de una.

## La herramienta: `quantic-ckp`

Es un binario aparte, que **no abre ninguna conexión**. Úselo en una máquina que nunca se
conecte a la red. La llave es una semilla de 128 bytes (32 para ML-DSA y 96 para SLH-DSA) en un
archivo de texto con suma de control, para poder respaldarla en papel y detectar errores al
copiarla a mano.

### Una vez: generar la llave

```sh
quantic-ckp keygen --out custodio.key      # no pisa un archivo existente; permisos 0600
```

Imprime las llaves públicas en JSON (`mldsa_pk`, `slh_pk`). Ese JSON es lo que se entrega en la
ceremonia para cargarlo en los parámetros de la red. `quantic-ckp pubkey --key custodio.key` lo
vuelve a mostrar.

### Cada checkpoint

1. **El coordinador** publica red, altura e id del bloque a fijar.
2. **Cada custodio** comprueba en su propio nodo que ese bloque está en su cadena activa
   (`getblockhash <altura>`). Después copia los tres datos a la máquina sin conexión y firma:

   ```sh
   quantic-ckp sign --key custodio.key --signer 3 --network mainnet --height 43200 --block <id>
   ```

   La firma (~69 KB en hex) sale por la salida estándar. La herramienta comprueba la firma
   antes de entregarla, y si la red ya tiene custodios cargados, también que la llave sea la
   del número `--signer`. `quantic-ckp message …` muestra el hash que se firma, por si se quiere
   comparar con lo que muestra otro custodio.
3. **El coordinador** junta las firmas (en hex, o `@archivo`), comprueba y entrega:

   ```sh
   quantic-ckp combine --height 43200 --block <id> @s0.hex @s1.hex @s3.hex @s4.hex @s6.hex > ckp.hex
   quantic-ckp verify --network mainnet @ckp.hex        # sale con código 1 si no alcanza
   quantic-cli rpc submitcheckpoint @ckp.hex
   ```

   `combine` ordena por custodio y descarta las firmas repetidas. Para probar antes de que la
   red tenga custodios: `verify --signers custodios.json --threshold 5`, con un arreglo de los
   JSON de `keygen`.

## En los nodos

- `submitcheckpoint <hex>` verifica y guarda: `true` si es nuevo, `false` si ya estaba, o un
  error si no alcanzan las firmas.
- Un checkpoint nuevo se guarda firmado y se reenvía a los pares que no lo tienen, también a
  los que se conectan después. Si contradice la cadena activa, el nodo deshace hasta antes del
  bloque que no coincide, que queda inválido.
- Antes de verificar las firmas (lo caro), el nodo comprueba que el checkpoint nombre al menos 5
  custodios existentes. Un par que manda firmas inválidas se castiga: cada intento le cuesta la
  conexión.
- `getcheckpointstatus` muestra los custodios cargados, el umbral, el último checkpoint, quiénes
  lo firmaron, a qué altura caduca y si está en la cadena activa.

Regtest no tiene custodios (umbral 0): ahí los checkpoints se ignoran. Las pruebas
(`crates/quantic-testkit/tests/checkpoints.rs`) arman una ceremonia de 7 llaves de prueba.
