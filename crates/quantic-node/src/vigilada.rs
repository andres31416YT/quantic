//! Cartera vigilada del nodo (solo vigilancia): `importaddresses`, `getnewaddress`,
//! `getwalletinfo`, `getbalance`, `listunspent`, `getreceivedbyaddress`,
//! `listreceivedbyaddress`, `gettransaction`, `listtransactions` y `listsinceblock`
//! (`docs/rpc.md`).
//!
//! **El nodo nunca tiene llaves:** solo compromisos, etiquetas y rutas (de `quantic-cli address
//! --listar N --exportar archivo`). Para gastar, `createqpsbt` y `quantic-cli firmar` fuera.
//!
//! Los movimientos confirmados salen de la columna `wallet` de la cadena, que se escribe y se
//! deshace con cada bloque (`quantic_chainstate::vigilada`); lo de la mempool se mira en cada
//! consulta. Montos en quanta.
use std::collections::{BTreeMap, HashMap, HashSet};

use quantic_chainstate::Chain;
use quantic_crypto::ids;
use quantic_mempool::Mempool;
use quantic_primitives::{Block, Hash48, OutPoint, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Tope de direcciones por `importaddresses`.
pub const MAX_IMPORT: usize = 100_000;
/// Tope del archivo de `importaddresses`.
pub const MAX_ARCHIVO: u64 = 64 * 1024 * 1024;
/// Marca del archivo que escribe `quantic-cli address --exportar`.
pub const MARCA_ARCHIVO: &str = "quantic_direcciones";

/// Ruta en la cartera: (cuenta, rama 0/1, índice).
pub type Ruta = (u32, u32, u32);

/// Datos de una dirección vigilada (en la columna `wallet`, en JSON).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    /// Etiqueta.
    #[serde(default)]
    pub label: String,
    /// Ruta en la cartera: (cuenta, rama 0/1, índice), si se sabe.
    #[serde(default)]
    pub path: Option<(u32, u32, u32)>,
    /// Ya la entregó `getnewaddress`.
    #[serde(default)]
    pub given: bool,
    /// Orden de importación.
    #[serde(default)]
    pub n: u64,
}

impl Meta {
    fn de_recepcion(&self) -> bool {
        self.path.is_none_or(|(_, rama, _)| rama == 0)
    }
}

fn leer_meta(chain: &Chain) -> Result<HashMap<Hash48, Meta>, String> {
    chain
        .state()
        .wallet_meta()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(c, v)| {
            serde_json::from_slice(&v)
                .map(|m| (c, m))
                .map_err(|_| "datos de la cartera vigilada ilegibles".to_string())
        })
        .collect()
}

fn texto(chain: &Chain, c: &Hash48) -> String {
    quantic_wallet::address::encode(chain.params().hrp, c).unwrap_or_default()
}

/// Una salida que paga a la cartera.
#[derive(Clone, Debug)]
struct Salida {
    c: Hash48,
    value: u64,
    /// `None` = en la mempool.
    height: Option<u64>,
    coinbase: bool,
    gastada_en_cadena: bool,
    gastada_en_mempool: bool,
}

/// Lo que una tx hace con la cartera.
#[derive(Clone, Debug, Default)]
struct TxCartera {
    /// (altura, posición); `None` = en la mempool.
    lugar: Option<(u64, u32)>,
    coinbase: bool,
    /// (vout, compromiso, valor).
    recibe: Vec<(u32, Hash48, u64)>,
    /// (salida gastada, compromiso, valor).
    gasta: Vec<(OutPoint, Hash48, u64)>,
}

/// Vista de la cartera en un momento: confirmado y mempool.
struct Vista<'a> {
    chain: &'a Chain,
    meta: HashMap<Hash48, Meta>,
    tip: u64,
    salidas: BTreeMap<OutPoint, Salida>,
    txs: HashMap<Hash48, TxCartera>,
    /// Confirmadas en orden de la cadena y después las de la mempool (por txid).
    orden: Vec<Hash48>,
    mempool: HashMap<Hash48, Transaction>,
    bloques: std::cell::RefCell<HashMap<u64, Option<Block>>>,
}

