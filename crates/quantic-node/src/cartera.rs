//! RPC de solo lectura para la cartera de `quantic-cli`, sin índices: el nodo no guarda nada de
//! la cartera ni conoce sus llaves, solo recibe compromisos (direcciones) y responde.
//!
//! * `scanutxos [compromisos]`: monedas sin gastar de esos compromisos (recorre el UTXO) y las
//!   salidas sin confirmar que les pagan en la mempool.
//! * `scanhistory [compromisos]`: transacciones que les pagan o gastan sus monedas (recorre los
//!   bloques de la cadena activa desde el génesis, y la mempool). En un nodo podado falla si
//!   falta algún bloque.
//!
//! Sin índices, los dos cuestan en proporción al UTXO o a la cadena: sirven para una cartera de
//! referencia, no para un servicio con miles de usuarios. Con `addrindex = true` leen solo los
//! registros de esos compromisos y responden lo mismo.
use std::collections::{HashMap, HashSet};

use quantic_chainstate::Chain;
use quantic_crypto::ids;
use quantic_mempool::Mempool;
use quantic_primitives::{Hash48, OutPoint};
use serde_json::{Value, json};

/// Compromisos por llamada.
pub const MAX_COMMITMENTS: usize = 1_000;

/// Lee la lista de compromisos (hex de 48 bytes).
pub fn parse_commitments(v: Option<&Value>) -> Result<HashSet<Hash48>, String> {
    let list = v
        .and_then(Value::as_array)
        .ok_or("falta la lista de compromisos (hex de 48 bytes)")?;
    if list.is_empty() || list.len() > MAX_COMMITMENTS {
        return Err(format!("entre 1 y {MAX_COMMITMENTS} compromisos"));
    }
    list.iter()
        .map(|x| {
            x.as_str()
                .and_then(|s| hex::decode(s).ok())
                .and_then(|b| Hash48::from_slice(&b))
                .ok_or_else(|| "compromiso inválido: hex de 48 bytes".to_string())
        })
        .collect()
}

/// Salidas que gastan las tx de la mempool.
fn mempool_spends(mp: &Mempool) -> HashSet<OutPoint> {
    mp.entries()
        .flat_map(|e| e.tx.inputs.iter().map(|i| i.prevout))
        .collect()
}

/// `scanutxos`.
pub fn scan_utxos(chain: &Chain, mp: &Mempool, cs: &HashSet<Hash48>) -> Result<Value, String> {
    let tip = chain.tip().map_or(0, |t| t.height);
    let next = tip + 1;
    let maturity = chain.params().coinbase_maturity;
    let spent = mempool_spends(mp);
    let mut coins = chain
        .state()
        .coins_with_commitments(cs)
        .map_err(|e| e.to_string())?;
    coins.sort_by_key(|(op, c)| (c.height, op.txid, op.vout));
    let confirmed: Vec<Value> = coins
        .iter()
        .map(|(op, c)| {
            json!({
                "txid": op.txid.to_string(),
                "vout": op.vout,
                "value": c.out.value.0,
                "commitment": c.out.commitment.to_string(),
                "height": c.height,
                "confirmations": next.saturating_sub(c.height),
                "coinbase": c.coinbase,
                "mature": !c.coinbase || next >= c.height.saturating_add(maturity),
                "spent_in_mempool": spent.contains(op),
            })
        })
        .collect();
    let mut unconfirmed = Vec::new();
    for (tx, _) in mp.snapshot() {
        let txid = ids::txid(&tx);
        for (i, o) in tx.outputs.iter().enumerate() {
            let vout = u32::try_from(i).unwrap_or(u32::MAX);
            if o.value.0 > 0 && cs.contains(&o.commitment) {
                unconfirmed.push(json!({
                    "txid": txid.to_string(),
                    "vout": vout,
                    "value": o.value.0,
                    "commitment": o.commitment.to_string(),
                    "spent_in_mempool": spent.contains(&OutPoint { txid, vout }),
                }));
            }
        }
    }
    Ok(json!({
        "height": tip,
        "coinbase_maturity": maturity,
        "confirmed": confirmed,
        "unconfirmed": unconfirmed,
    }))
}

