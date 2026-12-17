//! Estado de la cadena: UTXO persistente, aplicar y deshacer bloques, índice de commits.
//!
//! Regla de oro: el estado solo cambia en [`ChainState::apply_block`] y
//! [`ChainState::undo_block`], cada uno en **un** lote atómico de almacenamiento.
#![forbid(unsafe_code)]

pub mod chain;
pub mod index;
pub mod indices;

pub use chain::{Chain, ChainError, ChainEvent};
pub use indices::{AddrEvent, AddrOutput, Indices, TxLocation};

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use quantic_consensus::{
    UtxoView,
    commit_reveal::{CommitIndex, CommitRecord, MAX_COMMITS_PER_KEY},
    validation::{Coin, ConnectSummary},
};
use quantic_crypto::ids;
use quantic_primitives::{
    Block, Decodable, Encodable, Hash48, OutPoint, TxOut,
    encode::{DecodeError, Reader},
};
use quantic_storage::{Column, KvStore, Op, StorageError, for_each_prefix};
use thiserror::Error;

/// Errores.
#[derive(Debug, Error)]
pub enum ChainStateError {
    /// Almacenamiento.
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// Datos corruptos en disco.
    #[error("datos corruptos: {0}")]
    Corrupt(#[from] DecodeError),
}

fn key(op: &OutPoint) -> Vec<u8> {
    op.to_bytes()
}

/// Bytes de un registro de commit: altura (8) ‖ posición (4) ‖ salida (4) ‖ C (48).
const COMMIT_RECORD_BYTES: usize = 64;

fn encode_commit(r: &CommitRecord, out: &mut Vec<u8>) {
    out.extend_from_slice(&r.height.to_le_bytes());
    out.extend_from_slice(&r.tx_index.to_le_bytes());
    out.extend_from_slice(&r.vout.to_le_bytes());
    out.extend_from_slice(&r.c.0);
}

fn decode_commit(b: &[u8]) -> Option<CommitRecord> {
    if b.len() != COMMIT_RECORD_BYTES {
        return None;
    }
    Some(CommitRecord {
        height: u64::from_le_bytes(b.get(0..8)?.try_into().ok()?),
        tx_index: u32::from_le_bytes(b.get(8..12)?.try_into().ok()?),
        vout: u32::from_le_bytes(b.get(12..16)?.try_into().ok()?),
        c: Hash48(b.get(16..64)?.try_into().ok()?),
    })
}

/// Lista de commits de una clave. Estricta: un largo que no cuadra o más de
/// `MAX_COMMITS_PER_KEY` registros es corrupción.
fn decode_commit_list(b: &[u8]) -> Result<Vec<CommitRecord>, ChainStateError> {
    if !b.len().is_multiple_of(COMMIT_RECORD_BYTES)
        || b.len() / COMMIT_RECORD_BYTES > MAX_COMMITS_PER_KEY
    {
        return Err(DecodeError::Invalid("lista de commits").into());
    }
    b.chunks(COMMIT_RECORD_BYTES)
        .map(|c| decode_commit(c).ok_or(DecodeError::Invalid("commit").into()))
        .collect()
}

/// Clave del registro de deshacer de commits consumidos por un bloque.
pub(crate) fn undo_commits_key(id: &Hash48) -> Vec<u8> {
    [id.0.as_slice(), b"commits"].concat()
}

fn encode_coin(c: &Coin) -> Vec<u8> {
    let mut v = Vec::new();
    c.out.encode(&mut v);
    c.height.encode(&mut v);
    v.push(u8::from(c.coinbase));
    v
}

fn decode_coin(b: &[u8]) -> Result<Coin, DecodeError> {
    let mut r = Reader::new(b);
    let out = TxOut::decode(&mut r)?;
    let height = u64::decode(&mut r)?;
    let coinbase = u8::decode(&mut r)? == 1;
    Ok(Coin {
        out,
        height,
        coinbase,
    })
}

/// Monedas de unos datos de deshacer (`outpoint ‖ salida ‖ altura ‖ coinbase`, repetido).
pub(crate) fn decode_undo(undo: &[u8]) -> Result<Vec<(OutPoint, Coin)>, DecodeError> {
    let mut out = Vec::new();
    let mut r = Reader::new(undo);
    while !r.is_empty() {
        let op = OutPoint::decode(&mut r)?;
        let o = TxOut::decode(&mut r)?;
        let height = u64::decode(&mut r)?;
        let coinbase = u8::decode(&mut r)? == 1;
        out.push((
            op,
            Coin {
                out: o,
                height,
                coinbase,
            },
        ));
    }
    Ok(out)
}

/// Estado de la cadena sobre un [`KvStore`].
pub struct ChainState {
    store: Arc<dyn KvStore>,
    indices: Indices,
}

impl ChainState {
    /// Nuevo estado (sin índices opcionales: los enciende [`Chain::set_indices`]).
    pub fn new(store: Arc<dyn KvStore>) -> Self {
        Self {
            store,
            indices: Indices::default(),
        }
    }

