//! Carga y spam contra una red regtest de 4 nodos ([`crate::red`]), fuera del nodo.
//!
//! El plan (cuántas entradas, salidas y qué tarifa lleva cada tx) sale solo de la semilla y no
//! depende de la cadena: la misma carga se corre contra `quanticd` y contra `bitcoind`. Con la
//! misma semilla, el plan es el mismo; los tiempos dependen de la máquina.
//!
//! Solo regtest, en 127.0.0.1, con llaves de prueba. Ver `docs/pruebas-red.md`.
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use quantic_consensus::{ChainParams, emission::subsidy};
use quantic_crypto::{hash::sha256d, ids};
use quantic_p2p::{
    banman::BanMan,
    message::{InvKind, Message},
    peer::{Link, LocalNonces, PeerContext, PeerEvent, Timeouts, run_peer},
};
use quantic_primitives::{
    Amount, Decodable, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_wallet::{
    AccountKeys, address,
    builder::{commitment, sign_input},
};
use serde_json::{Value, json};

use crate::red::{NODOS, Nodo, Red, esperar};

/// Cada cuánto se mira la mempool de cada nodo: es la resolución de la propagación de una tx.
const MUESTREO: Duration = Duration::from_millis(250);

/// SplitMix64: generador simple y reproducible. No sirve para criptografía.
pub struct Azar(pub u64);

impl Azar {
    pub fn siguiente(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Entero en `a..=b`.
    pub fn entre(&mut self, a: u64, b: u64) -> u64 {
        a + self.siguiente() % (b - a + 1)
    }
}

/// Una tx del plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pedida {
    pub entradas: usize,
    pub salidas: usize,
    /// Tarifa total por vbyte, en la unidad mínima de la cadena (quanta o satoshis).
    pub tasa: u64,
}

/// Pagos corrientes: 1 a 3 entradas (70, 20 y 10 %), 2 salidas y tarifa al azar en `tasas`.
pub fn plan_pagos(semilla: u64, n: usize, tasas: (u64, u64)) -> Vec<Pedida> {
    let mut a = Azar(semilla);
    (0..n)
        .map(|_| Pedida {
            entradas: match a.entre(1, 10) {
                1..=7 => 1,
                8 | 9 => 2,
                _ => 3,
            },
            salidas: 2,
            tasa: a.entre(tasas.0, tasas.1),
        })
        .collect()
}

/// `n` tx iguales.
pub fn plan_fijo(n: usize, entradas: usize, salidas: usize, tasa: u64) -> Vec<Pedida> {
    vec![
        Pedida {
            entradas,
            salidas,
            tasa
        };
        n
    ]
}

#[derive(Clone, Debug)]
pub struct Moneda {
    txid: String,
    vout: u32,
    valor: u64,
}

/// Tx firmada y lista para enviar.
#[derive(Clone)]
pub struct Lista {
    pub hex: String,
    pub txid: String,
    pub vsize: u64,
    monedas: Vec<Moneda>,
}

impl Lista {
    pub fn bytes(&self) -> usize {
        self.hex.len() / 2
    }
}

/// Quién firma la carga: una sola llave de prueba, que se paga a sí misma.
pub enum Cuenta {
    Quantic(Box<AccountKeys>),
    Bitcoin {
        wif: String,
        direccion: String,
        script: String,
    },
}

/// Monto en BTC con 8 decimales, como lo espera el RPC de Bitcoin.
fn btc(v: u64) -> String {
    format!("{}.{:08}", v / 100_000_000, v % 100_000_000)
}

/// Llave privada de regtest en formato WIF (comprimida).
fn wif(secreto: &[u8; 32]) -> String {
    const ALFABETO: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut b = [&[0xEF][..], secreto, &[1]].concat();
    b.extend_from_slice(&sha256d(&b).0[..4]);
    // Sin ceros a la izquierda (empieza en 0xEF): basta con dividir por 58.
    let mut cifras = Vec::new();
    while b.iter().any(|x| *x != 0) {
        let mut resto = 0u32;
        for x in &mut b {
            let v = resto * 256 + u32::from(*x);
            *x = (v / 58) as u8;
            resto = v % 58;
        }
        cifras.push(ALFABETO[resto as usize]);
    }
    cifras.reverse();
    String::from_utf8(cifras).unwrap()
}

impl Cuenta {
    pub fn quantic() -> Self {
        Cuenta::Quantic(Box::new(crate::test_keys(0)))
    }

    /// Cuenta P2WPKH con una llave fija de prueba.
    pub async fn bitcoin(n: &Nodo) -> Self {
        let wif = wif(&[7; 32]);
        let d = n
            .rpc("getdescriptorinfo", vec![json!(format!("wpkh({wif})"))])
            .await;
        let a = n
            .rpc("deriveaddresses", vec![d["descriptor"].clone()])
            .await;
        let v = n.rpc("validateaddress", vec![a[0].clone()]).await;
        Cuenta::Bitcoin {
            wif,
            direccion: a[0].as_str().unwrap().into(),
            script: v["scriptPubKey"].as_str().unwrap().into(),
        }
    }

    pub fn direccion(&self) -> String {
        match self {
            Cuenta::Quantic(k) => address::encode("rqt", &commitment(k)).unwrap(),
            Cuenta::Bitcoin { direccion, .. } => direccion.clone(),
        }
    }

    /// Lo que cobra la coinbase de la altura `h` (con `h` < 150, antes del primer recorte de
    /// Bitcoin en regtest).
    fn coinbase(&self, h: u64) -> u64 {
        match self {
            Cuenta::Quantic(_) => subsidy(h),
            Cuenta::Bitcoin { .. } => 50 * 100_000_000,
        }
    }

    /// La tarifa total más baja que hoy entra en la mempool.
    pub async fn tasa_minima(&self, n: &Nodo) -> u64 {
        match self {
            // Base vigente + la propina mínima de retransmisión.
            Cuenta::Quantic(_) => {
                let i = n.rpc("getblockchaininfo", vec![]).await;
                i["base_fee"].as_u64().unwrap() + quantic_mempool::MIN_RELAY_TIP
            }
            Cuenta::Bitcoin { .. } => 1,
        }
    }

    async fn firmar(&self, n: &Nodo, entradas: &[Moneda], valores: &[u64]) -> Lista {
        match self {
            Cuenta::Quantic(k) => {
                let to = commitment(k);
                let gastadas: Vec<TxOut> = entradas
                    .iter()
                    .map(|m| TxOut::pay(Amount(m.valor), to))
                    .collect();
                let mut tx = Transaction {
                    version: 1,
                    inputs: entradas
                        .iter()
                        .map(|m| TxIn {
                            prevout: OutPoint {
                                txid: hash48(&m.txid),
                                vout: m.vout,
                            },
                            sequence: u32::MAX,
                            witness: Witness::default(),
                        })
                        .collect(),
                    outputs: valores.iter().map(|v| TxOut::pay(Amount(*v), to)).collect(),
                    lock_time: 0,
                    extensions: Vec::new(),
                };
                for i in 0..entradas.len() {
                    sign_input(&mut tx, i, &gastadas, k).unwrap();
                }
                Lista {
                    hex: hex::encode(tx.to_bytes()),
                    txid: ids::txid(&tx).to_string(),
                    vsize: tx.vsize() as u64,
                    monedas: Vec::new(),
                }
            }
            Cuenta::Bitcoin {
                wif,
                direccion,
                script,
            } => {
                let ins: Vec<Value> = entradas
                    .iter()
                    .map(|m| {
                        json!({ "txid": m.txid, "vout": m.vout, "scriptPubKey": script,
                                "amount": btc(m.valor) })
                    })
                    .collect();
                // El RPC no acepta dos veces la misma dirección: se arma con una salida y se
                // repite a mano en el hex (versión 2, sin testigo todavía).
                let una = n
                    .rpc(
                        "createrawtransaction",
                        vec![json!(ins), json!([{ direccion.as_str(): btc(valores[0]) }])],
                    )
                    .await;
                let cruda = repetir_salida(una.as_str().unwrap(), script, valores);
                let f = n
                    .rpc(
                        "signrawtransactionwithkey",
                        vec![json!(cruda), json!([wif]), json!(ins)],
                    )
                    .await;
                assert_eq!(f["complete"], json!(true), "{f}");
                let d = n.rpc("decoderawtransaction", vec![f["hex"].clone()]).await;
                Lista {
                    hex: f["hex"].as_str().unwrap().into(),
                    txid: d["txid"].as_str().unwrap().into(),
                    vsize: d["vsize"].as_u64().unwrap(),
                    monedas: Vec::new(),
                }
            }
        }
    }
}

fn hash48(s: &str) -> Hash48 {
    Hash48(hex::decode(s).unwrap().try_into().unwrap())
}

/// Cambia la única salida de una tx de Bitcoin sin firmar por `valores` salidas al mismo script.
fn repetir_salida(cruda: &str, script: &str, valores: &[u64]) -> String {
    let s = hex::decode(script).unwrap();
    let b = hex::decode(cruda).unwrap();
    // … | 1 (cantidad) | valor (8) | largo (1) | script | lock_time (4)
    let fin = b.len() - 4;
    let ini = fin - (1 + 8 + 1 + s.len());
    assert_eq!(b[ini], 1);
    let mut out = b[..ini].to_vec();
    match u8::try_from(valores.len()) {
        Ok(n) if n < 0xFD => out.push(n),
        _ => {
            out.push(0xFD);
            out.extend_from_slice(&u16::try_from(valores.len()).unwrap().to_le_bytes());
        }
    }
    for v in valores {
        out.extend_from_slice(&v.to_le_bytes());
        out.push(u8::try_from(s.len()).unwrap());
        out.extend_from_slice(&s);
    }
    out.extend_from_slice(&b[fin..]);
    hex::encode(out)
}

/// Arma y firma txs de una forma fija a la tarifa pedida. El vsize depende solo de la forma, así
/// que se mide una vez por forma.
pub struct Firmante {
    pub cuenta: Cuenta,
    vsizes: HashMap<(usize, usize), u64>,
}

impl Firmante {
    pub fn new(cuenta: Cuenta) -> Self {
        Self {
            cuenta,
            vsizes: HashMap::new(),
        }
    }

    async fn armar(&mut self, n: &Nodo, ins: &[Moneda], salidas: usize, tasa: u64) -> Lista {
        let total: u64 = ins.iter().map(|m| m.valor).sum();
        let repartir = |tarifa: u64| -> Vec<u64> {
            let queda = total.checked_sub(tarifa).expect("monedas chicas");
            let c = queda / salidas as u64;
            let mut v = vec![c; salidas];
            v[0] += queda - c * salidas as u64;
            v
        };
        let forma = (ins.len(), salidas);
        let vsize = match self.vsizes.get(&forma) {
            Some(v) => *v,
            None => {
                let v = self.cuenta.firmar(n, ins, &repartir(0)).await.vsize;
                self.vsizes.insert(forma, v);
                v
            }
        };
        let valores = repartir(vsize * tasa);
        let mut l = self.cuenta.firmar(n, ins, &valores).await;
        l.monedas = valores
            .iter()
            .enumerate()
            .map(|(i, v)| Moneda {
                txid: l.txid.clone(),
                vout: i as u32,
                valor: *v,
            })
            .collect();
        l
    }

    /// Mina hasta tener al menos `n` monedas iguales, confirmadas, y las devuelve.
    pub async fn fondear(&mut self, red: &Red, n: usize) -> Vec<Moneda> {
        const POR_TX: usize = 1_000;
        let a = self.cuenta.direccion();
        let txs = n.div_ceil(POR_TX);
        assert!(txs < 45, "demasiadas monedas");
        let todos: Vec<usize> = (0..NODOS).collect();
        red.minar(0, 101 + txs as u64, &a, &todos).await;
        let n0 = &red.nodos[0];
        let mut out = Vec::new();
        for h in 1..=txs as u64 {
            let id = n0.rpc("getblockhash", vec![json!(h)]).await;
            let b = n0.rpc("getblock", vec![id, json!(1)]).await;
            let cb = Moneda {
                txid: b["tx"][0].as_str().unwrap().into(),
                vout: 0,
                valor: self.cuenta.coinbase(h),
            };
            let l = self.armar(n0, &[cb], POR_TX, 10).await;
            n0.rpc("sendrawtransaction", vec![json!(l.hex)]).await;
            out.extend(l.monedas);
        }
        while n0.rpc("getmempoolinfo", vec![]).await["size"] != json!(0) {
            red.minar(0, 1, &a, &todos).await;
        }
        // Un bloque vacío: la tarifa base vuelve a bajar.
        red.minar(0, 1, &a, &todos).await;
        out
    }

    /// Firma todo el plan, gastando `monedas` (sin cadenas: cada tx gasta monedas confirmadas).
    pub async fn preparar(
        &mut self,
        n: &Nodo,
        plan: &[Pedida],
        monedas: &mut Vec<Moneda>,
    ) -> Vec<Lista> {
        let mut out = Vec::with_capacity(plan.len());
        for p in plan {
            let ins = monedas.split_off(monedas.len().checked_sub(p.entradas).expect("monedas"));
            out.push(self.armar(n, &ins, p.salidas, p.tasa).await);
        }
        out
    }
}

/// Monedas que gasta un plan.
pub fn monedas_de(plan: &[Pedida]) -> usize {
    plan.iter().map(|p| p.entradas).sum()
}

/// CPU (s) y memoria residente máxima (MB) de un proceso. Solo Linux; 0 en otros sistemas.
fn uso(pid: u32) -> (f64, u64) {
    let cpu = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| {
            // Después del nombre (que puede tener espacios): estado, ppid, … utime, stime.
            let c: Vec<u64> = s
                .rsplit_once(')')?
                .1
                .split_whitespace()
                .skip(11)
                .take(2)
                .filter_map(|x| x.parse().ok())
                .collect();
            // Linux expone siempre 100 pulsos por segundo a los programas (USER_HZ).
            Some(c.iter().sum::<u64>() as f64 / 100.0)
        });
    let mem = std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|s| {
            let l = s.lines().find(|l| l.starts_with("VmHWM:"))?.to_string();
            l.split_whitespace().nth(1)?.parse::<u64>().ok()
        });
    (cpu.unwrap_or(0.0), mem.unwrap_or(0) / 1024)
}