/// `scanhistory`.
pub fn scan_history(chain: &Chain, mp: &Mempool, cs: &HashSet<Hash48>) -> Result<Value, String> {
    let tip = chain.tip().map_or(0, |t| t.height);
    // Monedas propias vistas hasta ahora (para reconocer los gastos) y compromisos usados.
    let mut ours: HashMap<OutPoint, u64> = HashMap::new();
    let mut used: HashSet<Hash48> = HashSet::new();
    let mut rows = Vec::new();
    fn visit(
        cs: &HashSet<Hash48>,
        ours: &mut HashMap<OutPoint, u64>,
        used: &mut HashSet<Hash48>,
        tx: &quantic_primitives::Transaction,
        coinbase: bool,
    ) -> Option<Value> {
        let txid = ids::txid(tx);
        let mut sent = 0u64;
        if !coinbase {
            for i in &tx.inputs {
                if let Some(v) = ours.remove(&i.prevout) {
                    sent = sent.saturating_add(v);
                }
            }
        }
        let mut received = 0u64;
        for (i, o) in tx.outputs.iter().enumerate() {
            if o.value.0 > 0 && cs.contains(&o.commitment) {
                received = received.saturating_add(o.value.0);
                used.insert(o.commitment);
                let vout = u32::try_from(i).unwrap_or(u32::MAX);
                ours.insert(OutPoint { txid, vout }, o.value.0);
            }
        }
        (sent > 0 || received > 0).then(|| {
            json!({
                "txid": txid.to_string(),
                "coinbase": coinbase,
                "received": received,
                "sent": sent,
            })
        })
    }
    // Con addrindex, solo el génesis se recorre (no está en el índice: no se aplica al UTXO).
    let last = if chain.state().indices().addr { 0 } else { tip };
    for h in 0..=last {
        let id = chain
            .hash_at(h)
            .ok_or_else(|| format!("sin bloque en la altura {h}"))?;
        let b = chain
            .block(&id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("bloque {h} podado o sin datos: el historial necesita todos"))?;
        for (n, tx) in b.txs.iter().enumerate() {
            if let Some(mut r) = visit(cs, &mut ours, &mut used, tx, n == 0) {
                r["height"] = json!(h);
                r["blockhash"] = json!(id.to_string());
                r["confirmations"] = json!(tip + 1 - h);
                rows.push(r);
            }
        }
    }
    if last < tip {
        indexed_history(chain, cs, tip, &mut rows, &mut ours, &mut used)?;
    }
    for (tx, _) in mp.snapshot() {
        if let Some(mut r) = visit(cs, &mut ours, &mut used, &tx, false) {
            r["height"] = Value::Null;
            r["confirmations"] = json!(0);
            rows.push(r);
        }
    }
    let mut used: Vec<String> = used.iter().map(ToString::to_string).collect();
    used.sort();
    Ok(json!({ "height": tip, "transactions": rows, "used": used }))
}

/// Parte confirmada de `scanhistory` (alturas ≥ 1) desde `addrindex`: las mismas filas, en el
/// mismo orden, que recorriendo los bloques, y deja en `ours` las monedas sin gastar.
fn indexed_history(
    chain: &Chain,
    cs: &HashSet<Hash48>,
    tip: u64,
    rows: &mut Vec<Value>,
    ours: &mut HashMap<OutPoint, u64>,
    used: &mut HashSet<Hash48>,
) -> Result<(), String> {
    // (altura, posición) → (txid, recibido, enviado).
    let mut txs: std::collections::BTreeMap<(u64, u32), (Hash48, u64, u64)> =
        std::collections::BTreeMap::new();
    for c in cs {
        let events = chain.state().addr_events(c).map_err(|e| e.to_string())?;
        for e in &events {
            let t = txs.entry((e.height, e.position)).or_insert((e.txid, 0, 0));
            match e.what {
                Ok(_) => {
                    t.1 = t.1.saturating_add(e.value);
                    used.insert(*c);
                }
                Err(_) => t.2 = t.2.saturating_add(e.value),
            }
        }
        for o in quantic_chainstate::indices::outputs_from_events(&events) {
            if o.spent_by.is_none() {
                ours.insert(o.outpoint, o.value);
            }
        }
    }
    for ((h, pos), (txid, received, sent)) in txs {
        let id = chain
            .hash_at(h)
            .ok_or_else(|| format!("sin bloque en la altura {h}"))?;
        rows.push(json!({
            "txid": txid.to_string(),
            "coinbase": pos == 0,
            "received": received,
            "sent": sent,
            "height": h,
            "blockhash": id.to_string(),
            "confirmations": tip + 1 - h,
        }));
    }
    Ok(())
}