impl<'a> Vista<'a> {
    fn new(chain: &'a Chain, mp: &Mempool) -> Result<Self, String> {
        let meta = leer_meta(chain)?;
        let mut salidas = BTreeMap::new();
        let mut txs: HashMap<Hash48, TxCartera> = HashMap::new();
        let mut gastos = Vec::new();
        for c in meta.keys() {
            for e in chain.state().wallet_events(c).map_err(|e| e.to_string())? {
                let t = txs.entry(e.txid).or_default();
                t.lugar = Some((e.height, e.position));
                match (e.what, e.prevout) {
                    (Ok(vout), _) => {
                        t.coinbase |= e.coinbase;
                        t.recibe.push((vout, *c, e.value));
                        salidas.insert(
                            OutPoint { txid: e.txid, vout },
                            Salida {
                                c: *c,
                                value: e.value,
                                height: Some(e.height),
                                coinbase: e.coinbase,
                                gastada_en_cadena: false,
                                gastada_en_mempool: false,
                            },
                        );
                    }
                    (Err(_), Some(op)) => {
                        t.gasta.push((op, *c, e.value));
                        gastos.push(op);
                    }
                    (Err(_), None) => {}
                }
            }
        }
        for op in gastos {
            if let Some(s) = salidas.get_mut(&op) {
                s.gastada_en_cadena = true;
            }
        }
        let mut orden: Vec<(Option<(u64, u32)>, Hash48)> =
            txs.iter().map(|(id, t)| (t.lugar, *id)).collect();
        orden.sort();
        let mut orden: Vec<Hash48> = orden.into_iter().map(|(_, id)| id).collect();
        // Mempool: primero las salidas a la cartera (una tx puede gastar la de otra).
        let mut mempool = HashMap::new();
        let mut mem: Vec<(&Hash48, &Transaction)> = Vec::new();
        let ent: Vec<(Hash48, Transaction)> = mp
            .entries()
            .map(|e| (ids::txid(&e.tx), e.tx.clone()))
            .collect();
        for (id, tx) in &ent {
            mem.push((id, tx));
        }
        mem.sort_by_key(|(id, _)| **id);
        for (id, tx) in &mem {
            for (vout, o) in tx.outputs.iter().enumerate() {
                if o.value.0 > 0 && meta.contains_key(&o.commitment) {
                    let vout = u32::try_from(vout).unwrap_or(u32::MAX);
                    txs.entry(**id)
                        .or_default()
                        .recibe
                        .push((vout, o.commitment, o.value.0));
                    salidas.insert(
                        OutPoint { txid: **id, vout },
                        Salida {
                            c: o.commitment,
                            value: o.value.0,
                            height: None,
                            coinbase: false,
                            gastada_en_cadena: false,
                            gastada_en_mempool: false,
                        },
                    );
                }
            }
        }
        for (id, tx) in &mem {
            for i in &tx.inputs {
                if let Some(s) = salidas.get_mut(&i.prevout) {
                    s.gastada_en_mempool = true;
                    let (c, v) = (s.c, s.value);
                    txs.entry(**id).or_default().gasta.push((i.prevout, c, v));
                }
            }
            if txs.contains_key(*id) {
                orden.push(**id);
                mempool.insert(**id, (*tx).clone());
            }
        }
        Ok(Self {
            chain,
            meta,
            tip: chain.height(),
            salidas,
            txs,
            orden,
            mempool,
            bloques: Default::default(),
        })
    }

    fn conf(&self, h: Option<u64>) -> u64 {
        h.map_or(0, |h| self.tip.saturating_sub(h) + 1)
    }

    fn madura(&self, s: &Salida) -> bool {
        !s.coinbase
            || s.height.is_some_and(|h| {
                self.tip + 1 >= h.saturating_add(self.chain.params().coinbase_maturity)
            })
    }

    fn etiqueta(&self, c: &Hash48) -> String {
        self.meta
            .get(c)
            .map(|m| m.label.clone())
            .unwrap_or_default()
    }

    /// La tx completa (de su bloque o de la mempool), si se tiene.
    fn tx(&self, id: &Hash48) -> Option<Transaction> {
        if let Some(t) = self.mempool.get(id) {
            return Some(t.clone());
        }
        let (h, pos) = self.txs.get(id)?.lugar?;
        let mut cache = self.bloques.borrow_mut();
        let b = cache.entry(h).or_insert_with(|| {
            let bid = self.chain.hash_at(h)?;
            self.chain.block(&bid).ok().flatten()
        });
        b.as_ref()?.txs.get(usize::try_from(pos).ok()?).cloned()
    }

    fn bloque_de(&self, h: Option<u64>) -> Value {
        h.and_then(|h| self.chain.hash_at(h))
            .map_or(Value::Null, |id| json!(id.to_string()))
    }

    /// Filas al estilo de Bitcoin Core: una por salida recibida (`receive`, `generate` o
    /// `immature`) y, si la tx gasta de la cartera, una `send` por salida que no es de la
    /// cartera (negativa, con la tarifa si todas las entradas son de la cartera).
    fn filas(&self, id: &Hash48) -> Vec<Value> {
        let Some(t) = self.txs.get(id) else {
            return Vec::new();
        };
        let h = t.lugar.map(|(h, _)| h);
        let base = json!({
            "txid": id.to_string(),
            "confirmations": self.conf(h),
            "blockhash": self.bloque_de(h),
            "blockheight": h,
            "blockindex": t.lugar.map(|(_, p)| p),
        });
        let mut out = Vec::new();
        for (vout, c, v) in &t.recibe {
            let cat = if t.coinbase {
                let s = self.salidas.get(&OutPoint {
                    txid: *id,
                    vout: *vout,
                });
                if s.is_some_and(|s| self.madura(s)) {
                    "generate"
                } else {
                    "immature"
                }
            } else {
                "receive"
            };
            let mut f = base.clone();
            f["category"] = json!(cat);
            f["address"] = json!(texto(self.chain, c));
            f["label"] = json!(self.etiqueta(c));
            f["amount"] = json!(*v as i64);
            f["vout"] = json!(vout);
            out.push(f);
        }
        if !t.gasta.is_empty() {
            let gastado: u64 = t.gasta.iter().map(|(_, _, v)| v).sum();
            match self.tx(id) {
                Some(tx) => {
                    let todas_propias = tx.inputs.len() == t.gasta.len();
                    let sale: u64 = tx.outputs.iter().map(|o| o.value.0).sum();
                    let fee = todas_propias.then(|| gastado.saturating_sub(sale));
                    for (vout, o) in tx.outputs.iter().enumerate() {
                        if o.value.0 == 0 || self.meta.contains_key(&o.commitment) {
                            continue;
                        }
                        let mut f = base.clone();
                        f["category"] = json!("send");
                        f["address"] = json!(texto(self.chain, &o.commitment));
                        f["amount"] = json!(-(o.value.0 as i64));
                        f["vout"] = json!(vout);
                        if let Some(fee) = fee {
                            f["fee"] = json!(-(fee as i64));
                        }
                        out.push(f);
                    }
                }
                None => {
                    // Bloque podado: solo el neto.
                    let recibido: u64 = t.recibe.iter().map(|(_, _, v)| v).sum();
                    let mut f = base.clone();
                    f["category"] = json!("send");
                    f["amount"] = json!(-(gastado.saturating_sub(recibido) as i64));
                    out.push(f);
                }
            }
        }
        out
    }
}

