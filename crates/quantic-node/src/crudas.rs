//! Transacciones sin firmar (`docs/rpc.md`): `validateaddress`, `decoderawtransaction`,
//! `createrawtransaction`, `createqpsbt` y `decodeqpsbt`. El nodo no tiene llaves: arma la tx
//! y el QPSBT (`QTC-PSBT-v1`, ver [`quantic_wallet::qpsbt`]) para que se firmen fuera, con
//! `quantic-cli firmar`. Nada de esto toca el consenso ni la mempool.
use std::collections::HashSet;

use quantic_chainstate::Chain;
use quantic_consensus::validation::UtxoView;
use quantic_crypto::ids;
use quantic_mempool::Mempool;
use quantic_primitives::{
    Amount, Decodable, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_wallet::qpsbt::{Qpsbt, QpsbtInput};
use serde_json::{Value, json};

/// Tope de entradas de `createrawtransaction`/`createqpsbt`.
pub const MAX_ENTRADAS: usize = 1_000;
/// Tope de salidas.
pub const MAX_SALIDAS: usize = 1_000;

/// Transacción en JSON (valores en quanta; ids y testigos en hex). Con extensiones (versión
/// ≥ 2) agrega `extensions`: `kind` y `data` en hex de cada una (QIP-0002, QIP-0003).
pub fn tx_json(tx: &Transaction) -> Value {
    let mut v = tx_json_base(tx);
    if !tx.extensions.is_empty() {
        v["extensions"] = tx
            .extensions
            .iter()
            .map(|e| json!({ "kind": e.kind, "data": hex::encode(&e.data) }))
            .collect();
    }
    v
}

fn tx_json_base(tx: &Transaction) -> Value {
    json!({
        "txid": ids::txid(tx).to_string(),
        "wtxid": ids::wtxid(tx).to_string(),
        "version": tx.version,
        "size": tx.to_bytes().len(),
        "vsize": tx.vsize(),
        "locktime": tx.lock_time,
        "vin": tx.inputs.iter().map(|i| {
            if i.prevout.is_null() {
                json!({ "coinbase": true, "sequence": i.sequence })
            } else {
                json!({
                    "txid": i.prevout.txid.to_string(),
                    "vout": i.prevout.vout,
                    "sequence": i.sequence,
                    "witness": i.witness.0.iter().map(hex::encode).collect::<Vec<_>>(),
                })
            }
        }).collect::<Vec<_>>(),
        "vout": tx.outputs.iter().enumerate().map(|(n, o)| {
            let mut v = json!({
                "n": n,
                "value": o.value.0,
                "commitment": o.commitment.to_string(),
            });
            if let Some(r) = o.reveal {
                v["reveal"] = json!(r.to_string());
            }
            v
        }).collect::<Vec<_>>(),
    })
}

/// `validateaddress dirección`: si es válida **en esta red**, su compromiso. Una dirección de
/// otra red (otro prefijo) se marca inválida y lo dice.
pub fn validate_address(chain: &Chain, params: &[Value]) -> Result<Value, String> {
    let s = params
        .first()
        .and_then(Value::as_str)
        .ok_or("falta la dirección")?;
    let p = chain.params();
    if let Some(c) = quantic_wallet::address::decode(p.hrp, s) {
        return Ok(json!({
            "isvalid": true,
            "address": s,
            "commitment": c.to_string(),
            "network": p.network.name(),
        }));
    }
    let otra = ["qt", "tqt", "rqt"]
        .into_iter()
        .find(|h| *h != p.hrp && quantic_wallet::address::decode(h, s).is_some());
    let error = match otra {
        Some(h) => format!(
            "es una dirección de otra red (prefijo {h}1); este nodo es de {}",
            p.network.name()
        ),
        None => "no es una dirección Bech32m válida de Quantic".to_string(),
    };
    Ok(json!({ "isvalid": false, "address": s, "error": error }))
}

/// `decoderawtransaction hex`: la tx en JSON (lectura estricta: sin bytes de más).
pub fn decode_raw_transaction(params: &[Value]) -> Result<Value, String> {
    let h = params
        .first()
        .and_then(Value::as_str)
        .ok_or("falta la tx en hex")?;
    let b = hex::decode(h.trim()).map_err(|e| format!("hex inválido: {e}"))?;
    let tx = Transaction::from_bytes(&b).map_err(|e| format!("tx mal formada: {e}"))?;
    Ok(tx_json(&tx))
}

/// Lee `[{"txid", "vout", "sequence"?}, …]` `{"dirección": quanta, …}` o
/// `[{"dirección": quanta}, …]` `[locktime]` y arma la tx sin firmar (versión 1).
pub fn build_raw(chain: &Chain, params: &[Value]) -> Result<Transaction, String> {
    let ins = params
        .first()
        .and_then(Value::as_array)
        .ok_or("falta la lista de entradas [{\"txid\", \"vout\"}]")?;
    if ins.is_empty() || ins.len() > MAX_ENTRADAS {
        return Err(format!("entre 1 y {MAX_ENTRADAS} entradas"));
    }
    let mut vistos = HashSet::new();
    let mut inputs = Vec::new();
    for (n, i) in ins.iter().enumerate() {
        let txid = i
            .get("txid")
            .and_then(Value::as_str)
            .and_then(|s| hex::decode(s).ok())
            .and_then(|b| Hash48::from_slice(&b))
            .ok_or_else(|| format!("entrada {n}: falta txid (96 hex)"))?;
        let vout = i
            .get("vout")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| format!("entrada {n}: falta vout"))?;
        let sequence = match i.get("sequence") {
            None | Some(Value::Null) => u32::MAX,
            Some(v) => v
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| format!("entrada {n}: sequence inválido"))?,
        };
        let prevout = OutPoint { txid, vout };
        if !vistos.insert(prevout) {
            return Err(format!("entrada {n} repetida"));
        }
        inputs.push(TxIn {
            prevout,
            sequence,
            witness: Witness::default(),
        });
    }
    let outputs = parse_outputs(chain, params.get(1))?;
    let lock_time = match params.get(2) {
        None | Some(Value::Null) => 0,
        Some(v) => v
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or("locktime inválido")?,
    };
    Ok(Transaction {
        version: 1,
        inputs,
        outputs,
        lock_time,
        extensions: Vec::new(),
    })
}

