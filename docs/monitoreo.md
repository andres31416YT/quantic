# Monitoreo con Prometheus y Grafana

El monitoreo corre **fuera del nodo**. `monitoreo/exportador.py` lee el RPC y publica las métricas
en `/metrics`; Prometheus las guarda y evalúa las alertas; Grafana las dibuja. El nodo no cambia:
su RPC sigue en `127.0.0.1` y `rpc_allow_remote` sigue en `false`.

```text
quanticd (RPC en 127.0.0.1) ◀── exportador (127.0.0.1:9736) ◀── Prometheus ◀── Grafana
```

## Reglas

- **Nunca abra el RPC a internet para monitorear.** El exportador se niega a conectarse a algo que
  no sea loopback.
- **Credencial de solo lectura.** Un usuario de `rpcauth` limitado con `rpcwhitelist` a los seis
  métodos de abajo. El exportador rechaza la cookie, que puede todo. La lista la aplica el nodo:
  cualquier otro método da HTTP 403.
- `/metrics` no pide contraseña. Por eso escucha solo en `127.0.0.1`; otra dirección necesita
  `--escuchar-fuera-de-localhost`, y solo tiene sentido en una red privada.

## Poner el exportador junto a un nodo

1. Cree la credencial (no necesita red). El comando imprime la línea de `rpcauth`:

   ```sh
   quantic-cli rpcauth monitoreo --contrasena-archivo /etc/quantic/rpc-monitoreo
   ```

2. Agréguela a la configuración del nodo y reinícielo:

   ```toml
   rpcauth      = ["monitoreo:…$…"]
   rpcwhitelist = ["monitoreo:getblockchaininfo,getmempoolinfo,getconnectioncount,getblockheader,getblock,getblockhash"]
   ```

   Sin la línea de `rpcwhitelist`, ese usuario podría todo.

3. Corra el exportador (Python ≥ 3.10, sin dependencias) con un usuario sin privilegios que pueda
   leer ese archivo:

   ```sh
   monitoreo/exportador.py --rpc 127.0.0.1:19734 --usuario monitoreo \
     --contrasena-archivo /etc/quantic/rpc-monitoreo
   ```

   El RPC escucha en 9734 (mainnet), 19734 (testnet) o 29734 (regtest).

**Desde otra máquina**, con un túnel SSH. Puede llevar las métricas (el exportador queda junto al
nodo, lo más simple) o el RPC (el exportador queda en la máquina de monitoreo):

```sh
ssh -N -L 127.0.0.1:9736:127.0.0.1:9736 usuario@nodo     # métricas
ssh -N -L 127.0.0.1:19734:127.0.0.1:19734 usuario@nodo   # o el RPC
```

## Métricas

| Métrica | Qué es |
|---|---|
| `quantic_up` | 1 si el RPC respondió en esta lectura; 0 si no |
| `quantic_block_height` | Altura de la punta activa |
| `quantic_best_block_info{network,hash}` | Id de la punta, en la etiqueta `hash` (el valor siempre es 1). Es una serie nueva por bloque |
| `quantic_difficulty` | Dificultad de la punta, relativa a `0x1d00ffff` |
| `quantic_last_block_timestamp_seconds` | Hora del encabezado de la punta |
| `quantic_seconds_since_last_block` | Segundos desde esa hora |
| `quantic_last_block_size_bytes` | Tamaño del último bloque |
| `quantic_peers` | Conexiones P2P listas |
| `quantic_mempool_transactions`, `quantic_mempool_bytes` | Mempool: cantidad y bytes |
| `quantic_safe_mode` | 1 si el nodo está en modo seguro |
| `quantic_reorganizations_total` | Reorganizaciones vistas |
| `quantic_deep_reorganizations_total` | Las de más de 6 bloques |
| `quantic_last_reorganization_depth_blocks` | Bloques deshechos en la última |
| `quantic_exporter_rpc_failures_total` | Lecturas en que el RPC falló |

**Si el RPC no responde**, el exportador sigue en pie: publica `quantic_up 0` y quita las métricas
del nodo, para no mostrar datos viejos como si fueran de ahora. El motivo sale en su registro.

**Si la red no tiene génesis** (testnet y mainnet hoy), `quantic_up` es 1 y faltan las métricas de
la cadena.

**Reorganizaciones.** El exportador recuerda los últimos 64 bloques y los compara en cada lectura.
No ve una que empieza y se deshace entre dos lecturas, ni las de antes de arrancar; sus
contadores vuelven a 0 al reiniciarlo. El registro del nodo es la fuente completa.

## Alertas de ejemplo

`monitoreo/prometheus/alertas.yml`:

| Alerta | Cuándo |
|---|---|
| `QuanticNodoCaido` | el RPC o el exportador no responden durante 1 min |
| `QuanticSinBloques` | más de 20 min sin bloques |
| `QuanticPocosPares` | menos de 2 pares durante 5 min |
| `QuanticReorganizacionProfunda` | una reorganización de más de 6 bloques en la última hora |
| `QuanticModoSeguro` | el nodo está en modo seguro |

Con un bloque cada 120 s en promedio, pasar 20 min sin ninguno ocurre por azar más o menos una vez
al mes. La última alerta cubre lo que la anterior no puede: el nodo no sigue una rama que deshaga
más de 20 bloques, así que eso no llega a ser una reorganización.

Las alertas se ven en Prometheus (`/alerts`). Para recibirlas por correo o mensajería hay que
configurar un Alertmanager, que aquí no se incluye.

## Probarlo en regtest

`monitoreo/docker-compose.regtest.yml` levanta un nodo regtest, el exportador, Prometheus y
Grafana. **Es solo para regtest:** la contraseña del RPC (`PRUEBA-NO-USAR`) es pública.

```sh
GRAFANA_PASSWORD=elija-una docker compose -f monitoreo/docker-compose.regtest.yml up -d
# Prometheus: http://127.0.0.1:9090    Grafana: http://127.0.0.1:3000 (usuario admin)
GRAFANA_PASSWORD=x docker compose -f monitoreo/docker-compose.regtest.yml down -v
```

Los puertos se publican solo en `127.0.0.1`. El exportador comparte la red del nodo, así que el RPC
no sale de loopback ni dentro de Docker. Con un solo nodo, `QuanticPocosPares` se dispara: es lo
esperado. También `QuanticSinBloques`, si no mina.

Para usar el panel en otro Grafana, importe `monitoreo/grafana/paneles/quantic.json`. Espera una
fuente de datos de Prometheus con uid `quantic`.

## Pruebas

```sh
cargo build -p quantic-node && python3 -m unittest discover -s monitoreo/pruebas -v
monitoreo/probar-regtest.sh     # Docker: levanta todo, comprueba y baja
```

- Contra nodos regtest reales: cada métrica coincide con el RPC, una reorganización de 8 bloques
  se cuenta, y al matar el nodo el exportador sigue y publica `quantic_up 0`.
- La credencial documentada alcanza, y los métodos que escriben dan 403.
- Las alertas, con `promtool test rules` (`monitoreo/prometheus/alertas_test.yml`).

El CI corre todo esto.