    /// Índices que se mantienen al aplicar y deshacer bloques.
    pub fn indices(&self) -> Indices {
        self.indices
    }

    /// Cambia qué índices se mantienen desde el próximo bloque, **sin reconstruirlos**: el nodo
    /// usa [`Chain::set_indices`], que reconstruye lo que falta. Esto es para pruebas.
    pub fn set_indices(&mut self, i: Indices) {
        self.indices = i;
    }

    /// Dónde está la tx confirmada `txid` (`txindex`). `None` si no está o el índice está
    /// apagado.
    pub fn tx_location(&self, txid: &Hash48) -> Result<Option<TxLocation>, ChainStateError> {
        if !self.indices.tx {
            return Ok(None);
        }
        match self.store.get(Column::TxIndex, &txid.0)? {
            Some(b) => Ok(Some(
                TxLocation::from_bytes(&b).ok_or(DecodeError::Invalid("txindex"))?,
            )),
            None => Ok(None),
        }
    }

    /// Movimientos confirmados del compromiso `c` en orden de la cadena (`addrindex`; vacío si
    /// está apagado). Un registro ilegible es un error, no se salta.
    pub fn addr_events(&self, c: &Hash48) -> Result<Vec<AddrEvent>, ChainStateError> {
        let mut out = Vec::new();
        if !self.indices.addr {
            return Ok(out);
        }
        let mut bad = false;
        for_each_prefix(self.store.as_ref(), Column::AddrIndex, &c.0, &mut |k, v| {
            match indices::decode_addr(k, v) {
                Some(e) => {
                    out.push(e);
                    true
                }
                None => {
                    bad = true;
                    false
                }
            }
        })?;
        if bad {
            return Err(DecodeError::Invalid("addrindex").into());
        }
        Ok(out)
    }

    /// Punta aplicada: (id, altura). `None` si todavía no se aplicó ningún bloque.
    pub fn tip(&self) -> Result<Option<(Hash48, u64)>, ChainStateError> {
        let Some(b) = self.store.get(Column::Meta, b"tip")? else {
            return Ok(None);
        };
        let mut r = Reader::new(&b);
        let id = Hash48::decode(&mut r)?;
        let h = u64::from_le_bytes(r.array()?);
        Ok(Some((id, h)))
    }

    /// Fija el génesis como punta (no toca el UTXO: su coinbase no se puede gastar).
    pub fn set_genesis(&self, id: &Hash48) -> Result<(), ChainStateError> {
        self.store.write(vec![Op::Put(
            Column::Meta,
            b"tip".to_vec(),
            [id.0.as_slice(), &0u64.to_le_bytes()].concat(),
        )])?;
        Ok(())
    }

    /// Altura de la punta (0 sin bloques).
    pub fn tip_height(&self) -> u64 {
        self.tip().ok().flatten().map_or(0, |(_, h)| h)
    }

    /// Monedas sin gastar cuyo compromiso está en `commitments` (para la cartera). Con
    /// `addrindex` lee solo esos compromisos; sin él recorre todo el UTXO y cuesta en proporción
    /// a su tamaño. Un registro ilegible es un error, no se salta.
    pub fn coins_with_commitments(
        &self,
        commitments: &HashSet<Hash48>,
    ) -> Result<Vec<(OutPoint, Coin)>, ChainStateError> {
        let mut out = Vec::new();
        if self.indices.addr {
            for c in commitments {
                for o in indices::outputs_from_events(&self.addr_events(c)?) {
                    // El UTXO manda: el índice solo dice dónde mirar.
                    if o.spent_by.is_none()
                        && let Some(b) = self.store.get(Column::Utxo, &key(&o.outpoint))?
                    {
                        out.push((o.outpoint, decode_coin(&b)?));
                    }
                }
            }
            return Ok(out);
        }
        let mut bad: Option<DecodeError> = None;
        self.store.for_each(Column::Utxo, &mut |k, v| {
            let coin = match decode_coin(v) {
                Ok(c) => c,
                Err(e) => {
                    bad = Some(e);
                    return false;
                }
            };
            if commitments.contains(&coin.out.commitment) {
                match OutPoint::from_bytes(k) {
                    Ok(op) => out.push((op, coin)),
                    Err(e) => {
                        bad = Some(e);
                        return false;
                    }
                }
            }
            true
        })?;
        if let Some(e) = bad {
            return Err(e.into());
        }
        Ok(out)
    }

