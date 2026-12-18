# Datos de lanzamiento de testnet y mainnet

**Estos archivos se llenan solo con autorización explícita del responsable del proyecto.**
Hasta entonces quedan vacíos o con `PENDIENTE(usuario)`, y `quanticd --verificar-lanzamiento`
lista lo que falta. Ningún valor de ejemplo que parezca real va aquí.

Cada red tiene su carpeta (`testnet/`, `mainnet/`) con tres archivos. El día de la ceremonia
solo se pegan datos y se corren los scripts: no se toca lógica.

| Archivo | Lo llena | Paso de [`ceremonia-genesis.md`](../../docs/ceremonia-genesis.md) | Pasa a Rust con |
|---|---|---|---|
| `custodios.json` | el coordinador, con el JSON público de cada custodio (`quantic-ckp pubkey`), en el orden acordado (índices 0 a 6) | §3.2 y §3.3.1 | `scripts/custodios-a-rust.py <red>` → `crates/quantic-consensus/src/lanzamiento/<red>/custodios.rs` |
| `semillas.toml` | el responsable de infraestructura (dominios, operadores, registradores, IP y ASN) | plan de infraestructura ([`testnet.md`](../../docs/testnet.md), [`seeder.md`](../../docs/seeder.md)) | `scripts/semillas-a-rust.py <red>` → `…/lanzamiento/<red>/semillas.rs` |
| `genesis.toml` | el coordinador: hora y mensaje acordados en la reunión, id calculado | §3.3.2 y §3.3.3 | a mano en `genesis_spec` de `crates/quantic-consensus/src/genesis.rs` (hora, mensaje e id) |

`custodios.json` tiene el mismo formato que acepta `quantic-ckp verify --signers`: un arreglo de
`{"mldsa_pk": "<hex>", "slh_pk": "<hex>"}`. El script exige exactamente 7, todas las llaves
distintas y con su largo (ML-DSA-87 2 592 B, SLH-DSA-SHA2-256s 64 B), y escribe
`CUSTODIOS_SHA3_384`, el SHA3-384 del archivo que se lee en voz alta en §3.3.

`semillas.toml` explica sus reglas en el propio archivo: semillas DNS con DNSSEC de
operadores y registradores distintos, y direcciones fijas, como mucho 2 por /16 y en varios ASN.
Los mínimos dependen de la red ([ADR 0008](../../docs/adr/0008-minimos-semillas-testnet.md)):
mainnet ≥ 3 DNS, ≥ 6 fijas y ≥ 4 ASN; testnet ≥ 1 DNS, ≥ 3 fijas y ≥ 2 ASN. El script no
acepta otra red.

Los scripts necesitan Python ≥ 3.11 y `rustfmt`. Sus pruebas
(`python3 -m unittest discover -s scripts/pruebas`) usan solo datos ficticios marcados
`PRUEBA-NO-USAR`, en carpetas temporales; los scripts se niegan a escribir un archivo de prueba
sobre los datos de una red.

Después de llenar una red:

```sh
scripts/custodios-a-rust.py <red>
scripts/semillas-a-rust.py <red>
cargo test -p quantic-consensus           # parametros_congelados y datos_compilados_vacios_o_completos
cargo run -p quantic-testkit --example tabla-parametros > docs/parametros-lanzamiento.md
```
