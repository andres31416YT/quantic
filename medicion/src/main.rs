//! `quantic-medicion`: carga y medición para la tesis (`medicion/README.md`). **Solo regtest.**
//!
//! - `direccion`: la dirección de la cartera de PRUEBA a la que hay que minar.
//! - `generar`: reparte monedas en `n` salidas (fan-out, confirmado en un bloque) y escribe `n`
//!   transacciones firmadas de 1 entrada y 2 salidas, **sin mandarlas**, una por línea en
//!   hexadecimal. Así, el envío se puede medir aparte de la firma.
//! - `verificar`: vuelve a verificar todas las entradas de un bloque, en un solo hilo, y da el
//!   tiempo por bloque y por entrada. Es la misma función que usa el consenso
//!   (`quantic_script::verify::verify_input`), fuera del nodo.
//!
//! - `l2-preparar`, `l2-firmar`, `l2-motor` y `costo`: lo que necesita la comparación L1 / L2
//!   (`l1l2.py`); ver el módulo `l2`.
//!
//! No cambia nada del nodo: habla con él por RPC con la cookie de un nodo regtest efímero.
#![forbid(unsafe_code)]

mod l2;

use std::{collections::HashMap, io::Write, path::PathBuf, time::Instant};

use anyhow::{Context, bail, ensure};
use clap::{Parser, Subcommand};
use quantic_cli::{
    cartera::{self, Cartera},
    rpc::Rpc,
};
use quantic_consensus::ChainParams;
use quantic_crypto::{hybrid, ids, mldsa, schnorr};
use quantic_primitives::{
    Amount, Block, Decodable, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_script::{
    Leaf,
    leaf::standard_commitment,
    sighash::sighash,
    verify::{ScriptFlags, verify_input},
};
use quantic_wallet::address;
use serde_json::{Value, json};

/// Frase de PRUEBA (vector público de BIP-39): nunca con fondos reales.
const FRASE: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                     zoo zoo zoo zoo vote";
/// Salidas por transacción de reparto.
const POR_REPARTO: usize = 1_000;
/// Valor de cada salida repartida (quanta).
const VALOR: u64 = 200_000;

#[derive(Parser)]
#[command(version)]
struct Args {
    /// URL del RPC del nodo regtest (127.0.0.1).
    #[arg(long, global = true, default_value = "")]
    rpc: String,
    /// Cookie del nodo regtest.
    #[arg(long, global = true)]
    cookie: Option<PathBuf>,
    #[command(subcommand)]
    orden: Orden,
}

#[derive(Subcommand)]
enum Orden {
    /// Dirección de la cartera de PRUEBA a la que minar.
    Direccion,
    /// Reparte y escribe `n` transacciones firmadas sin mandarlas.
    Generar {
        #[arg(long)]
        n: usize,
        #[arg(long)]
        salida: PathBuf,
        /// Quanta por vbyte; por defecto, la tasa mínima del nodo. Nunca menos que esa.
        #[arg(long)]
        tasa: Option<u64>,
    },
    /// Verifica de nuevo todas las entradas del bloque `bloque`.
    Verificar {
        #[arg(long)]
        bloque: String,
        #[arg(long, default_value_t = 3)]
        repeticiones: usize,
    },
    /// Crea la salida puente y un depósito, y escribe la configuración del servicio L2.
    L2Preparar {
        #[arg(long)]
        dir: PathBuf,
        /// Puerto de la API del servicio (127.0.0.1).
        #[arg(long)]
        web: u16,
        /// Contraseña del usuario RPC `l2` (la misma de su `rpcauth` en el nodo).
        #[arg(long)]
        clave: String,
        /// Quanta del depósito de prueba (por defecto, 1 QTIC).
        #[arg(long, default_value_t = l2::DEPOSITO)]
        deposito_quanta: u64,
        /// Quanta de la salida puente inicial (por defecto, 1 QTIC): paga las tarifas de los lotes.
        #[arg(long, default_value_t = l2::PUENTE_INICIAL)]
        puente_quanta: u64,
    },
    /// Firma `n` transferencias de la L2 (y un retiro con `--retiro`) sin mandarlas.
    L2Firmar {
        #[arg(long)]
        n: usize,
        #[arg(long, default_value_t = 0)]
        nonce: u64,
        #[arg(long)]
        retiro: bool,
        #[arg(long)]
        salida: PathBuf,
    },
    /// Mide el motor de la L2 en el proceso, sin HTTP ni nodo.
    L2Motor {
        #[arg(long)]
        n: usize,
        #[arg(long, default_value_t = 3)]
        repeticiones: usize,
    },
    /// Bytes, vbytes, firmas y costo de las transacciones de un archivo (hexadecimal por línea).
    Costo {
        #[arg(long)]
        archivo: PathBuf,
    },
    /// Reconstruye el estado de la L2 desde publicaciones (`<dir>/<n>.hex`, de `GET /lote/<n>`),
    /// comprobándolas contra el nodo (`Puente::reaplicar`), con los parámetros de `l2-preparar`.
    /// Da la raíz del estado y los ids de las transacciones incluidas.
    L2Reconstruir {
        #[arg(long)]
        lotes: PathBuf,
        /// La salida puente inicial, `txid:vout`.
        #[arg(long)]
        puente_inicial: String,
        /// Su valor, en quanta: el mismo que se dio a `l2-preparar --puente-quanta`.
        #[arg(long, default_value_t = l2::PUENTE_INICIAL)]
        puente_quanta: u64,
    },
}

/// Llaves de PRUEBA de las salidas repartidas: hoja A (la que se gasta) y hoja B.
fn llaves() -> anyhow::Result<(hybrid::SecretKey, Leaf, Leaf)> {
    let sk = |n: u8| -> anyhow::Result<hybrid::SecretKey> {
        Ok(hybrid::SecretKey {
            schnorr: schnorr::SecretKey::from_bytes(&[n; 32])
                .map_err(|_| anyhow::anyhow!("semilla"))?,
            mldsa: mldsa::SecretKey::from_seed(&[n; 32]),
        })
    };
    let a = sk(1)?;
    let b = sk(2)?;
    let (la, lb) = (Leaf::Hybrid(a.public()), Leaf::Hybrid(b.public()));
    Ok((a, la, lb))
}

async fn rpc(a: &Args) -> anyhow::Result<Rpc> {
    let c = a.cookie.as_ref().context("falta --cookie")?;
    let t = std::fs::read_to_string(c).with_context(|| format!("{}", c.display()))?;
    ensure!(
        a.rpc.starts_with("http://127.0.0.1:"),
        "--rpc tiene que ser http://127.0.0.1:<puerto>"
    );
    let r = Rpc::new(a.rpc.clone(), t.trim().to_string());
    let i = r.call("getblockchaininfo", vec![]).await?;
    ensure!(
        i["network"] == json!("Regtest"),
        "solo regtest: el nodo es de {}",
        i["network"]
    );
    Ok(r)
}

fn cartera_de_prueba() -> anyhow::Result<Cartera> {
    Cartera::new(ChainParams::regtest(), FRASE, "", 0)
}

/// Firma `tx` (1 entrada, que gasta `gastada`) con la hoja A.
fn firmar(
    tx: &mut Transaction,
    gastada: &TxOut,
    sk: &hybrid::SecretKey,
    la: &Leaf,
    prueba: &[Hash48],
) -> anyhow::Result<()> {
    let msg = sighash(tx, 0, std::slice::from_ref(gastada), &la.hash());
    let s = sk.sign(&msg.0)?;
    tx.inputs[0].witness = Witness(vec![
        la.encode(),
        prueba.iter().flat_map(|h| h.0).collect(),
        [&s.schnorr[..], &s.mldsa].concat(),
    ]);
    Ok(())
}

async fn generar(
    r: &Rpc,
    n: usize,
    salida: &PathBuf,
    pedida: Option<u64>,
) -> anyhow::Result<Value> {
    let mut c = cartera_de_prueba()?;
    let minero = c.texto(&c.direcciones()[0])?;
    let (sk, la, lb) = llaves()?;
    let (compromiso, prueba, _) = standard_commitment(&la, &lb);
    let destino = address::encode(ChainParams::regtest().hrp, &compromiso).context("hrp")?;
    let mut monedas = Vec::with_capacity(n);
    let mut falta = n;
    while falta > 0 {
        let k = falta.min(POR_REPARTO);
        let envio = c
            .preparar_envio_varios(r, &vec![(destino.clone(), VALOR); k], None)
            .await?;
        cartera::enviar(r, &envio).await?;
        let txid = ids::txid(&envio.tx);
        for (i, o) in envio.tx.outputs.iter().enumerate() {
            if o.commitment == compromiso && o.value.0 == VALOR {
                monedas.push(OutPoint {
                    txid,
                    vout: u32::try_from(i)?,
                });
            }
        }
        falta -= k;
    }
    monedas.truncate(n);
    r.call("generatetoaddress", vec![json!(1), json!(minero)])
        .await?;
    let tasa = Cartera::tasa_minima(r).await?.max(pedida.unwrap_or(0));
    let gastada = TxOut::pay(Amount(VALOR), compromiso);
    let armar = |o: OutPoint, tarifa: u64| Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: o,
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![
            TxOut::pay(Amount(VALOR / 2), compromiso),
            TxOut::pay(Amount(VALOR - VALOR / 2 - tarifa), compromiso),
        ],
        lock_time: 0,
        extensions: Vec::new(),
    };
    // El tamaño no depende de la tarifa (firmas de largo fijo): se mide una vez.
    let mut muestra = armar(monedas[0], 0);
    firmar(&mut muestra, &gastada, &sk, &la, &prueba)?;
    let tarifa = (muestra.vsize() as u64).saturating_mul(tasa);
    ensure!(
        tarifa < VALOR / 2,
        "la tasa ({tasa}) es demasiado alta para {VALOR}"
    );
    let hilos = std::thread::available_parallelism().map_or(4, |n| n.get());
    let trozo = monedas.len().div_ceil(hilos).max(1);
    let firmadas: Vec<anyhow::Result<Vec<String>>> = std::thread::scope(|s| {
        monedas
            .chunks(trozo)
            .map(|ms| {
                s.spawn(|| {
                    ms.iter()
                        .map(|o| {
                            let mut tx = armar(*o, tarifa);
                            firmar(&mut tx, &gastada, &sk, &la, &prueba)?;
                            Ok(hex::encode(tx.to_bytes()))
                        })
                        .collect()
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| bail_hilo()))
            .collect()
    });
    let mut f = std::io::BufWriter::new(std::fs::File::create(salida)?);
    let mut total = 0usize;
    for parte in firmadas {
        for l in parte? {
            total += l.len() / 2;
            writeln!(f, "{l}")?;
        }
    }
    f.flush()?;
    Ok(json!({
        "n": monedas.len(),
        "bytes_tx": total as f64 / monedas.len().max(1) as f64,
        "vbytes_tx": muestra.vsize(),
        "tasa": tasa,
        "tarifa": tarifa,
    }))
}

fn bail_hilo() -> anyhow::Result<Vec<String>> {
    bail!("un hilo de firma terminó mal")
}

async fn verificar(r: &Rpc, bloque: &str, repeticiones: usize) -> anyhow::Result<Value> {
    ensure!(
        bloque.len() == 96 && bloque.bytes().all(|b| b.is_ascii_hexdigit()),
        "--bloque: 96 caracteres hexadecimales"
    );
    let hx = r.call("getblock", vec![json!(bloque), json!(0)]).await?;
    let b = Block::from_bytes(&hex::decode(hx.as_str().context("getblock")?)?)
        .map_err(|e| anyhow::anyhow!("bloque mal formado: {e:?}"))?;
    let mut previas: HashMap<Hash48, Transaction> = HashMap::new();
    let mut casos: Vec<(&Transaction, Vec<TxOut>)> = Vec::new();
    for tx in b.txs.iter().skip(1) {
        let mut gastadas = Vec::with_capacity(tx.inputs.len());
        for i in &tx.inputs {
            let p = i.prevout;
            if let std::collections::hash_map::Entry::Vacant(e) = previas.entry(p.txid) {
                let h = r
                    .call(
                        "getrawtransaction",
                        vec![json!(hex::encode(p.txid.0)), json!(false)],
                    )
                    .await?;
                let t = Transaction::from_bytes(&hex::decode(h.as_str().context("tx")?)?)
                    .map_err(|e| anyhow::anyhow!("tx mal formada: {e:?}"))?;
                e.insert(t);
            }
            let o = previas[&p.txid]
                .outputs
                .get(usize::try_from(p.vout)?)
                .cloned()
                .context("salida inexistente")?;
            gastadas.push(o);
        }
        casos.push((tx, gastadas));
    }
    let entradas: usize = casos.iter().map(|(t, _)| t.inputs.len()).sum();
    let flags = ScriptFlags {
        recovery_active: false,
        discourage_unknown_leaf: true,
    };
    let mut tiempos = Vec::with_capacity(repeticiones);
    for _ in 0..repeticiones.max(1) {
        let t = Instant::now();
        for (tx, gastadas) in &casos {
            for i in 0..tx.inputs.len() {
                verify_input(tx, i, gastadas, flags)
                    .map_err(|e| anyhow::anyhow!("entrada que no verifica: {e:?}"))?;
            }
        }
        tiempos.push(t.elapsed().as_secs_f64() * 1e3);
    }
    tiempos.sort_by(f64::total_cmp);
    let mediana = tiempos[tiempos.len() / 2];
    Ok(json!({
        "entradas": entradas,
        "txs": casos.len(),
        "bytes_bloque": b.to_bytes().len(),
        "ms_bloque": mediana,
        "us_entrada": if entradas == 0 { 0.0 } else { mediana * 1e3 / entradas as f64 },
        "repeticiones": tiempos.len(),
    }))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let a = Args::parse();
    let v = match &a.orden {
        Orden::Direccion => {
            let c = cartera_de_prueba()?;
            json!({ "direccion": c.texto(&c.direcciones()[0])? })
        }
        Orden::Generar { n, salida, tasa } => {
            ensure!(*n > 0, "--n tiene que ser mayor que 0");
            generar(&rpc(&a).await?, *n, salida, *tasa).await?
        }
        Orden::Verificar {
            bloque,
            repeticiones,
        } => verificar(&rpc(&a).await?, bloque, *repeticiones).await?,
        Orden::L2Preparar {
            dir,
            web,
            clave,
            deposito_quanta,
            puente_quanta,
        } => {
            let r = rpc(&a).await?;
            let montos = (*puente_quanta, *deposito_quanta);
            l2::preparar(
                &r,
                &a.rpc,
                dir,
                *web,
                clave,
                montos,
                &mut cartera_de_prueba()?,
            )
            .await?
        }
        Orden::L2Firmar {
            n,
            nonce,
            retiro,
            salida,
        } => l2::firmar(*n, *nonce, *retiro, salida)?,
        Orden::L2Motor { n, repeticiones } => l2::motor(*n, *repeticiones)?,
        Orden::Costo { archivo } => l2::costo(archivo)?,
        Orden::L2Reconstruir {
            lotes,
            puente_inicial,
            puente_quanta,
        } => l2::reconstruir(&rpc(&a).await?, lotes, puente_inicial, *puente_quanta)?,
    };
    println!("{v}");
    Ok(())
}