/// Parámetro entero opcional (`None` o `null` = `def`).
fn entero(params: &[Value], i: usize, def: u64, nombre: &str) -> Result<u64, String> {
    match params.get(i) {
        None | Some(Value::Null) => Ok(def),
        Some(v) => v.as_u64().ok_or_else(|| format!("{nombre}: un entero ≥ 0")),
    }
}

fn booleano(params: &[Value], i: usize, def: bool) -> Result<bool, String> {
    match params.get(i) {
        None | Some(Value::Null) => Ok(def),
        Some(Value::Bool(b)) => Ok(*b),
        Some(v) => match v.as_u64() {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(format!("el parámetro {} es true/false", i + 1)),
        },
    }
}

/// Lee las direcciones a importar: una lista (de textos u objetos `{"address", "change",
/// "index", "account"}`), el objeto que escribe `address --exportar`, o la ruta absoluta de
/// ese archivo en la máquina del nodo. Los errores no repiten el contenido del archivo.
fn direcciones_a_importar(
    chain: &Chain,
    v: Option<&Value>,
) -> Result<Vec<(Hash48, Option<Ruta>)>, String> {
    let leido;
    let v = match v {
        Some(Value::String(ruta)) => {
            let p = std::path::Path::new(ruta);
            if !p.is_absolute() {
                return Err("la ruta del archivo tiene que ser absoluta".into());
            }
            let md = std::fs::metadata(p).map_err(|_| "no se pudo leer el archivo".to_string())?;
            if !md.is_file() || md.len() > MAX_ARCHIVO {
                return Err(format!(
                    "no es un archivo normal de hasta {MAX_ARCHIVO} bytes"
                ));
            }
            let s =
                std::fs::read_to_string(p).map_err(|_| "no se pudo leer el archivo".to_string())?;
            leido = serde_json::from_str::<Value>(&s).map_err(|_| {
                "el archivo no es un JSON de quantic-cli address --exportar".to_string()
            })?;
            &leido
        }
        Some(v) => v,
        None => return Err("faltan las direcciones (lista, objeto o ruta de archivo)".into()),
    };
    let red = chain.params().network.name();
    let (lista, cuenta) = match v {
        Value::Array(a) => (a, None),
        Value::Object(o) if o.contains_key(MARCA_ARCHIVO) => {
            if o.get("network").and_then(Value::as_str) != Some(red) {
                return Err(format!("el archivo es de otra red (este nodo es de {red})"));
            }
            let cuenta = o
                .get("account")
                .and_then(Value::as_u64)
                .and_then(|a| u32::try_from(a).ok());
            (
                o.get("addresses")
                    .and_then(Value::as_array)
                    .ok_or("al archivo le falta la lista addresses")?,
                cuenta,
            )
        }
        _ => {
            return Err(
                "se espera una lista de direcciones o un archivo de address --exportar".into(),
            );
        }
    };
    if lista.is_empty() || lista.len() > MAX_IMPORT {
        return Err(format!("entre 1 y {MAX_IMPORT} direcciones"));
    }
    let hrp = chain.params().hrp;
    let mut out = Vec::new();
    for (n, x) in lista.iter().enumerate() {
        let (s, path) = match x {
            Value::String(s) => (s.as_str(), None),
            Value::Object(o) => {
                let s = o
                    .get("address")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("elemento {n}: falta address"))?;
                let num = |k: &str| {
                    o.get(k)
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok())
                };
                let path = match (num("index"), num("change")) {
                    (Some(i), Some(ch)) if ch <= 1 => {
                        Some((num("account").or(cuenta).unwrap_or(0), ch, i))
                    }
                    (None, None) => None,
                    _ => return Err(format!("elemento {n}: ruta incompleta o rama inválida")),
                };
                (s, path)
            }
            _ => return Err(format!("elemento {n}: no es una dirección")),
        };
        let c = quantic_wallet::address::decode(hrp, s)
            .ok_or_else(|| format!("elemento {n}: dirección inválida para {red}"))?;
        out.push((c, path));
    }
    Ok(out)
}