    /// Aplica un bloque ya validado por `connect_block`.
    pub fn apply_block(
        &self,
        b: &Block,
        height: u64,
        s: &ConnectSummary,
    ) -> Result<(), ChainStateError> {
        let mut batch = Vec::new();
        let mut undo = Vec::new();
        // Salidas creadas y gastadas en este mismo bloque: no entran al UTXO ni al deshacer.
        // (Antes se escribían después del borrado y quedaban vivas: doble gasto en el bloque
        // siguiente.)
        let created: HashSet<Hash48> = b.txs.iter().map(ids::txid).collect();
        let spent_here: HashSet<OutPoint> = s
            .spent
            .iter()
            .map(|(op, _)| *op)
            .filter(|op| created.contains(&op.txid))
            .collect();
        for (op, coin) in &s.spent {
            if spent_here.contains(op) {
                continue;
            }
            batch.push(Op::Delete(Column::Utxo, key(op)));
            op.encode(&mut undo);
            undo.extend_from_slice(&encode_coin(coin));
        }
        // Commits: primero se consumen los que usó el bloque (siempre los más antiguos), después
        // se agregan los nuevos, en orden de posición.
        let mut lists: HashMap<Hash48, Vec<CommitRecord>> = HashMap::new();
        let mut consumed = Vec::new();
        for k in &s.commits_used {
            let l = self.commit_list(&mut lists, k)?;
            if !l.is_empty() {
                let r = l.remove(0);
                k.encode(&mut consumed);
                encode_commit(&r, &mut consumed);
            }
        }
        for (ti, tx) in b.txs.iter().enumerate() {
            let txid = ids::txid(tx);
            for (vout, o) in tx.outputs.iter().enumerate() {
                let op = OutPoint {
                    txid,
                    vout: vout as u32,
                };
                if o.is_commit() {
                    // Salida de valor 0 = commit de commit-reveal: no entra al UTXO.
                    let l = self.commit_list(&mut lists, &o.commitment)?;
                    if l.len() < MAX_COMMITS_PER_KEY {
                        l.push(CommitRecord {
                            height,
                            tx_index: ti as u32,
                            vout: vout as u32,
                            c: o.reveal.unwrap_or(Hash48::ZERO),
                        });
                    }
                    continue;
                }
                if spent_here.contains(&op) {
                    continue;
                }
                let coin = Coin {
                    out: o.clone(),
                    height,
                    coinbase: ti == 0,
                };
                batch.push(Op::Put(Column::Utxo, key(&op), encode_coin(&coin)));
            }
        }
        let id = ids::block_id(&b.header);
        if self.indices.any() {
            let spent: HashMap<OutPoint, TxOut> =
                s.spent.iter().map(|(op, c)| (*op, c.out.clone())).collect();
            batch.extend(indices::block_ops(
                b,
                &id,
                height,
                &spent,
                self.indices,
                false,
            ));
        }
        Self::write_commit_lists(lists, &mut batch);
        if !consumed.is_empty() {
            batch.push(Op::Put(Column::Undo, undo_commits_key(&id), consumed));
        }
        batch.push(Op::Put(Column::Undo, id.0.to_vec(), undo));
        batch.push(Op::Put(
            Column::Meta,
            b"tip".to_vec(),
            [id.0.as_slice(), &height.to_le_bytes()].concat(),
        ));
        self.store.write(batch)?;
        Ok(())
    }

