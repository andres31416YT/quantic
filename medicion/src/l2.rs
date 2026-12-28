//! Comparación L1 / L2 en regtest (`medicion/README.md`): lo que necesita `l1l2.py` que solo se
//! puede hacer en Rust. **Solo regtest, llaves de PRUEBA.**
//!
//! - `l2-preparar`: crea la salida puente y un depósito con la cartera de PRUEBA, y escribe la
//!   configuración y las llaves del servicio `quantic-l2-servicio`, con los mismos parámetros que
//!   su prueba de punta a punta (11 de 15, consejo 5 de 7).
//! - `l2-firmar`: firma `n` transferencias (y, si se pide, un retiro) de la cuenta de prueba, sin
//!   mandarlas.
//! - `l2-motor`: mide el motor de la L2 (`quantic-l2-federada`) en el proceso, sin HTTP ni nodo:
//!   aplicar `n` transferencias firmadas (con su verificación) y armar y verificar el lote.
//! - `costo`: bytes, vbytes, firmas ML-DSA y costo de consenso (C23) de transacciones dadas, y los
//!   límites de bloque de regtest.
//!
//! No cambia el protocolo ni las reglas del puente: usa las funciones que ya existen.
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context, bail, ensure};
use quantic_cli::{
    cartera::{self, Cartera},
    rpc::Rpc,
};
use quantic_consensus::{ChainParams, blocksize};
use quantic_crypto::{hybrid, ids};
use quantic_l2_federada::{
    CadenaBase, Configuracion, Estado, Firmada, Lote, Tx,
    codigo::firmada_a_bytes,
    puente::{Parametros, compromiso_de_cuenta},
    tx::id_de,
};
use quantic_l2_servicio::llave_de_prueba;
use quantic_primitives::{Decodable, Encodable, Hash48, OutPoint, Transaction};
use quantic_script::leaf::policy_key_hash;
use quantic_wallet::address;
use serde_json::{Value, json};

/// Un QTIC en quanta.
const QTIC: u64 = 100_000_000;
/// Valor de la salida puente inicial: todo es sobrante de la federación, que paga con él las
/// tarifas de la cadena base.
pub const PUENTE_INICIAL: u64 = QTIC;
/// Depósito de la cuenta de prueba.
pub const DEPOSITO: u64 = QTIC;
/// Monto de cada transferencia de la L2.
const MONTO: u64 = 10_000;
/// Tarifa de la L2 de cada transferencia (la cobra la federación). Es un parámetro del piloto,
/// no una medición; es la que usa la prueba del servicio.
pub const TARIFA_L2: u64 = 1_000;
/// Monto del retiro de prueba: muy por encima del mínimo de D5.
const RETIRO: u64 = QTIC / 10;
/// Plazos en bloques: los de la prueba del servicio en regtest.
const T_R: u32 = 40;
const T_D: u32 = 60;
const C_DEP: u32 = 30;
/// Semillas de PRUEBA: federación 1..=15, consejo 101..=107, cuenta de tarifas 250, la cuenta
/// que deposita y paga 200 y los destinos 210..=219.
const CUENTA: u8 = 200;
const TARIFAS: u8 = 250;

fn llave(n: u8) -> anyhow::Result<hybrid::SecretKey> {
    llave_de_prueba(&[n; 32])
}

fn id(n: u8) -> anyhow::Result<Hash48> {
    Ok(id_de(&llave(n)?.public()))
}

/// Los parámetros del puente: los de la prueba de punta a punta del servicio.
fn params() -> anyhow::Result<Parametros> {
    Ok(Parametros {
        federacion: (1..=15u8)
            .map(|n| llave(n).map(|k| k.public()))
            .collect::<anyhow::Result<_>>()?,
        k: 11,
        consejo: (101..=107u8)
            .map(|n| llave(n).map(|k| k.public()))
            .collect::<anyhow::Result<_>>()?,
        k_consejo: 5,
        t_r: T_R,
        t_d: T_D,
        c_dep: C_DEP,
        cuenta_tarifas: id(TARIFAS)?,
    })
}

