# Ceremonia de génesis (borrador)

**Estado: borrador.** Describe el procedimiento; no crea ningún génesis ni cambia
`params.rs`. Hoy solo regtest tiene génesis (`crates/quantic-consensus/src/genesis.rs`). Mainnet
y testnet devuelven `None`, y sus custodios de checkpoints están vacíos (SUPUESTO **S4**). La
ceremonia se hace solo con autorización explícita del responsable del proyecto.

La ceremonia cierra S4: fija los 7 custodios de checkpoints y el bloque génesis de una red. Se
hace una vez para testnet (con custodios de prueba, ver [`testnet.md`](testnet.md)) y otra para
mainnet. Este documento habla de mainnet; testnet sigue los mismos pasos con criterios más
laxos.

## 1. Qué se fija

| Dato | Dónde queda | Cómo se obtiene |
|---|---|---|
| Llaves públicas de los 7 custodios (ML-DSA-87 + SLH-DSA-SHA2-256s) | `spec/lanzamiento/<red>/custodios.json` → `scripts/custodios-a-rust.py` → `lanzamiento/<red>/custodios.rs` (`checkpoint_signers`) | `quantic-ckp keygen` de cada custodio |
| Umbral | `checkpoint_threshold` (5, ya fijo) | — |
| Hora del génesis | `spec/lanzamiento/<red>/genesis.toml` y `genesis_spec` en `genesis.rs` | se acuerda antes, en UTC, redondeada |
| Mensaje del génesis (`note`) | ídem | se acuerda antes; ver 3.2 |
| Id (hash) del génesis | ídem: `genesis()` comprueba que el bloque armado dé ese id | se **calcula**: es determinista |
| `min_chainwork` | `params.rs` | 0 hasta el génesis; después del lanzamiento se fija en cada versión con el trabajo de la cadena real |
| Semillas DNS y fijas | `spec/lanzamiento/<red>/semillas.toml` → `scripts/semillas-a-rust.py` → `lanzamiento/<red>/semillas.rs` | `PENDIENTE(usuario)` hasta tener los nodos del plan de infraestructura; ver `seeder.md`. El binario de producción no arranca sin 3 semillas DNS y 6 fijas en mainnet, 1 y 3 en testnet ([ADR 0008](adr/0008-minimos-semillas-testnet.md)) |

Todo lo que se fija en la ceremonia es un dato en [`spec/lanzamiento/`](../spec/lanzamiento/README.md):
no se toca lógica. Estado de cada valor en [`parametros-lanzamiento.md`](parametros-lanzamiento.md).

El génesis es determinista: `build(params, hora, note)` arma la coinbase (que paga a
`H("QTC-GENESIS-v1" ‖ note)`, sin preimagen conocida, y nunca entra al UTXO), calcula las raíces
y busca el primer `nonce` que cumple la dificultad mínima de la red. Nadie elige el hash: lo
fijan la hora, el mensaje y los parámetros.

## 2. Requisitos de los custodios (S4)

- 7 personas u organizaciones distintas, de al menos 4 países. Nadie controla más de una llave,
  ni directa ni indirectamente (misma empresa, mismo empleador, misma familia).
- Llaves generadas en una máquina que nunca se conectó a la red y no se conectará, con el
  binario `quantic-ckp` compilado de forma reproducible (sumas SHA3-384 de `release.yml`).
- Cada custodio guarda la semilla de 128 bytes en papel (el formato tiene suma de control) en
  al menos dos lugares separados, y nadie más la conoce.
- Identidad pública: cada custodio publica quién es y cómo contactarlo para emergencias, en un
  canal que controla (web propia, firma PGP conocida, etc.).

## 3. Procedimiento

### 3.1 Antes (semanas)

1. Se elige a los 7 custodios y se publica la lista con su país y su organización.
2. Se fija la versión del código (commit y etiqueta firmada) que tendrá el génesis. Antes debe
   cumplirse la puerta de su red:
   - **Testnet:** la de la fase 0 ([`testnet.md`](testnet.md), «Puerta de entrada»), sin
     auditoría externa.
   - **Mainnet:** los criterios de salida de la fase 1 ([`testnet.md`](testnet.md) §5), entre
     ellos la primera y la segunda auditoría externa sin hallazgos críticos abiertos
     ([`audit-scope.md`](audit-scope.md), [ADR 0010](adr/0010-auditoria-puerta-mainnet.md)).
3. Cada custodio compila `quantic-ckp` desde ese commit y compara la suma SHA3-384 con la
   publicada y con la de al menos otro custodio.

### 3.2 Generación de llaves (cada custodio, por separado)

