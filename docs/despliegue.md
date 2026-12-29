# Despliegue por red

**Cada paso que publica algo o arranca una red pública requiere la autorización explícita del
responsable del proyecto.** Eso incluye la ceremonia de génesis, llenar `spec/lanzamiento/`,
crear una etiqueta `v*` (que publica binarios por `release.yml`), levantar semillas o nodos en
servidores, abrir puertos a Internet y tocar DNS o dominios.

Estado hoy: regtest está disponible; testnet y mainnet **no están lanzadas**. Lo que falta para
cada una está en [`parametros-lanzamiento.md`](parametros-lanzamiento.md) y lo lista
`quanticd --verificar-lanzamiento --network <red>`. Hasta que la lista salga completa, un
binario de producción no arranca testnet ni mainnet.

Archivos de despliegue (ninguno se levanta solo):

| Archivo | Qué es |
|---|---|
| `config/{mainnet,testnet,regtest}.toml.example` | Configuración del nodo por red |
| `config/quantic-seeder.{mainnet,testnet}.toml.example` | Sembrador DNS por red (zona `PENDIENTE(usuario)`) |
| `contrib/systemd/quanticd@.service` | Nodo con systemd, una instancia por red, endurecido |
| `contrib/systemd/quantic-seeder@.service` | Sembrador con systemd, una instancia por red |
| `docker/docker-compose.{testnet,mainnet}.yml` | Un nodo por red en Docker (el CI solo los valida) |
| `docker/docker-compose.regtest.yml` | Red regtest de 4 nodos ([`regtest.md`](regtest.md)) |

## 1. Puertos y cortafuegos

| Red | P2P (abrir a Internet) | RPC (nunca abrir) | Carpeta de datos | DNS 53 |
|---|---|---|---|---|
| mainnet | 9733/tcp | 127.0.0.1:9734 | `<datadir>/` | solo en las semillas |
| testnet | 19733/tcp | 127.0.0.1:19734 | `<datadir>/testnet/` | solo en las semillas |
| regtest | 29733/tcp (solo local) | 127.0.0.1:29734 | `<datadir>/regtest/` | — |

- **P2P:** entrada TCP abierta en el puerto de la red. Sin ella el nodo igual funciona (solo
  salientes), pero no ayuda a la red.
- **RPC:** no va cifrado. Solo escucha en 127.0.0.1. Un `rpc_listen` fuera de localhost no arranca
  sin `rpc_allow_remote = true`; si lo necesita, póngalo detrás de un túnel (SSH, WireGuard) y no
  lo publique. En Docker el RPC no se publica: se usa con `docker compose exec`.
- **DNS:** solo los servidores de semillas abren 53/udp y 53/tcp, redirigidos al 5353 del
  sembrador (que corre sin privilegios).
- Salida: el nodo necesita conectarse a cualquier IP en el puerto P2P de su red y resolver DNS.

## 2. Regtest (local)

Red local, sin valor y sin semillas. No necesita autorización.

Un nodo en su máquina:

```sh
cargo build --release -p quantic-node -p quantic-cli
target/release/quanticd --network regtest &        # datos en ~/.quantic/regtest/
ADDR=$(target/release/quantic-cli --network regtest address)   # pide la frase de prueba sin eco
target/release/quantic-cli --network regtest rpc generatetoaddress 10 "\"$ADDR\""
target/release/quantic-cli --network regtest rpc getblockchaininfo
```

Detenerlo: Ctrl-C (o `kill` de su PID). Para empezar de cero, borre `~/.quantic/regtest/`.

Red de 4 nodos en Docker, que se levanta, prueba y baja sola:

```sh
scripts/regtest-4-nodos.sh
```

Con systemd, si quiere un regtest persistente en una máquina de pruebas: `config/regtest.toml.example`
en `/etc/quantic/regtest.toml` y `systemctl start quanticd@regtest`.

## 3. Testnet

Orden estricto. Cada paso con **[autorización]** espera el visto bueno del responsable.

1. **Puerta de la fase 0** ([`testnet.md`](testnet.md), «Puerta de entrada»): las pruebas propias
   y el CI en verde en el commit que se lance, la autorrevisión de
   [`auditoria/`](auditoria/README.md) al día, `quanticd --network testnet --verificar-lanzamiento`
   sin pendientes y la autorización explícita del responsable. La auditoría externa no es
   requisito para la testnet, sino para la mainnet
   ([ADR 0010](adr/0010-auditoria-puerta-mainnet.md)).
