# Poda (M0-4)

Un nodo podado valida todo igual que un nodo archivo. La diferencia es que, después de conectar
los bloques, borra los viejos y sus datos para deshacer. Guarda el UTXO completo, el índice de
encabezados y los bloques recientes.

## Configuración

```toml
prune_mb = 0        # nodo archivo (por defecto): no borra nada
prune_mb = 11520    # podado: conserva unos 11,5 GB de bloques
```

- Cualquier valor por debajo de **11.520 MB** sube a 11.520: son 2 días de bloques de 8 MB.
- Sin importar el tamaño, **nunca se borran los últimos 1.440 bloques** (`MIN_BLOCKS_TO_KEEP`,
  2 días a 120 s), ni el génesis.
- La poda corre cada vez que avanza la punta: borra del más viejo al más nuevo hasta quedar bajo
  el objetivo.

## Por qué 1.440

- La reorganización máxima automática es de 20 bloques. Pasado eso el nodo entra en modo seguro
  (`reorg::choose`). Los 1.440 bloques conservados alcanzan de sobra para deshacer cualquier
  reorganización que el consenso permite.
- Una reorganización más profunda que 1.440 no se puede seguir sin los bloques: hay que
  sincronizar desde cero. Es lo mismo que en Bitcoin.
- Los bloques compactos solo se sirven a 10 o menos de la punta, así que la poda no les afecta.

## En la red

- Un nodo podado se anuncia con `NODE_NETWORK_LIMITED` (1024) en vez de `NODE_NETWORK` (1).
- A un par así no se le piden bloques que estén a 1.440 o más de su mejor bloque.
- Si igual le piden un bloque podado, contesta `notfound`.
- El sembrador DNS solo lista nodos con `NODE_NETWORK`, así que un nodo nuevo siempre encuentra
  nodos archivo para la descarga inicial.

## Archivo ↔ podado

- **De archivo a podado:** basta con poner `prune_mb` y reiniciar.
- **De podado a archivo:** no se puede con los mismos datos. Si la cadena ya se podó
  (`pruneheight` > 0), `quanticd` con `prune_mb = 0` no arranca y explica por qué; si no, se
  anunciaría como nodo archivo sin tener los bloques. Hay que borrar el directorio de datos y
  sincronizar de nuevo.

## RPC

- `getblockchaininfo` da `pruned` (modo poda activo), `pruneheight` (la altura más alta podada,
  0 si nada) y `size_on_disk` (bytes de bloques guardados).
- `pruneblockchain <altura>` poda a mano hasta esa altura, como mucho la punta menos 1.440. Solo
  con `prune_mb` > 0.
- `getpeerinfo` muestra los servicios de cada par.

## Código

- `quantic-chainstate/src/chain.rs`: `prune_to_size`, `prune_up_to`, `prune_height`,
  `stored_block_bytes` y el bit de estado `PRUNED` del índice. Borra bloque, datos para deshacer
  y compromisos consumidos en un solo lote atómico, junto con la altura podada.
- `quantic-node/src/sync.rs`: poda tras cada punta nueva y no pide bloques viejos a pares
  podados.
- `quantic-node/src/main.rs`: servicios anunciados y la negativa a arrancar como archivo con
  datos podados.

## Pruebas

- `poda_borra_lo_viejo_conserva_2_dias_y_sobrevive_al_reinicio`
- `poda_por_tamano_borra_solo_lo_necesario`
- `a_un_par_podado_no_se_le_piden_bloques_viejos`
- `nodo_podado_sincroniza_borra_lo_viejo_y_se_anuncia_limitado`: entre nodos reales.
