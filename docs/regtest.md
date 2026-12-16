# Red regtest de 4 nodos

Una red local de pruebas en Docker: cuatro `quanticd` en regtest conectados en anillo
(`n1 → n2 → n3 → n4 → n1`, con `addnode`) y RocksDB, igual que en producción. Regtest tiene
génesis propio, dificultad mínima sin ajuste y `generatetoaddress`. No tiene valor y no toca
ninguna red pública.

```bash
scripts/regtest-4-nodos.sh            # construye, levanta, prueba y baja la red
OUT=/tmp/regtest scripts/regtest-4-nodos.sh   # guarda captura y registros ahí
```

Hace falta Docker con `compose` y `python3`.

## Qué comprueba

1. **Conexión y sincronización.** Los 4 nodos forman el anillo. n1 mina 10 bloques y los 4
   llegan al mismo id.
2. **Cifrado obligatorio.** Mientras se sincroniza, `tcpdump` captura el puerto P2P desde la
   red de n1 (contenedor `nicolaka/netshoot`). Los ids de los 10 bloques viajan dentro de
   `headers`, `inv` y `getdata`, y **ninguno aparece en claro** en la captura. Solo los 4 bytes
   mágicos del inicio del apretón van sin cifrar.
3. **Partición y reunión.** Con `setban` cruzado, n1+n2 quedan separados de n3+n4. n1 mina 5
   bloques y n3 mina 8. Al reunirse (`clearbanned` + `addnode onetry`), n1 y n2 **reorganizan
   5 bloques** hacia la rama de 18, y `getchaintips` muestra la rama vieja como `valid-fork`.
4. **Modo seguro.** Otra partición: n1 mina 25 y n3 mina 30. Al reunirse:
   - n1 y n2 tendrían que deshacer 25 > 20 bloques, así que **entran en modo seguro sin
     deshacer nada** (`getsafemode` devuelve la bifurcación);
   - n3 y n4 siguen en su rama (altura 48).

Cada mitad mina a su propia dirección. Con la misma dirección, el mismo padre y la misma hora,
las dos ramas serían bloques idénticos y no habría bifurcación.

Las dos particiones duran menos de 2 min, así que ninguna rama cuenta como "oculta" (esa
regla, que pide el doble de trabajo, se prueba en `quantic-chainstate`).

## A mano

```bash
docker compose -f docker/docker-compose.regtest.yml -p quantic-regtest up -d --build
docker compose -f docker/docker-compose.regtest.yml -p quantic-regtest exec n1 sh -c \
  'quantic-cli --network regtest rpc getpeerinfo'
docker compose -f docker/docker-compose.regtest.yml -p quantic-regtest down -v
```

`--network regtest` apunta al RPC de regtest (`127.0.0.1:29734`) y lee el token de
`~/.quantic/regtest/.cookie`: cada red tiene su carpeta de datos (`<datadir>/regtest/`,
`<datadir>/testnet/`; mainnet usa `<datadir>/` misma), así que regtest nunca mezcla su
cadena, sus pares ni su cookie con las de otra red.

Los contenedores corren sin privilegios: usuario 10001, `read_only`, `cap_drop: [ALL]` y
`no-new-privileges`. El RPC solo escucha en 127.0.0.1 dentro de cada contenedor.

En CI lo corre el trabajo `integration`.