/// `importaddresses direcciones [etiqueta] [reescanear=true]`. Las ya vigiladas no cambian.
pub fn import_addresses(chain: &mut Chain, params: &[Value]) -> Result<Value, String> {
    let lista = direcciones_a_importar(chain, params.first())?;
    let label = match params.get(1) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) if s.len() <= 256 => s.clone(),
        _ => return Err("la etiqueta es un texto de hasta 256 bytes".into()),
    };
    let rescan = booleano(params, 2, true)?;
    let ya = leer_meta(chain)?;
    let base = ya.values().map(|m| m.n + 1).max().unwrap_or(0);
    let items: Vec<(Hash48, Vec<u8>)> = lista
        .iter()
        .enumerate()
        .map(|(i, (c, path))| {
            let m = Meta {
                label: label.clone(),
                path: *path,
                given: false,
                n: base + i as u64,
            };
            (*c, serde_json::to_vec(&m).unwrap_or_default())
        })
        .collect();
    let total = items.len();
    let nuevas = chain
        .watch_import(items, rescan.then_some(0))
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "imported": nuevas,
        "already_watched": total - nuevas,
        "rescanned": rescan,
        "watched": chain.state().watched().len(),
    }))
}

/// Direcciones de recepción: (total, libres). Libre = no entregada y sin movimientos.
fn libres(
    chain: &Chain,
    meta: &HashMap<Hash48, Meta>,
) -> Result<(Vec<(u64, Hash48)>, usize), String> {
    let mut total = 0;
    let mut v = Vec::new();
    for (c, m) in meta {
        if !m.de_recepcion() {
            continue;
        }
        total += 1;
        if !m.given
            && chain
                .state()
                .wallet_events(c)
                .map_err(|e| e.to_string())?
                .is_empty()
        {
            v.push((m.n, *c));
        }
    }
    v.sort();
    Ok((v, total))
}

fn aviso_pocas(libres: usize, total: usize) -> Option<String> {
    (total > 0 && libres * 10 < total).then(|| {
        format!(
            "quedan {libres} de {total} direcciones de recepción libres (menos del 10 %): \
             exporte más con quantic-cli address --listar N --exportar archivo e impórtelas"
        )
    })
}