/// Salidas `[{"dirección": quanta}, …]` (en ese orden) o `{"dirección": quanta, …}` (en orden
/// alfabético): montos enteros mayores que 0, direcciones de la red de `chain`, hasta
/// [`MAX_SALIDAS`].
pub fn parse_outputs(chain: &Chain, v: Option<&Value>) -> Result<Vec<TxOut>, String> {
    let pares: Vec<(&String, &Value)> = match v {
        Some(Value::Object(m)) => m.iter().collect(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| match x.as_object() {
                Some(m) if m.len() == 1 => m.iter().next().ok_or(()),
                _ => Err(()),
            })
            .collect::<Result<_, _>>()
            .map_err(|()| "cada salida es {\"dirección\": quanta}".to_string())?,
        _ => return Err("faltan las salidas {\"dirección\": quanta}".into()),
    };
    if pares.is_empty() || pares.len() > MAX_SALIDAS {
        return Err(format!("entre 1 y {MAX_SALIDAS} salidas"));
    }
    let hrp = chain.params().hrp;
    let mut outputs = Vec::new();
    for (dir, v) in pares {
        let c = quantic_wallet::address::decode(hrp, dir).ok_or_else(|| {
            format!(
                "dirección inválida para {}: {dir}",
                chain.params().network.name()
            )
        })?;
        let q = v
            .as_u64()
            .filter(|q| *q > 0)
            .ok_or_else(|| format!("{dir}: el monto va en quanta, entero y mayor que 0"))?;
        outputs.push(TxOut::pay(Amount(q), c));
    }
    Ok(outputs)
}

