# Faucet de testnet

`faucet/` es una página web que reparte monedas de testnet, **que no tienen valor**
([`testnet.md`](testnet.md)). Es un servicio aparte: no cambia el nodo ni los valores por defecto de
su RPC. **En mainnet se niega a arrancar.** Testnet todavía no está lanzada, así que hoy solo se
puede probar en regtest.

## Ponerlo en marcha

1. **Frase nueva, solo para el faucet**, en un archivo privado:

   ```sh
   quantic-cli new-wallet --archivo /etc/quantic-faucet/frase      # nace con permisos 0600
   ```

   También puede ir en la variable `QUANTIC_FAUCET_FRASE`, aunque el archivo es mejor: el entorno
   se puede leer en `/proc`. El faucet rechaza un archivo que otros puedan leer.

2. **Usuario RPC limitado** en el nodo. `quantic-cli rpcauth` genera la línea y la contraseña:

   ```sh
   quantic-cli rpcauth faucet --contrasena-archivo /etc/quantic-faucet/rpc
   ```

   ```toml
   # TOML del nodo
   rpcauth      = ["faucet:…"]
   rpcwhitelist = ["faucet:getblockchaininfo,getmempoolinfo,estimatefee,scanutxos,scanhistory,sendrawtransaction"]
   addrindex    = true     # recomendado: sin él, cada envío recorre toda la cadena
   ```

   El faucet solo acepta un RPC en loopback. Si el nodo está en otra máquina:
   `ssh -N -L 19734:127.0.0.1:19734 nodo`. Nunca abra el RPC.

3. **Configuración:** copie `faucet/faucet.testnet.toml.example` y ajústela.

4. **Arrancar y recargar:**

   ```sh
   cargo build --release -p quantic-faucet
   target/release/quantic-faucet --config faucet.toml
   ```

   Al arrancar muestra la dirección donde recargarlo. **Recárguelo con varias monedas**, no con una
   sola: el cambio de un envío no se puede gastar hasta que se confirma, así que con una moneda solo
   sale un envío por bloque.

5. **Publicarlo:** el faucet no cifra. Póngalo detrás de un proxy con TLS en la misma máquina, que
   agregue la IP del visitante a `X-Forwarded-For`, y use `ip_de_cabecera = true`. Sin esa opción,
   todos los visitantes cuentan como una sola IP y solo recibe el primero.

## Topes

| Opción | Qué limita |
|---|---|
| `monto` | Lo que entrega cada envío. La tarifa va aparte |
| `horas_entre_envios` | Un envío por dirección y uno por IP en ese plazo; mínimo 24 |
| `tope_diario` | Total repartido en las últimas 24 h, sin contar tarifas |
| `reserva_minima` | Saldo confirmado que siempre queda |
| `peticiones_por_minuto` | Peticiones por IP. Solo en memoria |

Los topes se guardan en `estado/topes.json` **antes** de difundir cada envío. Si el faucet se corta a
medias, o el nodo no confirma la difusión, ese envío cuenta como hecho. Si el archivo está dañado o es
de otra red, el faucet no arranca en vez de empezar de cero. Dos faucets no pueden usar la misma
carpeta.

De una IPv6 se toman los primeros 64 bits, que es lo que suele recibir un solo cliente. Nada de esto
detiene a alguien con muchas IP: para eso están el tope diario y la reserva.

## Captcha

Antes de pedir, el navegador resuelve una prueba de trabajo de unos segundos (`captcha_bits`). No
usa servicios ni scripts de terceros, y no se envía ningún dato del visitante a nadie. A cambio, **no
distingue a una persona de un programa**: solo encarece los pedidos en masa. Se puede apagar
únicamente en regtest.

## Qué se guarda

- De la IP y de la dirección, solo un HMAC-SHA256 con una sal propia de cada faucet. Se borra al
  vencer la espera.
- En el registro salen el monto y el id de cada transacción. Nunca la IP, la dirección pedida, la
  frase ni la contraseña del RPC.

La sal está en el mismo archivo (0600). Quien lo robe podría probar las IPv4 una por una, así que
cuídelo como un secreto.

## Si algo no funciona

| Mensaje | Motivo |
|---|---|
| «El faucet no puede enviar ahora» | El registro dice la causa: reserva, nodo caído, en modo seguro o de otra red |
| `el nodo es de … y la configuración de …` | El RPC apunta a un nodo de otra red |
| `ya la usa otro faucet` | Hay otro proceso con la misma carpeta `estado` |

## Pruebas

```sh
cargo build -p quantic-node && cargo test -p quantic-faucet    # incluye un nodo regtest efímero
node --test faucet/pruebas/pow.test.mjs                        # prueba de trabajo del navegador
```