/// `getnewaddress [etiqueta]`: la próxima dirección de recepción importada que no se entregó
/// ni recibió nada. Error si no queda ninguna; aviso en el registro con menos del 10 %.
pub fn get_new_address(chain: &Chain, params: &[Value]) -> Result<Value, String> {
    let meta = leer_meta(chain)?;
    let (libres_v, total) = libres(chain, &meta)?;
    let Some((_, c)) = libres_v.first().copied() else {
        return Err(
            "no quedan direcciones libres: exporte más con quantic-cli address --listar N \
             --exportar archivo e impórtelas con importaddresses"
                .into(),
        );
    };
    let mut m = meta.get(&c).cloned().unwrap_or_default();
    m.given = true;
    if let Some(Value::String(l)) = params.first() {
        if l.len() > 256 {
            return Err("la etiqueta es un texto de hasta 256 bytes".into());
        }
        m.label = l.clone();
    }
    chain
        .state()
        .set_wallet_meta(&c, serde_json::to_vec(&m).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if let Some(a) = aviso_pocas(libres_v.len() - 1, total) {
        tracing::warn!("{a}");
    }
    Ok(json!(texto(chain, &c)))
}

/// `getwalletinfo`.
pub fn get_wallet_info(chain: &Chain) -> Result<Value, String> {
    let meta = leer_meta(chain)?;
    let (libres_v, total) = libres(chain, &meta)?;
    let mut v = json!({
        "watch_only": true,
        "addresses": meta.len(),
        "receive_addresses": total,
        "receive_free": libres_v.len(),
        "given": meta.values().filter(|m| m.given).count(),
        "private_keys": false,
    });
    if let Some(a) = aviso_pocas(libres_v.len(), total) {
        v["warning"] = json!(a);
    }
    Ok(v)
}

/// `getbalance [minconf=1]`: salidas sin gastar (ni en la cadena ni en la mempool), maduras,
/// con al menos `minconf` confirmaciones (0 = también las de la mempool).
pub fn get_balance(chain: &Chain, mp: &Mempool, params: &[Value]) -> Result<Value, String> {
    let minconf = entero(params, 0, 1, "minconf")?;
    let v = Vista::new(chain, mp)?;
    let total: u64 = v
        .salidas
        .values()
        .filter(|s| !s.gastada_en_cadena && !s.gastada_en_mempool && v.madura(s))
        .filter(|s| v.conf(s.height) >= minconf)
        .map(|s| s.value)
        .sum();
    Ok(json!(total))
}

/// `listunspent [minconf=1] [maxconf=9999999]`.
pub fn list_unspent(chain: &Chain, mp: &Mempool, params: &[Value]) -> Result<Value, String> {
    let minconf = entero(params, 0, 1, "minconf")?;
    let maxconf = entero(params, 1, 9_999_999, "maxconf")?;
    let v = Vista::new(chain, mp)?;
    let mut out = Vec::new();
    for (op, s) in &v.salidas {
        let conf = v.conf(s.height);
        if s.gastada_en_cadena || s.gastada_en_mempool || conf < minconf || conf > maxconf {
            continue;
        }
        let mut x = json!({
            "txid": op.txid.to_string(),
            "vout": op.vout,
            "address": texto(chain, &s.c),
            "label": v.etiqueta(&s.c),
            "amount": s.value,
            "confirmations": conf,
            "coinbase": s.coinbase,
            "spendable": v.madura(s),
        });
        if let Some((a, ch, i)) = v.meta.get(&s.c).and_then(|m| m.path) {
            x["path"] = json!({ "account": a, "change": ch, "index": i });
        }
        out.push((s.height.unwrap_or(u64::MAX), x));
    }
    out.sort_by_key(|(h, _)| *h);
    Ok(Value::Array(out.into_iter().map(|(_, x)| x).collect()))
}

fn recibido(v: &Vista<'_>, c: &Hash48, minconf: u64) -> (u64, Option<u64>, Vec<String>) {
    let mut total = 0;
    let mut conf_min: Option<u64> = None;
    let mut txids = Vec::new();
    for (op, s) in &v.salidas {
        if s.c != *c || !v.madura(s) {
            continue;
        }
        let conf = v.conf(s.height);
        if conf < minconf {
            continue;
        }
        total += s.value;
        conf_min = Some(conf_min.map_or(conf, |m| m.min(conf)));
        let t = op.txid.to_string();
        if !txids.contains(&t) {
            txids.push(t);
        }
    }
    (total, conf_min, txids)
}

/// `getreceivedbyaddress dirección [minconf=1]`: lo recibido (sin coinbase inmaduras).
pub fn get_received_by_address(
    chain: &Chain,
    mp: &Mempool,
    params: &[Value],
) -> Result<Value, String> {
    let s = params
        .first()
        .and_then(Value::as_str)
        .ok_or("falta la dirección")?;
    let c = quantic_wallet::address::decode(chain.params().hrp, s)
        .ok_or("dirección inválida para esta red")?;
    let minconf = entero(params, 1, 1, "minconf")?;
    let v = Vista::new(chain, mp)?;
    if !v.meta.contains_key(&c) {
        return Err("la dirección no está en la cartera vigilada (importaddresses)".into());
    }
    Ok(json!(recibido(&v, &c, minconf).0))
}

/// `listreceivedbyaddress [minconf=1] [incluir_vacias=false]`.
pub fn list_received_by_address(
    chain: &Chain,
    mp: &Mempool,
    params: &[Value],
) -> Result<Value, String> {
    let minconf = entero(params, 0, 1, "minconf")?;
    let vacias = booleano(params, 1, false)?;
    let v = Vista::new(chain, mp)?;
    let mut cs: Vec<(&Hash48, &Meta)> = v.meta.iter().collect();
    cs.sort_by_key(|(_, m)| m.n);
    let mut out = Vec::new();
    for (c, m) in cs {
        let (amount, conf, txids) = recibido(&v, c, minconf);
        if txids.is_empty() && !vacias {
            continue;
        }
        out.push(json!({
            "address": texto(chain, c),
            "label": m.label,
            "amount": amount,
            "confirmations": conf.unwrap_or(0),
            "txids": txids,
        }));
    }
    Ok(Value::Array(out))
}

/// `gettransaction txid`: una tx de la cartera (confirmada o en la mempool).
pub fn get_transaction(chain: &Chain, mp: &Mempool, params: &[Value]) -> Result<Value, String> {
    let id = params
        .first()
        .and_then(Value::as_str)
        .and_then(|s| hex::decode(s).ok())
        .and_then(|b| Hash48::from_slice(&b))
        .ok_or("falta el txid (96 hex)")?;
    let v = Vista::new(chain, mp)?;
    let t = v
        .txs
        .get(&id)
        .ok_or("no es una tx de la cartera vigilada")?;
    let recibido: u64 = t.recibe.iter().map(|(_, _, x)| x).sum();
    let gastado: u64 = t.gasta.iter().map(|(_, _, x)| x).sum();
    let filas = v.filas(&id);
    let h = t.lugar.map(|(h, _)| h);
    let mut r = json!({
        "txid": id.to_string(),
        "amount": recibido as i64 - gastado as i64,
        "confirmations": v.conf(h),
        "blockhash": v.bloque_de(h),
        "blockheight": h,
        "blockindex": t.lugar.map(|(_, p)| p),
        "in_mempool": t.lugar.is_none(),
        "details": filas,
    });
    if let Some(fee) = filas.iter().find_map(|f| f.get("fee").cloned()) {
        // Como Bitcoin Core: `amount` sin la tarifa, que va aparte (negativa).
        r["amount"] = json!(recibido as i64 - gastado as i64 - fee.as_i64().unwrap_or(0));
        r["fee"] = fee;
    }
    if let Some(tx) = v.tx(&id) {
        r["hex"] = json!(hex::encode(quantic_primitives::Encodable::to_bytes(&tx)));
    }
    Ok(r)
}

/// `listtransactions [etiqueta="*"] [cantidad=10] [salto=0]`: las filas más recientes (las de
/// la mempool al final), de la más vieja a la más nueva, como Bitcoin Core.
pub fn list_transactions(chain: &Chain, mp: &Mempool, params: &[Value]) -> Result<Value, String> {
    let label = match params.first() {
        None | Some(Value::Null) => "*".to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => return Err("la etiqueta es un texto (\"*\" = todas)".into()),
    };
    let count = usize::try_from(entero(params, 1, 10, "cantidad")?).unwrap_or(usize::MAX);
    let skip = usize::try_from(entero(params, 2, 0, "salto")?).unwrap_or(usize::MAX);
    if count > 10_000 {
        return Err("cantidad: hasta 10000".into());
    }
    let v = Vista::new(chain, mp)?;
    let mut out = Vec::new();
    let mut saltadas = 0;
    // De la más nueva a la más vieja, leyendo solo los bloques necesarios.
    'fuera: for id in v.orden.iter().rev() {
        for f in v.filas(id).into_iter().rev() {
            if label != "*" && f["label"].as_str() != Some(label.as_str()) {
                continue;
            }
            if saltadas < skip {
                saltadas += 1;
                continue;
            }
            if out.len() >= count {
                break 'fuera;
            }
            out.push(f);
        }
    }
    out.reverse();
    Ok(Value::Array(out))
}

