# Programa de recompensas por fallos de seguridad

> **BORRADOR, NO ACTIVO.** Este programa no está en marcha: **no se paga nada** por ningún reporte
> mientras este aviso siga aquí. No está publicado en ninguna plataforma. Los montos quedan
> `PENDIENTE(usuario)`. Lo que vale hoy es [`SECURITY.md`](../SECURITY.md): cómo reportar, en qué
> plazo respondemos y cuándo se divulga. Si este borrador y `SECURITY.md` se contradicen, manda
> `SECURITY.md`.

## 1. Cómo reportar

Igual que en [`SECURITY.md`](../SECURITY.md):

- **En privado**, con [**Report a vulnerability**](https://github.com/andres31416YT/quantic/security/advisories/new)
  (pestaña *Security* del repositorio). Solo los mantenedores ven el reporte.
- **Nunca** en un issue, una discusión, un PR ni una red social.
- Un reporte por fallo, con una forma de reproducirlo **en regtest** (pasos, script o prueba) y la
  versión: el commit de `main`.

## 2. Estado del proyecto

Quantic está antes del génesis: **no existe ninguna red pública**, ni mainnet ni testnet. Todo se
prueba en regtest, en nodos propios y locales. Mientras sea así, un fallo que obligue a un hard fork
se corrige sin coordinar ninguna red. Eso no le quita gravedad: la gravedad se mide por lo que
permitiría en una red en marcha.

## 3. Alcance

### 3.1 Entra

Lo que [`SECURITY.md`](../SECURITY.md) llama alcance prioritario, en este orden:

1. Aceptar un bloque o una transacción inválidos (división de consenso, inflación, robo).
2. Fallos de verificación en ML-DSA, SLH-DSA o el combinador híbrido.
3. Ataques al transporte P2P (descifrado, suplantación, eclipse).
4. Denegación de servicio que tumbe nodos con poco costo.

Y el código de este repositorio, en `main`:

| Parte | Dónde | Nota |
|---|---|---|
| Nodo: consenso, estado de la cadena, mempool, P2P, RPC | `crates/` | Las cinco crates de [`docs/audit-scope.md`](audit-scope.md) son el centro |
| Cartera y CLI | `crates/quantic-wallet`, `crates/quantic-cli` | Llaves, derivación, firma |
| Custodios de checkpoints | `crates/quantic-ckp` | Firma sin conexión 5 de 7 |
| Seeder | `crates/quantic-seeder` | |
| Herramientas de testnet y regtest | `faucet/`, `cartera-web/`, `explorador/`, `l2-federada/`, `l2-servicio/` | Gravedad máxima **Alta** (§ 4), con dos excepciones que son **Crítica**: que el fallo alcance también al nodo o al consenso, o que permita robar fondos de la L2 (del puente o de un depósito) con menos de `k` firmas de la federación |

### 3.2 Queda fuera

- **Lo que ya está documentado como límite del diseño:**
  - La L2 federada es **de confianza en la federación**: si `k` de sus `n` miembros se ponen de
    acuerdo, pueden robar los fondos. Tampoco tiene salida unilateral
    ([`docs/l2/federada.md`](l2/federada.md)). Robar con menos de `k` firmas sí entra, y es Crítica.
  - Con la válvula de emergencia activa, una dirección ya usada no está protegida por el
    commit-reveal ([`docs/threat-model.md`](threat-model.md)).
  - Un atacante con la mayoría del poder de cálculo puede reorganizar hasta 20 bloques. Saltarse ese
    límite, o los checkpoints 5 de 7, sí entra.
- **Romper matemáticamente** ML-DSA-87, SLH-DSA, ML-KEM-1024, X25519 o Schnorr. Eso se reporta al
  NIST o a quien mantenga la primitiva. Sí entra el **uso** que hace Quantic de ellas: contextos,
  combinador, verificación doble, comparaciones en tiempo constante, manejo de secretos.
- **Fallos de una dependencia** que no tengan un camino de ataque a través de Quantic. Se reportan
  aguas arriba. Si Quantic queda expuesto, sí entra.
- Denegación de servicio por volumen (inundar la red o la máquina) sin un fallo que la abarate.
- Lo que exige acceso previo a la máquina del nodo, a su archivo de configuración o a la cookie o
  la contraseña del RPC.
- Ingeniería social, phishing, ataques físicos, y ataques a cuentas de GitHub, correo o DNS de los
  mantenedores.
- Hallazgos de escáneres automáticos sin una forma de explotarlos; encabezados HTTP que faltan sin
  impacto; self-XSS.
- Pedir monedas de prueba de más al faucet dentro de sus límites. Las monedas de testnet y regtest
  no valen nada.
- Fallos en ramas que no son `main`, como `experimental/solo-schnorr`, que no es segura a propósito
  y nunca se fusiona.

## 4. Niveles de gravedad

Los ejemplos son orientativos. La gravedad final la decide el equipo según el impacto en una red en
marcha y lo que cueste explotarlo.

| Nivel | Qué es | Ejemplos en Quantic | Monto |
|---|---|---|---|
| **Crítica** | Robo, inflación o división de consenso; ejecución de código a distancia | Un bloque que unos nodos aceptan y otros no; crear QTIC fuera de la emisión (C17) o quemar menos de lo debido (C10); gastar una hoja 0x01 con una sola de las dos firmas (Schnorr o ML-DSA-87) o una hoja 0x03 con menos de `k` firmas; una firma ML-DSA que acepte una sola de las dos librerías y pase igual; saltarse el commit-reveal (C13), el tope de reorganización de 20 bloques (C16) o los checkpoints 5 de 7 (C15); hacer que un nodo marque inválido para siempre un bloque honesto; robar fondos de la L2 federada (del puente o de un depósito, con `l2-federada` o `l2-servicio`) con menos de `k` firmas de la federación, por ejemplo 10 de 15; ejecutar código en el nodo desde la red o el RPC; sacar llaves de la cartera | `PENDIENTE(usuario)` |
| **Alta** | Tumbar nodos con poco costo, romper el transporte P2P o filtrar secretos | Un mensaje P2P o un bloque que haga entrar en pánico al nodo o le agote la memoria; descifrar o suplantar el transporte (X25519 + ML-KEM-1024); aislar un nodo (eclipse) con pocos recursos pese a los ≥ 10 salientes y la diversidad /16; que el explorador mande sus credenciales del RPC al navegador; que la cartera web saque llaves del navegador; acreditar dos veces un depósito en la L2 | `PENDIENTE(usuario)` |
| **Media** | Degradar el servicio o saltarse una defensa sin llegar a lo anterior | Saltarse los límites por par de anuncios o de mensajes; llenar el mempool o el disco a un costo menor que la tarifa; que el RPC acepte métodos fuera de `rpcwhitelist`; XSS en el explorador que la CSP no frene | `PENDIENTE(usuario)` |
| **Baja** | Endurecimiento o fugas menores | Mensajes de error que revelan rutas o versiones; un límite que se puede afinar sin impacto demostrado; registros que guardan más de lo necesario | `PENDIENTE(usuario)` |

## 5. Reglas para investigar sin dañar a nadie

- **Solo en regtest**, en nodos propios y en la máquina propia. Hoy no hay ninguna red pública; si
  en el futuro la hay, no se ataca un nodo, un faucet, un seeder ni un explorador ajeno.
- Nada de denegación de servicio contra infraestructura de otros. Para demostrar un DoS basta con
  regtest.
- No acceder a datos ni a fondos de otras personas. Si eso pasa por accidente, se para ahí, no se
  guarda nada y se cuenta en el reporte.
- No divulgar nada antes de que se publique el arreglo o se cumplan los 90 días de
  [`SECURITY.md`](../SECURITY.md), lo que llegue primero, salvo que se acuerde otra fecha.
- No pedir pago a cambio de no divulgar.
- Quien investigue de buena fe con estas reglas no recibirá acciones legales del proyecto por
  hacerlo. *(Texto del borrador: lo confirma el responsable antes de activar el programa.)*

## 6. Plazos

| Paso | Plazo | Origen |
|---|---|---|
| Acuse de recibo | 72 h | [`SECURITY.md`](../SECURITY.md) |
| Primera evaluación de gravedad | 7 días | propuesta de este borrador |
| Arreglo de un fallo Crítico | lo antes posible, con el objetivo de 30 días | propuesta de este borrador |
| Divulgación coordinada | 90 días desde el reporte, o antes si el arreglo ya está publicado y quien reportó está de acuerdo | [`SECURITY.md`](../SECURITY.md) |
| Pago | `PENDIENTE(usuario)` | sin programa activo, no hay pago |

## 7. Quién recibe la recompensa (cuando el programa se active)

- El primero que reporte el fallo, en privado y con una forma de reproducirlo.
- Un fallo con la misma causa que otro ya reportado cuenta como duplicado.
- Quien siga las reglas de § 5.
- Montos, forma de pago, requisitos legales e impuestos: `PENDIENTE(usuario)`.

## 8. Antes de activarlo

- [ ] El responsable fija los montos y la forma de pago.
- [ ] El responsable confirma el texto de buena fe (§ 5) y los plazos propuestos (§ 6).
- [ ] Se quita el aviso de borrador y se enlaza desde `SECURITY.md`.
- [ ] Se decide si se publica en alguna plataforma. Hasta entonces, no se publica en ninguna.
