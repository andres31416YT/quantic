# Guía para el equipo auditor

Quantic es una blockchain de capa 1 pensada para resistir computadoras cuánticas en todas sus capas:
prueba de trabajo SHA-256d con minería fusionada con Bitcoin, modelo UTXO, firmas híbridas Schnorr +
ML-DSA-87, hojas de recuperación SLH-DSA y transporte P2P con ML-KEM-1024. Está escrita en Rust.

**Estado: antes del génesis.** No existe el bloque génesis de mainnet ni de testnet. Solo se puede usar
regtest, en local. No hay red pública, ni monedas con valor, ni nadie en riesgo: cualquier hallazgo,
también uno que cambie el consenso, se puede corregir sin coordinar un hard fork.

## 1. Orden de lectura

| | Documento | Para qué |
|---|---|---|
| 1 | [`audit-scope.md`](../audit-scope.md) | Qué entra, qué no, propiedades que deben valer y preguntas concretas |
| 2 | [`consensus-rules.md`](../consensus-rules.md) | Las reglas normativas, C1 a C24 |
| 3 | [`threat-model.md`](../threat-model.md) | Contra quién se defiende y qué queda fuera |
| 4 | [QIP-0001](../qip/0001-registro-de-hojas.md), [QIP-0002](../qip/0002-extensiones.md), [QIP-0003](../qip/0003-compromiso-l2.md) | Hojas de gasto, extensiones y compromiso L2 |
| 5 | [`lista-verificacion.md`](lista-verificacion.md) | Qué prueba demuestra cada regla, y qué no se puede demostrar con pruebas |
| 6 | [`autorrevision.md`](autorrevision.md) | Lo que ya se revisó dentro del proyecto y lo que se encontró |

Si un documento y el código no dicen lo mismo, eso ya es un hallazgo: repórtelo.

## 2. Compilar y correr todo

El toolchain está fijado en `rust-toolchain.toml` (Rust 1.97.0; `rustup` lo instala solo) y las
dependencias en `Cargo.lock`. Las pruebas usan solo `127.0.0.1`.

```sh
bash scripts/check.sh                          # formato, clippy, pruebas y red regtest de 4 nodos
cargo test -p quantic-testkit --test vectores  # los vectores de consenso
bash scripts/verificar-generadores.sh          # los generadores Python los reproducen byte a byte
cargo test --release -p quantic-crypto --features dual-verify   # las dos ML-DSA-87
cargo deny check                               # avisos de seguridad, licencias y orígenes
```

- `check.sh` necesita además Python 3 y Node. Tarda varios minutos.
- **Binario de producción:** `cargo build --release -p quantic-node --features production`. Enciende
  RocksDB y la verificación doble de ML-DSA, y necesita `clang` y `libclang-dev`. Sin génesis, ese
  binario se niega a arrancar en testnet y mainnet: es lo esperado.
- **Fuzzers** (`fuzz/fuzz_targets/`), con `cargo-fuzz` y un Rust nightly:

  ```sh
  cd fuzz && cargo +nightly fuzz run decode_tx -- -max_total_time=600
  ```

- **Regtest a mano:** [`regtest.md`](../regtest.md).

El paquete que reciben lo arma `scripts/paquete-auditoria.sh <commit>`, que necesita `cargo-cyclonedx`
para el SBOM y se niega a armarlo sin él. Su manifiesto explica cómo
comprobar los hashes y cómo volver a generar las mismas fuentes desde el repositorio.

## 3. Cómo reportar

**Nunca en un issue ni en un PR: el repositorio es público.** Use
[**Report a vulnerability**](https://github.com/andres31416YT/quantic/security/advisories/new), como
dice [`SECURITY.md`](../../SECURITY.md), con un aviso por hallazgo. Los de severidad crítica o alta, en
cuanto los confirmen, sin esperar al informe. Los informativos pueden ir juntos en el informe.

### Severidad

Se mide el efecto que tendría con la red en marcha, aunque hoy no lo esté. Los ejemplos son inventados.

| Severidad | Criterio | Ejemplo en Quantic |
|---|---|---|
| Crítica | Crear o robar monedas, o dividir la cadena, a distancia y a bajo costo | Un gasto de hoja 0x01 que se acepta con solo una de las dos firmas (C11) |
| Alta | Lo mismo con condiciones difíciles de reunir, o tumbar nodos con poco costo | Una transacción pequeña que tarda minutos en validarse, por no contar en el costo por firma (C23) |
| Media | Perjudica a un nodo o a un usuario sin romper el consenso, o necesita acceso local | Un índice opcional que queda mal después de una reorganización |
| Baja | Efecto pequeño, o una defensa que falla con otra detrás | Un decodificador que reserva más memoria de la necesaria antes de rechazar |
| Informativa | Sin efecto directo: claridad, documentación o buenas prácticas | Una regla de `consensus-rules.md` que cita una función que ya cambió de nombre |

### Plantilla de hallazgo

```text
Título:
Severidad:       crítica | alta | media | baja | informativa, y por qué
Regla afectada:  C1–C24, o la propiedad de § 2.2 del alcance
Commit:
Archivo y línea:
Descripción:     qué pasa y qué debería pasar
Reproducción:    pasos o prueba. Lo ideal, una prueba de Rust que falle, en regtest
Impacto:         quién puede hacerlo, qué necesita y qué consigue
Propuesta:       cómo corregirlo, y si cambia el consenso
```

## 4. Qué esperamos recibir

1. **Un informe** con el hash completo del commit auditado, el alcance que de verdad se cubrió, el
   método, los hallazgos con su severidad y lo que quedó sin revisar.
2. **Respuesta a las preguntas** de `audit-scope.md` § 2.4, también cuando no haya hallazgo.
3. **Una revisión de las correcciones:** por cada hallazgo, si quedó corregido, en qué commit, y si el
   arreglo introduce algo nuevo.

Los plazos de respuesta y de divulgación son los de `SECURITY.md`: respuesta en 72 h y divulgación
coordinada a 90 días.
