//! Índices opcionales para exchanges y exploradores, apagados por defecto:
//!
//! * `txindex`: txid → (bloque, altura, posición). `getrawtransaction` encuentra cualquier tx
//!   confirmada sin que le den el id del bloque.
//! * `addrindex`: compromiso → salidas que le pagan y gastos de esas salidas. Reemplaza el
//!   barrido completo del UTXO y de la cadena de `scanutxos` y `scanhistory`.
//!
//! Se escriben en el **mismo lote atómico** que el UTXO al aplicar y al deshacer cada bloque
//! ([`crate::ChainState::apply_block`], [`crate::ChainState::undo_block`]): nunca quedan
//! desfasados de la cadena, tampoco en una reorganización ni tras un corte de luz. Se
//! reconstruyen desde los bloques y sus datos de deshacer, por eso no conviven con la poda.
//!
//! No tocan el consenso: solo leen bloques ya validados.
use std::collections::HashMap;

use quantic_crypto::ids;
use quantic_primitives::{Block, Hash48, OutPoint, TxOut};
use quantic_storage::{Column, Op};

/// Índices activos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Indices {
    /// `txindex`.
    pub tx: bool,
    /// `addrindex`.
    pub addr: bool,
}

impl Indices {
    /// ¿Alguno activo?
    pub fn any(self) -> bool {
        self.tx || self.addr
    }
}

/// Marca en `Meta` de un índice completo y al día (se borra al apagarlo: al volver a
/// encenderlo se reconstruye).
pub(crate) const META_TXINDEX: &[u8] = b"idx:tx";
/// Ídem para `addrindex`.
pub(crate) const META_ADDRINDEX: &[u8] = b"idx:addr";

/// Dónde está una tx confirmada.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxLocation {
    /// Bloque.
    pub block: Hash48,
    /// Altura.
    pub height: u64,
    /// Posición en el bloque (0 = coinbase).
    pub position: u32,
}

impl TxLocation {
    pub(crate) fn to_bytes(self) -> Vec<u8> {
        let mut v = Vec::with_capacity(60);
        v.extend_from_slice(&self.block.0);
        v.extend_from_slice(&self.height.to_le_bytes());
        v.extend_from_slice(&self.position.to_le_bytes());
        v
    }

    pub(crate) fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() != 60 {
            return None;
        }
        Some(Self {
            block: Hash48(b.get(0..48)?.try_into().ok()?),
            height: u64::from_le_bytes(b.get(48..56)?.try_into().ok()?),
            position: u32::from_le_bytes(b.get(56..60)?.try_into().ok()?),
        })
    }
}

/// Una salida que pagó a un compromiso, y quién la gastó.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddrOutput {
    /// Salida.
    pub outpoint: OutPoint,
    /// Valor en quanta.
    pub value: u64,
    /// Altura del bloque.
    pub height: u64,
    /// Posición de la tx en el bloque.
    pub position: u32,
    /// ¿Coinbase?
    pub coinbase: bool,
    /// Gasto confirmado: (txid, entrada, altura).
    pub spent_by: Option<(Hash48, u32, u64)>,
}

/// Un movimiento confirmado de un compromiso: una tx que le paga o que gasta sus salidas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddrEvent {
    /// Altura.
    pub height: u64,
    /// Posición de la tx en el bloque.
    pub position: u32,
    /// txid.
    pub txid: Hash48,
    /// `Ok(vout)` si es una salida que le paga, `Err(entrada)` si es un gasto.
    pub what: Result<u32, u32>,
    /// Valor de la salida (o de la salida gastada).
    pub value: u64,
    /// Coinbase (solo salidas).
    pub coinbase: bool,
    /// Salida gastada (solo gastos).
    pub prevout: Option<OutPoint>,
}

const KIND_OUT: u8 = 0;
const KIND_SPEND: u8 = 1;

/// Clave de `addrindex`: compromiso (48) ‖ altura (8, BE) ‖ posición (4, BE) ‖ tipo (1) ‖ n.º de
/// salida o entrada (4, BE). El orden de las claves es el de la cadena.
fn addr_key(c: &Hash48, height: u64, position: u32, kind: u8, n: u32) -> Vec<u8> {
    let mut k = Vec::with_capacity(65);
    k.extend_from_slice(&c.0);
    k.extend_from_slice(&height.to_be_bytes());
    k.extend_from_slice(&position.to_be_bytes());
    k.push(kind);
    k.extend_from_slice(&n.to_be_bytes());
    k
}

/// Lee un registro de `addrindex`.
pub(crate) fn decode_addr(k: &[u8], v: &[u8]) -> Option<AddrEvent> {
    if k.len() != 65 {
        return None;
    }
    let height = u64::from_be_bytes(k.get(48..56)?.try_into().ok()?);
    let position = u32::from_be_bytes(k.get(56..60)?.try_into().ok()?);
    let kind = *k.get(60)?;
    let n = u32::from_be_bytes(k.get(61..65)?.try_into().ok()?);
    let txid = Hash48(v.get(0..48)?.try_into().ok()?);
    match kind {
        KIND_OUT if v.len() == 57 => Some(AddrEvent {
            height,
            position,
            txid,
            what: Ok(n),
            value: u64::from_le_bytes(v.get(48..56)?.try_into().ok()?),
            coinbase: *v.get(56)? == 1,
            prevout: None,
        }),
        KIND_SPEND if v.len() == 108 => Some(AddrEvent {
            height,
            position,
            txid,
            what: Err(n),
            value: u64::from_le_bytes(v.get(100..108)?.try_into().ok()?),
            coinbase: false,
            prevout: Some(OutPoint {
                txid: Hash48(v.get(48..96)?.try_into().ok()?),
                vout: u32::from_le_bytes(v.get(96..100)?.try_into().ok()?),
            }),
        }),
        _ => None,
    }
}