    /// Deshace el bloque de la punta (reorganización ≤ 20 bloques).
    pub fn undo_block(&self, b: &Block, prev_tip: (Hash48, u64)) -> Result<(), ChainStateError> {
        let id = ids::block_id(&b.header);
        let mut batch = Vec::new();
        // Commits: se quitan los que agregó el bloque y vuelven al frente los que consumió.
        let mut lists: HashMap<Hash48, Vec<CommitRecord>> = HashMap::new();
        for (ti, tx) in b.txs.iter().enumerate() {
            for (vout, o) in tx.outputs.iter().enumerate() {
                if o.is_commit() {
                    let l = self.commit_list(&mut lists, &o.commitment)?;
                    l.retain(|r| {
                        !(r.height == prev_tip.1 + 1
                            && r.tx_index == ti as u32
                            && r.vout == vout as u32)
                    });
                }
            }
        }
        let consumed = self
            .store
            .get(Column::Undo, &undo_commits_key(&id))?
            .unwrap_or_default();
        if !consumed.len().is_multiple_of(48 + COMMIT_RECORD_BYTES) {
            return Err(DecodeError::Invalid("deshacer commits").into());
        }
        for chunk in consumed.chunks(48 + COMMIT_RECORD_BYTES).rev() {
            let (k, r) = chunk.split_at(48);
            let k = Hash48(k.try_into().map_err(|_| DecodeError::Invalid("clave"))?);
            let r = decode_commit(r).ok_or(DecodeError::Invalid("commit"))?;
            self.commit_list(&mut lists, &k)?.insert(0, r);
        }
        Self::write_commit_lists(lists, &mut batch);
        batch.push(Op::Delete(Column::Undo, undo_commits_key(&id)));
        for tx in &b.txs {
            let txid = ids::txid(tx);
            for (vout, o) in tx.outputs.iter().enumerate() {
                if o.is_commit() {
                    continue;
                } else {
                    batch.push(Op::Delete(
                        Column::Utxo,
                        key(&OutPoint {
                            txid,
                            vout: vout as u32,
                        }),
                    ));
                }
            }
        }
        let undo = self.store.get(Column::Undo, &id.0)?.unwrap_or_default();
        let created: HashSet<Hash48> = b.txs.iter().map(ids::txid).collect();
        if self.indices.any() {
            let coins = decode_undo(&undo)?;
            let list: Vec<(OutPoint, TxOut)> =
                coins.into_iter().map(|(op, c)| (op, c.out)).collect();
            let spent = indices::spent_from_undo(b, &list);
            batch.extend(indices::block_ops(
                b,
                &id,
                prev_tip.1 + 1,
                &spent,
                self.indices,
                true,
            ));
        }
        let mut r = Reader::new(&undo);
        while !r.is_empty() {
            let op = OutPoint::decode(&mut r)?;
            let out = TxOut::decode(&mut r)?;
            let height = u64::decode(&mut r)?;
            let cb = u8::decode(&mut r)? == 1;
            // Una moneda que creó este mismo bloque no vuelve (datos de deshacer anteriores a la
            // corrección la incluían).
            if created.contains(&op.txid) {
                continue;
            }
            batch.push(Op::Put(
                Column::Utxo,
                key(&op),
                encode_coin(&Coin {
                    out,
                    height,
                    coinbase: cb,
                }),
            ));
        }
        batch.push(Op::Delete(Column::Undo, id.0.to_vec()));
        batch.push(Op::Put(
            Column::Meta,
            b"tip".to_vec(),
            [prev_tip.0.0.as_slice(), &prev_tip.1.to_le_bytes()].concat(),
        ));
        self.store.write(batch)?;
        Ok(())
    }
}

impl ChainState {
    /// Lista de commits de `k`, cargada una vez por lote.
    fn commit_list<'a>(
        &self,
        lists: &'a mut HashMap<Hash48, Vec<CommitRecord>>,
        k: &Hash48,
    ) -> Result<&'a mut Vec<CommitRecord>, ChainStateError> {
        if !lists.contains_key(k) {
            let l = match self.store.get(Column::Commits, &k.0)? {
                Some(b) => decode_commit_list(&b)?,
                None => Vec::new(),
            };
            lists.insert(*k, l);
        }
        lists
            .get_mut(k)
            .ok_or(ChainStateError::Corrupt(DecodeError::Invalid("commits")))
    }

    fn write_commit_lists(lists: HashMap<Hash48, Vec<CommitRecord>>, batch: &mut Vec<Op>) {
        for (k, l) in lists {
            if l.is_empty() {
                batch.push(Op::Delete(Column::Commits, k.0.to_vec()));
            } else {
                let mut v = Vec::with_capacity(l.len() * COMMIT_RECORD_BYTES);
                for r in &l {
                    encode_commit(r, &mut v);
                }
                batch.push(Op::Put(Column::Commits, k.0.to_vec(), v));
            }
        }
    }
}

impl UtxoView for ChainState {
    fn coin(&self, op: &OutPoint) -> Option<Coin> {
        // Un error de disco se trata como "no existe": el bloque se rechaza, nunca se acepta.
        self.store
            .get(Column::Utxo, &key(op))
            .ok()
            .flatten()
            .and_then(|b| decode_coin(&b).ok())
    }
}

impl CommitIndex for ChainState {
    // Un error de disco o una lista corrupta se tratan como "sin commit": con la válvula activa
    // el gasto se rechaza, nunca se acepta.
    fn oldest_commit(&self, key: &Hash48) -> Option<CommitRecord> {
        let b = self.store.get(Column::Commits, &key.0).ok().flatten()?;
        decode_commit_list(&b).ok()?.first().copied()
    }
}