```sh
quantic-ckp keygen --out custodio.key      # en la máquina sin conexión
quantic-ckp pubkey --key custodio.key      # JSON con mldsa_pk y slh_pk
```

El JSON público se saca de la máquina sin conexión en un medio de solo lectura o a mano (QR),
nunca la semilla.

### 3.3 Reunión (en línea, grabada y con acta)

1. Cada custodio lee en voz alta el SHA3-384 de su JSON público, y el coordinador arma
   `custodios.json` en el orden acordado (índice 0 a 6). Se publica el archivo y su SHA3-384.
2. Se acuerdan la hora y el mensaje del génesis. **La hora es la del arranque real de la red**
   (cuando los pools empiezan a minar), o unos minutos después, nunca antes: ASERT regala un
   bloque por cada 120 s que el génesis quede antes del arranque (un día son ~710 bloques;
   [`dificultad-inicial.md`](dificultad-inicial.md)). Si la ceremonia o la publicación se
   atrasan, se rehace el génesis con la hora nueva. El mensaje debe incluir algo que **no se podía
   conocer antes** del día (por ejemplo, el id de un bloque reciente de Bitcoin) para demostrar
   que el génesis no se preparó con antelación. Máximo recomendado: 80 bytes en ASCII.
3. El coordinador calcula el génesis sin conexión y prepara el commit, que solo pega datos.
   No se publica todavía:

   ```sh
   # custodios.json → spec/lanzamiento/<red>/custodios.json; valida 7 llaves distintas y
   # escribe lanzamiento/<red>/custodios.rs con su SHA3-384 (el que se leyó en voz alta)
   scripts/custodios-a-rust.py <red>

   # id del génesis: hora y mensaje acordados (o --note-hex con los bytes exactos)
   quantic-ckp genesis --network <red> --time <unix> --note "<mensaje>"
   ```

   `quantic-ckp genesis` imprime en JSON la hora, el mensaje (texto y hex), el nonce, las
   raíces, el encabezado y el id; no escribe archivos ni toca el código. Valida que el mensaje
   sea ASCII imprimible de 1 a 80 bytes y que la hora no sea anterior al 5-dic-2026. Si ningún
   nonce de 32 bits cumple la dificultad con esa hora (con `0x1d00ffff` pasa en ~37 % de las
   horas), lo dice y hay que acordar otra hora, por ejemplo un segundo después. Con la
   dificultad de testnet y mainnet tarda minutos.

   Hora, mensaje e id van a `spec/lanzamiento/<red>/genesis.toml` y a `genesis_spec` en
   `crates/quantic-consensus/src/genesis.rs`: `genesis()` comprueba al armar el bloque que dé
   ese id. `quanticd --verificar-lanzamiento --network <red>` tiene que salir con 0; incluye
   **«hora del génesis = arranque real»**, que falla si el génesis es de hace más de 2 h.
   `quantic-ckp genesis` también avisa en ese caso.

### 3.4 Prueba de posesión y aceptación

Cada custodio calcula el id del génesis por su cuenta (sección 4) y, si coincide, lo firma en su
máquina sin conexión como un checkpoint de altura 0:

```sh
quantic-ckp sign --key custodio.key --signer <i> --network mainnet --height 0 --block <id_génesis>
```

Ese checkpoint **no se envía a la red**: prueba que cada custodio tiene la llave que entregó y
que acepta ese génesis. El coordinador los combina y cualquiera puede comprobarlos:

```sh
quantic-ckp combine --height 0 --block <id_génesis> @s0.hex … @s6.hex > aceptacion.hex
quantic-ckp verify --network mainnet --signers custodios.json --threshold 7 @aceptacion.hex
```

Se exige **7 de 7**: si un custodio no firma, la ceremonia se repite con su reemplazo.

### 3.5 Publicación

Se publican juntos, y nada se cambia después:

- el commit y la etiqueta firmada de la versión;
- `custodios.json` y su SHA3-384;
- la hora, el mensaje (en hex y en texto) y el id del génesis;
- `aceptacion.hex` (las 7 firmas);
- el acta y la grabación de la reunión;
- las sumas SHA3-384 de los binarios.

## 4. Verificación independiente

Cualquiera puede comprobar, sin confiar en el coordinador ni en los custodios, que el génesis
publicado es el acordado. Se pide expresamente que lo hagan al menos el equipo auditor, dos
custodios y una persona ajena al proyecto, y que publiquen su resultado.