fn privado(p: &Path, texto: &str) -> anyhow::Result<()> {
    std::fs::write(p, texto).with_context(|| format!("{}", p.display()))?;
    // Como en `l2-servicio/src/disco.rs`: el modo 0600 existe solo en unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn publicas(r: std::ops::RangeInclusive<u8>) -> anyhow::Result<String> {
    let mut t = String::new();
    for n in r {
        let pk = llave(n)?.public();
        t.push_str(&format!(
            "{}{}\n",
            hex::encode(pk.schnorr),
            hex::encode(&pk.mldsa)
        ));
    }
    Ok(t)
}

fn texto(o: &OutPoint) -> String {
    format!("{}:{}", hex::encode(o.txid.0), o.vout)
}

/// Paga `monto` a `compromiso` con la cartera de PRUEBA y mina un bloque para confirmarlo.
async fn pagar(
    r: &Rpc,
    c: &mut Cartera,
    minero: &str,
    compromiso: Hash48,
    monto: u64,
) -> anyhow::Result<(OutPoint, cartera::Envio)> {
    let a = address::encode(ChainParams::regtest().hrp, &compromiso).context("hrp")?;
    let envio = c.preparar_envio(r, &a, monto, None).await?;
    cartera::enviar(r, &envio).await?;
    let vout = envio
        .tx
        .outputs
        .iter()
        .position(|o| o.commitment == compromiso && o.value.0 == monto)
        .context("el envío no tiene la salida pedida")?;
    r.call("generatetoaddress", vec![json!(1), json!(minero)])
        .await?;
    Ok((
        OutPoint {
            txid: ids::txid(&envio.tx),
            vout: u32::try_from(vout)?,
        },
        envio,
    ))
}

/// Crea la salida puente y el depósito, y escribe la configuración del servicio en `dir`.
/// `(r, rpc_url)`: el RPC del nodo y su URL, que va a la configuración.
pub async fn preparar(
    (r, rpc_url): (&Rpc, &str),
    dir: &Path,
    web: u16,
    clave: &str,
    (puente, deposito_monto): (u64, u64),
    c: &mut Cartera,
) -> anyhow::Result<Value> {
    ensure!(
        puente > 0 && deposito_monto > 0,
        "el puente y el depósito tienen que ser mayores que 0"
    );
    ensure!(
        clave.len() >= 16 && clave.bytes().all(|b| b.is_ascii_graphic() && b != b'\''),
        "--clave: al menos 16 caracteres visibles, sin comillas"
    );
    let rpc_puerto = rpc_url
        .strip_prefix("http://127.0.0.1:")
        .context("--rpc tiene que ser http://127.0.0.1:<puerto>")?;
    let p = params()?;
    let cuenta = id(CUENTA)?;
    let minero = c.texto(&c.direcciones()[0])?;
    let (inicial, _) = pagar(r, c, &minero, p.compromiso_puente(), puente).await?;
    let (deposito, envio) = pagar(
        r,
        c,
        &minero,
        p.compromiso_deposito(&cuenta),
        deposito_monto,
    )
    .await?;

    std::fs::create_dir_all(dir)?;
    privado(&dir.join("clave-rpc"), clave)?;
    let semillas: String = (1..=11u8)
        .map(|n| format!("{}\n", hex::encode([n; 32])))
        .collect();
    privado(&dir.join("firmantes"), &semillas)?;
    std::fs::write(dir.join("federacion"), publicas(1..=15)?)?;
    std::fs::write(dir.join("consejo"), publicas(101..=107)?)?;
    let d = dir.display();
    let cfg = dir.join("servicio.toml");
    std::fs::write(
        &cfg,
        format!(
            "[servidor]\nred = 'regtest'\nescuchar = '127.0.0.1:{web}'\n\
             rpc = 'http://127.0.0.1:{rpc_puerto}'\nrpc_usuario = 'l2'\n\
             rpc_contrasena_archivo = '{d}/clave-rpc'\npeticiones_por_minuto = 1000\n\
             [l2]\ndatos = '{d}/datos'\nfederacion_llaves = '{d}/federacion'\n\
             firmantes_archivo = '{d}/firmantes'\nconsejo_llaves = '{d}/consejo'\n\
             k = 11\nk_consejo = 5\nt_r = {T_R}\nt_d = {T_D}\nc_dep = {C_DEP}\n\
             cuenta_tarifas = '{}'\npuente_inicial = '{}'\nintervalo_lote_s = 0\n",
            hex::encode(p.cuenta_tarifas.0),
            texto(&inicial),
        ),
    )?;
    Ok(json!({
        "config": cfg,
        "puente_inicial": texto(&inicial),
        "deposito": texto(&deposito),
        "cuenta": hex::encode(cuenta.0),
        "deposito_monto": deposito_monto,
        "puente_monto": puente,
        "deposito_bytes": envio.tx.to_bytes().len(),
        "deposito_vbytes": envio.tx.vsize(),
        "deposito_tarifa": envio.tarifa,
        "deposito_tasa": envio.tasa,
    }))
}