/// Registros de `addrindex` del bloque `b` en `height`: (compromiso, clave, valor), en el orden
/// de la cadena. Con `filter`, solo los de esos compromisos (la cartera vigilada).
pub(crate) fn addr_entries(
    b: &Block,
    height: u64,
    spent: &HashMap<OutPoint, TxOut>,
    filter: Option<&std::collections::HashSet<Hash48>>,
) -> Vec<(Hash48, Vec<u8>, Vec<u8>)> {
    let keep = |c: &Hash48| filter.is_none_or(|f| f.contains(c));
    let mut out = Vec::new();
    for (ti, tx) in b.txs.iter().enumerate() {
        let position = u32::try_from(ti).unwrap_or(u32::MAX);
        let txid = ids::txid(tx);
        if ti > 0 {
            for (n, i) in tx.inputs.iter().enumerate() {
                let Some(o) = spent.get(&i.prevout) else {
                    continue;
                };
                if !keep(&o.commitment) {
                    continue;
                }
                let n = u32::try_from(n).unwrap_or(u32::MAX);
                let mut v = Vec::with_capacity(108);
                v.extend_from_slice(&txid.0);
                v.extend_from_slice(&i.prevout.txid.0);
                v.extend_from_slice(&i.prevout.vout.to_le_bytes());
                v.extend_from_slice(&o.value.0.to_le_bytes());
                out.push((
                    o.commitment,
                    addr_key(&o.commitment, height, position, KIND_SPEND, n),
                    v,
                ));
            }
        }
        for (n, o) in tx.outputs.iter().enumerate() {
            // Los commits de commit-reveal (valor 0) no son pagos.
            if o.is_commit() || o.value.0 == 0 || !keep(&o.commitment) {
                continue;
            }
            let n = u32::try_from(n).unwrap_or(u32::MAX);
            let mut v = Vec::with_capacity(57);
            v.extend_from_slice(&txid.0);
            v.extend_from_slice(&o.value.0.to_le_bytes());
            v.push(u8::from(ti == 0));
            out.push((
                o.commitment,
                addr_key(&o.commitment, height, position, KIND_OUT, n),
                v,
            ));
        }
    }
    out
}

/// Escrituras (o borrados, si `undo`) de los índices `idx` para el bloque `b` en `height`.
/// `spent` da la salida que gastó cada entrada (también las creadas en el mismo bloque).
pub(crate) fn block_ops(
    b: &Block,
    id: &Hash48,
    height: u64,
    spent: &HashMap<OutPoint, TxOut>,
    idx: Indices,
    undo: bool,
) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut put = |col: Column, k: Vec<u8>, v: Vec<u8>| {
        ops.push(if undo {
            Op::Delete(col, k)
        } else {
            Op::Put(col, k, v)
        });
    };
    for (ti, tx) in b.txs.iter().enumerate() {
        let position = u32::try_from(ti).unwrap_or(u32::MAX);
        let txid = ids::txid(tx);
        if idx.tx {
            let loc = TxLocation {
                block: *id,
                height,
                position,
            };
            put(Column::TxIndex, txid.0.to_vec(), loc.to_bytes());
        }
    }
    if idx.addr {
        for (_, k, v) in addr_entries(b, height, spent, None) {
            put(Column::AddrIndex, k, v);
        }
    }
    ops
}

/// Salidas gastadas por `b` a partir de sus datos de deshacer (las monedas que borró del UTXO)
/// y de sus propias salidas (las creadas y gastadas en el mismo bloque no van al deshacer).
pub(crate) fn spent_from_undo(b: &Block, undo: &[(OutPoint, TxOut)]) -> HashMap<OutPoint, TxOut> {
    let mut m: HashMap<OutPoint, TxOut> = undo.iter().cloned().collect();
    for tx in &b.txs {
        let txid = ids::txid(tx);
        for (vout, o) in tx.outputs.iter().enumerate() {
            m.entry(OutPoint {
                txid,
                vout: u32::try_from(vout).unwrap_or(u32::MAX),
            })
            .or_insert_with(|| o.clone());
        }
    }
    m
}

/// Salidas de un compromiso a partir de sus registros, con su gasto si lo hay.
pub fn outputs_from_events(events: &[AddrEvent]) -> Vec<AddrOutput> {
    let mut outs: Vec<AddrOutput> = Vec::new();
    let mut by_op: HashMap<OutPoint, usize> = HashMap::new();
    for e in events {
        if let Ok(vout) = e.what {
            let op = OutPoint { txid: e.txid, vout };
            by_op.insert(op, outs.len());
            outs.push(AddrOutput {
                outpoint: op,
                value: e.value,
                height: e.height,
                position: e.position,
                coinbase: e.coinbase,
                spent_by: None,
            });
        }
    }
    for e in events {
        if let (Err(n), Some(prev)) = (e.what, e.prevout)
            && let Some(&i) = by_op.get(&prev)
            && let Some(o) = outs.get_mut(i)
        {
            o.spent_by = Some((e.txid, n, e.height));
        }
    }
    outs
}