/// `listsinceblock [id de bloque] [confirmaciones_objetivo=1]`: las filas de las tx en bloques
/// después de ese (en la cadena activa) y en la mempool; en `removed`, las de bloques de una
/// rama abandonada entre ese bloque y la cadena activa (reorganización); `lastblock` para la
/// próxima llamada y `safemode`.
pub fn list_since_block(chain: &Chain, mp: &Mempool, params: &[Value]) -> Result<Value, String> {
    let target = entero(params, 1, 1, "confirmaciones_objetivo")?;
    if target == 0 {
        return Err("confirmaciones_objetivo: al menos 1".into());
    }
    let v = Vista::new(chain, mp)?;
    let mut removidas_bloques = Vec::new();
    let desde = match params.first() {
        None | Some(Value::Null) => 0,
        Some(Value::String(s)) if s.is_empty() => 0,
        Some(Value::String(s)) => {
            let id = hex::decode(s)
                .ok()
                .and_then(|b| Hash48::from_slice(&b))
                .ok_or("id de bloque inválido")?;
            let mut cur = chain.entry(&id).ok_or("bloque desconocido")?;
            // Hasta la cadena activa: lo que queda en el camino es una rama abandonada.
            while chain.hash_at(cur.height) != Some(cur.id) {
                removidas_bloques.push((cur.id, cur.height));
                cur = chain
                    .entry(&cur.header.prev_block)
                    .ok_or("rama sin conexión con la cadena activa")?;
            }
            cur.height
        }
        Some(_) => return Err("el id de bloque va en hex".into()),
    };
    let mut transactions = Vec::new();
    for id in &v.orden {
        let h = v.txs.get(id).and_then(|t| t.lugar).map(|(h, _)| h);
        if h.is_none_or(|h| h > desde) {
            transactions.extend(v.filas(id));
        }
    }
    // Rama abandonada: tx que pagan a la cartera o gastan una salida suya.
    let mut removed = Vec::new();
    let mut propias: HashSet<OutPoint> = v.salidas.keys().copied().collect();
    removidas_bloques.reverse();
    for (bid, h) in removidas_bloques {
        let Ok(Some(b)) = chain.block(&bid) else {
            continue;
        };
        for (pos, tx) in b.txs.iter().enumerate() {
            let txid = ids::txid(tx);
            let mut filas = Vec::new();
            for (vout, o) in tx.outputs.iter().enumerate() {
                if o.value.0 > 0 && v.meta.contains_key(&o.commitment) {
                    let vout = u32::try_from(vout).unwrap_or(u32::MAX);
                    propias.insert(OutPoint { txid, vout });
                    filas.push(json!({
                        "category": if pos == 0 { "orphan" } else { "receive" },
                        "address": texto(chain, &o.commitment),
                        "label": v.etiqueta(&o.commitment),
                        "amount": o.value.0,
                        "vout": vout,
                    }));
                }
            }
            if pos > 0 && tx.inputs.iter().any(|i| propias.contains(&i.prevout)) {
                filas.push(json!({ "category": "send" }));
            }
            for mut f in filas {
                f["txid"] = json!(txid.to_string());
                f["blockhash"] = json!(bid.to_string());
                f["blockheight"] = json!(h);
                f["confirmations"] = json!(0);
                removed.push(f);
            }
        }
    }
    let last = v.tip.saturating_add(1).saturating_sub(target);
    Ok(json!({
        "transactions": transactions,
        "removed": removed,
        "lastblock": chain.hash_at(last).map(|h| h.to_string()),
        "safemode": chain.safe_mode().is_some(),
    }))
}

/// Tx de la mempool que tocan la cartera (pagan a una dirección vigilada o gastan una salida
/// vigilada): para `txnotify`.
pub fn toca_la_cartera(chain: &Chain, mp: &Mempool, tx: &Transaction) -> bool {
    use quantic_consensus::validation::UtxoView;
    let w = chain.state().watched();
    if w.is_empty() {
        return false;
    }
    tx.outputs.iter().any(|o| w.contains(&o.commitment))
        || tx.inputs.iter().any(|i| {
            chain
                .state()
                .coin(&i.prevout)
                .map(|c| c.out.commitment)
                .or_else(|| {
                    mp.get(&i.prevout.txid).and_then(|e| {
                        usize::try_from(i.prevout.vout)
                            .ok()
                            .and_then(|v| e.tx.outputs.get(v))
                            .map(|o| o.commitment)
                    })
                })
                .is_some_and(|c| w.contains(&c))
        })
}