/// Firma `n` transferencias desde `nonce` y, si `retiro`, un retiro con el nonce siguiente.
pub fn firmar(n: usize, nonce: u64, retiro: bool, salida: &PathBuf) -> anyhow::Result<Value> {
    let fed = params()?.id();
    let sk = llave(CUENTA)?;
    let de = id(CUENTA)?;
    let destinos: Vec<Hash48> = (210..=219u8).map(id).collect::<anyhow::Result<_>>()?;
    let mut txs: Vec<Tx> = (0..n)
        .map(|i| Tx::Transferencia {
            de,
            a: destinos[i % destinos.len()],
            monto: MONTO,
            tarifa: TARIFA_L2,
            nonce: nonce + i as u64,
        })
        .collect();
    if retiro {
        txs.push(Tx::Retiro {
            de,
            destino: compromiso_de_cuenta(&de),
            monto: RETIRO,
            tarifa: TARIFA_L2,
            nonce: nonce + n as u64,
        });
    }
    let firmadas = firmar_en_paralelo(&txs, &sk, &fed)?;
    let mut f = std::io::BufWriter::new(std::fs::File::create(salida)?);
    let mut bytes = 0usize;
    for t in &firmadas {
        let b = firmada_a_bytes(t);
        bytes += b.len();
        writeln!(f, "{}", hex::encode(b))?;
    }
    f.flush()?;
    Ok(json!({
        "n": firmadas.len(),
        "bytes_tx_l2": bytes as f64 / firmadas.len().max(1) as f64,
        "tarifa_l2": TARIFA_L2,
        "monto": MONTO,
        "retiro": retiro.then_some(RETIRO),
    }))
}

