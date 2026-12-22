# ADR 0008: mínimos de semillas por red (testnet más bajos, mainnet igual)

- Estado: aceptado (2026-12-18, #91; propuesto el mismo día), antes del génesis
- Afecta a: `scripts/semillas-a-rust.py` y `quanticd --verificar-lanzamiento`
  (`lanzamiento::minimos_semillas`). No toca el consenso.

## Contexto

Un nodo nuevo encuentra sus primeros pares por las semillas DNS y, si fallan, por una lista de
direcciones fijas compilada en el binario. Hasta ahora había un solo juego de mínimos para
testnet y mainnet: ≥ 3 semillas DNS (con DNSSEC, de operadores y registradores distintos),
≥ 6 direcciones fijas (como mucho 2 por /16 o /32) en ≥ 4 sistemas autónomos (ASN). Un binario
de producción no arranca la red si no se cumplen.

Esos mínimos protegen contra un ataque de eclipse en el primer arranque: quien controle todas las
semillas controla a quién se conecta un nodo nuevo, y puede mostrarle una cadena falsa. En
mainnet eso cuesta dinero. En testnet las monedas no valen nada, y al principio la red la mina un
minero propio del proyecto y la sostienen pocos nodos (ver la decisión sobre la minería de
testnet). Exigir 3 operadores de DNS, 6 servidores y 4 proveedores distintos solo para levantar
testnet retrasa el ensayo general sin proteger nada que tenga valor.

## Decisión

Los mínimos se eligen **por red, de forma explícita**:

| Red | Semillas DNS | Direcciones fijas | ASN distintos |
|---|---|---|---|
| mainnet | ≥ 3 | ≥ 6 | ≥ 4 |
| testnet | ≥ 1 | ≥ 3 | ≥ 2 |

- **Mainnet no cambia**: los mismos 3, 6 y 4 de antes. Hay pruebas que fallan si alguno baja.
- Las demás reglas son iguales en las dos redes: DNSSEC obligatorio, operadores y registradores
  distintos, direcciones públicas, puerto P2P de la red, sin repetir, como mucho 2 por grupo de
  red.
- Regtest no tiene semillas: es local. El script no la acepta y `--verificar-lanzamiento` no le
  pide nada (igual que antes).
- **No hay caso por defecto.** En el script, una red que no está en `MINIMOS` es un error (lo
  rechaza `argparse` y, por dentro, `validar`). En Rust, `minimos_semillas` es un `match` sin
  comodín: una red nueva no compila hasta que se le den sus mínimos. Si por algún motivo una red
  de lanzamiento no los tuviera, la verificación usa los de mainnet, nunca menos.
- El ASN solo lo comprueba el script (el binario no lo conoce); el binario comprueba DNS y fijas.

## Consecuencias

- Testnet se puede lanzar con 1 semilla DNS y 3 servidores en 2 proveedores. Un nodo nuevo de
  testnet es más fácil de eclipsar que uno de mainnet. Se acepta porque testnet no tiene valor y
  porque su seguridad, al principio, ya depende del minero propio.
- Testnet deja de ser un ensayo exacto de la infraestructura de mainnet en este punto. El ensayo
  de los demás pasos (ceremonia, custodios, verificación) no cambia.
- Antes de mainnet hay que tener los 3, 6 y 4 completos: el script y el binario de producción lo
  siguen exigiendo.
- Subir los mínimos de testnet más adelante es posible sin tocar el consenso; bajarlos de mainnet
  requiere otro ADR.
