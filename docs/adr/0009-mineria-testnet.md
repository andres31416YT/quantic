# ADR 0009: quién mina la testnet al principio, y qué asegura la AuxPoW

- Estado: aceptado (2026-12-22, decisión del dueño; propuesto el 2026-12-18), antes del génesis
  de testnet. **Aceptarlo no autoriza a lanzar testnet ni a levantar ninguna red:** el génesis
  sigue en pausa hasta que el dueño lo decida.
- Afecta a: la operación de testnet y la de mainnet. **Sin cambios de código** (ni consenso, ni
  firmas, ni parámetros).
- Relacionado: [`mineria-fusionada.md`](../mineria-fusionada.md), [`testnet.md`](../testnet.md),
  [`dificultad-inicial.md`](../dificultad-inicial.md), [ADR 0008](0008-minimos-semillas-testnet.md)

## Contexto

Testnet se fusiona con **testnet4** de Bitcoin (decidido en `testnet.md`). Al lanzarla no va a
haber ningún pool real de testnet4 minándola: nadie la conoce todavía, y no tiene sentido pedir
a un pool que integre una red que no existe. Testnet tampoco tiene ancla de dificultad: arranca
en `pow_limit` (en promedio 2^32 hashes SHA-256d por bloque), con fase de arranque de 1 h hasta
el bloque 2 160.

Hay que decidir quién produce los bloques desde el bloque 1, y dejar escrito qué asegura y qué
no asegura la AuxPoW, porque de eso depende la seguridad de mainnet.

## Decisión

### 1. Un minero propio desde el lanzamiento; los pools reales, después

- Testnet la mina desde el bloque 1 un **minero propio del proyecto**: el pool de prueba de
  `scripts/regtest-4-nodos.sh` (paso 5), adaptado. Hoy ese pool arma una coinbase con el
  `commitment` de `getauxblock`, la rama Merkle y un encabezado de 80 B con un bloque anterior
  inventado, y mina hasta el objetivo de Quantic. Adaptado quiere decir:
  - toma la plantilla de un nodo **testnet4 real** (`bitcoind -testnet4`, `getblocktemplate`) y
    pone el compromiso `QNTCBLK:` ‖ id en su coinbase, así el encabezado es un candidato real
    de testnet4 y el ensayo se parece a lo que hará un pool de verdad;
  - el trabajo lo hace hardware SHA-256d (un ASIC o un minero en C/GPU), no Python;
  - entrega con `submitauxblock` y, si el mismo encabezado alcanza el objetivo de testnet4,
    también lo entrega a testnet4.
- **Los pools reales de testnet4 se invitan después**, cuando la red esté estable y documentada
  (`mineria-fusionada.md`). El minero propio puede seguir como respaldo.

### 2. Qué comprueba `check_auxpow`, y qué no (por diseño)

`quantic_consensus::auxpow::check_auxpow` exige tres cosas, todas obligatorias:

1. la etiqueta `QNTCBLK:` aparece **exactamente una vez** en la coinbase del padre, seguida del
   id del bloque de Quantic;
2. la rama Merkle lleva el txid de esa coinbase a la raíz del encabezado padre de 80 B;
3. SHA-256d de ese encabezado ≤ **objetivo de Quantic**.

**No verifica la cadena padre**: ni su bloque anterior, ni su altura, ni su dificultad, ni que
ese bloque exista en Bitcoin. Es el mismo diseño que Namecoin desde 2011, y es intencional:

- el nodo de Quantic no necesita un nodo de Bitcoin ni confiar en uno;
- un pool cobra en Quantic por encabezados que **no** alcanzan el objetivo de Bitcoin (ese es el
  sentido de la minería fusionada: no gastar energía extra);
- lo que se prueba es **trabajo SHA-256d gastado sobre este bloque de Quantic**, que no se
  puede reutilizar para otro (el id va comprometido una sola vez en la coinbase).

Consecuencia: el pool de prueba con un bloque anterior inventado produce bloques de testnet
válidos. Conectarlo a testnet4 real es una decisión de operación, para ensayar; el consenso no
lo exige ni lo comprueba.

### 3. De qué depende la seguridad de mainnet

Como la AuxPoW solo mide trabajo, **la seguridad de mainnet depende de cuánto hash de Bitcoin
participe** minando Quantic. Un atacante necesita superar ese hash, no el de todo Bitcoin: si
participa el 5 % del hash de Bitcoin, basta un poco más que eso, alquilado o desviado. Por eso
existen, y no se tocan:

- **`max_reorg_depth` = 20**: ningún nodo sigue una rama que deshaga más de 20 bloques;
- **checkpoints 5 de 7** (S4, C15, ML-DSA-87 + SLH-DSA-256s), cada 30 bloques, que fijan la
  historia aunque aparezca una rama con más trabajo;
- el **ancla de dificultad** de mainnet (1 PH/s) y la fase de arranque, que limitan lo que se
  puede minar barato al principio.

En testnet el problema es el mismo y más agudo: con solo el minero propio y la dificultad en
`pow_limit`, cualquiera con un ASIC puede superarlo. Eso es aceptable en una red sin valor, y
justamente sirve para ensayar los checkpoints y el modo seguro con ataques reales.

### 4. Reglas de operación

- **RPC del minero solo en `127.0.0.1`** (o `::1`), o desde otra máquina **por túnel SSH**
  (`ssh -L 19734:127.0.0.1:19734 …`). Nunca `rpc_allow_remote = true` en el nodo del minero: el
  RPC no va cifrado, y `getauxblock`/`submitauxblock` deciden quién cobra cada bloque. El nodo ya
  se niega a escuchar el RPC fuera de localhost sin esa opción.
- **Las 7 llaves de custodio de testnet son de prueba.** Se generan con `quantic-ckp` y el
  procedimiento completo (para ensayarlo), pueden tenerlas miembros del proyecto, y **nunca se
  reutilizan en mainnet**: ni las llaves, ni las frases, ni el hardware donde se generaron.
- **Las de mainnet salen de otra ceremonia**: sin conexión, con llaves nuevas, con los criterios
  completos de S4 y el procedimiento de `ceremonia-genesis.md`.
- Nada de esto arranca ninguna red: cada paso sigue necesitando la autorización explícita del
  responsable del proyecto.

## Consecuencias

- Testnet tiene bloques desde el primer minuto sin depender de terceros, y el minero propio
  ensaya el mismo protocolo (`getauxblock`/`submitauxblock`) que usarán los pools reales.
- Mientras solo mine el proyecto, testnet está centralizada y es fácil de atacar. Se acepta: no
  tiene valor y sirve para ensayar las defensas.
- Queda escrito, para auditores y pools, que la AuxPoW no valida la cadena padre y que la
  seguridad de mainnet descansa en el hash que participe más los checkpoints y el tope de
  reorganización.
- No hay cambios de código. Si más adelante se quisiera una comprobación automática de que las
  llaves de custodio de testnet y mainnet son distintas, iría en otro PR.