fn firmar_en_paralelo(
    txs: &[Tx],
    sk: &hybrid::SecretKey,
    fed: &Hash48,
) -> anyhow::Result<Vec<Firmada>> {
    let hilos = std::thread::available_parallelism().map_or(4, |n| n.get());
    let trozo = txs.len().div_ceil(hilos).max(1);
    let partes: Vec<anyhow::Result<Vec<Firmada>>> = std::thread::scope(|s| {
        txs.chunks(trozo)
            .map(|ts| {
                s.spawn(move || {
                    ts.iter()
                        .map(|t| Ok(Firmada::firmar(t.clone(), sk, fed)?))
                        .collect()
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| bail!("un hilo de firma terminó mal"))
            })
            .collect()
    });
    let mut v = Vec::with_capacity(txs.len());
    for p in partes {
        v.extend(p?);
    }
    Ok(v)
}

/// Cadena base del motor: todo depósito está barrido con las confirmaciones pedidas. Solo sirve
/// para darle saldo a la cuenta de prueba; no se mide la cadena base.
struct Firme;

impl CadenaBase for Firme {
    fn confirmaciones_del_barrido(&self, _: &OutPoint) -> Option<u32> {
        Some(C_DEP)
    }
}

fn mediana(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(f64::NAN)
}

/// Mide el motor de la L2 en este proceso, en un hilo, con `n` transferencias ya firmadas.
pub fn motor(n: usize, repeticiones: usize) -> anyhow::Result<Value> {
    ensure!(n > 0, "--n tiene que ser mayor que 0");
    let p = params()?;
    let fed = p.id();
    let mut base = Estado::nuevo(Configuracion {
        federacion: fed,
        miembros: p.federacion.iter().map(policy_key_hash).collect(),
        k: p.k,
        cuenta_tarifas: p.cuenta_tarifas,
        confirmaciones_deposito: p.c_dep,
    })?;
    let de = id(CUENTA)?;
    base.aplicar(
        &Firmada {
            tx: Tx::Deposito {
                a: de,
                origen: OutPoint {
                    txid: Hash48([7; 48]),
                    vout: 0,
                },
                monto: DEPOSITO,
            },
            firma: None,
        },
        &Firme,
    )?;
    let destinos: Vec<Hash48> = (210..=219u8).map(id).collect::<anyhow::Result<_>>()?;
    let txs: Vec<Tx> = (0..n)
        .map(|i| Tx::Transferencia {
            de,
            a: destinos[i % destinos.len()],
            monto: MONTO,
            tarifa: TARIFA_L2,
            nonce: i as u64,
        })
        .collect();
    let firmadas = firmar_en_paralelo(&txs, &llave(CUENTA)?, &fed)?;
    let (mut aplicar, mut armar, mut verificar) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..repeticiones.max(1) {
        let mut e = base.clone();
        let t = Instant::now();
        for f in &firmadas {
            e.aplicar(f, &Firme)?;
        }
        aplicar.push(t.elapsed().as_secs_f64());

        let mut e = base.clone();
        let t = Instant::now();
        let lote = Lote::armar(&mut e, None, firmadas.clone(), &Firme)?;
        armar.push(t.elapsed().as_secs_f64());

        let mut e = base.clone();
        let t = Instant::now();
        lote.verificar(&mut e, None, &Firme)?;
        verificar.push(t.elapsed().as_secs_f64());
    }
    let (a, b, v) = (mediana(aplicar), mediana(armar), mediana(verificar));
    let nf = n as f64;
    Ok(json!({
        "n": n,
        "repeticiones": repeticiones.max(1),
        "aplicar_us_tx": a * 1e6 / nf,
        "aplicar_tx_por_s": nf / a,
        "armar_lote_ms": b * 1e3,
        "armar_tx_por_s": nf / b,
        "verificar_lote_ms": v * 1e3,
        "verificar_tx_por_s": nf / v,
    }))
}

/// Bytes, vbytes, firmas ML-DSA y costo (C23) de cada transacción de `archivo` (hexadecimal, una
/// por línea), y los límites de bloque de regtest.
pub fn costo(archivo: &Path) -> anyhow::Result<Value> {
    let mut txs = Vec::new();
    for l in std::fs::read_to_string(archivo)?.lines() {
        let l = l.trim();
        if l.is_empty() {
            continue;
        }
        let t = Transaction::from_bytes(&hex::decode(l)?)
            .map_err(|e| anyhow::anyhow!("tx mal formada: {e:?}"))?;
        txs.push(json!({
            "txid": hex::encode(ids::txid(&t).0),
            "bytes": t.to_bytes().len(),
            "vbytes": t.vsize(),
            "firmas_mldsa": blocksize::tx_sigs(&t),
            "costo": blocksize::tx_cost(&t),
        }));
    }
    let p = ChainParams::regtest();
    Ok(json!({
        "txs": txs,
        "bloque_min": p.min_block_bytes,
        "bloque_max": p.max_block_bytes,
        "costo_firma_mldsa": blocksize::MLDSA_SIG_COST,
        "intervalo_s_regtest": p.target_spacing,
        "intervalo_s_mainnet": ChainParams::mainnet().target_spacing,
        "intervalo_s_testnet": ChainParams::testnet().target_spacing,
    }))
}

/// Reconstruye el estado desde las publicaciones `0.hex`, `1.hex`… de `lotes`, comprobando
/// cada una contra el nodo (todo salvo las 21 confirmaciones de la última). `valor` es el de la
/// salida puente inicial.
pub fn reconstruir(r: &Rpc, lotes: &Path, inicial: &str, valor: u64) -> anyhow::Result<Value> {
    let o = quantic_l2_servicio::outpoint(inicial).context("--puente-inicial: txid:vout")?;
    let mut p =
        quantic_l2_federada::puente::Puente::nuevo(params()?, ChainParams::regtest(), (o, valor))?;
    let h = quantic_l2_servicio::PorRpc(r);
    let mut txids = Vec::new();
    let mut txids_lote = Vec::new();
    let mut n = 0u64;
    loop {
        let ruta = lotes.join(format!("{n}.hex"));
        let Ok(t) = std::fs::read_to_string(&ruta) else {
            break;
        };
        let b = hex::decode(t.trim()).with_context(|| format!("{}", ruta.display()))?;
        let publ = quantic_l2_federada::codigo::publicacion_de_bytes(&b)
            .map_err(|_| anyhow::anyhow!("{}: publicación mal formada", ruta.display()))?;
        p.reaplicar(&publ, &h)
            .map_err(|e| anyhow::anyhow!("lote {n}: {e}"))?;
        txids.extend(publ.lote.txs.iter().map(|t| hex::encode(t.txid().0)));
        txids_lote.push(hex::encode(ids::txid(&publ.tx).0));
        n += 1;
    }
    Ok(json!({
        "lotes": n,
        "raiz_estado": hex::encode(p.estado().raiz().0),
        "txids": txids,
        // La transacción de la cadena base de cada lote, en orden.
        "txids_lote": txids_lote,
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn el_motor_aplica_arma_y_verifica() {
        let v = motor(3, 1).unwrap();
        assert_eq!(v["n"], 3);
        assert!(v["aplicar_tx_por_s"].as_f64().unwrap() > 0.0);
        assert!(v["verificar_lote_ms"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn firma_transferencias_y_un_retiro_que_el_servicio_puede_leer() {
        let dir = std::env::temp_dir().join(format!("medicion-l2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let salida = dir.join("txs.hex");
        let v = firmar(2, 5, true, &salida).unwrap();
        assert_eq!(v["n"], 3);
        let fed = params().unwrap().id();
        let lineas: Vec<String> = std::fs::read_to_string(&salida)
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        assert_eq!(lineas.len(), 3);
        for (i, l) in lineas.iter().enumerate() {
            let f =
                quantic_l2_federada::codigo::firmada_de_bytes(&hex::decode(l).unwrap()).unwrap();
            f.comprobar_firma(&fed).unwrap();
            match (i, &f.tx) {
                (0 | 1, Tx::Transferencia { nonce, tarifa, .. }) => {
                    assert_eq!(*nonce, 5 + i as u64);
                    assert_eq!(*tarifa, TARIFA_L2);
                }
                (2, Tx::Retiro { nonce, .. }) => assert_eq!(*nonce, 7),
                _ => panic!("transacción inesperada en la línea {i}"),
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn los_parametros_son_los_de_la_prueba_del_servicio() {
        let p = params().unwrap();
        assert_eq!((p.k, p.federacion.len()), (11, 15));
        assert_eq!((p.k_consejo, p.consejo.len()), (5, 7));
        p.comprobar(&ChainParams::regtest()).unwrap();
    }
}
