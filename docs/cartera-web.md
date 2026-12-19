# Cartera web de testnet

`cartera-web/` es una cartera gráfica para el navegador: crear o restaurar, ver el saldo, recibir con
QR y enviar. **Solo funciona en testnet y regtest**, con monedas sin valor. En mainnet no arranca el
servidor ni se abre la cartera. Testnet todavía no está lanzada, así que hoy solo se puede usar en
regtest.

## Qué corre dónde

| Parte | Dónde | Qué hace |
|---|---|---|
| `nucleo/` | Navegador (WebAssembly, en un worker) | Frase, llaves, elección de monedas y firma híbrida Schnorr + ML-DSA-87 |
| `web/` | Navegador | La interfaz. Pide todo al worker; no maneja llaves |
| `servidor/` | Servidor | Entrega la página y reenvía seis métodos al nodo |

El núcleo es la misma cartera de `quantic-cli` ([`cartera.md`](cartera.md)) compilada a WebAssembly:
la misma frase da las mismas direcciones. No implementa criptografía propia.

**La frase y las llaves no salen del navegador.** Al servidor solo llegan compromisos (direcciones) y
transacciones ya firmadas.

## En qué se confía

- **En el servidor, para el código.** Él entrega la página: uno malicioso podría entregar una que
  robe la frase. Es el límite de toda cartera web. Por eso es solo para monedas de prueba, y debe ir
  detrás de TLS.
- **En el servidor, para la privacidad.** Ve juntas todas las direcciones de una cartera, y la IP. No
  las guarda ni las anota.
- **En el servidor, para lo que se muestra.** Podría mentir sobre el saldo o la comisión. No puede
  gastar: la firma cubre el valor de cada moneda, y una comisión de más de 1 000 quanta/vB se rechaza.
- **En el navegador y sus extensiones.** Una extensión con acceso a la página puede leer la frase
  cuando se muestra o se escribe.

## Qué se guarda en el navegador

Un solo valor de `localStorage`: la frase (y la contraseña BIP-39, si hay) cifrada con
XChaCha20-Poly1305. La llave sale de la contraseña con Argon2id (64 MiB, 3 pasadas, 1 hilo). Los
parámetros no se leen de lo guardado, así que alterarlo no los debilita.

La contraseña tiene que medir 12 caracteres o más. Si se olvida, solo queda restaurar con las 24
palabras. La cartera se bloquea sola a los 10 minutos sin uso, y **Borrar de este navegador** quita lo
guardado.

## Enviar

Antes de firmar se comprueban la dirección (una de otra red se rechaza y dice de cuál es), el monto,
que el nodo sea de la misma red y que no esté en modo seguro. Después se muestran red, destino, monto,
comisión y total, y nada sale hasta confirmarlo. Solo se envía la transacción que se mostró, y una
sola vez.

## Ponerla en marcha

1. **Compilar** a `cartera-web/dist`. Hace falta la herramienta `wasm-bindgen` con la versión exacta
   que fija `Cargo.toml`:

   ```sh
   cargo install wasm-bindgen-cli --version 0.2.130 --locked
   cartera-web/compilar.sh
   cargo build --release -p quantic-cartera-web
   ```

2. **Usuario RPC limitado** en el nodo, con la línea que da `quantic-cli rpcauth cartera-web
   --contrasena-archivo /etc/quantic-cartera-web/rpc`:

   ```toml
   rpcauth      = ["cartera-web:…"]
   rpcwhitelist = ["cartera-web:getblockchaininfo,getmempoolinfo,estimatefee,scanutxos,scanhistory,sendrawtransaction"]
   addrindex    = true     # recomendado: sin él, cada consulta recorre toda la cadena
   ```

3. **Configurar y arrancar** con `cartera-web/servidor/cartera-web.testnet.toml.example`:

   ```sh
   target/release/quantic-cartera-web --config cartera-web.toml
   ```

El servidor solo acepta un RPC en loopback (o un túnel SSH) y escucha en loopback. Para publicarlo,
póngalo detrás de un proxy con TLS en la misma máquina y use `ip_de_cabecera = true`, para que el
límite de peticiones cuente por visitante.

## Pruebas

```sh
cargo build -p quantic-node -p quantic-cli
cargo test -p quantic-cartera-nucleo -p quantic-cartera-web    # incluye un nodo regtest efímero

# En Firefox sin interfaz, con la cartera compilada. Necesita Firefox y geckodriver.
cartera-web/compilar.sh && cargo build -p quantic-cartera-web
python3 -m unittest discover -s cartera-web/pruebas -v
```

La prueba del navegador anota todo lo que sale de él y comprueba que no aparecen la frase ni la
contraseña.