| Qué | Cómo |
|---|---|
| **El código es el publicado** | Compilar desde la etiqueta firmada y comparar las sumas SHA3-384 de `quanticd` y `quantic-ckp` |
| **El id del génesis** | (a) `quantic-ckp genesis --network mainnet --time <hora> --note-hex <mensaje en hex>` con el binario compilado desde la etiqueta. (b) Con la implementación independiente en Python, sin código Rust: `python3 spec/vectors/generadores/genesis.py --bits 1d00ffff --time <hora> --note "<mensaje>"`. Arma la coinbase y el encabezado según `consensus-rules.md` (C1–C3, C5; etiquetas `QTC-GENESIS-v1`, `QTC-TXID-v1`, `QTC-WTXID-v1`, `QTC-MERKLE-v1`, `QTC-BLOCK-v1`), busca el primer `nonce` y da el id. Con esa dificultad, en Python puede tardar horas. Ya reproduce byte a byte el génesis de regtest y dos casos `PRUEBA-NO-USAR` (`spec/vectors/genesis.json`, verificado en cada PR). (c) Una vez publicado el binario, `quanticd --network mainnet` sin datos y `getblockhash 0` |
| **El mensaje** | Que el texto publicado sea exactamente los bytes del génesis (`getblock <id> 2`, testigo de la coinbase), y que el dato "no conocible antes" (id de bloque de Bitcoin) sea real y de ese día |
| **Las llaves de los custodios** | (a) `custodios.json` publicado = el que está en `params.rs` del commit (comparar SHA3-384). (b) `quantic-ckp verify --network mainnet --signers custodios.json --threshold 7 @aceptacion.hex` sale con código 0. (c) Cada custodio confirma, en su propio canal (sección 2), el SHA3-384 de **su** llave pública |
| **Un nodo en marcha usa esos custodios** | `getcheckpointstatus`: 7 custodios, umbral 5 |

Si cualquiera de estas comprobaciones falla, el génesis no se usa: se publica el fallo y se
repite la ceremonia.

## 5. Pérdida o compromiso de una llave de custodio

Recordatorio de lo que hace el código (`checkpoint.rs`): un checkpoint necesita 5 de 7 firmas,
cada una doble (ML-DSA-87 y SLH-DSA); caduca a los 262.800 bloques (~1 año). Las llaves de los
custodios están en `params.rs`: **hoy no hay forma de cambiarlas sin un hard fork.**

### 5.1 Antes del génesis

- **Pérdida:** el custodio genera una llave nueva (3.2) y se repite desde 3.3. Nada está
  publicado todavía, así que no hay costo.
- **Compromiso** (o sospecha): igual que la pérdida, y además el custodio explica qué pasó. Si
  el compromiso pudo afectar a la máquina sin conexión o al binario, todos los custodios
  revisan sus equipos antes de seguir.
- **Si ya se publicó** el génesis pero la red no arrancó (nadie minó encima): se descarta ese
  génesis y la ceremonia se repite entera, con mensaje nuevo.

### 5.2 Después del génesis

| Situación | Consecuencia | Qué se hace |
|---|---|---|
| 1 o 2 llaves **perdidas** | Siguen 5 custodios: los checkpoints siguen saliendo | Se agenda el reemplazo en el próximo hard fork planificado |
| 3 o más **perdidas** | No se pueden emitir checkpoints. La cadena sigue funcionando (los checkpoints caducan y no bloquean nada), pero pierde esa defensa contra el alquiler de hashrate | Hard fork para reemplazar las llaves, con prioridad |
| 1 a 4 llaves **comprometidas** | Nadie puede firmar un checkpoint sin al menos una llave honesta más: no hay riesgo inmediato | El custodio publica la revocación en su canal y deja de firmar con esa llave. Los demás no firman ningún checkpoint que no hayan comprobado en su propio nodo (ya es la regla). Hard fork para reemplazarla |
| 5 o más **comprometidas** | Pueden firmar un checkpoint falso y forzar a los nodos a deshacer hasta él | Emergencia: aviso público, versión de emergencia que quita esos custodios y rechaza sus checkpoints, y coordinación con mineros y casas de cambio |

El hard fork de reemplazo se publica como QIP, con altura de activación y las llaves nuevas
generadas con el mismo procedimiento (3.2 a 3.5). La llave vieja deja de valer desde esa altura.

**En estudio:** una rotación sin hard fork, firmada por el umbral de los custodios vigentes y con
retardo, se va a escribir como QIP (issue #61). Simplifica la pérdida, pero agrega superficie de
ataque a una defensa de consenso; la QIP tiene que mostrar que no la baja. Hasta que se apruebe,
la rotación es por hard fork, como se describe arriba.