/// Un bloque minado durante la carga.
#[derive(Clone, Debug)]
pub struct Bloque {
    pub txs: u64,
    pub bytes: u64,
    /// Tarifa base con la que se minó (solo Quantic; 0 en Bitcoin).
    pub base: u64,
    /// Armarlo, minarlo y conectarlo en el nodo que lo mina.
    pub armar: Duration,
    /// Desde que el RPC lo devolvió hasta que fue la punta de los 4.
    pub propagacion: Duration,
}

/// Lo que se midió en un escenario.
#[derive(Debug, Default)]
pub struct Medicion {
    pub enviadas: usize,
    pub aceptadas: usize,
    /// Motivo → cuántas.
    pub rechazos: BTreeMap<String, usize>,
    /// Segundos enviando.
    pub envio: f64,
    /// Segundos en total, hasta el último bloque.
    pub total: f64,
    pub bloques: Vec<Bloque>,
    /// Desde el envío hasta verla en la mempool de los 4, ordenado. Solo las que se vieron en
    /// las 4 antes de minarse.
    pub propagacion: Vec<f64>,
    pub mempool_txs: u64,
    pub mempool_bytes: u64,
    /// Segundos de CPU de los 4 nodos durante el escenario.
    pub cpu: f64,
    /// Memoria residente máxima del nodo que más usó, en MB (incluye preparar las monedas).
    pub memoria: u64,
}