/// Un cambio menor que esto (quanta) no se crea: va a la tarifa (como en `quantic-cli enviar`).
pub const CAMBIO_MINIMO: u64 = 1_000;

/// Tasa mínima de ahora: base del próximo bloque + propina mínima de la mempool.
pub fn tasa_minima(chain: &Chain, mp: &Mempool) -> u64 {
    chain
        .next_block_base_fee()
        .unwrap_or(quantic_consensus::fees::MIN_BASE_FEE)
        .saturating_add(mp.min_tip_rate())
}

/// `walletcreatefundedqpsbt salidas [opciones]`: arma un QPSBT que paga `salidas` con monedas de
/// la cartera vigilada, listo para `quantic-cli firmar`. Opciones (objeto):
/// - `feerate`: quanta/vB (base + propina); por defecto la de `estimatefee 6` o la mínima;
///   nunca menos que la mínima;
/// - `minconf` (1): confirmaciones de las monedas;
/// - `change_address`: dirección vigilada para el cambio; por defecto, la primera libre de la
///   rama de cambio (que queda marcada como entregada);
/// - `consolidar` (false): además de lo necesario, suma las monedas más chicas que todavía
///   pagan su propio costo, sin pasar el tope de tamaño.
///
/// Elige de la moneda más grande a la más chica (las menos entradas posibles: cada una pesa
/// unos 1 900 vB). Error si haría falta pasar el tope de 100 000 vB de la política.
pub fn wallet_create_funded_qpsbt(
    chain: &Chain,
    mp: &Mempool,
    params: &[Value],
) -> Result<Value, String> {
    use quantic_primitives::{Amount, TxIn, TxOut, Witness};
    use quantic_wallet::qpsbt::{Qpsbt, QpsbtInput};
    let salidas = crate::crudas::parse_outputs(chain, params.first())?;
    let op = match params.get(1) {
        None | Some(Value::Null) => serde_json::Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err("las opciones van en un objeto".into()),
    };
    for k in op.keys() {
        if !["feerate", "minconf", "change_address", "consolidar"].contains(&k.as_str()) {
            return Err(format!("opción desconocida: {k}"));
        }
    }
    let minima = tasa_minima(chain, mp);
    let tasa = match op.get("feerate") {
        None | Some(Value::Null) => {
            let base = chain
                .next_block_base_fee()
                .unwrap_or(quantic_consensus::fees::MIN_BASE_FEE);
            mp.estimator()
                .estimate(6)
                .map_or(minima, |t| base.saturating_add(t))
                .max(minima)
        }
        Some(v) => {
            let t = v.as_u64().ok_or("feerate: quanta por vbyte, entero")?;
            if t < minima {
                return Err(format!(
                    "feerate {t} es menor que la mínima de ahora ({minima} quanta/vB: base del \
                     próximo bloque + propina mínima)"
                ));
            }
            t
        }
    };
    let minconf = op
        .get("minconf")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1);
    let consolidar = op
        .get("consolidar")
        .map(|v| v.as_bool().ok_or("consolidar: true o false"))
        .transpose()?
        .unwrap_or(false);
    let v = Vista::new(chain, mp)?;
    let hrp = chain.params().hrp;
    // Cambio.
    let (cambio_c, marcar) = match op.get("change_address") {
        Some(Value::String(s)) => {
            let c = quantic_wallet::address::decode(hrp, s)
                .ok_or("change_address: dirección inválida para esta red")?;
            if !v.meta.contains_key(&c) {
                return Err("change_address no está en la cartera vigilada".into());
            }
            (c, false)
        }
        Some(_) => return Err("change_address: una dirección".into()),
        None => {
            let mut libres: Vec<(u64, Hash48)> = v
                .meta
                .iter()
                .filter(|(c, m)| {
                    m.path.is_some_and(|(_, rama, _)| rama == 1)
                        && !m.given
                        && !v.salidas.values().any(|s| s.c == **c)
                        && !v.txs.values().any(|t| t.gasta.iter().any(|g| g.1 == **c))
                })
                .map(|(c, m)| (m.n, *c))
                .collect();
            libres.sort();
            let c = libres.first().map(|x| x.1).ok_or(
                "sin dirección de cambio libre: exporte la rama de cambio con quantic-cli address \
                 --listar N --rama-cambio --exportar archivo e impórtela, o use change_address",
            )?;
            (c, true)
        }
    };
    // Monedas gastables, de la más grande a la más chica.
    let mut monedas: Vec<(OutPoint, &Salida)> = v
        .salidas
        .iter()
        .filter(|(_, s)| {
            !s.gastada_en_cadena
                && !s.gastada_en_mempool
                && v.madura(s)
                && s.height.is_some()
                && v.conf(s.height) >= minconf
        })
        .map(|(o, s)| (*o, s))
        .collect();
    monedas.sort_by(|a, b| b.1.value.cmp(&a.1.value).then(a.0.cmp(&b.0)));
    let pagar: u64 = salidas
        .iter()
        .try_fold(0u64, |a, o| a.checked_add(o.value.0))
        .ok_or("montos fuera de rango")?;
    let tope = quantic_mempool::MAX_STANDARD_VSIZE as usize;
    // vsize con `n` entradas de la hoja A, con o sin cambio.
    let vsize = |n: usize, con_cambio: bool| -> usize {
        let mut outs = salidas.clone();
        if con_cambio {
            outs.push(TxOut::pay(Amount(1), cambio_c));
        }
        let tx = Transaction {
            version: 1,
            inputs: monedas
                .iter()
                .take(n)
                .map(|(o, _)| TxIn {
                    prevout: *o,
                    sequence: u32::MAX,
                    witness: Witness::default(),
                })
                .collect(),
            outputs: outs,
            lock_time: 0,
            extensions: Vec::new(),
        };
        Qpsbt {
            magic: chain.params().magic,
            tx,
            inputs: Vec::new(),
        }
        .vsize_firmada(&vec![quantic_wallet::qpsbt::HOJA_A_BYTES; n])
    };
    let mut n = 0;
    let mut total = 0u64;
    let elegidas = loop {
        if n > 0 {
            let fee = (vsize(n, true) as u64).saturating_mul(tasa);
            if total >= pagar.saturating_add(fee) {
                break n;
            }
            let fee_sin = (vsize(n, false) as u64).saturating_mul(tasa);
            if total >= pagar.saturating_add(fee_sin) {
                break n;
            }
        }
        let Some((_, s)) = monedas.get(n) else {
            return Err(format!(
                "saldo gastable insuficiente: {total} quanta en {n} monedas no pagan {pagar} más \
                 la tarifa"
            ));
        };
        total += s.value;
        n += 1;
        if vsize(n, true) > tope {
            return Err(format!(
                "harían falta más de {} entradas y la tx pasaría de {tope} vB: consolide antes \
                 (consolidar) o pague en varias tx",
                n - 1
            ));
        }
    };
    // Consolidar: las más chicas que pagan su propio peso, sin pasar el tope.
    let mut extra: Vec<OutPoint> = Vec::new();
    if consolidar {
        let por_entrada = (vsize(elegidas + 1, true) - vsize(elegidas, true)) as u64;
        let mut k = elegidas;
        for (o, s) in monedas[elegidas..].iter().rev() {
            if s.value <= por_entrada.saturating_mul(tasa) || vsize(k + 1, true) > tope {
                continue;
            }
            extra.push(*o);
            total += s.value;
            k += 1;
        }
    }
    let mut entradas: Vec<OutPoint> = monedas.iter().take(elegidas).map(|(o, _)| *o).collect();
    entradas.extend(extra);
    // La tx final y su tarifa.
    let armar = |con_cambio: bool, cambio: u64| -> Transaction {
        let mut outs = salidas.clone();
        if con_cambio {
            outs.push(TxOut::pay(Amount(cambio), cambio_c));
        }
        Transaction {
            version: 1,
            inputs: entradas
                .iter()
                .map(|o| TxIn {
                    prevout: *o,
                    sequence: u32::MAX,
                    witness: Witness::default(),
                })
                .collect(),
            outputs: outs,
            lock_time: 0,
            extensions: Vec::new(),
        }
    };
    let mut inputs = Vec::new();
    for o in &entradas {
        let (mut prev_tx, out) = crate::crudas::prev_of(chain, mp, o)?;
        for x in &mut prev_tx.inputs {
            x.witness = Witness::default();
        }
        inputs.push(QpsbtInput {
            value: out.value.0,
            commitment: out.commitment,
            prev_tx,
            leaf: None,
            path: v.meta.get(&out.commitment).and_then(|m| m.path),
        });
    }
    let lens = vec![quantic_wallet::qpsbt::HOJA_A_BYTES; entradas.len()];
    let mut q = Qpsbt {
        magic: chain.params().magic,
        tx: armar(true, 1),
        inputs,
    };
    let fee_con = (q.vsize_firmada(&lens) as u64).saturating_mul(tasa);
    let cambio = total
        .checked_sub(pagar)
        .and_then(|x| x.checked_sub(fee_con));
    let changepos: i64 = match cambio.filter(|c| *c >= CAMBIO_MINIMO) {
        Some(c) => {
            q.tx = armar(true, c);
            salidas.len() as i64
        }
        None => {
            q.tx = armar(false, 0);
            -1
        }
    };
    q.check().map_err(|e| e.to_string())?;
    let vs = q.vsize_estimada();
    if vs > tope {
        return Err(format!("la tx mediría {vs} vB, más que el tope de {tope}"));
    }
    if marcar && changepos >= 0 {
        let mut m = v.meta.get(&cambio_c).cloned().unwrap_or_default();
        m.given = true;
        chain
            .state()
            .set_wallet_meta(
                &cambio_c,
                serde_json::to_vec(&m).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
    }
    let fee = q.fee().unwrap_or(0);
    Ok(json!({
        "qpsbt": q.to_hex(),
        "fee": fee,
        "feerate": fee / (vs as u64).max(1),
        "vsize_estimated": vs,
        "size_estimated": q.size_estimada(),
        "inputs": entradas.len(),
        "changepos": changepos,
        "change_address": (changepos >= 0).then(|| texto(chain, &cambio_c)),
    }))
}