2. **[autorización] Ceremonia de testnet** con custodios de prueba
   ([`ceremonia-genesis.md`](ceremonia-genesis.md), criterios de S4 relajados).
3. **[autorización] Llenar `spec/lanzamiento/testnet/`:** `custodios.json`, `semillas.toml` y
   `genesis.toml` ([`spec/lanzamiento/README.md`](../spec/lanzamiento/README.md)).
4. Pasar los datos a Rust y comprobar, en un PR con CI verde:

   ```sh
   scripts/custodios-a-rust.py testnet
   scripts/semillas-a-rust.py testnet
   # hora, mensaje e id en genesis_spec (crates/quantic-consensus/src/genesis.rs)
   cargo test --workspace
   cargo run -p quantic-testkit --example tabla-parametros > docs/parametros-lanzamiento.md
   scripts/verificar-lanzamiento.sh testnet        # tiene que salir con 0
   ```

   Y a mano el flujo `Lanzamiento` (`.github/workflows/lanzamiento.yml`), que corre
   `testnet_listo_para_lanzar` con `production`.
5. **Verificación independiente** del génesis (`ceremonia-genesis.md` §4): `quantic-ckp genesis`
   y `spec/vectors/generadores/genesis.py` dan el mismo id.
6. **[autorización] Etiqueta firmada `v…`**: dispara `release.yml`, que publica los binarios con
   sus sumas y atestaciones. Nadie crea la etiqueta sin el visto bueno.
7. **[autorización] Semillas:** sembradores DNS con `quantic-seeder@testnet`
   (`config/quantic-seeder.testnet.toml.example`), con DNSSEC y los dominios del plan
   ([`seeder.md`](seeder.md)). Comprobar que las zonas responden firmadas.
8. **[autorización] Nodos** según el plan de infraestructura: `quanticd@testnet` o
   `docker/docker-compose.testnet.yml`, en regiones, proveedores y ASN distintos. Justo antes,
   a mano: `quanticd --network testnet --verificar-lanzamiento` (con la hora del génesis: tiene
   que estar en el futuro o ser de hace ≤ 2 h; [`dificultad-inicial.md`](dificultad-inicial.md)).
   `ExecStartPre` vuelve a correr `--verificar-lanzamiento --ya-arrancada`, que omite solo la
   hora, para que los nodos puedan reiniciar después del arranque.
9. **Minería fusionada con testnet4** de Bitcoin: pools piloto con `getauxblock` /
   `submitauxblock` ([`mineria-fusionada.md`](mineria-fusionada.md)). El primer bloque después
   del génesis llega por fusión.
10. **Monitoreo** desde el primer bloque (`testnet.md` §3): bifurcaciones, reorganizaciones,
    tiempo entre bloques, mempool, pares, checkpoints y reparto de la minería.

## 4. Mainnet

1. **Criterios de salida de la fase 1** cumplidos ([`testnet.md`](testnet.md) §5). Entre ellos,
   la primera auditoría externa (`crypto`, `script`, `consensus` y `chainstate`) y la segunda,
   ambas sin hallazgos críticos abiertos ([`audit-scope.md`](audit-scope.md)).
2. **[autorización] Ceremonia de mainnet** con los 7 custodios definitivos (S4 completo).
3. **[autorización]** Llenar `spec/lanzamiento/mainnet/` y pasar los datos a Rust como en
   testnet (paso 4, con `mainnet`). `scripts/verificar-lanzamiento.sh mainnet` sale con 0 y el
   flujo `Lanzamiento` pasa.
4. Revisar [`parametros-lanzamiento.md`](parametros-lanzamiento.md): ningún
   `PENDIENTE(usuario)` en mainnet.

Orden del día del lanzamiento (cada paso, **[autorización]**):

1. **Publicar binarios:** etiqueta firmada → `release.yml` (sumas SHA3-384 y atestaciones).
2. **Verificación independiente:** el equipo auditor, dos custodios y una persona ajena
   compilan desde la etiqueta, comparan sumas y reproducen el génesis
   (`ceremonia-genesis.md` §4). Si alguna comprobación falla, se detiene todo.
3. **Semillas y nodos arriba:** sembradores `quantic-seeder@mainnet` con DNSSEC y nodos
   `quanticd@mainnet` del plan de infraestructura. Comprobar que se encuentran entre sí y que
   `getpeerinfo` muestra ≥ 10 salientes y ≤ 2 por /16.