impl Medicion {
    pub fn confirmadas(&self) -> u64 {
        self.bloques.iter().map(|b| b.txs).sum()
    }

    pub fn bloque_mayor(&self) -> u64 {
        self.bloques.iter().map(|b| b.bytes).max().unwrap_or(0)
    }

    /// Percentil `p` (0–100) de la propagación de las tx, en segundos.
    pub fn percentil(&self, p: usize) -> f64 {
        percentil(&self.propagacion, p)
    }
}

fn percentil(v: &[f64], p: usize) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v[(v.len() - 1) * p / 100]
}

/// Cómo se aplica una carga.
#[derive(Clone, Copy, Debug)]
pub struct Ritmo {
    /// Tx por segundo, repartidas entre los 4 nodos.
    pub por_segundo: f64,
    /// Cada cuánto se mina un bloque, por turnos entre los 4 nodos.
    pub bloque_cada: Duration,
    /// Bloques como mucho; si la mempool se vacía antes, termina antes.
    pub max_bloques: usize,
}

/// Envía `txs` a ritmo constante mientras se minan bloques, y mide.
pub async fn aplicar(red: &Arc<Red>, direccion: &str, txs: &[Lista], r: Ritmo) -> Medicion {
    let cpu0: f64 = red.nodos.iter().map(|n| uso(n.pid()).0).sum();
    let t0 = Instant::now();
    let enviado: Arc<Mutex<HashMap<String, Instant>>> = Arc::default();
    let visto: Arc<Mutex<HashMap<String, [Option<Instant>; NODOS]>>> = Arc::default();
    let rechazos: Arc<Mutex<BTreeMap<String, usize>>> = Arc::default();
    let fin = Arc::new(AtomicBool::new(false));
    let (max_txs, max_bytes) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));

    let mut envios = Vec::new();
    for i in 0..NODOS {
        let propias: Vec<(usize, Lista)> = txs
            .iter()
            .cloned()
            .enumerate()
            .skip(i)
            .step_by(NODOS)
            .collect();
        let (red, enviado, rechazos) = (red.clone(), enviado.clone(), rechazos.clone());
        envios.push(tokio::spawn(async move {
            for (k, l) in propias {
                let cuando = t0 + Duration::from_secs_f64(k as f64 / r.por_segundo);
                tokio::time::sleep_until(cuando.into()).await;
                let t = Instant::now();
                match red.nodos[i]
                    .rpc
                    .call("sendrawtransaction", vec![json!(l.hex)])
                    .await
                {
                    Ok(_) => {
                        enviado.lock().unwrap().insert(l.txid, t);
                    }
                    Err(e) => *rechazos.lock().unwrap().entry(e.to_string()).or_default() += 1,
                }
            }
            Instant::now()
        }));
    }
    let mut observadores = Vec::new();
    for i in 0..NODOS {
        let (red, visto, fin) = (red.clone(), visto.clone(), fin.clone());
        let (max_txs, max_bytes) = (max_txs.clone(), max_bytes.clone());
        observadores.push(tokio::spawn(async move {
            while !fin.load(Ordering::Relaxed) {
                let m = red.nodos[i].rpc("getmempoolinfo", vec![]).await;
                max_txs.fetch_max(m["size"].as_u64().unwrap(), Ordering::Relaxed);
                max_bytes.fetch_max(m["bytes"].as_u64().unwrap(), Ordering::Relaxed);
                let v = red.nodos[i].rpc("getrawmempool", vec![]).await;
                let ahora = Instant::now();
                {
                    let mut visto = visto.lock().unwrap();
                    for t in v.as_array().unwrap() {
                        let e = visto.entry(t.as_str().unwrap().into()).or_default();
                        e[i].get_or_insert(ahora);
                    }
                }
                tokio::time::sleep(MUESTREO).await;
            }
        }));
    }

    let mut m = Medicion {
        enviadas: txs.len(),
        ..Default::default()
    };
    let mut proximo = t0 + r.bloque_cada;
    while m.bloques.len() < r.max_bloques {
        tokio::time::sleep_until(proximo.into()).await;
        proximo += r.bloque_cada;
        let listos = envios.iter().all(|e| e.is_finished());
        let mut tamanos = Vec::new();
        for n in &red.nodos {
            tamanos.push(n.rpc("getmempoolinfo", vec![]).await["size"] != json!(0));
        }
        // Termina cuando no queda ninguna en ningún nodo: a uno pueden faltarle tx en camino, o
        // haberlas rechazado porque subió la tarifa base.
        if listos && tamanos == [false; NODOS] {
            break;
        }
        let turno = m.bloques.len() % NODOS;
        m.bloques.push(minar_y_medir(red, turno, direccion).await);
    }
    m.total = t0.elapsed().as_secs_f64();
    for e in envios {
        let t = e.await.unwrap();
        m.envio = m.envio.max((t - t0).as_secs_f64());
    }
    fin.store(true, Ordering::Relaxed);
    for o in observadores {
        o.await.unwrap();
    }
    let (enviado, visto) = (enviado.lock().unwrap(), visto.lock().unwrap());
    m.aceptadas = enviado.len();
    m.propagacion = enviado
        .iter()
        .filter_map(|(id, t)| {
            let v = visto.get(id)?;
            let ultimo = v.iter().copied().collect::<Option<Vec<_>>>()?;
            Some(
                ultimo
                    .iter()
                    .max()?
                    .saturating_duration_since(*t)
                    .as_secs_f64(),
            )
        })
        .collect();
    m.propagacion.sort_by(f64::total_cmp);
    m.rechazos = rechazos.lock().unwrap().clone();
    m.mempool_txs = max_txs.load(Ordering::Relaxed);
    m.mempool_bytes = max_bytes.load(Ordering::Relaxed);
    let usos: Vec<(f64, u64)> = red.nodos.iter().map(|n| uso(n.pid())).collect();
    m.cpu = usos.iter().map(|u| u.0).sum::<f64>() - cpu0;
    m.memoria = usos.iter().map(|u| u.1).max().unwrap();
    m
}

