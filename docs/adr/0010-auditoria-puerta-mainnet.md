# ADR 0010: la auditoría externa es puerta de la mainnet, no de la testnet

- Estado: aceptado (2026-12-28, decisión del responsable del proyecto), antes del génesis
- Afecta a: la hoja de ruta (`especificacion-repositorio.md`), `testnet.md`, `despliegue.md` y
  `ceremonia-genesis.md`. Solo documentación: no toca el código, el consenso, los parámetros ni
  `spec/lanzamiento/`.

## Contexto

La hoja de ruta ponía la auditoría externa de `crypto`, `script` y `consensus` como puerta de la
fase 0. Es decir, la testnet pública no se lanzaba hasta tener esa auditoría sin hallazgos
críticos abiertos. La segunda auditoría ya era una puerta de la fase 1, antes de la mainnet.

## Decisión

La testnet no espera a la auditoría externa; la mainnet sí.

- **Puerta de la testnet (fase 0):** las pruebas propias y el CI en verde en el commit que se
  lance, la autorrevisión de `docs/auditoria/` al día, `quanticd --network testnet
  --verificar-lanzamiento` sin pendientes y la autorización explícita del responsable.
- **Puerta de la mainnet (fase 1):** se suma a lo que ya se pedía la primera auditoría externa
  (`crypto`, `script`, `consensus` y `chainstate`). Con la segunda, las dos tienen que estar sin
  hallazgos críticos abiertos.

## Motivo

Las monedas de testnet no tienen valor, y la red sirve para encontrar fallos antes de que haya
algo que perder. Esperar a la auditoría para lanzarla retrasa ese ensayo sin proteger nada que
tenga valor.

## Costo

El código público, todavía sin auditar, corre en una red pública. Quien encuentre un fallo puede
explotarlo en la testnet antes de informarlo. Se acepta porque ahí no hay valor que perder. Para
limitarlo:

- `testnet.md` avisa de que la testnet corre sin auditoría externa y de que puede reiniciarse si
  aparece un fallo grave.
- Los fallos se informan por el canal de `SECURITY.md`, como antes.

## Lo que no cambia

- La mainnet no pierde ningún requisito: siguen los 3 meses sin división de consenso, la segunda
  auditoría, los pools con ≥ 10 % del hashrate de BTC y el resto de criterios de salida de la
  fase 1 (`testnet.md` §5).
- El alcance de la primera auditoría (`audit-scope.md`) y el de la segunda no cambian.
- Esta decisión **no autoriza a lanzar la testnet**. Hace falta la autorización explícita del
  responsable, y crear el génesis sigue siendo una ceremonia aparte (`ceremonia-genesis.md`).