/// La tx que creó `op` y su salida: del conjunto UTXO (leyendo el bloque de esa altura en la
/// cadena activa) o de la mempool. Error si la salida ya se gastó en la cadena, no existe o
/// su bloque se podó.
pub fn prev_of(chain: &Chain, mp: &Mempool, op: &OutPoint) -> Result<(Transaction, TxOut), String> {
    if let Some(coin) = chain.state().coin(op) {
        let id = chain
            .hash_at(coin.height)
            .ok_or("la cadena activa no tiene esa altura")?;
        let b = chain
            .block(&id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| {
                format!(
                    "el bloque {id} (altura {}) que creó la moneda ya no está (¿poda?): sin la tx \
                     anterior no se arma el QPSBT",
                    coin.height
                )
            })?;
        let tx = b
            .txs
            .into_iter()
            .find(|t| ids::txid(t) == op.txid)
            .ok_or("la tx no está en su bloque")?;
        return Ok((tx, coin.out));
    }
    if let Some(e) = mp.get(&op.txid) {
        let out = usize::try_from(op.vout)
            .ok()
            .and_then(|v| e.tx.outputs.get(v))
            .ok_or("la tx de la mempool no tiene esa salida")?
            .clone();
        return Ok((e.tx.clone(), out));
    }
    Err(format!(
        "{}:{} no existe o ya se gastó (ni en el conjunto UTXO ni en la mempool)",
        op.txid, op.vout
    ))
}

/// `createqpsbt` con los parámetros de `createrawtransaction`: la tx más, por entrada, el
/// valor, el compromiso y la tx anterior completa (sin testigos). Las salidas tienen que sumar
/// como mucho lo que las entradas; lo que sobra es la tarifa.
pub fn create_qpsbt(chain: &Chain, mp: &Mempool, params: &[Value]) -> Result<Qpsbt, String> {
    let tx = build_raw(chain, params)?;
    let mut inputs = Vec::new();
    for i in &tx.inputs {
        let (mut prev_tx, out) = prev_of(chain, mp, &i.prevout)?;
        if out.is_commit() {
            return Err(format!(
                "{}:{} es una salida de compromiso (valor 0): no se gasta así",
                i.prevout.txid, i.prevout.vout
            ));
        }
        for x in &mut prev_tx.inputs {
            x.witness = Witness::default();
        }
        inputs.push(QpsbtInput {
            value: out.value.0,
            commitment: out.commitment,
            prev_tx,
            leaf: None,
            path: None,
        });
    }
    let q = Qpsbt {
        magic: chain.params().magic,
        tx,
        inputs,
    };
    q.check().map_err(|e| e.to_string())?;
    Ok(q)
}

/// `decodeqpsbt hex`: qué gasta, a quién paga, la tarifa y el tamaño previsto ya firmado.
pub fn decode_qpsbt(chain: &Chain, params: &[Value]) -> Result<Value, String> {
    let h = params
        .first()
        .and_then(Value::as_str)
        .ok_or("falta el QPSBT en hex")?;
    let p = chain.params();
    let q = Qpsbt::from_hex(h, p.magic).map_err(|e| e.to_string())?;
    let dir = |c: &Hash48| quantic_wallet::address::encode(p.hrp, c).unwrap_or_default();
    let vsize = q.vsize_estimada();
    let fee = q.fee().unwrap_or(0);
    Ok(json!({
        "tx": tx_json(&q.tx),
        "inputs": q.inputs.iter().zip(&q.tx.inputs).map(|(d, i)| {
            let mut v = json!({
                "txid": i.prevout.txid.to_string(),
                "vout": i.prevout.vout,
                "value": d.value,
                "address": dir(&d.commitment),
                "commitment": d.commitment.to_string(),
            });
            if let Some((a, c, n)) = d.path {
                v["path"] = json!({ "account": a, "change": c, "index": n });
            }
            if let Some((leaf, proof)) = &d.leaf {
                v["leaf"] = json!(hex::encode(leaf));
                v["proof"] = json!(proof.iter().map(ToString::to_string).collect::<Vec<_>>());
            }
            v
        }).collect::<Vec<_>>(),
        "outputs": q.tx.outputs.iter().map(|o| json!({
            "address": dir(&o.commitment),
            "value": o.value.0,
        })).collect::<Vec<_>>(),
        "total_in": q.total_in(),
        "total_out": q.total_out(),
        "fee": fee,
        "size_estimated": q.size_estimada(),
        "vsize_estimated": vsize,
        "feerate_estimated": fee / (vsize as u64).max(1),
    }))
}