async fn minar_y_medir(red: &Red, turno: usize, direccion: &str) -> Bloque {
    let mina = &red.nodos[turno];
    let base = mina.rpc("getblockchaininfo", vec![]).await["base_fee"].as_u64();
    let t = Instant::now();
    mina.minar(1, direccion).await;
    let armar = t.elapsed();
    let t = Instant::now();
    let id = mina.punta().await;
    let llegar = |i: usize| {
        let id = &id;
        async move {
            while red.nodos[i].punta().await != *id {
                assert!(t.elapsed() < Duration::from_secs(60), "n{i} sin el bloque");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    };
    tokio::join!(llegar(0), llegar(1), llegar(2), llegar(3));
    let propagacion = t.elapsed();
    let b = mina.rpc("getblock", vec![json!(id), json!(1)]).await;
    Bloque {
        txs: b["tx"].as_array().unwrap().len() as u64 - 1,
        bytes: b["size"].as_u64().unwrap(),
        base: base.unwrap_or(0),
        armar,
        propagacion,
    }
}

/// Resultado de la inundación de tx inválidas.
#[derive(Debug, Default)]
pub struct Inundacion {
    pub conexiones: usize,
    /// Tx inválidas que el atacante llegó a mandar.
    pub enviadas: usize,
    /// Conexiones que el nodo cortó.
    pub cortadas: usize,
    /// De la primera tx inválida al corte, ordenado (s).
    pub hasta_el_corte: Vec<f64>,
    /// CPU del nodo atacado durante el ataque (s).
    pub cpu: f64,
    pub duracion: f64,
}

/// Espera como mucho `plazo` a que el nodo tenga exactamente `n` conexiones; si no, falla.
async fn espera_conexiones(nodo: &Nodo, n: u64, plazo: Duration) {
    let t0 = Instant::now();
    loop {
        let hay = nodo.rpc("getconnectioncount", vec![]).await;
        if hay == json!(n) {
            return;
        }
        assert!(
            t0.elapsed() < plazo,
            "{hay} conexiones y no {n} tras {plazo:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Un par abre `conexiones` conexiones seguidas con el nodo; en cada una anuncia `por_conexion`
/// tx con la firma alterada y las manda cuando el nodo se las pide. En regtest el nodo solo corta
/// (todos comparten 127.0.0.1); en las demás redes además banea la IP 24 h.
pub async fn inundar(n: &Nodo, validas: &[Lista], conexiones: usize) -> Inundacion {
    let por_conexion = validas.len() / conexiones;
    let destino = std::net::SocketAddr::from(([127, 0, 0, 1], n.p2p_port));
    let mut out = Inundacion {
        conexiones,
        ..Default::default()
    };
    let (cpu0, t0) = (uso(n.pid()).0, Instant::now());
    for lote in validas.chunks_exact(por_conexion).take(conexiones) {
        let malas: HashMap<Hash48, Transaction> = lote
            .iter()
            .map(|l| {
                let mut tx = Transaction::from_bytes(&hex::decode(&l.hex).unwrap()).unwrap();
                // Último byte de la firma ML-DSA-87 de la primera entrada.
                *tx.inputs[0].witness.0[2].last_mut().unwrap() ^= 1;
                (ids::wtxid(&tx), tx)
            })
            .collect();
        let ctx = Arc::new(PeerContext {
            params: ChainParams::regtest(),
            height: Arc::new(AtomicU64::new(0)),
            addr_from: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            relay: true,
            nonces: Arc::new(LocalNonces::default()),
            banman: Arc::new(BanMan::in_memory()),
            timeouts: Timeouts::default(),
            services: quantic_p2p::peer::NODE_NETWORK,
        });
        let link = Link {
            addr: destino,
            outbound: true,
            permit: None,
            close: Arc::default(),
        };
        let s = tokio::net::TcpStream::connect(destino).await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
        tokio::spawn(run_peer(s, link, ctx, tx));
        let mut salida = None;
        let mut primera = None;
        let limite = tokio::time::Instant::now() + Duration::from_secs(30);
        while let Ok(Some(ev)) = tokio::time::timeout_at(limite, rx.recv()).await {
            match ev {
                PeerEvent::Ready { sender, .. } => {
                    let inv = malas.keys().map(|w| (InvKind::Tx, *w)).collect();
                    let _ = sender.send(Message::Inv(inv)).await;
                    salida = Some(sender);
                }
                PeerEvent::Message(_, Message::GetData(v)) => {
                    for (_, w) in v {
                        let Some(t) = malas.get(&w) else { continue };
                        primera.get_or_insert_with(Instant::now);
                        if let Some(s) = &salida
                            && s.send(Message::Tx(Box::new(t.clone()))).await.is_ok()
                        {
                            out.enviadas += 1;
                        }
                    }
                }
                PeerEvent::Disconnected(..) => {
                    if let Some(p) = primera {
                        out.cortadas += 1;
                        out.hasta_el_corte.push(p.elapsed().as_secs_f64());
                    }
                    break;
                }
                PeerEvent::Message(..) => {}
            }
        }
    }
    out.hasta_el_corte.sort_by(f64::total_cmp);
    out.duracion = t0.elapsed().as_secs_f64();
    out.cpu = uso(n.pid()).0 - cpu0;
    out
}

/// Mempool llena: lo que quedó después de mandar tx baratas y después caras.
#[derive(Debug)]
pub struct Llena {
    pub tope: u64,
    /// Bytes que cuenta el nodo contra el tope.
    pub ocupada: u64,
    pub baratas: usize,
    pub baratas_dentro: usize,
    pub caras: usize,
    pub caras_dentro: usize,
    /// Cómo rechaza una barata nueva cuando ya está llena.
    pub rechazo: String,
    /// Todas las tx del bloque siguiente, y cuántas son caras.
    pub bloque: (usize, usize),
}

/// Llena la mempool de n0 con `baratas` y después manda `caras`.
pub async fn llenar_mempool(
    red: &Red,
    direccion: &str,
    tope_mb: u64,
    baratas: &[Lista],
    caras: &[Lista],
) -> Llena {
    let n = &red.nodos[0];
    let (ultima, baratas) = baratas.split_last().unwrap();
    for l in baratas.iter().chain(caras) {
        // Las baratas que ya no caben se rechazan: es lo que se mide.
        let _ = n.rpc.call("sendrawtransaction", vec![json!(l.hex)]).await;
    }
    let rechazo = n
        .rpc
        .call("sendrawtransaction", vec![json!(ultima.hex)])
        .await
        .map_or_else(|e| e.to_string(), |_| "aceptada".into());
    let dentro = n.rpc("getrawmempool", vec![]).await;
    let dentro: Vec<&str> = dentro
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    let cuenta = |v: &[Lista]| {
        v.iter()
            .filter(|l| dentro.contains(&l.txid.as_str()))
            .count()
    };
    let info = n.rpc("getmempoolinfo", vec![]).await;
    let (baratas_dentro, caras_dentro) = (cuenta(baratas), cuenta(caras));
    n.minar(1, direccion).await;
    let b = n
        .rpc("getblock", vec![json!(n.punta().await), json!(1)])
        .await;
    let txs: Vec<&str> = b["tx"].as_array().unwrap()[1..]
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    let de_caras = caras
        .iter()
        .filter(|l| txs.contains(&l.txid.as_str()))
        .count();
    Llena {
        // Bitcoin cuenta la memoria (`usage`) y en MB de 10^6; Quantic, los bytes de las tx.
        tope: info["maxmempool"].as_u64().unwrap_or(tope_mb * 1024 * 1024),
        ocupada: info["usage"]
            .as_u64()
            .unwrap_or_else(|| info["bytes"].as_u64().unwrap()),
        baratas: baratas.len(),
        baratas_dentro,
        caras: caras.len(),
        caras_dentro,
        rechazo,
        bloque: (txs.len(), de_caras),
    }
}

/// Red de `bitcoind` con la misma topología.
pub async fn red_bitcoin(bin: &str, nombre: &str, extra: &[&str]) -> Red {
    let bin = Path::new(bin);
    Red::arrancar_con(nombre, async |d: &Path, p2p, connect| {
        Nodo::intentar_bitcoind(bin, d, p2p, connect, extra).await
    })
    .await
}

/// Contra qué se corre la carga: la ruta de su binario.
pub enum Motor {
    Quantic(String),
    Bitcoin(String),
}

impl Motor {
    async fn red(&self, nombre: &str, mempool_mb: u64) -> (Arc<Red>, Firmante) {
        let (red, cuenta) = match self {
            Motor::Quantic(bin) => (
                Red::arrancar(bin, nombre, &format!("mempool_mb = {mempool_mb}")).await,
                Cuenta::quantic(),
            ),
            Motor::Bitcoin(bin) => {
                let tope = format!("-maxmempool={mempool_mb}");
                let red = red_bitcoin(bin, nombre, &[&tope]).await;
                let c = Cuenta::bitcoin(&red.nodos[0]).await;
                (red, c)
            }
        };
        (Arc::new(red), Firmante::new(cuenta))
    }
}

/// Tamaño de los escenarios.
#[derive(Clone, Copy, Debug)]
pub struct Escala {
    pub semilla: u64,
    /// Pagos de la carga sostenida, y su ritmo.
    pub pagos: (usize, Ritmo),
    /// Tx de spam con la tarifa mínima, y su ritmo.
    pub spam: (usize, Ritmo),
    /// Tx de 50 firmas, y su ritmo.
    pub firmas: (usize, Ritmo),
    /// Conexiones del atacante y tx inválidas que anuncia en cada una.
    pub inundacion: (usize, usize),
    /// Tope de la mempool (MB), tx baratas y tx caras.
    pub llena: (u64, usize, usize),
}

fn ritmo(por_segundo: f64, cada: u64, max_bloques: usize) -> Ritmo {
    Ritmo {
        por_segundo,
        bloque_cada: Duration::from_secs(cada),
        max_bloques,
    }
}

impl Escala {
    /// Para CI: comprueba que todo funciona; los números no sirven como medida.
    pub fn corta() -> Self {
        Self {
            semilla: 1,
            pagos: (80, ritmo(20.0, 3, 10)),
            spam: (60, ritmo(30.0, 2, 6)),
            firmas: (2, ritmo(2.0, 3, 6)),
            inundacion: (3, 4),
            llena: (1, 170, 40),
        }
    }

    /// Para el informe.
    pub fn larga() -> Self {
        Self {
            semilla: 1,
            pagos: (3_600, ritmo(30.0, 15, 16)),
            spam: (1_200, ritmo(60.0, 10, 12)),
            firmas: (24, ritmo(2.0, 6, 10)),
            inundacion: (20, 5),
            llena: (5, 900, 200),
        }
    }
}

/// Filas del informe, en Markdown. Comprueba en cada escenario lo que tiene que cumplirse.
pub async fn correr(m: &Motor, e: Escala) -> String {
    let es_quantic = matches!(m, Motor::Quantic(_));
    let mut out = format!(
        "| Escenario | Tx enviadas | Aceptadas | Tx/s aceptadas | Tx/s confirmadas | Bloques | \
         Bloque mayor (B) | Mempool máx. | Propagación tx p50 / p95 | Propagación bloque media / \
         máx. | CPU (4 nodos) | Memoria máx. |\n|{}\n",
        "---|".repeat(12)
    );
    let mut detalle = String::new();

    // 1. Carga sostenida.
    let (red, mut f) = m.red("pagos", 300).await;
    let plan = plan_pagos(e.semilla, e.pagos.0, (30, 90));
    let mut mon = f.fondear(&red, monedas_de(&plan)).await;
    let txs = f.preparar(&red.nodos[0], &plan, &mut mon).await;
    let r = aplicar(&red, &f.cuenta.direccion(), &txs, e.pagos.1).await;
    converge(&red).await;
    assert_eq!(r.aceptadas, txs.len(), "{:?}", r.rechazos);
    assert_eq!(r.confirmadas(), txs.len() as u64, "{:?}", r.bloques);
    fila(&mut out, &mut detalle, "Carga sostenida", &r);
    drop(red);

    // 2. Spam con la tarifa mínima de este momento; después, un pago corriente.
    let (red, mut f) = m.red("spam", 300).await;
    let mut mon = f.fondear(&red, e.spam.0 + 1).await;
    let n0 = &red.nodos[0];
    let min = f.cuenta.tasa_minima(n0).await;
    let spam = f
        .preparar(n0, &plan_fijo(e.spam.0, 1, 2, min), &mut mon)
        .await;
    let r = aplicar(&red, &f.cuenta.direccion(), &spam, e.spam.1).await;
    let mut quedan = 0;
    for n in &red.nodos {
        let i = n.rpc("getmempoolinfo", vec![]).await;
        quedan = quedan.max(i["size"].as_u64().unwrap());
    }
    fila(&mut out, &mut detalle, "Spam con tarifa mínima", &r);
    let pago = f.preparar(n0, &plan_fijo(1, 1, 2, 90), &mut mon).await;
    n0.rpc("sendrawtransaction", vec![json!(pago[0].hex)]).await;
    n0.minar(1, &f.cuenta.direccion()).await;
    let b = n0
        .rpc("getblock", vec![json!(n0.punta().await), json!(1)])
        .await;
    assert!(
        b["tx"].as_array().unwrap().contains(&json!(pago[0].txid)),
        "el spam dejó afuera un pago corriente"
    );
    converge(&red).await;
    detalle += &format!(
        "- Con {quedan} tx de spam todavía en alguna mempool, un pago a 90 por vB entró en el bloque \
         siguiente.\n"
    );
    drop(red);

    // 3. Muchas firmas por tx (50 entradas: cerca del máximo estándar de Quantic).
    let (red, mut f) = m.red("firmas", 300).await;
    let invalidas = e.inundacion.0 * e.inundacion.1;
    let mut mon = f.fondear(&red, e.firmas.0 * 50 + invalidas).await;
    let n0 = &red.nodos[0];
    let txs = f
        .preparar(n0, &plan_fijo(e.firmas.0, 50, 1, 30), &mut mon)
        .await;
    let r = aplicar(&red, &f.cuenta.direccion(), &txs, e.firmas.1).await;
    converge(&red).await;
    assert_eq!(r.confirmadas(), txs.len() as u64, "{:?}", r.rechazos);
    fila(&mut out, &mut detalle, "50 firmas por tx", &r);

    // 4. Un par que manda tx con la firma alterada.
    if es_quantic {
        let validas = f
            .preparar(n0, &plan_fijo(invalidas, 1, 2, 30), &mut mon)
            .await;
        let i = inundar(n0, &validas, e.inundacion.0).await;
        assert_eq!(i.cortadas, i.conexiones, "no cortó al atacante: {i:?}");
        assert_eq!(n0.rpc("getrawmempool", vec![]).await, json!([]));
        // El atacante ve el corte antes de que el nodo lo quite de su cuenta (#109).
        for n in &red.nodos {
            espera_conexiones(n, 2, Duration::from_secs(5)).await;
        }
        // La tx buena sigue entrando: la alterada no la bloquea.
        n0.rpc("sendrawtransaction", vec![json!(validas[0].hex)])
            .await;
        detalle += &format!(
            "- **Inundación de tx inválidas:** {} conexiones, {} tx inválidas enviadas, {} cortes. De \
             la primera tx inválida al corte: p50 {:.0} ms, máx. {:.0} ms. CPU del nodo atacado: \
             {:.2} s en {:.1} s. Ninguna entró en la mempool y los demás pares siguieron \
             conectados.\n",
            i.conexiones,
            i.enviadas,
            i.cortadas,
            percentil(&i.hasta_el_corte, 50) * 1e3,
            percentil(&i.hasta_el_corte, 100) * 1e3,
            i.cpu,
            i.duracion
        );
    }
    drop(red);

    // 5. Mempool llena.
    let (tope, baratas, caras) = e.llena;
    let (red, mut f) = m.red("llena", tope).await;
    let mut mon = f.fondear(&red, baratas + 1 + caras).await;
    let n0 = &red.nodos[0];
    let b = f
        .preparar(n0, &plan_fijo(baratas + 1, 1, 2, 20), &mut mon)
        .await;
    let c = f.preparar(n0, &plan_fijo(caras, 1, 2, 60), &mut mon).await;
    let l = llenar_mempool(&red, &f.cuenta.direccion(), tope, &b, &c).await;
    assert!(l.ocupada <= l.tope, "{l:?}");
    assert!(l.baratas_dentro < l.baratas, "no se llenó: {l:?}");
    assert_eq!(l.caras_dentro, l.caras, "desalojó una cara: {l:?}");
    assert_ne!(l.rechazo, "aceptada", "{l:?}");
    assert_eq!(l.bloque.1, l.caras, "una cara quedó fuera del bloque");
    detalle += &format!(
        "- **Mempool llena** (tope {} B): ocupada {} B. De {} baratas (20 por vB) quedaron {}; de {} \
         caras (60 por vB), {}. Una barata más: «{}». En el bloque siguiente entraron las {} caras \
         entre {} tx.\n",
        l.tope,
        l.ocupada,
        l.baratas,
        l.baratas_dentro,
        l.caras,
        l.caras_dentro,
        l.rechazo,
        l.bloque.1,
        l.bloque.0
    );
    format!("{out}\n{detalle}")
}

fn fila(tabla: &mut String, detalle: &mut String, nombre: &str, m: &Medicion) {
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    eprintln!("{nombre}: {} bloques en {:.0} s", m.bloques.len(), m.total);
    let props: Vec<f64> = m.bloques.iter().map(|b| ms(b.propagacion)).collect();
    let media = props.iter().sum::<f64>() / props.len() as f64;
    let armar: f64 = m.bloques.iter().map(|b| ms(b.armar)).sum::<f64>() / props.len() as f64;
    *tabla += &format!(
        "| {nombre} | {} | {} | {:.1} | {:.1} | {} | {} | {} tx, {:.2} MB | {} | \
         {media:.0} ms / {:.0} ms | {:.1} s en {:.0} s | {} MB |\n",
        m.enviadas,
        m.aceptadas,
        m.aceptadas as f64 / m.envio,
        m.confirmadas() as f64 / m.total,
        m.bloques.len(),
        m.bloque_mayor(),
        m.mempool_txs,
        m.mempool_bytes as f64 / 1e6,
        if m.propagacion.is_empty() {
            "—".into()
        } else {
            format!("{:.1} s / {:.1} s", m.percentil(50), m.percentil(95))
        },
        props.iter().copied().fold(0.0, f64::max),
        m.cpu,
        m.total,
        m.memoria
    );
    let series: Vec<String> = m
        .bloques
        .iter()
        .map(|b| {
            format!(
                "{} tx/{:.2} MB/base {}",
                b.txs,
                b.bytes as f64 / 1e6,
                b.base
            )
        })
        .collect();
    *detalle += &format!(
        "- **{nombre}:** vistas en las 4 mempool antes de minarse: {} de {}. Armar y conectar un \
         bloque: {armar:.0} ms de media. Rechazos: {:?}. Bloques: {}.\n",
        m.propagacion.len(),
        m.aceptadas,
        m.rechazos,
        series.join(", ")
    );
}

/// Espera a que los 4 nodos tengan la misma punta.
pub async fn converge(red: &Red) {
    esperar("la misma punta en los 4", async || {
        let p = red.nodos[0].punta().await;
        for n in &red.nodos[1..] {
            if n.punta().await != p {
                return false;
            }
        }
        true
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_misma_semilla_da_el_mismo_plan() {
        let a = plan_pagos(7, 500, (10, 60));
        assert_eq!(a, plan_pagos(7, 500, (10, 60)));
        assert_ne!(a, plan_pagos(8, 500, (10, 60)));
        assert!(a.iter().all(|p| (1..=3).contains(&p.entradas)
            && p.salidas == 2
            && (10..=60).contains(&p.tasa)));
        // Valores de referencia de SplitMix64 con semilla 1234567 (los publica
        // Rosetta Code, «Pseudo-random numbers/Splitmix64»).
        let mut z = Azar(1_234_567);
        assert_eq!(z.siguiente(), 6_457_827_717_110_365_317);
        assert_eq!(z.siguiente(), 3_203_168_211_198_807_973);
    }

    #[test]
    fn montos_de_bitcoin() {
        assert_eq!(btc(5_000_000_001), "50.00000001");
        assert_eq!(btc(294), "0.00000294");
    }
}
