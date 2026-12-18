//! RPC de los índices opcionales (`docs/rpc.md`): `getaddressutxos`, `getaddresstxids`,
//! `getaddressbalance` y `getindexinfo`. Solo leen: no tocan el consenso ni la mempool. Las
//! direcciones van como texto (`qt1…`, `tqt1…`, `rqt1…`) y tienen que ser de la red del nodo.
use std::collections::BTreeSet;

use quantic_chainstate::{Chain, indices::outputs_from_events};
use quantic_primitives::Hash48;
use serde_json::{Value, json};

use crate::cartera::MAX_COMMITMENTS;

/// Error para un método que necesita `addrindex` apagado.
pub const SIN_ADDRINDEX: &str =
    "addrindex está apagado: póngalo en la configuración (addrindex = true) y reinicie el nodo";

/// Lee una lista de 1 a [`MAX_COMMITMENTS`] direcciones de la red de `chain`.
pub fn parse_addresses(chain: &Chain, v: Option<&Value>) -> Result<Vec<(String, Hash48)>, String> {
    let list = v
        .and_then(Value::as_array)
        .ok_or("falta la lista de direcciones")?;
    if list.is_empty() || list.len() > MAX_COMMITMENTS {
        return Err(format!("entre 1 y {MAX_COMMITMENTS} direcciones"));
    }
    let hrp = chain.params().hrp;
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for x in list {
        let s = x.as_str().ok_or("cada dirección va como texto")?;
        let c = quantic_wallet::address::decode(hrp, s).ok_or_else(|| {
            format!(
                "dirección inválida para {}: {s}",
                chain.params().network.name()
            )
        })?;
        if seen.insert(c) {
            out.push((s.to_string(), c));
        }
    }
    Ok(out)
}

fn need_addr(chain: &Chain) -> Result<(), String> {
    if chain.state().indices().addr {
        Ok(())
    } else {
        Err(SIN_ADDRINDEX.into())
    }
}

/// `getaddressutxos [direcciones]`: monedas confirmadas sin gastar, en orden de la cadena.
pub fn get_address_utxos(chain: &Chain, v: Option<&Value>) -> Result<Value, String> {
    need_addr(chain)?;
    let addrs = parse_addresses(chain, v)?;
    let next = chain.height() + 1;
    let maturity = chain.params().coinbase_maturity;
    let mut rows = Vec::new();
    for (a, c) in &addrs {
        let ev = chain.state().addr_events(c).map_err(|e| e.to_string())?;
        for o in outputs_from_events(&ev) {
            if o.spent_by.is_some() {
                continue;
            }
            rows.push((
                (o.height, o.position, o.outpoint.vout),
                json!({
                    "address": a,
                    "txid": o.outpoint.txid.to_string(),
                    "vout": o.outpoint.vout,
                    "value": o.value,
                    "height": o.height,
                    "confirmations": next.saturating_sub(o.height),
                    "coinbase": o.coinbase,
                    "mature": !o.coinbase || next >= o.height.saturating_add(maturity),
                }),
            ));
        }
    }
    rows.sort_by_key(|(k, _)| *k);
    Ok(Value::Array(rows.into_iter().map(|(_, v)| v).collect()))
}

/// `getaddresstxids [direcciones] [desde] [hasta]`: txid confirmados que pagan a esas
/// direcciones o gastan sus monedas, sin repetir, en orden de la cadena. `desde` y `hasta` son
/// alturas inclusivas.
pub fn get_address_txids(chain: &Chain, params: &[Value]) -> Result<Value, String> {
    need_addr(chain)?;
    let addrs = parse_addresses(chain, params.first())?;
    let height = |i: usize, default: u64| -> Result<u64, String> {
        match params.get(i) {
            None | Some(Value::Null) => Ok(default),
            Some(v) => v
                .as_u64()
                .ok_or_else(|| format!("el parámetro {} es una altura", i + 1)),
        }
    };
    let from = height(1, 0)?;
    let to = height(2, u64::MAX)?;
    if from > to {
        return Err("«desde» es mayor que «hasta»".into());
    }
    let mut txs: BTreeSet<(u64, u32, Hash48)> = BTreeSet::new();
    for (_, c) in &addrs {
        for e in chain.state().addr_events(c).map_err(|e| e.to_string())? {
            if (from..=to).contains(&e.height) {
                txs.insert((e.height, e.position, e.txid));
            }
        }
    }
    Ok(Value::Array(
        txs.into_iter()
            .map(|(_, _, t)| json!(t.to_string()))
            .collect(),
    ))
}

/// `getaddressbalance [direcciones]`: saldo confirmado (sin gastar), parte inmadura de ese
/// saldo y total recibido, en quanta.
pub fn get_address_balance(chain: &Chain, v: Option<&Value>) -> Result<Value, String> {
    need_addr(chain)?;
    let addrs = parse_addresses(chain, v)?;
    let next = chain.height() + 1;
    let maturity = chain.params().coinbase_maturity;
    let (mut balance, mut immature, mut received) = (0u64, 0u64, 0u64);
    for (_, c) in &addrs {
        let ev = chain.state().addr_events(c).map_err(|e| e.to_string())?;
        for o in outputs_from_events(&ev) {
            received = received.saturating_add(o.value);
            if o.spent_by.is_none() {
                balance = balance.saturating_add(o.value);
                if o.coinbase && next < o.height.saturating_add(maturity) {
                    immature = immature.saturating_add(o.value);
                }
            }
        }
    }
    Ok(json!({
        "balance": balance,
        "immature": immature,
        "received": received,
        "height": chain.height(),
    }))
}

/// `getindexinfo`: los índices encendidos y hasta dónde llegan (siempre a la punta: se
/// escriben en el mismo lote que cada bloque).
pub fn get_index_info(chain: &Chain) -> Value {
    let i = chain.state().indices();
    let h = chain.height();
    let mut m = serde_json::Map::new();
    if i.tx {
        m.insert(
            "txindex".into(),
            json!({ "synced": true, "best_block_height": h }),
        );
    }
    if i.addr {
        m.insert(
            "addrindex".into(),
            json!({ "synced": true, "best_block_height": h }),
        );
    }
    Value::Object(m)
}