4. **Primer bloque minado por fusión:** un pool con Bitcoin mainnet entrega el bloque 1 por
   `submitauxblock`; se confirma en todos los nodos de monitoreo.

## 5. Si algo falla en las primeras 24 h

- **Reorganización:** hasta 20 bloques se sigue la rama con más trabajo y se avisa (≥ 3 bloques
  ya es una alerta de monitoreo). Revisar `getchaintips` en varios nodos para ver si es una
  carrera normal o un ataque.
- **Modo seguro** (`getsafemode`): una rama válida con más trabajo divergió más de 20 bloques, o
  una rama oculta sin el doble de trabajo. El nodo **no** reorganiza solo. Se avisa en el canal
  público, se identifica la rama y se analiza la causa. Hoy **no hay** un comando RPC para salir
  del modo seguro (`Chain::clear_safe_mode` existe pero no se expone): la salida es una decisión
  explícita (checkpoint firmado por los custodios o versión nueva), nunca un atajo para
  "destrabar" sin ese análisis.
- **División de consenso** (una rama `invalid` en un nodo y `active` en otro): se detiene la
  minería piloto, se pide a los pools que paren, se publica el aviso y se analiza qué regla
  difiere. Se arregla con una versión nueva; si la cadena no se puede salvar, testnet se
  reinicia (`testnet.md` §4) y mainnet sigue el procedimiento de emergencia de la QIP que
  corresponda.
- **Volver a una versión anterior:** solo si la nueva no cambió el formato de la base. Detener
  el servicio, reinstalar el binario anterior verificado (sumas de su release) y arrancar. Si la
  base ya se migró, sincronizar desde cero en una carpeta nueva. Nunca se reutiliza una carpeta de
  otra red: la marca de red de la base lo impide.
- **Semillas caídas:** los nodos usan la lista fija tras 60 s; levantar la semilla de respaldo
  de otro operador. Sin DNSSEC válido, las respuestas se descartan (no se relaja).
- **Checkpoints:** si hace falta un checkpoint de emergencia, 5 de 7 custodios firman con
  `quantic-ckp` sin conexión ([`checkpoints.md`](checkpoints.md)).

## 6. Memoria del nodo

Con RocksDB (`--features production`), los búferes de escritura (memtables) de todas las familias
de columnas juntas tienen un tope de **64 MiB** (`TOPE_MEMTABLES`, `set_db_write_buffer_size`).
Antes, cada una de las 11 familias podía guardar hasta 64 MiB por búfer. El tope **limita esos
búferes, no el RSS total del proceso**: la caché de bloques, los lectores de tablas, la mempool y
lo que retiene el asignador de memoria van aparte. El WAL y el formato en disco no cambian.

Medido en regtest, con un nodo solo, 3 repeticiones de cada ritmo en orden al azar
(`medicion/comparar_memoria.py`, resultados en `medicion/resultados/memoria-2026-12-23/`). Las
cifras son medianas, con el rango entre corchetes:

| Ritmo | Sin tope: RSS pico | 64 MiB: RSS pico | 64 MiB + `MALLOC_ARENA_MAX=2`: RSS pico | memtables pico, sin tope → 64 |
|---|---|---|---|---|
| lento (50 tx por bloque, 3 s) | 180 MiB [178–182] | 193 MiB [192–195] | 160 MiB [152–167] | 71 → 55 MiB |
| rápido (200 tx por bloque) | 248 MiB [245–300] | 254 MiB [243–264] | 194 MiB [151–200] | 87 → 56 MiB |

La velocidad no cambia (tx/s y latencia de bloque dentro de la variación). Un tope de 128 MiB no
mejoró ni la velocidad ni el RSS pico más que la variación entre repeticiones. En ninguna corrida
se perdió un bloque confirmado tras un SIGKILL.

**Opción para operadores en Linux con glibc:** `MALLOC_ARENA_MAX=2` en el entorno de `quanticd`
(por ejemplo, `Environment=MALLOC_ARENA_MAX=2` en la unidad de systemd). Con muchos hilos, glibc
abre varias zonas de memoria y retiene lo liberado. Con 2 zonas, el RSS pico bajó un 24 % al ritmo
rápido (194 frente a 254 MiB, sin que los rangos se toquen), sin cambiar la velocidad. El código
no cambia de asignador: es solo una opción del entorno. Otros sistemas o asignadores no se
midieron.

Para seguir la memoria de RocksDB, pon `estadisticas_almacen_s = 60`: el nodo anota cada minuto
`memoria del almacén` con las memtables, la caché, los lectores y el tamaño de las SST.

